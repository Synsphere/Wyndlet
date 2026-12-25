"""Standard library tests of the repository check harness; no Rust or GPU."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import check


class HarnessTests(unittest.TestCase):
    def test_explicit_locked_scopes(self):
        self.assertEqual(check.commands('core'), [['cargo', 'test', '-p', 'wyndlet-core', '--locked']])
        for scope in ('workspace', 'release'):
            for command in check.commands(scope):
                if command[1] in {'check', 'test', 'build', 'clippy'}:
                    self.assertIn('--locked', command)
        self.assertIn(['cargo', 'fmt', '--all', '--', '--check'], check.commands('release'))

    def test_missing_lock_not_created(self):
        with tempfile.TemporaryDirectory() as path:
            with self.assertRaisesRegex(RuntimeError, 'missing'):
                check.require_lock(Path(path), False)
            self.assertFalse((Path(path) / 'Cargo.lock').exists())

    def test_untracked_lock_requires_explicit_bootstrap(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            (root / 'Cargo.lock').write_text('# fixture', encoding='utf-8')
            with patch.object(check.subprocess, 'run', return_value=subprocess.CompletedProcess([], 1)):
                with self.assertRaisesRegex(RuntimeError, 'not tracked'):
                    check.require_lock(root, False)
                check.require_lock(root, True)

    def test_line_endings_and_binary_attributes(self):
        good = (b'i/lf w/lf attr/text eol=lf\tsrc.rs\0'
                b'i/lf w/crlf attr/text eol=crlf\tlauncher.cmd\0'
                b'i/-text w/-text attr/-text\tasset.png\0')
        with patch.object(check.subprocess, 'check_output', return_value=good):
            check.verify_checkout(Path('.'))
        for bad in (b'i/crlf w/crlf attr/text eol=lf\tsrc.rs\0',
                    b'i/lf w/crlf attr/text eol=lf\tsrc.rs\0',
                    b'i/lf w/mixed attr/text eol=lf\tsrc.rs\0',
                    b'i/-text w/-text attr/text\tasset.png\0'):
            with patch.object(check.subprocess, 'check_output', return_value=bad):
                with self.assertRaises(RuntimeError):
                    check.verify_checkout(Path('.'))

    def test_isolated_environment_failure_cleanup(self):
        seen = []
        before = dict(os.environ)
        def fail(command, *, cwd, env, check):
            scratch = Path(env['TEMP'])
            self.assertTrue(scratch.is_dir())
            self.assertEqual(env['TMP'], env['TMPDIR'])
            seen.append(scratch)
            return subprocess.CompletedProcess(command, 7)
        with patch.object(check, 'verify_checkout'), patch.object(check, 'require_lock'), patch.object(
            check, 'temp_parent', return_value=None
        ), patch.object(check.subprocess, 'run', side_effect=fail):
            self.assertEqual(check.run_checks('core', False, False), 7)
        self.assertEqual(len(seen), 1)
        self.assertFalse(seen[0].exists())
        self.assertEqual(dict(os.environ), before)


if __name__ == '__main__':
    unittest.main()
