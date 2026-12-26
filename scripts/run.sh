#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
if [[ ! -f Cargo.lock ]]; then
    printf '%s\n' 'Cargo.lock is missing. Restore the reviewed lockfile from the repository.' >&2
    exit 1
fi
# shellcheck source=scripts/bootstrap.sh
source scripts/bootstrap.sh
wyndlet_bootstrap "$PWD"
if [[ ${WYNDLET_BOOTSTRAP_ONLY:-0} == 1 ]]; then
    printf '%s\n' 'Wyndlet prerequisites verified.'
    exit 0
fi
if [[ -z ${DISPLAY:-} && -z ${WAYLAND_DISPLAY:-} ]]; then
    printf '%s\n' 'Wyndlet requires an active graphical session (X11, Wayland or WSLg).' >&2
    exit 1
fi
"$WYNDLET_RUSTUP" run "$WYNDLET_TOOLCHAIN" cargo build --workspace --release --locked
exec "$WYNDLET_RUSTUP" run "$WYNDLET_TOOLCHAIN" cargo run -p wyndlet --release --locked -- "$@"
