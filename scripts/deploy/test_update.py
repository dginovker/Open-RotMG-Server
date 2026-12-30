import hashlib
import importlib.util
import io
import contextlib
import json
import re
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import unittest.mock
import urllib.error

spec = importlib.util.spec_from_file_location('update', Path(__file__).with_name('update.py'))
update = importlib.util.module_from_spec(spec)
spec.loader.exec_module(update)


class UpdateTest(unittest.TestCase):

    def test_closed_job_output_keeps_the_deploy_running_and_logged(self):
        class Closed(io.StringIO):
            def write(self, text):
                raise BrokenPipeError(32, 'Broken pipe')
        log = io.StringIO()
        output = update.Output(Closed(), log)
        print('{"restart_warning": "Server restarting in 180 seconds"}', file=output, flush=True)
        print('{"service_restored": "a"}', file=output, flush=True)
        lines = [json.loads(line) for line in log.getvalue().splitlines() if line]
        self.assertEqual([line.get('output') for line in lines], [None, 'detached', None])
        self.assertEqual(lines[-1], {'service_restored': 'a'})
    def test_deploy_waits_for_a_running_scheduled_backup(self):
        states = ['activating\n', 'activating\n', 'inactive\n']
        with patch.object(update.subprocess, 'check_output', side_effect=states), \
                patch.object(update.time, 'sleep') as sleep, \
                patch.object(update, 'run', side_effect=RuntimeError('backup tests reached')), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            with self.assertRaisesRegex(RuntimeError, 'backup tests reached'):
                update.install_backups(Path('/nonexistent-stage'))
        self.assertEqual(sleep.call_count, 2)
        self.assertEqual(output.getvalue().count('waiting_for_backup'), 2)
        with patch.object(update.subprocess, 'check_output', return_value='failed\n'):
            with self.assertRaisesRegex(RuntimeError, 'Backup service is failed'):
                update.install_backups(Path('/nonexistent-stage'))

    def test_low_priority_shadow_gets_minutes_to_become_ready_but_not_the_retention_grace(self):
        clock = [0.0]
        def health(url, timeout):
            if clock[0] < 120:
                raise OSError('starting')
            return contextlib.nullcontext(io.StringIO('{"uptime_seconds": 120}'))
        process = unittest.mock.Mock(**{'poll.return_value': None})
        with patch.object(update.urllib.request, 'urlopen', side_effect=health), \
                patch.object(update.time, 'monotonic', side_effect=lambda: clock[0]), \
                patch.object(update.time, 'sleep', side_effect=lambda s: clock.__setitem__(0, clock[0] + s)):
            self.assertEqual(update.ready(18939, process, update.SHADOW_READINESS_SECONDS)['uptime_seconds'], 120)
            clock[0] = 0.0
            with self.assertRaisesRegex(RuntimeError, 'readiness deadline'):
                update.ready(18923)
        grace = int(re.search(r'JOURNAL_RETENTION_GRACE[^=]*= std::time::Duration::from_secs\((\d+)\)',
                              Path(__file__).parents[2].joinpath('src/server.rs').read_text())[1])
        self.assertLess(update.SHADOW_READINESS_SECONDS + 20, grace)

    def test_rehearsal_may_settle_live_world_events_only_as_origin_lost(self):
        payload = {'event': 'e', 'kind': 'terminal', 'version': 1, 'content_fp': 'f', 'payload': 'p', 'payload_hash': 'h'}
        before = {'world_events': [{**payload, 'status': 2, 'result': '{"allocations":1}'}],
                  'world_entitlements': [{'event': 'e', 'ordinal': 0, 'status': 0}, {'event': 'other', 'ordinal': 0, 'status': 0}]}
        lost = json.dumps({'reconciliation': {'disposition': 'origin_lost', 'previous_status': 2, 'previous_result': {'allocations': 1}}})
        after = {'world_events': [{**payload, 'status': 3, 'result': lost}],
                 'world_entitlements': [{'event': 'e', 'ordinal': 0, 'status': 2}, {'event': 'other', 'ordinal': 0, 'status': 0}]}
        update.verify_migration(before, after)
        for changed in [{**after, 'world_entitlements': [after['world_entitlements'][0], {'event': 'other', 'ordinal': 0, 'status': 2}]},
                        {**after, 'world_events': [{**after['world_events'][0], 'payload': 'q'}]},
                        {**after, 'world_events': [{**after['world_events'][0], 'result': lost.replace('"previous_status": 2', '"previous_status": 1')}]}]:
            with self.assertRaises(RuntimeError):
                update.verify_migration(before, changed)

    def test_superseded_restart_cancels_only_an_advertised_countdown(self):
        config = {'bind': '127.0.0.1:18923'}
        metadata = {'revision': 'a' * 40, 'manifest': {}}
        notice = 'Server restart postponed. This countdown is cancelled.'
        stale = 'Main advanced during restart warning; no cutover performed'
        for warned, revision, reply, error in [
                (True, 'b' * 40, {'players': 2}, stale),
                (False, 'b' * 40, {'players': 2}, stale),
                (True, 'a' * 40, {'players': 2}, 'cutover reached'),
                (True, 'b' * 40, OSError('transport unavailable'), stale + '; restart postponement announcement failed: transport unavailable'),
                (True, 'b' * 40, None, stale + '; restart postponement announcement failed: Running server did not acknowledge restart postponement')]:
            with self.subTest(warned=warned, revision=revision, reply=reply), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                lock = root / 'backup.lock'
                lock.touch()
                with patch.object(update, 'LAST_BACKUP', root / 'last-success.json'), \
                        patch.object(update, 'run'), patch.object(update, 'rehearse'), \
                        patch.object(update, 'install_backups'), patch.object(update, 'files', return_value={}), \
                        patch.object(update, 'current_hazards', return_value=[]), \
                        patch.object(update, 'main_revision', side_effect=['a' * 40, revision]), \
                        patch.object(update, 'warn_restart', return_value={'process': {}, 'receipt': {}} if warned else False), \
                        patch.object(update, 'restart_request', return_value={'state': 'consumed'}), \
                        patch.object(update, 'announce', side_effect=reply if isinstance(reply, Exception) else None, return_value=reply) as announce, \
                        patch.object(update, 'outcome', side_effect=RuntimeError('cutover reached')) as outcome, \
                        patch.object(update, 'stop_prepared') as stop, patch.object(update, 'drain_process') as drain, \
                        patch.object(update, 'exchange') as exchange, contextlib.redirect_stdout(io.StringIO()) as output:
                    with self.assertRaises(RuntimeError) as raised:
                        update.deploy(root / 'stage', root, metadata, config)
                    self.assertEqual(str(raised.exception), error)
                if warned and revision != metadata['revision']:
                    announce.assert_called_once_with(config, notice)
                else:
                    announce.assert_not_called()
                if revision == metadata['revision']:
                    outcome.assert_called_once_with(root, 'cutover', root / 'stage')
                else:
                    outcome.assert_not_called()
                if warned and revision != metadata['revision'] and isinstance(reply, dict):
                    self.assertEqual(json.loads(output.getvalue()), {'restart_postponed': notice, 'players': 2})
                stop.assert_not_called()
                drain.assert_not_called()
                exchange.assert_not_called()

    def test_a_running_build_that_cannot_drain_is_still_replaced(self):
        # Live Nov 3: 0cc052d6 could not drain its failed bot sessions, so every deploy of the fix restored it instead.
        refused = 'Drain preparation failed: account=994 operation=autonomous_reentry stage=publication: invalid market memory bounds'
        for error, replaced in [(update.DrainRefused(refused), True), (RuntimeError('Drain process replaced before stop'), False)]:
            with self.subTest(error=str(error)), tempfile.TemporaryDirectory() as directory:
                root, state = Path(directory), Path(directory) / 'state'
                state.mkdir()
                (state / 'server.pem').write_text('key')
                (root / 'backup.lock').touch()
                live = root / 'server'
                live.mkdir()
                (live / 'REVISION').write_text('a' * 40 + '\n')
                calls = []
                show = lambda args, **_: {'Result': 'exit-code\n', 'MainPID': '7\n'}[args[4]]
                patches = {'LAST_BACKUP': root / 'last-success.json', 'LIVE': live, 'rehearse': None, 'install_backups': None,
                           'outcome': None, 'copy_db': None, 'ready': None, 'start_backup': None}
                with contextlib.ExitStack() as stack:
                    for name, value in patches.items():
                        stack.enter_context(patch.object(update, name, value) if value else patch.object(update, name))
                    for name, kwargs in {'run': {'side_effect': lambda *a: calls.append(a)}, 'files': {'return_value': {}},
                                         'main_revision': {'return_value': 'a' * 40}, 'current_hazards': {'return_value': []}, 'warn_restart': {'return_value': {'process': {}, 'receipt': {}}},
                                         'restart_request': {'return_value': {'state': 'consumed'}},
                                         'stop_prepared': {'side_effect': error}, 'digest': {'return_value': 'sha'},
                                         'exchange': {'side_effect': lambda *a: calls.append(('exchange',))}}.items():
                        stack.enter_context(patch.object(update, name, **kwargs))
                    stack.enter_context(patch.object(update.subprocess, 'check_output', side_effect=show))
                    restore = stack.enter_context(patch.object(update, 'restore_service', return_value='already_running'))
                    output = stack.enter_context(contextlib.redirect_stdout(io.StringIO()))
                    metadata = {'revision': 'a' * 40, 'manifest': {}, 'binary_sha256': 'sha'}
                    config = {'bind': '127.0.0.1:18923', 'state': str(state)}
                    if replaced:
                        update.deploy(root / 'stage', root, metadata, config)
                    else:
                        self.assertRaises(RuntimeError, update.deploy, root / 'stage', root, metadata, config)
                if replaced:
                    restore.assert_not_called()
                    self.assertEqual([c for c in calls if c in [('systemctl', 'stop', 'openrotmg.service'), ('exchange',)]],
                                     [('systemctl', 'stop', 'openrotmg.service'), ('exchange',)])
                    self.assertIn({'replacing_undrained_server': refused, 'shutdown_result': 'exit-code'},
                                  [json.loads(line) for line in output.getvalue().splitlines()])
                else:
                    restore.assert_called_once()
                    self.assertNotIn(('exchange',), calls)

    def test_helper_install_tracks_release_and_rejects_invalid_source(self):
        with tempfile.TemporaryDirectory() as directory:
            installed, source = Path(directory) / 'update.py', Path(directory) / 'source.py'
            installed.write_text('old = 1\n')
            source.write_text('old = 1\n')
            with patch.object(update, 'HELPER', installed), contextlib.redirect_stdout(io.StringIO()):
                self.assertFalse(update.install_helper(source))
                source.write_text('new = 2\n')
                self.assertTrue(update.install_helper(source))
                self.assertEqual(installed.read_text(), 'new = 2\n')
                self.assertEqual(installed.stat().st_mode & 0o777, 0o755)
                source.write_text('def broken(:\n')
                with self.assertRaises(SyntaxError):
                    update.install_helper(source)
                self.assertEqual(installed.read_text(), 'new = 2\n')

    def test_failed_cutover_restarts_the_previous_release(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            live, old = root / 'server', root / 'server-stage-old'
            live.mkdir()
            (live / 'REVISION').write_text('new\n')
            (root / 'previous-server-path').write_text(str(old) + '\n')
            calls = []
            def swap(a, b):
                calls.append(('exchange', a, b))
                (live / 'REVISION').write_text('old\n')
            stopped = unittest.mock.MagicMock(returncode=3)
            with patch.object(update, 'LIVE', live), patch.object(update, 'exchange', side_effect=swap), \
                    patch.object(update.subprocess, 'run', return_value=stopped), \
                    patch.object(update, 'run', side_effect=lambda *a: calls.append(a)), \
                    patch.object(update, 'ready', side_effect=lambda port: calls.append(('ready', port))), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(update.restore_service({'bind': '127.0.0.1:18923'}, root), 'old')
            self.assertEqual(calls, [('exchange', live, old), ('systemctl', 'reset-failed', 'openrotmg.service'),
                                     ('systemctl', 'start', 'openrotmg.service'), ('ready', 18923)])
            self.assertTrue((root / 'restored-server-path').exists())
            running = unittest.mock.MagicMock(returncode=0)
            with patch.object(update.subprocess, 'run', return_value=running), patch.object(update, 'run') as run:
                self.assertEqual(update.restore_service({'bind': '127.0.0.1:18923'}, root), 'already_running')
                run.assert_not_called()

    def test_caddy_install_reloads_changes_and_restores_on_failure(self):
        with tempfile.TemporaryDirectory() as directory:
            live, source = Path(directory) / 'Caddyfile', Path(directory) / 'source'
            live.write_text('old')
            source.write_text('old')
            calls = []
            with patch.object(update, 'CADDY', live), patch.object(update, 'run', side_effect=lambda *a: calls.append(a)):
                self.assertFalse(update.install_caddy(source))
                self.assertEqual(calls, [])
                source.write_text('new')
                ok = unittest.mock.MagicMock(status=200)
                ok.__enter__.return_value = ok
                with patch.object(update.urllib.request, 'urlopen', return_value=ok), contextlib.redirect_stdout(io.StringIO()):
                    self.assertTrue(update.install_caddy(source))
                self.assertEqual(live.read_text(), 'new')
                self.assertEqual([c[0] for c in calls], ['caddy', 'systemctl'])
                source.write_text('broken')
                with patch.object(update.urllib.request, 'urlopen', side_effect=urllib.error.URLError('down')), \
                        self.assertRaises(urllib.error.URLError):
                    update.install_caddy(source)
                self.assertEqual(live.read_text(), 'new')

    def delivery(self, transform=lambda entries: entries):
        contents = {'openrotmg': b'binary', 'REVISION': b'a' * 40 + b'\n'}
        inner = io.BytesIO()
        with tarfile.open(fileobj=inner, mode='w:gz') as archive:
            for name, value in contents.items():
                entry = tarfile.TarInfo(name)
                entry.size = len(value)
                archive.addfile(entry, io.BytesIO(value))
        metadata = {'format': 1, 'revision': 'a' * 40, 'binary_sha256': hashlib.sha256(b'binary').hexdigest(),
                    'manifest': {k: hashlib.sha256(v).hexdigest() for k, v in contents.items()},
                    'archive_sha256': hashlib.sha256(inner.getvalue()).hexdigest()}
        output = io.BytesIO()
        with tarfile.open(fileobj=output, mode='w:') as archive:
            for name, data in transform([('release.json', json.dumps(metadata).encode()), ('server.tar.gz', inner.getvalue())]):
                entry = tarfile.TarInfo(name)
                entry.size = len(data)
                archive.addfile(entry, io.BytesIO(data))
        return output.getvalue(), metadata

    def test_delivery_rejects_stale_main_unsafe_paths_corruption_and_limits(self):
        raw, _ = self.delivery()
        with patch.object(update, 'main_revision', return_value='b' * 40), patch.object(update, 'deploy') as deploy:
            with self.assertRaisesRegex(RuntimeError, 'Main advanced'):
                update.main('a' * 40, raw)
            deploy.assert_not_called()
        for transform, error in [
                (lambda entries: entries + [('../escape', b'bad')], 'Expected only'),
                (lambda entries: entries + [entries[0]], 'Expected only'),
                (lambda entries: [(n, b'corrupt' if n == 'server.tar.gz' else d) for n, d in entries], 'archive mismatch')]:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / 'REVISION').write_text('b' * 40)
                raw, _ = self.delivery(transform)
                with patch.object(update, 'ROOT', root / 'state'), patch.object(update, 'LIVE', root), \
                        patch.object(update, 'main_revision', return_value='a' * 40), patch.object(update, 'deploy') as deploy:
                    with self.assertRaisesRegex(RuntimeError, error):
                        update.main('a' * 40, raw)
                    deploy.assert_not_called()
                    self.assertEqual(json.loads((root / 'state/status.json').read_text())['state'], 'failed')
        with patch.object(update, 'main_revision', return_value='a' * 40), patch.object(update, 'LIMIT', 1):
            with self.assertRaisesRegex(RuntimeError, 'exceeds'):
                update.main('a' * 40, raw)











    def test_uploaded_backup_requires_fresh_restore_and_actual_running_revision(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'REVISION').write_text('a' * 40)
            receipt = root / 'receipt.json'
            proof = {'uploaded_at': '2026-10-15T12:00:00+00:00', 'restored': True, 'revisions': {'server': 'a' * 40}}
            with patch.object(update, 'LIVE', root), patch.object(update, 'LAST_BACKUP', receipt):
                receipt.write_text(json.dumps(proof))
                stamp = update.datetime.datetime.fromisoformat(proof['uploaded_at']).timestamp()
                update.verify_backup(stamp - 1)
                with self.assertRaisesRegex(RuntimeError, 'Fresh uploaded backup'):
                    update.verify_backup(stamp + 1)
                for change in [{'restored': False}, {'revisions': {'server': 'b' * 40}}]:
                    receipt.write_text(json.dumps({**proof, **change}))
                    with self.assertRaisesRegex(RuntimeError, 'Fresh uploaded backup'):
                        update.verify_backup(stamp - 1)







if __name__ == '__main__':
    unittest.main()
