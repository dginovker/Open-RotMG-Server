#!/usr/bin/python3 -I
import ctypes
import datetime
import fcntl
import hashlib
import importlib.util
import io
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import sqlite3
import subprocess
import sys
import tarfile
import time
import urllib.error
import urllib.request
from contextlib import closing

REPO = 'https://github.com/OpenRotMG/Open-RotMG-Server'
LIVE = Path('/opt/openrotmg/server')
ROOT = Path('/var/lib/openrotmg-deploy')
BACKUPS = Path('/opt/openrotmg-backup')
CONFIG = Path('/etc/openrotmg/config.json')
ANNOUNCE_TOKEN = Path('/etc/openrotmg/discord-link-token')
# Give players time to finish safely before cutover: https://github.com/OpenRotMG/Open-RotMG-Server/issues/689
RESTART_NOTICE_SECONDS = 180
# Leaves the 240-minute deploy job time for its build, rehearsal, backups and countdown.
SAFE_RESTART_WAIT = 150 * 60
DRAIN_TIMEOUT = 20
DRAIN_HTTP_TIMEOUT = 3
LAST_BACKUP = Path('/var/lib/openrotmg-backup/last-success.json')
LOCK = Path('/run/lock/openrotmg-deploy.lock')
CADDY = Path('/etc/caddy/Caddyfile')
HELPER = Path('/opt/openrotmg-deploy/update.py')
PUBLIC_HEALTH = 'https://game.openrotmg.org/health'
LIMIT = 64 * 1024 * 1024
sys.dont_write_bytecode = True
os.environ['PYTHONDONTWRITEBYTECODE'] = '1'


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def files(root):
    return {str(p.relative_to(root)): digest(p) for p in root.rglob('*') if p.is_file()}


def outcome(work, state, stage=None, reason=None):
    identity = list((stage.stat().st_dev, stage.stat().st_ino)) if stage is not None and stage.exists() else None
    value = {'format': 1, 'state': state, 'stage': str(stage) if stage is not None else None,
             'stage_identity': identity, 'reason': reason}
    temporary = work / 'outcome.json.new'
    temporary.write_text(json.dumps(value) + '\n')
    temporary.replace(work / 'outcome.json')


def active_paths():
    paths = set()
    for process in Path('/proc').glob('[0-9]*'):
        for link in [process / 'exe', process / 'cwd', *list((process / 'fd').glob('*'))]:
            try:
                target = Path(os.readlink(link))
            except (FileNotFoundError, ProcessLookupError):
                continue
            if target.is_absolute():
                paths.add(target)
        try:
            paths.update(Path(os.fsdecode(arg)) for arg in (process / 'cmdline').read_bytes().split(b'\0') if arg.startswith(b'/'))
        except (FileNotFoundError, ProcessLookupError):
            continue
    return paths


def retain_deployments(apply=True):
    attempts, metadata, pinned = {}, {}, []
    cache = ROOT / 'release-manifests'
    require(not cache.is_symlink() and (not cache.exists() or cache.is_dir()), 'Unsafe release manifest cache')
    for path in cache.glob('*.json'):
        require(not path.is_symlink() and re.fullmatch('[0-9a-f]{40}\\.json', path.name), 'Unsafe cached manifest path')
        value = json.loads(path.read_text())
        require(value['format'] == 1 and path.stem == value['revision'], 'Invalid cached release manifest')
        metadata[path.stem] = value
    for work in sorted(ROOT.iterdir(), key=lambda p: p.name):
        if not re.fullmatch('[0-9a-f]{40}-[0-9]+', work.name):
            continue
        require(work.is_dir() and not work.is_symlink(), 'Unsafe deployment workspace: ' + str(work))
        if (work / 'release.json').exists():
            value = json.loads((work / 'release.json').read_text())
            require(value['revision'] == work.name[:40] and value['format'] == 1, 'Invalid retained release metadata')
            if value['revision'] in metadata:
                require(metadata[value['revision']]['manifest'] == value['manifest'], 'Conflicting release metadata')
            metadata[value['revision']] = value
        receipt = json.loads((work / 'outcome.json').read_text()) if (work / 'outcome.json').exists() else None
        if receipt is not None:
            require(receipt['format'] == 1 and receipt['state'] in {'preparing', 'cutover', 'success', 'failed', 'pinned', 'artifact_only'},
                    'Invalid deployment outcome: ' + str(work))
            if receipt['state'] == 'success':
                require(receipt['stage'] is not None and (work / 'previous-server-path').read_text().strip() == receipt['stage']
                        and all((work / 'cutover' / n).is_file() for n in ['game.db', 'server.pem']),
                        'Invalid successful cutover receipt: ' + str(work))
        attempts[work] = receipt
    live_revision = (LIVE / 'REVISION').read_text().strip()
    keep = set()
    for state, limit in [('success', 2), ('failed', 3)]:
        ordered = sorted((w for w, r in attempts.items() if r is not None and r['state'] == state),
                         key=lambda w: int(w.name.rsplit('-', 1)[1]), reverse=True)
        keep.update(ordered[:limit])
    # Two completed cutovers retain the two preceding source trees and frozen saves.
    keep.update(w for w, r in attempts.items() if r is None or r['state'] not in {'success', 'failed', 'artifact_only'}
                or w.name[:40] == live_revision or (w / 'retain').exists() or (w / 'rehearsal-running').exists())
    running = active_paths() if set(attempts) - keep else set()
    keep.update(w for w in attempts if any(w == p or w in p.parents for p in running))
    for work, receipt in attempts.items():
        if work in keep:
            continue
        if receipt['state'] == 'artifact_only':
            require(receipt['stage'] is None and {p.name for p in work.iterdir()} <= {'outcome.json', 'release.json', 'server.tar.gz'},
                    'Artifact-only workspace contains unclassified evidence: ' + str(work))
        if receipt['stage'] is None:
            continue
        stage = Path(receipt['stage'])
        require(stage.parent == LIVE.parent and re.fullmatch('server-stage-[0-9]+', stage.name)
                and not stage.is_symlink(), 'Unsafe retained stage: ' + str(stage))
        if not stage.exists() and receipt['state'] == 'failed':
            continue
        # Pinning every stage whose files drifted kept them forever and filled the disk; only a running stage is kept.
        if any(stage == p or stage in p.parents for p in running):
            keep.add(work)
            pinned.append({'path': str(work), 'reason': 'stage is in use'})
    protected = {LIVE}
    revisions = {live_revision}
    for work in keep:
        revisions.add(work.name[:40])
        receipt = attempts[work]
        if receipt is not None and receipt['stage'] is not None:
            protected.add(Path(receipt['stage']))
        if (work / 'previous-server-path').exists():
            protected.add(Path((work / 'previous-server-path').read_text().strip()))
        if (work / 'shadow.json').exists():
            protected.add(Path(json.loads((work / 'shadow.json').read_text())['data']).parent)
    for stage in protected:
        if (stage / 'REVISION').exists():
            revisions.add((stage / 'REVISION').read_text().strip())
    remove = set(attempts) - keep
    for work in remove.copy():
        receipt = attempts[work]
        if receipt['stage'] is not None:
            stage = Path(receipt['stage'])
            if stage in protected:
                remove.discard(work)
                keep.add(work)
                revisions.add(work.name[:40])
                pinned.append({'path': str(work), 'reason': 'stage is referenced by a kept attempt'})
            elif stage.exists():
                remove.add(stage)
    releases = BACKUPS / 'releases'
    current = (BACKUPS / 'current').resolve()
    if attempts and releases.exists():
        require((BACKUPS / 'current').is_symlink() and current.is_dir(), 'Backup tool pointer is invalid')
        for bundle in releases.iterdir():
            if not re.fullmatch('[0-9a-f]{40}', bundle.name) or bundle == current or bundle.name in revisions:
                continue
            if any(bundle == p or bundle in p.parents for p in running):
                revisions.add(bundle.name)
                continue
            remove.add(bundle)
    remove.update(p for p in cache.glob('*.json') if p.stem not in revisions)
    result = {'retention': 'applied' if apply else 'dry_run', 'remove': sorted(str(p) for p in remove),
              'kept_attempts': len(keep), 'unresolved_attempts': sum(r is None or r['state'] not in {'success', 'failed', 'artifact_only'}
                  or (w / 'retain').exists() or (w / 'rehearsal-running').exists() for w, r in attempts.items()),
              'review': pinned}
    if apply and attempts:
        temporary = ROOT / 'retention.json.new'
        result['retention'] = 'applying'
        temporary.write_text(json.dumps(result) + '\n')
        temporary.replace(ROOT / 'retention.json')
        # Rollback manifests must outlive the retired attempts that originally delivered them.
        cache.mkdir(mode=0o700, exist_ok=True)
        for revision in revisions & metadata.keys():
            source = cache / (revision + '.json.new')
            source.write_text(json.dumps(metadata[revision]) + '\n')
            source.replace(cache / (revision + '.json'))
        for path in sorted(remove, key=str):
            if path.is_dir():
                shutil.rmtree(path)
            else:
                path.unlink()
        result['retention'] = 'applied'
        temporary.write_text(json.dumps(result) + '\n')
        temporary.replace(ROOT / 'retention.json')
    print(json.dumps(result), flush=True)
    return result


def status(state, desired, **fields):
    value = {'state': state, 'desired': desired, 'running': (LIVE / 'REVISION').read_text().strip(),
             'checked_at': int(time.time()), **fields}
    temporary = ROOT / 'status.json.new'
    temporary.write_text(json.dumps(value) + '\n')
    temporary.replace(ROOT / 'status.json')
    print(json.dumps(value), flush=True)


def unpack(archive, directory, metadata):
    directory.mkdir(mode=0o755)
    directory.chmod(0o755)
    with tarfile.open(archive) as bundle:
        members = bundle.getmembers()
        require(sum(m.size for m in members) <= LIMIT and len({m.name for m in members}) == len(members),
                'Release exceeds size limit or contains duplicate paths')
        for member in members:
            require(not Path(member.name).is_absolute() and '..' not in Path(member.name).parts
                    and str(Path(member.name)) == member.name and member.isfile(), 'Unsafe release archive member')
        bundle.extractall(directory)
    for path in directory.rglob('*'):
        path.chmod(0o755 if path.is_dir() or path.name == 'openrotmg' or path.suffix == '.sh' else 0o644)
    require(files(directory) == metadata['manifest'], 'Release manifest mismatch')
    require(digest(directory / 'openrotmg') == metadata['binary_sha256'], 'Release binary mismatch')
    require((directory / 'REVISION').read_text().strip() == metadata['revision'], 'Release revision mismatch')


def copy_db(source, target):
    with closing(sqlite3.connect(Path(source).resolve().as_uri() + '?mode=ro', uri=True)) as src, closing(sqlite3.connect(target)) as dst:
        src.backup(dst)
    target.chmod(0o600)


def rows(path):
    with closing(sqlite3.connect(Path(path).resolve().as_uri() + '?mode=ro', uri=True)) as db:
        db.row_factory = sqlite3.Row
        db.execute('BEGIN')
        require(db.execute('PRAGMA integrity_check').fetchone()[0] == 'ok', 'SQLite integrity failed')
        require(not db.execute('PRAGMA foreign_key_check').fetchall(), 'SQLite foreign keys failed')
        tables = [r[0] for r in db.execute("SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'")]
        return {table: [dict(row) for row in db.execute('SELECT * FROM "' + table.replace('"', '""') + '" ORDER BY 1')] for table in tables}


def accept_origin_loss(before, after):
    # The rehearsal never hosts the copied Store's live worlds, so it settles their in-flight events as origin-lost,
    # exactly as the real restart will; live loot made this fail most deploys after the XML runtime.
    current = {row['event']: row for row in after.get('world_events', [])}
    lost = set()
    for row in before.get('world_events', []):
        new = current.get(row['event'])
        if new is None or row['status'] == 3 or new['status'] != 3:
            continue
        reconciliation = json.loads(new['result'])['reconciliation']
        require({k: v for k, v in new.items() if k not in ('status', 'result')}
                == {k: v for k, v in row.items() if k not in ('status', 'result')}
                and reconciliation['previous_status'] == row['status']
                and reconciliation['previous_result'] == (row['result'] and json.loads(row['result']))
                and reconciliation['disposition'] in ('origin_lost', 'aborted_origin_lost', 'committed_effect_origin_lost'),
                f'World event {row["event"]} changed without an origin-loss reconciliation')
        lost.add(row['event'])
    events = [current[row['event']] if row['event'] in lost else row for row in before.get('world_events', [])]
    entitlements = [{**row, 'status': 2} if row['event'] in lost and row['status'] == 0 else row
                     for row in before.get('world_entitlements', [])]
    return {**before, **({'world_events': events} if 'world_events' in before else {}),
            **({'world_entitlements': entitlements} if 'world_entitlements' in before else {})}


def verify_migration(before, after):
    before = accept_origin_loss(before, after)
    # Only old lazy Vaults gain intentionally provisioned rows; current paid state is never repaired.
    if 'vaults' in before and all('vault_mask' not in row for row in before.get('accounts', [])):
        existing = {row['account'] for row in before['vaults']}
        expected = [{**row, 'chest': 0} for row in before['vaults']]
        expected += [{'account': row['id'], 'chest': 0, 'items': '[-1,-1,-1,-1,-1,-1,-1,-1]', 'revision': 0}
                     for row in before.get('accounts', []) if row['id'] not in existing]
        require(sorted(after.get('vaults', []), key=lambda row: row['account'])
                == sorted(expected, key=lambda row: row['account']), 'Vault migration changed stored items or ownership')
        before = {**before, 'vaults': sorted(expected, key=lambda row: row['account'])}
    if 'deaths' in before and 'legacy_claims' not in before and ('legacy_claims' in after or 'level_credits' in after):
        require(after.get('legacy_claims') == [] and after.get('level_credits') == [],
                'Fame migration manufactured claims or credits')
        require(len(before.get('characters', [])) == len(after.get('characters', [])),
                'Migration changed existing records: character count')
        updated = []
        for old, new in zip(before.get('characters', []), after.get('characters', [])):
            original, current = json.loads(old['stats']), json.loads(new['stats'])
            expected = dict(original)
            if 'schema' not in original:
                # The old writer supported only level-one Wizards; do not accept arbitrary added class metadata.
                require('class' not in original and 'base' not in original
                        and original.get('level') == 1 and original.get('exp') == 0,
                        'Unrecognized legacy character metadata')
                expected.update(schema=1, **{'class': 782}, base=[100, 100, 12, 0, 10, 15, 12, 12])
            if 'lifetime' not in original:
                expected['lifetime'] = {'version': 1, 'completeness': 'known_only',
                    'shots': 0, 'projectile_hits': 0, 'kills': 0, 'god_kills': 0,
                    'cube_kills': 0, 'oryx_kills': 0, 'inventory_potion_used': False,
                    'ability_used': False, 'teleported': False, 'tiles': original.get('tiles', 0),
                    'level_assists': 0, 'qualified_quests': 0, 'realm_exits': []}
            require(current == expected, 'Fame migration changed existing character history')
            updated.append({**old, 'stats': new['stats']})
        before = {**before, 'characters': updated}
        for old, new in zip(before['deaths'], after.get('deaths', [])):
            base = json.loads(old['snapshot'])['fame']
            equipment = old.get('equipment_fame', 0)
            expected = {'version': 1, 'policy': 'legacy_paid', 'base': base,
                        'rows': [{'kind': 'well_equipped', 'amount': equipment}] if equipment else [],
                        'total': base + equipment}
            require(json.loads(new['receipt']) == expected, 'Fame migration changed a previously paid receipt')
    require(all(table in after and len(data) == len(after[table])
                and all(a.items() <= b.items() for a, b in zip(data, after[table]))
                for table, data in before.items()), 'Migration changed existing records')


# The shadow runs at user.slice CPUWeight 1 behind live players; plus its 20 s stop it must stay under the server's 300 s retention grace.
SHADOW_READINESS_SECONDS = 240


def ready(port, process=None, seconds=45):
    deadline = time.monotonic() + seconds
    while True:
        if process is not None:
            require(process.poll() is None, 'Rehearsal exited before readiness; inspect shadow.log')
        try:
            with urllib.request.urlopen(f'http://127.0.0.1:{port}/health', timeout=3) as response:
                health = json.load(response)
            require(type(health['uptime_seconds']) is int, 'Invalid server health')
            return health
        except OSError:
            require(time.monotonic() < deadline, 'Server readiness deadline exceeded')
            time.sleep(.2)


def backup_module(stage):
    os.environ['OPENROTMG_BACKUP_BINARY'] = str(stage / 'openrotmg')
    spec = importlib.util.spec_from_file_location('release_backup', stage / 'scripts/backups/backup.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def verify_backup(started):
    proof = json.loads(LAST_BACKUP.read_text())
    uploaded = datetime.datetime.fromisoformat(proof['uploaded_at']).timestamp()
    require(proof.get('restored') is True and uploaded >= started
            and proof['revisions']['server'] == (LIVE / 'REVISION').read_text().strip(),
            'Fresh uploaded backup and exact restore were not verified')


def start_backup():
    require(subprocess.check_output(['systemctl', 'show', 'openrotmg-backup', '-p', 'Result', '--value'], text=True).strip() == 'success',
            'Previous backup failed; resolve it or await its scheduled retry')
    # Successful deployment backups must not consume the scheduled job's failure-retry budget.
    run('systemctl', 'reset-failed', 'openrotmg-backup.service')
    started = time.time()
    run('systemctl', 'start', 'openrotmg-backup.service')
    require(subprocess.check_output(['systemctl', 'show', 'openrotmg-backup', '-p', 'Result', '--value'], text=True).strip() == 'success', 'Independent GitHub backup failed')
    verify_backup(started)


def install_backups(stage):
    # The daily 02:00 backup can still be running; its unit times out after 30 minutes.
    deadline = time.monotonic() + 35 * 60
    while (state := subprocess.check_output(['systemctl', 'show', 'openrotmg-backup', '-p', 'ActiveState', '--value'], text=True).strip()) == 'activating':
        require(time.monotonic() < deadline, 'Backup service stayed activating for 35 minutes; inspect its journal')
        print(json.dumps({'waiting_for_backup': state}), flush=True)
        time.sleep(30)
    require(state == 'inactive', f'Backup service is {state}; inspect its journal before retrying')
    run('runuser', '-u', 'openrotmg', '--', sys.executable, '-B', '-W', 'error::ResourceWarning',
        '-m', 'unittest', 'discover', '-s', str(stage / 'scripts/backups'), '-p', 'test_*.py')
    revision = (stage / 'REVISION').read_text().strip()
    releases = BACKUPS / 'releases'
    releases.mkdir(exist_ok=True)
    bundle = releases / revision
    sources = {'backup.py': stage / 'scripts/backups/backup.py', 'openrotmg': stage / 'openrotmg',
               'REVISION': stage / 'REVISION', 'openrotmg-backup.sh': stage / 'scripts/backups/openrotmg-backup.sh'}
    sources.update({str(path.relative_to(stage)): path for path in (stage / 'data').rglob('*') if path.is_file()})
    if not bundle.exists():
        temporary = releases / (revision + '.new')
        temporary.mkdir()
        for name, source in sources.items():
            target = temporary / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(source.read_bytes())
            target.chmod(0o755 if name in {'openrotmg', 'openrotmg-backup.sh'} else 0o644)
        temporary.rename(bundle)
    require(files(bundle) == {name: digest(path) for name, path in sources.items()}, 'Backup tool bundle differs from release')
    pointer = BACKUPS / 'current.new'
    pointer.symlink_to(bundle)
    pointer.replace(BACKUPS / 'current')
    wrapper = BACKUPS / 'run.sh.new'
    wrapper.write_text('#!/bin/sh\nset -eu\nexec /opt/openrotmg-backup/current/openrotmg-backup.sh\n')
    wrapper.chmod(0o755)
    wrapper.replace(BACKUPS / 'run.sh')
    start_backup()


def announce(config, text):
    token = ANNOUNCE_TOKEN.read_text().strip()
    request = urllib.request.Request(
        'http://127.0.0.1:' + config['bind'].rsplit(':', 1)[1] + '/internal/discord/announce',
        data=json.dumps({'text': text}).encode(), headers={'authorization': 'Bearer ' + token, 'content-type': 'application/json'})
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            return json.load(response)
    except urllib.error.HTTPError as error:
        error.close()
        if error.code == 404:
            return None
        raise RuntimeError('Announcement rejected: HTTP ' + str(error.code)) from error


def warn_restart(config):
    state = subprocess.check_output(['systemctl', 'show', 'openrotmg', '-p', 'ActiveState', '--value'], text=True).strip()
    if state != 'active':
        print(json.dumps({'restart_warning': 'skipped', 'service_state': state}), flush=True)
        return False
    process = drain_process(config)
    pending = restart_request(config, process, 'begin', owner=secrets.token_hex(32), seconds=RESTART_NOTICE_SECONDS)
    require(pending['state'] == 'pending', 'Restart countdown was not acknowledged')
    def warn(seconds):
        notice = 'Server restarting in ' + str(seconds) + ' seconds to apply an update.'
        result = announce(config, notice)
        require(result is not None, 'Running server did not acknowledge restart warning')
        print(json.dumps({'restart_warning': notice, 'seconds': seconds, **result}), flush=True)
    warn(RESTART_NOTICE_SECONDS)
    reminders = [30, 10, 2]
    deadline = time.monotonic() + RESTART_NOTICE_SECONDS
    while time.monotonic() < deadline:
        time.sleep(max(0, min(1, deadline - time.monotonic())))
        pending = restart_request(config, process, 'status', receipt=pending['receipt'])
        if pending['state'] == 'cancelled':
            raise RestartCancelled(pending['actor_id'])
        require(pending['state'] == 'pending', 'Restart countdown is no longer pending')
        if reminders and deadline - time.monotonic() <= reminders[0]:
            warn(reminders.pop(0))
    return {'process': process, 'receipt': pending['receipt']}


def drain_process(config):
    pid = int(subprocess.check_output(
        ['systemctl', 'show', 'openrotmg', '-p', 'MainPID', '--value'], text=True))
    require(pid > 0, 'Drain requires the running Phase 3-capable backend first')
    stat = Path(f'/proc/{pid}/stat').read_text().rsplit(')', 1)[1].split()
    require(stat[0] != 'Z', 'Drain process has exited')
    host, port = config['bind'].rsplit(':', 1)
    address = ipaddress.ip_address(host.strip('[]'))
    require(address.is_loopback and 0 < int(port) < 65536, 'Drain endpoint must be a literal loopback address')
    family = 'tcp' if address.version == 4 else 'tcp6'
    inodes = [row[9] for line in Path(f'/proc/net/{family}').read_text().splitlines()[1:]
              if (row := line.split())[3] == '0A' and int(row[1].rsplit(':', 1)[1], 16) == int(port)]
    require(len(inodes) == 1, 'Drain requires one unambiguous configured listener')
    owned = False
    for fd in Path(f'/proc/{pid}/fd').iterdir():
        try:
            owned = str(fd.readlink()) == f'socket:[{inodes[0]}]'
        except FileNotFoundError:
            continue  # Unrelated worker descriptors can close during enumeration.
        if owned:
            break
    require(owned, 'Drain endpoint is not owned by the running service process')
    return {'pid': pid, 'start_ticks': int(stat[19]), 'binary_sha256': digest(f'/proc/{pid}/exe'),
            'listener_inode': inodes[0]}


def lifecycle_request(config, operation, payload=None):
    host, port = config['bind'].rsplit(':', 1)
    require(ipaddress.ip_address(host.strip('[]')).is_loopback and 0 < int(port) < 65536,
            'Drain endpoint must be a literal loopback address')
    token = ANNOUNCE_TOKEN.read_text().strip()
    require(bool(token), 'Drain authorization token is empty')
    request = urllib.request.Request(
        f'http://{host}:{int(port)}/internal/lifecycle/{operation}',
        data=json.dumps(payload).encode() if payload is not None else b'',
        headers={'authorization': 'Bearer ' + token, 'content-type': 'application/json'})

    class NoRedirect(urllib.request.HTTPRedirectHandler):
        def redirect_request(self, req, fp, code, msg, headers, newurl):
            fp.close()
            raise RuntimeError('Drain endpoint redirected; refusing readiness')

    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    try:
        with opener.open(request, timeout=DRAIN_HTTP_TIMEOUT) as response:
            value = json.load(response)
    except urllib.error.HTTPError as error:
        with error:
            detail = error.read(4096).decode(errors='replace')
        raise RuntimeError(f'Drain {operation} rejected: HTTP {error.code}: {detail}') from error
    return value


def drain_request(config, operation, receipt=None):
    value = lifecycle_request(config, operation, receipt)
    require(isinstance(value, dict) and set(value) == {'receipt', 'state', 'errors'}, 'Invalid drain response')
    returned = value['receipt']
    require(isinstance(returned, dict) and set(returned) == {'instance', 'generation'}
            and isinstance(returned['instance'], str) and re.fullmatch('[0-9a-f]{64}', returned['instance'])
            and type(returned['generation']) is int and returned['generation'] > 0, 'Invalid drain receipt')
    require(value['state'] in {'preparing', 'ready', 'failed', 'cancelled'}
            and isinstance(value['errors'], list) and all(isinstance(e, str) for e in value['errors']),
            'Invalid drain status')
    require(receipt is None or returned == receipt, 'Stale drain receipt returned')
    require(value['state'] != 'ready' or not value['errors'], 'Ready drain returned errors')
    return value


def current_hazards(config):
    if subprocess.check_output(['systemctl', 'show', 'openrotmg', '-p', 'ActiveState', '--value'], text=True).strip() != 'active':
        return []
    hazards = lifecycle_request(config, 'restart-hazards', {})['hazards']
    require(isinstance(hazards, list) and all(isinstance(h, str) for h in hazards), 'Invalid restart hazards')
    return hazards


def wait_for_safe_restart(config, revision, deadline):
    """A restart resets near-closed Realms and ejects endgame players, so the countdown waits for a gap."""
    while hazards := current_hazards(config):
        print(json.dumps({'restart_deferred': hazards}), flush=True)
        require(time.monotonic() < deadline, 'No safe restart window; no cutover performed: ' + '; '.join(hazards))
        time.sleep(60)
        require(main_revision() == revision, 'Main advanced while waiting for a safe restart; no cutover performed')


class Output(io.TextIOBase):
    """GitHub cancels or times out the job's SSH session; a closed pipe must not abort a countdown or cutover."""
    def __init__(self, stream, log):
        self.stream, self.log, self.detached = stream, log, False

    def write(self, text):
        self.log.write(text)
        self.log.flush()
        if not self.detached:
            try:
                self.stream.write(text)
                self.stream.flush()
            except BrokenPipeError:
                self.detached = True
                self.log.write('\n' + json.dumps({'output': 'detached', 'at': time.time()}) + '\n')
        return len(text)


def safe_restart_lock(config, revision):
    deadline = time.monotonic() + SAFE_RESTART_WAIT
    while True:
        wait_for_safe_restart(config, revision, deadline)
        lock = LAST_BACKUP.with_name('backup.lock').open('rb')
        fcntl.flock(lock, fcntl.LOCK_EX)
        # A scheduled backup can hold this lock for 25 minutes, long enough for a Realm to near its close.
        if not current_hazards(config):
            return lock
        lock.close()


def restart_live(config):
    """Dated content such as the snowy Nexus is chosen at process start, so the live release restarts through the deploy gate."""
    revision = (LIVE / 'REVISION').read_text().strip()
    require(main_revision() == revision, 'Main differs from the live release; its deploy will restart the server')
    work = ROOT / 'restarts' / str(time.time_ns())
    work.mkdir(mode=0o700, parents=True)
    with safe_restart_lock(config, revision):
        warned = warn_restart(config)
        require(warned, 'Server is not running; nothing to restart')
        decision = restart_request(config, warned['process'], 'consume', receipt=warned['receipt'])
        if decision['state'] == 'cancelled':
            require(announce(config, 'Server restart cancelled. This countdown will not restart the server.') is not None,
                    'Restart cancelled but announcement was not acknowledged')
            raise RestartCancelled(decision['actor_id'])
        require(decision['state'] == 'consumed', 'Restart cutover was not acknowledged')
        try:
            stop_prepared(config, work, warned['process'])
        except DrainRefused as refused:
            run('systemctl', 'stop', 'openrotmg.service')
            print(json.dumps({'stopping_undrained_server': str(refused)}), flush=True)
        run('systemctl', 'start', 'openrotmg.service')
        ready(int(config['bind'].rsplit(':', 1)[1]))
    print(json.dumps({'restarted': revision}), flush=True)


class RestartCancelled(RuntimeError):
    pass


def restart_request(config, process, operation, **payload):
    require(drain_process(config) == process, 'Restart process replaced; refusing cutover')
    value = lifecycle_request(config, 'restart', {'operation': operation, **payload})
    require(drain_process(config) == process, 'Restart process replaced during request; refusing cutover')
    require(isinstance(value, dict) and value.get('state') in {'pending', 'cancelled', 'consumed'}, 'Invalid restart status')
    receipt = value.get('receipt')
    require(isinstance(receipt, dict) and set(receipt) == {'instance', 'owner', 'deadline_ms'}
            and all(isinstance(receipt[k], str) and re.fullmatch('[0-9a-f]{64}', receipt[k]) for k in ['instance', 'owner'])
            and type(receipt['deadline_ms']) is int and receipt['deadline_ms'] > 0, 'Invalid restart receipt')
    require(receipt == payload['receipt'] if 'receipt' in payload else receipt['owner'] == payload['owner'], 'Stale restart receipt returned')
    require(value['state'] != 'cancelled' or isinstance(value.get('actor_id'), str)
            and re.fullmatch('[0-9]{17,20}', value['actor_id']), 'Invalid restart cancellation actor')
    return value


def write_drain_receipt(work, evidence):
    path = work / 'drain-receipt.json'
    temporary = path.with_suffix('.json.new')
    with temporary.open('w') as output:
        json.dump(evidence, output, indent=2)
        output.write('\n')
        output.flush()
        os.fsync(output.fileno())
    temporary.replace(path)


def checked_drain_request(config, process, operation, receipt=None):
    require(drain_process(config) == process, 'Drain process replaced; refusing stop/cancel')
    value = drain_request(config, operation, receipt)
    require(drain_process(config) == process, 'Drain process replaced during request; refusing stop/cancel')
    return value


def settle_drain(config, evidence):
    deadline = time.monotonic() + DRAIN_TIMEOUT
    while evidence['drain']['state'] == 'preparing':
        require(time.monotonic() < deadline, 'Drain readiness timed out')
        time.sleep(.1)
        evidence['drain'] = checked_drain_request(
            config, evidence['process'], 'status', evidence['drain']['receipt'])
    return evidence['drain']


def cancel_drain(config, work, evidence):
    # Repeat prepare only to recover a lost first reply on the exact same process, never to deploy.
    if 'drain' not in evidence:
        evidence['drain'] = checked_drain_request(config, evidence['process'], 'prepare')
    settle_drain(config, evidence)
    receipt = evidence['drain']['receipt']
    evidence['drain'] = checked_drain_request(config, evidence['process'], 'cancel', receipt)
    require(evidence['drain']['state'] == 'cancelled', 'Drain cancellation was not acknowledged')
    evidence['stage'] = 'cancelled_after_failure'
    write_drain_receipt(work, evidence)


class DrainRefused(RuntimeError):
    pass


def stop_prepared(config, work, process=None):
    """Called under the deploy then backup locks; owns only readiness and the service stop."""
    evidence = {'stage': 'preparing', 'process': drain_process(config)}
    require(process is None or evidence['process'] == process, 'Restart process replaced before drain')
    write_drain_receipt(work, evidence)
    try:
        evidence['drain'] = checked_drain_request(config, evidence['process'], 'prepare')
        write_drain_receipt(work, evidence)
        result = settle_drain(config, evidence)
        if result['state'] != 'ready':
            raise DrainRefused('Drain preparation failed: ' + '; '.join(result['errors']))
        evidence['stage'] = 'validating_before_stop'
        evidence['drain'] = checked_drain_request(config, evidence['process'], 'status', result['receipt'])
        if evidence['drain']['state'] != 'ready':
            raise DrainRefused('Drain readiness is no longer current: ' + '; '.join(evidence['drain']['errors']))
        evidence['stage'] = 'stopping'
        write_drain_receipt(work, evidence)
        require(drain_process(config) == evidence['process'], 'Drain process replaced before stop')
        run('systemctl', 'stop', 'openrotmg.service')
    except BaseException as error:
        evidence['original_error'] = str(error)
        try:
            cancel_drain(config, work, evidence)
        except BaseException as cancellation:
            evidence['cancellation_error'] = str(cancellation)
            failure = f'{error}; drain cancellation failed: {cancellation}; recovery: {work}'
            try:
                write_drain_receipt(work, evidence)
            except BaseException as journal:
                failure += f'; recovery receipt write failed: {journal}'
            raise RuntimeError(failure) from error
        raise
    evidence['stage'] = 'stopped'
    write_drain_receipt(work, evidence)
    return evidence


def rehearse(stage, work, config):
    run(sys.executable, '-B', str(stage / 'scripts/backups/release_contract.py'),
        str(stage / 'openrotmg'), str(stage / 'data'), str(work / 'writer-contract'),
        (stage / 'REVISION').read_text().strip())
    shadow = work / 'shadow'
    shadow.mkdir(mode=0o700)
    copy_db(Path(config['state']) / 'game.db', shadow / 'game.db')
    shutil.copyfile(Path(config['state']) / 'server.pem', shadow / 'server.pem')
    (shadow / 'server.pem').chmod(0o600)
    before = rows(shadow / 'game.db')
    cfg = {**config, 'bind': '127.0.0.1:18939', 'data': str(stage / 'data'),
           'state': str(shadow), 'shore_bots': False, 'bot_llm': False}
    # A migration rehearsal must never bind the live server's public game socket.
    cfg.pop('native', None)
    path = work / 'shadow.json'
    path.write_text(json.dumps(cfg))
    with (work / 'shadow.log').open('w') as log:
        # An unconfirmed child exit must retain its executable and diagnostics.
        running = work / 'rehearsal-running'
        running.touch()
        process = subprocess.Popen([str(stage / 'openrotmg'), '--config', str(path)],
                                   stdout=log, stderr=subprocess.STDOUT)
        try:
            health = ready(18939, process, SHADOW_READINESS_SECONDS)
            require(health['players'] == health['bots'] == health['qa_actors'] == 0, 'Unexpected rehearsal actors')
        finally:
            if process.poll() is None:
                process.send_signal(signal.SIGTERM)
            process.wait(timeout=20)
            running.unlink()
        require(process.returncode == 0, 'Rehearsal shutdown failed')
    after = rows(shadow / 'game.db')
    verify_migration(before, after)
    module = backup_module(stage)
    archive = work / 'shadow-export.json.gz'
    bundle = module.export(shadow / 'game.db', '/var/lib/openrotmg-discord-bot/levels.sqlite', archive,
                           stage / 'REVISION', '/opt/openrotmg-discord-bot/REVISION', stage / 'REVISION')
    restored = work / 'restored'
    module.restore(archive, restored)
    run(str(stage / 'openrotmg'), '--backup-load', str(restored / 'game.db'), str(stage / 'data'))
    require(module.snapshot(restored / 'game.db', module.RELOADED_GAME) == bundle['game']
            and module.snapshot(restored / 'levels.sqlite', module.DISCORD) == bundle['discord'], 'Credential-free restore mismatch')


def exchange(live, stage):
    libc = ctypes.CDLL(None, use_errno=True)
    require(libc.renameat2(-100, os.fsencode(live), -100, os.fsencode(stage), 2) == 0,
            'Atomic source exchange failed; frozen recovery state retained')


def restore_service(config, work):
    """A failed cutover must not leave production stopped; restart whichever release is safest to run."""
    if subprocess.run(['systemctl', 'is-active', '--quiet', 'openrotmg.service']).returncode == 0:
        return 'already_running'
    previous = work / 'previous-server-path'
    if previous.exists():
        exchange(LIVE, Path(previous.read_text().strip()))
        previous.rename(work / 'restored-server-path')
    run('systemctl', 'reset-failed', 'openrotmg.service')
    run('systemctl', 'start', 'openrotmg.service')
    ready(int(config['bind'].rsplit(':', 1)[1]))
    revision = (LIVE / 'REVISION').read_text().strip()
    print(json.dumps({'service_restored': revision}), flush=True)
    return revision


def deploy(stage, work, metadata, config):
    try:
        run('runuser', '-u', 'openrotmg', '--', 'test', '-x', str(stage / 'openrotmg'))
        rehearse(stage, work, config)
    except Exception:
        require(stage.parent == LIVE.parent and stage.name.startswith('server-stage-') and not stage.is_symlink(),
                'Refusing cleanup outside the owned candidate directory')
        reason = ('rehearsal exit unconfirmed' if (work / 'rehearsal-running').exists()
                  else 'release files changed' if files(stage) != metadata['manifest'] else None)
        if reason is None:
            shutil.rmtree(stage)
        print(json.dumps({'candidate_cleanup': 'removed' if reason is None else 'retained',
                          'stage': str(stage), 'reason': reason, 'recovery_directory': str(work)}), flush=True)
        raise
    install_backups(stage)
    require(files(stage) == metadata['manifest'], 'Rehearsal changed release files')
    require(main_revision() == metadata['revision'], 'Main advanced during rehearsal; no cutover performed')
    with safe_restart_lock(config, metadata['revision']):
        try:
            warned = warn_restart(config)
            current = main_revision() == metadata['revision']
            if warned and current:
                decision = restart_request(config, warned['process'], 'consume', receipt=warned['receipt'])
                if decision['state'] == 'cancelled':
                    raise RestartCancelled(decision['actor_id'])
                require(decision['state'] == 'consumed', 'Restart cutover was not acknowledged')
        except RestartCancelled as cancelled:
            notice = 'Server update restart cancelled. This countdown will not restart the server.'
            require(announce(config, notice) is not None, 'Restart cancelled but announcement was not acknowledged')
            print(json.dumps({'restart_cancelled_by': str(cancelled), 'revision': metadata['revision']}), flush=True)
            raise
        # A safely rejected stale cutover must not leave players expecting the advertised restart: https://github.com/OpenRotMG/Open-RotMG-Server/issues/1026
        if warned and not current:
            notice = 'Server restart postponed. This countdown is cancelled.'
            try:
                result = announce(config, notice)
                require(result is not None, 'Running server did not acknowledge restart postponement')
            except Exception as error:
                raise RuntimeError('Main advanced during restart warning; no cutover performed; restart postponement announcement failed: ' + str(error)) from error
            print(json.dumps({'restart_postponed': notice, **result}), flush=True)
        require(current, 'Main advanced during restart warning; no cutover performed')
        outcome(work, 'cutover', stage)
        cutover = 'stop'
        try:
            try:
                stop_prepared(config, work, warned['process'] if warned else None)
            except DrainRefused as refused:
                # Live Nov 3: the build being replaced could not drain its own failed sessions, which blocked every fix.
                # Saves are atomic, so stopping it loses only those sessions' unsaved work, exactly as a manual restart would.
                run('systemctl', 'stop', 'openrotmg.service')
                result = subprocess.check_output(['systemctl', 'show', 'openrotmg', '-p', 'Result', '--value'], text=True).strip()
                print(json.dumps({'replacing_undrained_server': str(refused), 'shutdown_result': result}), flush=True)
            else:
                cutover = 'shutdown_result'
                require(subprocess.check_output(['systemctl', 'show', 'openrotmg', '-p', 'Result', '--value'], text=True).strip() == 'success', 'Shutdown save failed; no source exchange performed')
            cutover = 'freeze_recovery'
            frozen = work / 'cutover'
            frozen.mkdir(mode=0o700)
            copy_db(Path(config['state']) / 'game.db', frozen / 'game.db')
            shutil.copyfile(Path(config['state']) / 'server.pem', frozen / 'server.pem')
            (frozen / 'server.pem').chmod(0o600)
            cutover = 'source_exchange'
            exchange(LIVE, stage)
            (work / 'previous-server-path').write_text(str(stage) + '\n')
            cutover = 'start'
            run('runuser', '-u', 'openrotmg', '--', 'test', '-x', str(LIVE / 'openrotmg'))
            run('systemctl', 'start', 'openrotmg.service')
            cutover = 'verify_running'
            ready(int(config['bind'].rsplit(':', 1)[1]))
            require((LIVE / 'REVISION').read_text().strip() == metadata['revision'], 'Activated revision mismatch')
            require(digest(LIVE / 'openrotmg') == metadata['binary_sha256'], 'Activated binary mismatch')
            pid = int(subprocess.check_output(['systemctl', 'show', 'openrotmg', '-p', 'MainPID', '--value'], text=True))
            require(pid > 0 and digest(f'/proc/{pid}/exe') == metadata['binary_sha256'], 'Running process binary mismatch')
        except BaseException as error:
            failure = {'stage': cutover, 'error': str(error), 'recovery': str(work), 'previous_server': str(stage)}
            (work / 'post-stop-failure.json').write_text(json.dumps(failure, indent=2) + '\n')
            try:
                failure['restored'] = restore_service(config, work)
            except BaseException as restore:
                failure['restore_error'] = str(restore)
            (work / 'post-stop-failure.json').write_text(json.dumps(failure, indent=2) + '\n')
            raise RuntimeError(f'Post-stop {cutover} failed: {error}; restored: {failure.get("restored")}; recovery: {work}') from error
    try:
        start_backup()
    except BaseException as error:
        (work / 'post-stop-failure.json').write_text(json.dumps(
            {'stage': 'backup_after_start', 'error': str(error), 'recovery': str(work), 'previous_server': str(stage)}, indent=2) + '\n')
        raise RuntimeError(f'Post-stop backup_after_start failed: {error}; recovery: {work}') from error


def install_caddy(source):
    new = source.read_bytes()
    old = CADDY.read_bytes()
    if new == old:
        return False
    candidate = CADDY.with_name('Caddyfile.new')
    candidate.write_bytes(new)
    candidate.chmod(0o644)
    run('caddy', 'validate', '--config', str(candidate), '--adapter', 'caddyfile')
    previous = CADDY.with_name('Caddyfile.previous')
    previous.write_bytes(old)
    previous.chmod(0o644)
    candidate.replace(CADDY)
    try:
        run('systemctl', 'reload', 'caddy')
        with urllib.request.urlopen(PUBLIC_HEALTH, timeout=15) as response:
            require(response.status == 200, 'Public health failed after Caddy reload')
    except Exception:
        shutil.copyfile(previous, CADDY)
        run('systemctl', 'reload', 'caddy')
        raise
    print(json.dumps({'caddy': 'reloaded', 'sha256': hashlib.sha256(new).hexdigest()}), flush=True)
    return True


def install_helper(source):
    new = source.read_bytes()
    if new == HELPER.read_bytes():
        return False
    compile(new, str(source), 'exec')
    candidate = HELPER.with_name('update.py.new')
    candidate.write_bytes(new)
    candidate.chmod(0o755)
    candidate.replace(HELPER)
    print(json.dumps({'deploy_helper': 'installed', 'sha256': hashlib.sha256(new).hexdigest()}), flush=True)
    return True


def main_revision():
    revision = subprocess.check_output(['git', 'ls-remote', '--exit-code', REPO + '.git', 'refs/heads/main'], text=True, timeout=30).split()[0]
    require(re.fullmatch('[0-9a-f]{40}', revision), 'Invalid main revision')
    return revision


def main(desired, raw):
    require(re.fullmatch('[0-9a-f]{40}', desired), 'Only an exact server commit SHA is accepted')
    require(main_revision() == desired, 'Main advanced; refusing stale server deployment')
    require(len(raw) <= LIMIT, 'Deployment archive exceeds 64 MiB')
    ROOT.mkdir(mode=0o700, exist_ok=True)
    retain_deployments()
    require(shutil.disk_usage(ROOT).free >= 2 * 1024**3, 'Less than 2 GiB free; inspect retained recovery data before deploying')
    work = None
    try:
        with tarfile.open(fileobj=io.BytesIO(raw), mode='r:') as archive:
            members = archive.getmembers()
            require(sorted(m.name for m in members) == ['release.json', 'server.tar.gz']
                    and all(m.isfile() for m in members) and sum(m.size for m in members) <= LIMIT,
                    'Expected only release.json and server.tar.gz')
            release = archive.extractfile('release.json').read()
            package = archive.extractfile('server.tar.gz').read()
        metadata = json.loads(release)
        require(metadata['format'] == 1 and metadata['revision'] == desired, 'Artifact source mismatch')
        require(hashlib.sha256(package).hexdigest() == metadata['archive_sha256'], 'Artifact archive mismatch')
        config = json.loads(CONFIG.read_text())
        if (LIVE / 'REVISION').read_text().strip() == desired:
            require(files(LIVE) == metadata['manifest'], 'Already deployed server differs from this artifact')
            pid = int(subprocess.check_output(['systemctl', 'show', 'openrotmg', '-p', 'MainPID', '--value'], text=True))
            require(pid > 0 and digest(f'/proc/{pid}/exe') == metadata['binary_sha256'], 'Running process binary mismatch')
            ready(int(config['bind'].rsplit(':', 1)[1]))
            verify_backup(0)
            status('up_to_date', desired)
            return
        work = ROOT / (desired + '-' + str(time.time_ns()))
        work.mkdir(mode=0o700)
        (work / 'release.json').write_bytes(release)
        (work / 'server.tar.gz').write_bytes(package)
        del release, package
        outcome(work, 'preparing')
        stage = LIVE.with_name('server-stage-' + str(time.time_ns()))
        unpack(work / 'server.tar.gz', stage, metadata)
        outcome(work, 'preparing', stage)
        status('rehearsing', desired)
        deploy(stage, work, metadata, config)
        outcome(work, 'success', stage)
        install_caddy(LIVE / 'scripts/deploy/Caddyfile')
        # The next release must run this release's reviewed helper, not a hand-installed copy.
        install_helper(LIVE / 'scripts/deploy/update.py')
        retain_deployments()
        status('deployed', desired, recovery_directory=str(work), backup=json.loads(LAST_BACKUP.read_text()))
    except RestartCancelled as cancelled:
        outcome(work, 'failed', stage, 'Restart cancelled by Discord actor ' + str(cancelled))
        status('cancelled', desired, recovery_directory=str(work), actor_id=str(cancelled))
        raise
    except Exception as error:
        if work is not None and (work / 'outcome.json').exists():
            receipt = json.loads((work / 'outcome.json').read_text())
            if receipt['state'] != 'success':
                stage = Path(receipt['stage']) if receipt['stage'] is not None else None
                safe = receipt['state'] == 'preparing' and stage is not None and not any((work / n).exists() for n in
                    ['rehearsal-running', 'drain-receipt.json', 'cutover', 'previous-server-path', 'post-stop-failure.json'])
                safe = safe and (not stage.exists() or files(stage) == metadata['manifest'])
                outcome(work, 'failed' if safe else 'pinned', stage, str(error))
                retain_deployments()
        activated = (LIVE / 'REVISION').read_text().strip() == desired
        state = 'activated_unverified' if activated else 'failed'
        status(state, desired, recovery_directory=str(work) if work is not None else None, error=str(error))
        raise


if __name__ == '__main__':
    os.umask(0o077)
    require(len(sys.argv) == 2, 'Expected the server commit SHA or --restart')
    restart = sys.argv[1] == '--restart'
    raw = b'' if restart else sys.stdin.buffer.read(LIMIT + 1)
    with LOCK.open('a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        sys.stdout = Output(sys.stdout, (ROOT / 'deploy.log').open('a'))
        print(json.dumps({'deploy': sys.argv[1], 'started_at': time.time()}), flush=True)
        try:
            restart_live(json.loads(CONFIG.read_text())) if restart else main(sys.argv[1], raw)
        except RestartCancelled:
            sys.exit('Update cancelled by Discord; running server unchanged')
