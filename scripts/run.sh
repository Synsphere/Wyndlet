#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if [[ ! -f Cargo.lock ]]; then cargo generate-lockfile; fi
exec cargo run --release --locked "$@"
