"""The promises of scripts/sim/simclock.c: hours pass at once, the same way every time, and real time is fatal."""
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

PROGRAM = r'''
#define _GNU_SOURCE
#include <errno.h>
#include <linux/futex.h>
#include <poll.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/random.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>
static uint32_t word;
static __thread int mine;
static long now(clockid_t c) { struct timespec t; clock_gettime(c, &t); return t.tv_sec; }
static void *worker(void *n) {
    unsigned char dice;
    mine = (long)n;
    for (int i = 0; i < 40; i++) {
        getrandom(&dice, 1, 0);
        nanosleep(&(struct timespec){dice, 0}, NULL);
        printf("%d at %ld\n", mine, now(CLOCK_REALTIME));
    }
    return n;
}
int main(int argc, char **argv) {
    pthread_t t[8];
    if (!strcmp(argv[1], "rdtsc")) return __builtin_ia32_rdtsc();
    if (!strcmp(argv[1], "raw")) { struct timespec t; long r; __asm__("syscall" : "=a"(r) : "a"(SYS_clock_gettime), "D"(0), "S"(&t) : "rcx", "r11", "memory"); return r; }
    if (!strcmp(argv[1], "deadlock")) return syscall(SYS_futex, &word, FUTEX_WAIT, 0, NULL, NULL, 0);
    for (long i = 0; i < 8; i++) pthread_create(&t[i], NULL, worker, (void *)i);
    for (long i = 0; i < 8; i++) { void *out; pthread_join(t[i], &out); if ((long)out != i) return 3; }
    long before = now(CLOCK_MONOTONIC);
    if (syscall(SYS_futex, &word, FUTEX_WAIT, 0, &(struct timespec){3600, 0}, NULL, 0) != -1 || errno != ETIMEDOUT) return 4;
    if (poll(NULL, 0, 5000) || now(CLOCK_MONOTONIC) - before != 3605) return 5;
    return 0;
}
'''


class Simclock(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        root = Path(cls.folder.name)
        (root / 'program.c').write_text(PROGRAM)
        source = Path(__file__).parent / 'sim/simclock.c'
        subprocess.run(['gcc', '-O2', '-Wall', '-Werror', '-shared', '-fPIC', '-fvisibility=hidden', '-o', root / 'simclock.so', source], check=True)
        subprocess.run(['gcc', '-O2', '-o', root / 'program', root / 'program.c', '-lpthread'], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.folder.cleanup()

    def run_program(self, mode, seed=1):
        root = Path(self.folder.name)
        return subprocess.run([root / 'program', mode], capture_output=True, text=True, timeout=60, env=dict(
            LD_PRELOAD=str(root / 'simclock.so'), SIM_SEED=str(seed), SIM_EPOCH='1798653600', SIM_SECONDS='1000000'))

    def test_hours_pass_at_once_and_repeat(self):
        started = time.monotonic()
        first, second, other = self.run_program('work'), self.run_program('work'), self.run_program('work', 2)
        self.assertEqual((first.returncode, first.stdout.count('\n')), (0, 320), first.stderr)
        self.assertEqual(first.stdout, second.stdout)
        self.assertNotEqual(first.stdout, other.stdout)
        self.assertLess(time.monotonic() - started, 50)

    def test_real_time_and_deadlock_are_fatal(self):
        for mode, message in dict(rdtsc='real clock read', raw='real time through syscall 228', deadlock='deadlock').items():
            result = self.run_program(mode)
            self.assertEqual(result.returncode, -6, mode)
            self.assertIn(message, result.stderr)


if __name__ == '__main__':
    unittest.main()
