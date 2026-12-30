// LD_PRELOAD shim: runs an unmodified server in simulated time. Its threads take turns in a fixed order on one
// kernel thread, the clock stands still while any of them works and jumps to the next timer once all of them wait. Random bytes come from SIM_SEED.
// Whatever would still see real time or wait on it kills the process: rdtsc (also the vDSO clocks) and the syscalls in trap().
#define _GNU_SOURCE
#undef _FORTIFY_SOURCE
#include <asm/prctl.h>
#include <dlfcn.h>
#include <errno.h>
#include <execinfo.h>
#include <fcntl.h>
#include <linux/filter.h>
#include <linux/futex.h>
#include <linux/seccomp.h>
#include <poll.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/ucontext.h>
#include <time.h>
#include <unistd.h>

#define EXPORT __attribute__((visibility("default")))
#define NS 1000000000LL
#define NEVER INT64_MAX
#define OURS 0x51A1 // unused 6th syscall argument that tells trap() the shim itself is polling
enum { FREE, READY, RUNNING, FUTEX, POLL, SLEEP, JOIN, DONE };
struct cleanup {
    void (*run)(void *);
    void *object;
    struct cleanup *next;
};
static struct thread {
    int state, timed_out, detached;
    uint32_t *addr, mask;
    void *stack; // saved stack pointer while another thread has its turn
    uint32_t *leave; // tells the kernel thread, which only lends its stack and thread-locals, to end
    struct cleanup *cleanups;
    void *result;
    int64_t deadline;
    uint64_t since; // order in which waits began
    struct pollfd *fds;
    int nfds;
    pthread_t id, target;
    void *(*start)(void *);
    void *arg;
} T[1024];
static int threads = 1;
static int self;
static struct thread *done; // finished; its kernel thread may leave once nobody runs on its stack
static int64_t now, epoch, end = NEVER;
static uint64_t order, seed;
static int (*real_atexit)(void (*)(void *), void *, void *);
static int (*real_create)(pthread_t *, const pthread_attr_t *, void *(*)(void *), void *);
static int (*real_join)(pthread_t, void **), (*real_open)(const char *, int, ...);
#define START (1000000 * NS) // monotonic time at launch; Instants may lie before it

static long sys(long n, long a, long b, long c, long d, long e, long f) {
    long r;
    register long r10 __asm__("r10") = d, r8 __asm__("r8") = e, r9 __asm__("r9") = f;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c), "r"(r10), "r"(r8), "r"(r9) : "rcx", "r11", "memory");
    return r;
}
static long result(long r) {
    if (r < 0 && r > -4096) return errno = -r, -1;
    return r;
}
static void die(const char *what) {
    void *at[48];
    dprintf(2, "sim-clock: %s, %.3f s after launch, thread %d\n", what, now / 1e9, self);
    backtrace_symbols_fd(at, backtrace(at, 48), 2);
    signal(SIGABRT, SIG_DFL);
    abort();
}

// Saves the callee's registers and stack pointer in *from and continues on the stack `to`.
void swap(void **from, void *to);
__asm__(".text\n.type swap,@function\nswap:\n push %rbp\n push %rbx\n push %r12\n push %r13\n push %r14\n push %r15\n mov %rsp,(%rdi)\n"
        " mov %rsi,%rsp\n pop %r15\n pop %r14\n pop %r13\n pop %r12\n pop %rbx\n pop %rbp\n ret\n");
static void settle(void) {
    if (!done) return;
    struct thread *t = done;
    done = NULL;
    __atomic_store_n(t->leave, 1, __ATOMIC_SEQ_CST);
    sys(SYS_futex, (long)t->leave, FUTEX_WAKE | FUTEX_PRIVATE_FLAG, 1, 0, 0, 0);
    real_join(t->id, &t->result); // so that nothing ever runs beside the simulation
}
static int polled(struct pollfd *fds, int n, int block) {
    return sys(SYS_poll, (long)fds, n, block ? -1 : 0, 0, 0, OURS);
}
// Puts the calling thread in `state` and returns when it is its turn again.
static void turn(int state, int64_t deadline) {
    struct thread *me = &T[self];
    me->state = state, me->deadline = deadline, me->since = order++, me->timed_out = 0;
    int next;
    for (;;) {
        next = -1;
        for (int i = 0; i < threads; i++)
            if (T[i].state == READY && (next < 0 || T[i].since < T[next].since)) next = i;
        if (next >= 0) break;
        struct pollfd fds[256];
        int n = 0;
        int64_t soonest = NEVER;
        for (int i = 0; i < threads; i++) {
            if (T[i].state < FUTEX || T[i].state > JOIN) continue;
            if (T[i].deadline < soonest) soonest = T[i].deadline;
            if (T[i].state != POLL) continue;
            if (n + T[i].nfds > 256) die("too many polled files");
            memcpy(fds + n, T[i].fds, T[i].nfds * sizeof *fds), n += T[i].nfds;
        }
        if (soonest == NEVER && !n) die("deadlock: every thread waits and nothing will wake one");
        if (end < soonest) soonest = end;
        if (n && polled(fds, n, soonest == NEVER) > 0) {
            n = 0;
            for (int i = 0; i < threads; i++) {
                if (T[i].state != POLL) continue;
                for (int k = 0; k < T[i].nfds; k++)
                    if (fds[n + k].revents) T[i].state = READY;
                n += T[i].nfds;
            }
            continue;
        }
        if (soonest == NEVER) continue; // a signal ended the blocking poll
        if (soonest > now) now = soonest;
        if (now >= end) end = NEVER, dprintf(2, "sim-clock: end\n"), kill(getpid(), SIGTERM);
        for (int i = 0; i < threads; i++)
            if (T[i].state >= FUTEX && T[i].state <= JOIN && T[i].deadline <= now) T[i].state = READY, T[i].timed_out = 1;
    }
    if (next == self) {
        me->state = RUNNING;
        return;
    }
    if (state == DONE) done = me;
    self = next, T[next].state = RUNNING;
    sys(SYS_arch_prctl, ARCH_SET_FS, T[next].id, 0, 0, 0, 0); // glibc's pthread_t is the thread-local base
    swap(&me->stack, T[next].stack);
    settle();
}
static void ready(struct thread *t) { t->state = READY, t->since = order++; }

static long futex(uint32_t *addr, int op, uint32_t val, const struct timespec *t, uint32_t mask) {
    int cmd = op & ~(FUTEX_PRIVATE_FLAG | FUTEX_CLOCK_REALTIME);
    if (cmd == FUTEX_WAIT || cmd == FUTEX_WAIT_BITSET) {
        if (*addr != val) return errno = EAGAIN, -1;
        int64_t at = NEVER;
        if (t) at = t->tv_sec * NS + t->tv_nsec + (cmd == FUTEX_WAIT ? now : op & FUTEX_CLOCK_REALTIME ? -epoch : -START);
        T[self].addr = addr, T[self].mask = cmd == FUTEX_WAIT ? ~0u : mask;
        turn(FUTEX, at);
        return T[self].timed_out ? (errno = ETIMEDOUT, -1) : 0;
    }
    if (cmd != FUTEX_WAKE && cmd != FUTEX_WAKE_BITSET) die("unsupported futex operation");
    if (cmd == FUTEX_WAKE) mask = ~0u;
    uint32_t woken = 0;
    while (woken < val) {
        int first = -1;
        for (int i = 0; i < threads; i++)
            if (T[i].state == FUTEX && T[i].addr == addr && T[i].mask & mask && (first < 0 || T[i].since < T[first].since)) first = i;
        if (first < 0) break;
        ready(&T[first]), woken++;
    }
    return woken;
}
static void fill(unsigned char *p, size_t n) {
    for (size_t i = 0; i < n; i++) {
        uint64_t z = seed += 0x9E3779B97F4A7C15ull;
        z = (z ^ z >> 30) * 0xBF58476D1CE4E5B9ull, z = (z ^ z >> 27) * 0x94D049BB133111EBull;
        p[i] = z ^ z >> 31;
    }
}
EXPORT ssize_t getrandom(void *p, size_t n, unsigned flags) { return fill(p, n), n; }
EXPORT int getentropy(void *p, size_t n) { return fill(p, n), 0; }
EXPORT long syscall(long n, ...) {
    va_list v;
    va_start(v, n);
    long a = va_arg(v, long), b = va_arg(v, long), c = va_arg(v, long), d = va_arg(v, long), e = va_arg(v, long), f = va_arg(v, long);
    va_end(v);
    if (n == SYS_futex) return futex((uint32_t *)a, b, c, (void *)d, f);
    if (n == SYS_getrandom) return getrandom((void *)a, b, c);
    return result(sys(n, a, b, c, d, e, f));
}

EXPORT int clock_gettime(clockid_t clock, struct timespec *t) {
    int wall = clock == CLOCK_REALTIME || clock == CLOCK_REALTIME_COARSE;
    int64_t at = now + (wall ? epoch : START);
    return *t = (struct timespec){at / NS, at % NS}, 0;
}
EXPORT int gettimeofday(struct timeval *t, void *zone) { return *t = (struct timeval){(epoch + now) / NS, (epoch + now) % NS / 1000}, 0; }
EXPORT time_t time(time_t *t) {
    time_t at = (epoch + now) / NS;
    return t ? *t = at : at;
}
EXPORT int clock_nanosleep(clockid_t clock, int flags, const struct timespec *t, struct timespec *rest) {
    int64_t at = t->tv_sec * NS + t->tv_nsec;
    turn(SLEEP, flags & TIMER_ABSTIME ? at - (clock == CLOCK_REALTIME ? epoch : START) : now + at);
    return 0;
}
EXPORT int nanosleep(const struct timespec *t, struct timespec *rest) { return clock_nanosleep(CLOCK_MONOTONIC, 0, t, rest); }
EXPORT int sched_yield(void) { return turn(READY, NEVER), 0; }
EXPORT int poll(struct pollfd *fds, nfds_t n, int ms) {
    int r = polled(fds, n, 0);
    if (r || !ms) return result(r);
    T[self].fds = fds, T[self].nfds = n;
    turn(POLL, ms < 0 ? NEVER : now + ms * 1000000LL);
    return result(polled(fds, n, 0));
}
EXPORT int epoll_wait(int ep, struct epoll_event *events, int max, int ms) {
    long r = sys(SYS_epoll_wait, ep, (long)events, max, 0, 0, 0);
    if (r || !ms) return result(r);
    struct pollfd fd = {ep, POLLIN, 0};
    T[self].fds = &fd, T[self].nfds = 1;
    turn(POLL, ms < 0 ? NEVER : now + ms * 1000000LL);
    return result(sys(SYS_epoll_wait, ep, (long)events, max, 0, 0, 0));
}

static void run(void) {
    settle();
    struct thread *me = &T[self];
    void *out = me->start(me->arg);
    for (struct cleanup *c; (c = me->cleanups); free(c)) me->cleanups = c->next, c->run(c->object);
    me->result = out;
    for (int i = 0; i < threads; i++)
        if (T[i].state == JOIN && pthread_equal(T[i].target, me->id)) ready(&T[i]);
    turn(DONE, NEVER);
}
static void await(uint32_t *flag) {
    while (!__atomic_load_n(flag, __ATOMIC_SEQ_CST)) sys(SYS_futex, (long)flag, FUTEX_WAIT | FUTEX_PRIVATE_FLAG, 0, 0, 0, 0);
}
static void *enter(void *slot) {
    uint32_t leave = 0;
    sigset_t all;
    sigfillset(&all), pthread_sigmask(SIG_SETMASK, &all, NULL); // a handler would run over the borrowed stack
    void **top = (void **)(((uintptr_t)&leave - 8192) & ~15ul) - 2;
    top[0] = (void *)run, top[1] = 0, memset(top - 6, 0, 6 * sizeof *top);
    T[(long)slot].stack = top - 6, T[(long)slot].leave = &leave;
    __atomic_store_n(&T[(long)slot].state, READY, __ATOMIC_SEQ_CST);
    sys(SYS_futex, (long)&T[(long)slot].state, FUTEX_WAKE | FUTEX_PRIVATE_FLAG, 1, 0, 0, 0);
    await(&leave);
    return T[(long)slot].result;
}
EXPORT int __cxa_thread_atexit_impl(void (*f)(void *), void *object, void *library) {
    if (!self) return real_atexit(f, object, library);
    struct cleanup *c = malloc(sizeof *c);
    *c = (struct cleanup){f, object, T[self].cleanups}, T[self].cleanups = c;
    return 0;
}
static int find(pthread_t id) {
    for (int i = 0; i < threads; i++)
        if (T[i].state != FREE && pthread_equal(T[i].id, id) && !T[i].detached) return i;
    die("unknown thread");
    return -1;
}
EXPORT int pthread_create(pthread_t *id, const pthread_attr_t *attr, void *(*start)(void *), void *arg) {
    int i = 0;
    while (i < threads && T[i].state != FREE && !(T[i].state == DONE && T[i].detached)) i++;
    if (i == 1024) die("too many threads");
    if (i == threads) threads++;
    T[i] = (struct thread){.start = start, .arg = arg};
    int r = real_create(id, attr, enter, (void *)(long)i);
    if (r) return T[i].state = FREE, r;
    T[i].id = *id, T[i].since = order++;
    await((uint32_t *)&T[i].state);
    return 0;
}
EXPORT int pthread_join(pthread_t id, void **out) {
    int i = find(id);
    T[self].target = id;
    if (T[i].state != DONE) turn(JOIN, NEVER);
    if (out) *out = T[i].result;
    return T[i].state = FREE, 0;
}
EXPORT int pthread_detach(pthread_t id) { return T[find(id)].detached = 1, 0; }

// The same machine for every run: 4 processors, no thread priorities, no scheduler statistics; and no waiting for the disk.
EXPORT int sched_getaffinity(pid_t pid, size_t size, cpu_set_t *set) {
    memset(set, 0, size);
    for (int i = 0; i < 4; i++) CPU_SET_S(i, size, set);
    return 0;
}
EXPORT int sigaltstack(const stack_t *new, stack_t *old) {
    if (old) *old = (stack_t){.ss_flags = SS_DISABLE};
    return 0;
}
EXPORT int pthread_setname_np(pthread_t id, const char *name) { return 0; }
EXPORT int setpriority(int which, id_t who, int value) { return 0; }
EXPORT int fsync(int fd) { return 0; }
EXPORT int fdatasync(int fd) { return 0; }
EXPORT int open64(const char *path, int flags, ...) {
    va_list v;
    va_start(v, flags);
    int mode = va_arg(v, int);
    va_end(v);
    if (!strcmp(path, "/dev/urandom") || !strcmp(path, "/dev/random") || !strcmp(path, "/proc/thread-self/schedstat")) {
        char text[4096] = "0 0 0\n";
        int fd = memfd_create("sim", MFD_CLOEXEC);
        if (path[1] == 'd') fill((void *)text, sizeof text);
        if (write(fd, text, path[1] == 'd' ? sizeof text : 6) < 0) die("memfd");
        return lseek(fd, 0, SEEK_SET), fd;
    }
    return real_open(path, flags, mode);
}
EXPORT int open(const char *path, int flags, ...) {
    va_list v;
    va_start(v, flags);
    int mode = va_arg(v, int);
    va_end(v);
    return open64(path, flags, mode);
}

static void caught(int sig, siginfo_t *info, void *context) {
    unsigned char *at = (void *)((ucontext_t *)context)->uc_mcontext.gregs[REG_RIP];
    char what[80];
    if (sig == SIGSYS) snprintf(what, sizeof what, "real time through syscall %d", info->si_syscall), die(what);
    if (at[0] == 0x0F && (at[1] == 0x31 || (at[1] == 0x01 && at[2] == 0xF9))) die("real clock read (rdtsc)");
    signal(sig, SIG_DFL); // any other fault happens again and kills the process
}
#define LOAD(field) BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, field))
#define ON(value, yes, no) BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, value, yes, no)
#define KILL BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_TRAP)
#define ALLOW BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW)
#define NEVER_CALL(n) ON(SYS_##n, 0, 1), KILL
static void trap(void) {
    struct sock_filter code[] = {
        LOAD(nr),
        NEVER_CALL(clock_gettime), NEVER_CALL(gettimeofday), NEVER_CALL(time), NEVER_CALL(nanosleep), NEVER_CALL(clock_nanosleep),
        NEVER_CALL(timerfd_create), NEVER_CALL(timer_create), NEVER_CALL(setitimer), NEVER_CALL(alarm), NEVER_CALL(select),
        NEVER_CALL(pselect6), NEVER_CALL(ppoll), NEVER_CALL(epoll_pwait), NEVER_CALL(epoll_pwait2), NEVER_CALL(pause),
        NEVER_CALL(futex_waitv), NEVER_CALL(io_uring_setup),
        ON(SYS_poll, 0, 4), LOAD(args[5]), ON(OURS, 1, 0), KILL, ALLOW,
        ON(SYS_epoll_wait, 0, 4), LOAD(args[3]), ON(0, 1, 0), KILL, ALLOW,
        ON(SYS_futex, 0, 8), LOAD(args[1]), BPF_STMT(BPF_ALU | BPF_AND | BPF_K, 0x7F), ON(FUTEX_WAIT, 1, 0), ON(FUTEX_WAIT_BITSET, 0, 3),
        LOAD(args[3]), ON(0, 1, 0), KILL, ALLOW,
        ALLOW,
    };
    struct sock_fprog program = {sizeof code / sizeof *code, code};
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &program) || prctl(PR_SET_TSC, PR_TSC_SIGSEGV))
        die("cannot forbid the real clocks");
}
static int64_t number(const char *name) {
    const char *text = getenv(name);
    char *rest;
    int64_t value = text ? strtoll(text, &rest, 10) : 0;
    if (!text || !*text || *rest) dprintf(2, "sim-clock: %s must be a whole number\n", name), _exit(2);
    return value;
}
__attribute__((constructor)) static void begin(void) {
    T[0].state = RUNNING, T[0].id = pthread_self();
    seed = number("SIM_SEED"), epoch = number("SIM_EPOCH") * NS, end = number("SIM_SECONDS") * NS;
    real_create = dlsym(RTLD_NEXT, "pthread_create"), real_join = dlsym(RTLD_NEXT, "pthread_join");
    real_open = dlsym(RTLD_NEXT, "open64"), real_atexit = dlsym(RTLD_NEXT, "__cxa_thread_atexit_impl");
    void *warm[4];
    backtrace(warm, 4); // loads libgcc now; die() must not allocate
    struct sigaction action = {.sa_sigaction = caught, .sa_flags = SA_SIGINFO};
    sigaction(SIGSEGV, &action, NULL), sigaction(SIGSYS, &action, NULL);
    trap();
    dprintf(2, "sim-clock: simulated time, seed %lu, start %lld, %lld s\n", seed, epoch / NS, end / NS);
}
