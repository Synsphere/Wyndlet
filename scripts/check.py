#!/usr/bin/env python3
"""Explicit locked Rust checks with private per-run temporary storage.

Python is a development helper only. No dependency resolution, installation,
elevation or application launch is performed by this script.
"""
from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BINARY_SUFFIXES = {'.png', '.jpg', '.jpeg', '.gif', '.webp', '.ico', '.bmp',
                   '.hdr', '.exr', '.ktx2', '.dds', '.glb', '.bin', '.ttf',
                   '.otf', '.woff', '.woff2', '.pdf', '.zip', '.gz', '.7z',
                   '.bundle', '.wav', '.mp3', '.flac', '.mp4', '.webm',
                   '.exe', '.dll', '.so', '.dylib', '.pdb'}


def commands(scope: str, strict_format: bool = False) -> list[list[str]]:
    result = []
    if strict_format or scope == 'release':
        result.append(['cargo', 'fmt', '--all', '--', '--check'])
    result.append(['cargo', 'test', '-p', 'wyndlet-core', '--locked'])
    if scope != 'core':
        result.extend([
            ['cargo', 'check', '--workspace', '--all-targets', '--locked'],
            ['cargo', 'test', '--workspace', '--locked'],
        ])
    if scope == 'release':
        result.extend([
            ['cargo', 'clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings'],
            ['cargo', 'build', '--workspace', '--release', '--locked'],
        ])
    return result


def verify_checkout(root: Path) -> None:
    """Check both Git index and checkout, without decoding binary assets."""
    records = subprocess.check_output(
        ['git', 'ls-files', '--eol', '-z'], cwd=root
    ).decode('utf-8', errors='strict')
    for record in records.split('\0'):
        if not record:
            continue
        header, path = record.split('\t', 1)
        index, working, *_ = header.split()
        suffix = Path(path).suffix.lower()
        if index in {'i/crlf', 'i/mixed'}:
            raise RuntimeError(f'Non-LF index text: {path}')
        if working == 'w/mixed' or (working == 'w/crlf' and suffix not in {'.cmd', '.bat'}):
            raise RuntimeError(f'Unexpected checkout line endings: {path}')
        if suffix in BINARY_SUFFIXES and 'attr/-text' not in header:
            raise RuntimeError(f'Missing binary attribute: {path}')


def require_lock(root: Path, allow_bootstrap: bool) -> None:
    lock = root / 'Cargo.lock'
    if not lock.is_file() or lock.stat().st_size == 0:
        raise RuntimeError('Cargo.lock missing or empty: explicitly generate and review it first.')
    tracked = subprocess.run(
        ['git', 'ls-files', '--error-unmatch', 'Cargo.lock'], cwd=root,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False,
    ).returncode == 0
    if not tracked and not allow_bootstrap:
        raise RuntimeError('Cargo.lock is not tracked: review and commit it before strict checks.')
    if not tracked:
        print('BOOTSTRAP ONLY: using an untracked lockfile; not release evidence.', flush=True)


def temp_parent() -> Path | None:
    # Avoid redirected Windows TEMP and stale shared test scratch.
    if os.name == 'nt':
        local = os.environ.get('LOCALAPPDATA')
        if not local or not Path(local).is_absolute():
            raise RuntimeError('Windows LOCALAPPDATA must be an absolute writable path.')
        parent = Path(local) / 'Wyndlet' / 'test-tmp'
        parent.mkdir(parents=True, exist_ok=True)
        return parent
    return None


def probe(root: Path) -> None:
    original = root / 'probe.txt'
    renamed = root / 'renamed.txt'
    original.write_bytes(b'wyndlet-temp-probe')
    if original.read_bytes() != b'wyndlet-temp-probe':
        raise RuntimeError('Temporary file readback failed')
    original.replace(renamed)
    if renamed.read_bytes() != b'wyndlet-temp-probe':
        raise RuntimeError('Temporary file rename/readback failed')
    renamed.unlink()


def run_checks(scope: str, allow_bootstrap: bool, strict_format: bool) -> int:
    verify_checkout(ROOT)
    require_lock(ROOT, allow_bootstrap)
    # Only this run's own scratch is removed; never delete target or global TEMP.
    with tempfile.TemporaryDirectory(prefix='wyndlet-', dir=temp_parent()) as path:
        scratch = Path(path).resolve()
        probe(scratch)
        env = dict(os.environ, TEMP=str(scratch), TMP=str(scratch), TMPDIR=str(scratch))
        for command in commands(scope, strict_format):
            print('+ ' + ' '.join(command), flush=True)
            result = subprocess.run(command, cwd=ROOT, env=env, check=False)
            if result.returncode:
                return result.returncode if result.returncode > 0 else 1
    print('Selected source checks passed; no graphical acceptance claimed.', flush=True)
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--scope', choices=('core', 'workspace', 'release'), required=True)
    parser.add_argument('--strict-format', action='store_true')
    parser.add_argument('--allow-bootstrap-lock', action='store_true',
                        help='Initial source qualification only; never for release.')
    args = parser.parse_args()
    if args.scope == 'release' and args.allow_bootstrap_lock:
        parser.error('Release checks require a tracked lockfile.')
    try:
        return run_checks(args.scope, args.allow_bootstrap_lock, args.strict_format)
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(f'Check failed: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main())
