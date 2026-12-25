#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if ! command -v cargo >/dev/null 2>&1; then
    printf '%s\n' 'Cargo is required; install Rust via rustup.' >&2
    exit 127
fi
if [[ ! -f Cargo.lock ]]; then
    printf '%s\n' 'Cargo.lock is missing. Explicitly run cargo generate-lockfile, review it, then retry.' >&2
    exit 1
fi
exec cargo run --release --locked -- "$@"
