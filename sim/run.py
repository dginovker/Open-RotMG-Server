#!/usr/bin/env python3
"""Runs one or two unmodified server builds with a bot population in simulated time (see simclock.c).

RESULTS gets before/ and after/ with server.log, and `job`, as the soak scripts expect. Fails unless every side reached its end.
"""
import argparse
import calendar
import hashlib
import json
from pathlib import Path
import os
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent


def digest(log):
    """Hash of everything the server logged except its process id, port, paths and the state of the real machine: equal means the runs were the same."""
    whole = hashlib.sha256()
    for line in log.open('rb'):
        if not any(word in line for word in (b'"pid', b'"host snapshot"', b'127.0.0.1:', bytes(log.parent))):
            whole.update(line)
    return whole.hexdigest()[:16]


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('results', type=Path)
    p.add_argument('build', nargs='+', help='BINARY DATA [BINARY DATA]: before, after')
    p.add_argument('--client', type=Path, required=True, help='directory with index.html, client.swf and vendor/')
    p.add_argument('--minutes', type=int, default=60)
    p.add_argument('--map', type=int, default=7, help='realm_seed: which map, and the only seed the server itself has')
    p.add_argument('--seed', type=int, default=1, help='every other random choice; another seed is another sample')
    p.add_argument('--start', type=int, help='date and time in the simulation, unix seconds')
    p.add_argument('--db', type=Path, help='starting accounts for every side')
    for name, value in dict(population=80, veterans=5, traders=10, realms=2).items():
        p.add_argument('--' + name, type=int, default=value)
    p.add_argument('--real-before', action='store_true', help='run the before side in real time from now on, and simulate after from the same moment')
    p.add_argument('--after-env', action='append', default=[], metavar='NAME=VALUE', help='environment for the after side only')
    a = p.parse_args()
    if len(a.build) not in (2, 4):
        p.error('give BINARY DATA for one or two sides')
    if a.real_before:
        a.start = int(time.time())
    if a.db and not a.start:
        p.error('--db needs --start, a time shortly after those accounts were last saved: cooldowns and plans in them have dates')
    a.start = a.start or 1798653600
    a.results.mkdir(parents=True)
    library = a.results.resolve() / 'simclock.so'
    subprocess.run(['gcc', '-O2', '-Wall', '-shared', '-fPIC', '-fvisibility=hidden', '-o', library, HERE / 'simclock.c'], check=True)
    names = [Path(b).name.removeprefix('openrotmg-') for b in a.build[::2]]
    (a.results / 'job').write_text(f'{a.map} {names[0]} {names[-1]} quiet\n')
    servers, started = {}, time.monotonic()
    for i, side in enumerate(['before', 'after'][:len(names)]):
        d = a.results.resolve() / side
        (d / 'state').mkdir(parents=True, mode=0o700)
        (d / 'config.json').write_text(json.dumps(dict(
            bind='127.0.0.1:0', origin='http://127.0.0.1:1', data=str(Path(a.build[2 * i + 1]).resolve(strict=True)), client=str(a.client.resolve(strict=True)),
            state=str(d / 'state'), max_players=120, behind_proxy=False, bot_llm=False, bot_population=a.population, bot_veterans=a.veterans,
            bot_traders=a.traders, realm_seed=a.map, realm_count=a.realms)))
        if a.db:
            subprocess.run(['cp', '--no-preserve=mode', a.db.resolve(strict=True), d / 'state/game.db'], check=True)
            (d / 'state/game.db').chmod(0o600)
        real = a.real_before and side == 'before'
        clock = ['timeout', '--preserve-status', str(a.minutes * 60)] if real else [
            'setarch', '-R', 'env', f'LD_PRELOAD={library}', f'SIM_SEED={a.seed}', f'SIM_EPOCH={a.start}', f'SIM_SECONDS={a.minutes * 60}']
        servers[side] = subprocess.Popen(
            [*clock, Path(a.build[2 * i]).resolve(strict=True), '--config', 'config.json'],
            cwd=d, env={**os.environ, **(dict(pair.split('=', 1) for pair in a.after_env) if side == 'after' else {})}, stdout=(d / 'server.log').open('w'), stderr=(d / 'server.err').open('w'))
    failed, running, told = False, dict(servers), started
    while running:
        time.sleep(1)
        if time.monotonic() > told + 300:
            told = time.monotonic()
            print('simulated minutes so far:', ', '.join(f'{side} {minutes(a.results / side / "server.log", a.start):.1f}' for side in running), flush=True)
        for side, server in servers.items():
            if side in running:
                pid, status, used = os.wait4(server.pid, os.WNOHANG)
                if pid:
                    del running[side]
                    failed |= report(a, side, names[side == 'after'], status, used, time.monotonic() - started)
    sys.exit(failed)


def minutes(log, start):
    """Simulated minutes in the log so far."""
    with log.open('rb') as f:
        f.seek(max(0, log.stat().st_size - 100_000))
        times = [line[14:33].decode() for line in f.read().split(b'\n')[1:] if line.startswith(b'{"timestamp":"') and len(line) > 33]
    return (calendar.timegm(time.strptime(times[-1], '%Y-%m-%dT%H:%M:%S')) - start) / 60 if times else 0


def report(a, side, name, status, used, wall):
    d, cpu = a.results.resolve() / side, used.ru_utime + used.ru_stime
    messages = [line for line in (d / 'server.err').read_text().splitlines() if line.startswith('sim-clock:')]
    failed = status != 0 or messages[-1:] != ['sim-clock: end'] and not (a.real_before and side == 'before')
    print(f'{side} {name}: {"FAILED, " if failed else ""}{a.minutes} simulated minutes in {wall / 60:.1f} real ({a.minutes * 60 / wall:.2f}x), '
          f'{cpu / 60:.1f} cpu minutes, {used.ru_maxrss / 1024:.0f} MB, log {digest(d / "server.log")}', flush=True)
    if failed:
        print(f'status {status}, {messages[-1:]}; see server.err in {d}')
    return failed


main()
