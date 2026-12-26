"""Verify immutable native launch generations with mocked builds, no Rust/GPU."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent
NAMES = ('wyndlet', 'wyndlet-xeyes', 'wyndlet-minesweeper', 'wyndlet-mediaslide', 'wyndlet-timeline')


class LaunchGenerations(unittest.TestCase):
    def fixture(self, directory, suffix):
        root = Path(directory) / 'repo with spaces'
        scripts = root / 'scripts'
        scripts.mkdir(parents=True)
        (root / 'Cargo.lock').write_text('# fixture\n', encoding='utf-8')
        old = root / 'target' / 'release'
        old.mkdir(parents=True)
        for name in NAMES:
            (old / (name + suffix)).write_bytes(b'legacy process executable')
        return root, scripts, old

    def check_generations(self, root, old, suffix):
        generations = sorted((root / 'target' / 'wyndlet-runs').iterdir())
        self.assertEqual(len(generations), 2)
        for generation in generations:
            self.assertEqual({p.name for p in generation.iterdir()}, {n + suffix for n in NAMES})
            for name in NAMES:
                self.assertEqual((old / (name + suffix)).read_bytes(), b'legacy process executable')
        return generations

    @unittest.skipUnless(os.name == 'posix' and shutil.which('bash'), 'requires bash')
    def test_linux_immutable_launch_directories_and_args(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, scripts, old = self.fixture(temporary, '')
            shutil.copyfile(SCRIPTS / 'run.sh', scripts / 'run.sh')
            (scripts / 'bootstrap.sh').write_text('wyndlet_bootstrap() { WYNDLET_RUSTUP="$1/scripts/mock-rustup"; WYNDLET_TOOLCHAIN=mock; }\n')
            fake = scripts / 'mock-rustup'
            fake.write_text('''#!/usr/bin/env bash
set -euo pipefail
[[ "$*" == *'cargo build --workspace --release --locked --target-dir'* ]]
release="${!#}/release"
mkdir -p "$release"
for name in wyndlet wyndlet-xeyes wyndlet-minesweeper wyndlet-mediaslide wyndlet-timeline; do
    printf '%s\\n' '#!/usr/bin/env bash' 'printf "ARG=%s\\n" "$@"' > "$release/$name"
    chmod +x "$release/$name"
done
''')
            fake.chmod(0o755)
            env = dict(os.environ, DISPLAY=':fake', WYNDLET_BOOTSTRAP_ONLY='0')
            for _ in range(2):
                result = subprocess.run(['bash', str(scripts / 'run.sh'), '--directory', 'a b'], env=env, capture_output=True, text=True, check=True, timeout=10)
                self.assertIn('ARG=--directory\nARG=a b\n', result.stdout)
            self.check_generations(root, old, '')

    @unittest.skipUnless(os.name == 'nt' and shutil.which('powershell.exe'), 'requires Windows PowerShell')
    def test_windows_immutable_launch_directories_and_args(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, scripts, old = self.fixture(temporary, '.exe')
            shutil.copyfile(SCRIPTS / 'run.ps1', scripts / 'run.ps1')
            (scripts / 'bootstrap.ps1').write_text('''function Initialize-Wyndlet($root) {
    [pscustomobject]@{Rustup=(Join-Path $root 'scripts\\mock-rustup.ps1');Toolchain='mock'}
}
''', encoding='utf-8')
            (scripts / 'mock-rustup.ps1').write_text('''$ErrorActionPreference = 'Stop'
if (($args -join ' ') -notmatch 'cargo build --workspace --release --locked --target-dir') { exit 9 }
$release = Join-Path $args[-1] 'release'
$null = New-Item -Path $release -ItemType Directory -Force
foreach ($name in @('wyndlet.exe','wyndlet-xeyes.exe','wyndlet-minesweeper.exe','wyndlet-mediaslide.exe', 'wyndlet-timeline.exe')) {
    Copy-Item -LiteralPath $env:ComSpec -Destination (Join-Path $release $name) -Force
}
exit 0
''', encoding='utf-8')
            env = dict(os.environ, WYNDLET_BOOTSTRAP_ONLY='0')
            for _ in range(2):
                result = subprocess.run(['powershell.exe','-NoProfile','-ExecutionPolicy','Bypass','-File',str(scripts/'run.ps1'),'/d','/c','echo','WYNDLET_STAGE_OK'], env=env, capture_output=True, text=True, check=True, timeout=30)
                self.assertIn('WYNDLET_STAGE_OK', result.stdout)
            self.check_generations(root, old, '.exe')


if __name__ == '__main__':
    unittest.main()
