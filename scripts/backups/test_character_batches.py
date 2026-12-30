import json
import subprocess
import unittest
from unittest.mock import patch
import backup


class CommunityBatches(unittest.TestCase):
    # Live Dec 27 2026: bot memory and trades together passed the validator's 32 MiB and blocked deploys.
    def test_every_mind_and_trade_is_validated_in_bounded_batches(self):
        minds = [{'account': i, 'revision': 1, 'mind': 'm' * (3 * 1024 * 1024)} for i in range(1, 12)]
        trades = [{'id': str(i), 'owners': '[]', 'writes': '[]', 'revisions': '[]', 'delivery': None, 'market_key': None} for i in range(3)]
        game = {'accounts': [{'id': i} for i in range(1, 12)], 'characters': [], 'bot_minds': minds, 'trade_transactions': trades}
        seen = {'bot_minds': [], 'trade_transactions': []}

        def validate(command, *, input, **kwargs):
            self.assertEqual(command, ['/release/openrotmg', '--backup-validate-community'])
            self.assertLess(len(input), 5 * 1024 * 1024)
            rows = json.loads(input)
            for table in seen:
                seen[table] += rows[table]
            return subprocess.CompletedProcess(command, 0, json.dumps({'validated_minds': len(rows['bot_minds']), 'validated_trade_receipts': len(rows['trade_transactions'])}), '')

        with patch.dict('os.environ', OPENROTMG_BACKUP_BINARY='/release/openrotmg'), patch.object(backup.subprocess, 'run', side_effect=validate):
            backup.validate_community(game)
        self.assertEqual(seen, {'bot_minds': minds, 'trade_transactions': trades})


class CharacterBatches(unittest.TestCase):
    def test_bounded_batches_preserve_every_record_and_legacy_mode(self):
        values = [{'index': i, 'text': '\u2603' * 350000} for i in range(3)]
        batches = []

        def validate(command, *, input, **kwargs):
            self.assertEqual(command, ['/release/openrotmg', '--backup-validate', 'legacy'])
            self.assertLessEqual(len(input.encode()), 4 * 1024 * 1024)
            rows = json.loads(input)
            batches.append(rows)
            return subprocess.CompletedProcess(command, 0, json.dumps({'validated_characters': len(rows)}), '')

        with patch.dict('os.environ', OPENROTMG_BACKUP_BINARY='/release/openrotmg'), patch.object(backup.subprocess, 'run', side_effect=validate):
            backup.characters(values, legacy=True)
        self.assertEqual(len(batches), 3)
        self.assertEqual([row for batch in batches for row in batch], values)

    def test_later_batch_failure_and_invalid_receipt_are_not_ignored(self):
        values = [{'text': 'x' * (3 * 1024 * 1024)}] * 2
        for failure in [subprocess.CompletedProcess([], 1, '', 'Unsupported character payload'),
                        subprocess.CompletedProcess([], 0, '{"validated_characters":0}', '')]:
            with self.subTest(failure=failure), patch.dict('os.environ', OPENROTMG_BACKUP_BINARY='/release/openrotmg'), patch.object(backup.subprocess, 'run', side_effect=[subprocess.CompletedProcess([], 0, '{"validated_characters":1}', ''), failure]) as run:
                with self.assertRaises(ValueError):
                    backup.characters(values)
                self.assertEqual(run.call_count, 2)

    def test_empty_input_and_oversized_single_record(self):
        with patch.dict('os.environ', OPENROTMG_BACKUP_BINARY='/release/openrotmg'), patch.object(backup.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, '{"validated_characters":0}', '')) as run:
            backup.characters([])
            self.assertEqual(run.call_args.kwargs['input'], '[]')
            run.reset_mock()
            with self.assertRaisesRegex(ValueError, '4 MiB'):
                backup.characters([{'text': 'x' * (4 * 1024 * 1024)}])
            run.assert_not_called()
