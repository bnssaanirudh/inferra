"""The demo bootstrap must never overwrite an existing workspace."""
import sys
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'tools'))
from service.container_init import initialize

class ContainerInitTest(unittest.TestCase):
    def test_existing_directory_never_replayed(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)/'demo'
            root.mkdir()
            marker=root/'keep'
            marker.write_text('existing')
            with patch('service.container_init.subprocess.run') as replay:
                with self.assertRaises(FileExistsError):
                    initialize(root,'inferra','fixture.jsonl')
                replay.assert_not_called()
            self.assertEqual(marker.read_text(),'existing')

    def test_failed_replay_does_not_issue_credentials(self):
        with TemporaryDirectory() as tmp:
            root=Path(tmp)/'demo'
            with patch('service.container_init.subprocess.run',side_effect=RuntimeError('failed')):
                with self.assertRaises(RuntimeError):
                    initialize(root,'inferra','fixture.jsonl')
            self.assertFalse((root/'tenant').exists())
