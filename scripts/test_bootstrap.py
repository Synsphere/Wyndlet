"""Exercise Linux bootstrap policy without networking or changing the host."""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BOOTSTRAP = ROOT / 'scripts' / 'bootstrap.sh'


@unittest.skipUnless(shutil.which('bash') and os.name == 'posix', 'Bash fixture')
class BootstrapTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix='wyndlet-bootstrap-test-')
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        self.cargo_home = self.root / 'cargo home'
        self.cargo_bin = self.cargo_home / 'bin'
        self.cargo_bin.mkdir(parents=True)
        self.log = self.root / 'calls'
        self.state = self.root / 'state'
        self.fixture = self.root / 'rustup-fixture'
        self.fixture.write_text('''#!/bin/bash
printf '%s\\n' "$*" >> "$LOG"
case "$1 $2" in
    'toolchain list') if [[ -f $STATE ]]; then printf '%s\\n' '1.97.1-x86_64-unknown-linux-gnu'; fi ;;
    'component list') printf '%s\\n' 'rustfmt-x86_64-unknown-linux-gnu' 'clippy-x86_64-unknown-linux-gnu' ;;
    'toolchain install') [[ ${FAIL_INSTALL:-0} == 0 ]] || exit 37; : > "$STATE" ;;
    'run 1.97.1-x86_64-unknown-linux-gnu') printf '%s\\n' 'cargo fixture' ;;
    *) exit 99 ;;
esac
''', encoding='utf-8')
        self.fixture.chmod(0o700)
        for command in ('awk', 'grep', 'sed', 'cp', 'mktemp', 'rm', 'chmod', 'sha256sum'):
            (self.bin / command).symlink_to(shutil.which(command))
        self.env = dict(os.environ, PATH=str(self.bin), CARGO_HOME=str(self.cargo_home),
                        HOME=str(self.root), LOG=str(self.log), STATE=str(self.state),
                        FIXTURE=str(self.fixture), TMPDIR=str(self.root),
                        WYNDLET_NO_BOOTSTRAP='0')

    def shell(self, code, **extra):
        return subprocess.run(['/bin/bash', '-euo', 'pipefail', '-c',
                               f'source "$1"\n{code}', 'fixture', str(BOOTSTRAP), str(ROOT)],
                              env=dict(self.env, **extra), capture_output=True, text=True, timeout=15)

    def initialise(self, **extra):
        return self.shell('''
wyndlet_host() { printf '%s\\n' x86_64-unknown-linux-gnu; }
wyndlet_install_system() { printf '%s\\n' system-check >> "$LOG"; }
wyndlet_install_rustup() { printf '%s\\n' rustup-bootstrap >> "$LOG"; cp "$FIXTURE" "$CARGO_HOME/bin/rustup"; }
wyndlet_bootstrap "$2"
''', **extra)

    def install_fixture(self):
        shutil.copy2(self.fixture, self.cargo_bin / 'rustup')

    def test_system_probe_requires_x11_keyboard_runtime_package(self):
        result = self.shell(r'''
cc() { :; }
function c++ { :; }
make() { :; }
curl() { :; }
pkg-config() {
    printf '%s\n' "$*" >> "$LOG"
    for arg in "$@"; do
        if [[ $arg == xkbcommon-x11 ]]; then return 1; fi
    done
    return 0
}
wyndlet_install_system
''', WYNDLET_NO_BOOTSTRAP='1')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('bootstrap is disabled', result.stderr)
        self.assertIn('xkbcommon-x11', self.log.read_text())

    def test_apt_installs_x11_keyboard_prerequisite(self):
        result = self.shell(r'''
apt-get() { :; }
wyndlet_system_ready() { [[ -f $STATE ]]; }
wyndlet_root_command() {
    printf '%s\n' "$*" >> "$LOG"
    if [[ $1 == apt-get && $2 == install ]]; then
        for arg in "$@"; do
            if [[ $arg == libxkbcommon-x11-dev ]]; then : > "$STATE"; fi
        done
    fi
}
wyndlet_install_system
''')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('libxkbcommon-x11-dev', self.log.read_text())

    def test_existing_cargo_home_is_found_without_path_or_install(self):
        self.install_fixture()
        self.state.touch()
        result = self.initialise(WYNDLET_NO_BOOTSTRAP='1')
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.log.read_text()
        self.assertNotIn('rustup-bootstrap', calls)
        self.assertNotIn('toolchain install', calls)
        self.assertIn('run 1.97.1-x86_64-unknown-linux-gnu cargo --version', calls)

    def test_missing_rustup_is_installed_then_pinned_toolchain_used(self):
        result = self.initialise()
        self.assertEqual(result.returncode, 0, result.stderr)
        calls = self.log.read_text()
        self.assertIn('rustup-bootstrap', calls)
        self.assertIn('toolchain install 1.97.1-x86_64-unknown-linux-gnu', calls)
        self.assertIn('cargo --version', calls)
        self.assertTrue(self.state.exists())

    def test_no_bootstrap_rejects_missing_rustup(self):
        result = self.initialise(WYNDLET_NO_BOOTSTRAP='1')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('bootstrap is disabled', result.stderr)
        self.assertFalse((self.cargo_bin / 'rustup').exists())

    def test_failed_toolchain_install_never_starts_cargo(self):
        self.install_fixture()
        result = self.initialise(FAIL_INSTALL='1')
        self.assertEqual(result.returncode, 37)
        self.assertNotIn('cargo --version', self.log.read_text())

    def test_wrong_download_checksum_is_rejected_and_scratch_cleaned(self):
        result = self.shell('''
curl() {
    local dest
    while (($#)); do
        if [[ $1 == -o ]]; then dest=$2; shift 2; else shift; fi
    done
    if [[ $dest == *.sha256 ]]; then printf '%064d\\n' 0 > "$dest"
    else printf '%s\\n' '#!/bin/bash' 'echo executed >> "$LOG"' > "$dest"; fi
}
wyndlet_install_rustup x86_64-unknown-linux-gnu
''')
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('checksum mismatch', result.stderr)
        self.assertFalse(self.log.exists())
        self.assertEqual(list(self.root.glob('wyndlet-bootstrap.*')), [])

    def test_valid_download_is_executed_and_scratch_cleaned(self):
        result = self.shell('''
curl() {
    local dest
    while (($#)); do
        if [[ $1 == -o ]]; then dest=$2; shift 2; else shift; fi
    done
    if [[ $dest == *.sha256 ]]; then sha256sum "${dest%.sha256}" > "$dest"
    else printf '%s\\n' '#!/bin/bash' 'printf "%s\\n" "$*" >> "$LOG"' > "$dest"; fi
}
wyndlet_install_rustup x86_64-unknown-linux-gnu
''')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('--default-host x86_64-unknown-linux-gnu --default-toolchain none', self.log.read_text())
        self.assertEqual(list(self.root.glob('wyndlet-bootstrap.*')), [])


if __name__ == '__main__':
    unittest.main()
