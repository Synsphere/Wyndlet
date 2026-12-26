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
# Never execute from Cargo's mutable output directory. Keep launch generations
# intact for any live viewer or independently running native applications.
build_dir="$PWD/target/wyndlet-build"
"$WYNDLET_RUSTUP" run "$WYNDLET_TOOLCHAIN" cargo build --workspace --release --locked --target-dir "$build_dir"
mkdir -p "$PWD/target/wyndlet-runs"
stage=$(mktemp -d "$PWD/target/wyndlet-runs/run.XXXXXXXXXX")
for name in wyndlet wyndlet-xeyes wyndlet-minesweeper wyndlet-mediaslide wyndlet-timeline; do
    cp -- "$build_dir/release/$name" "$stage/$name"
done
exec "$stage/wyndlet" "$@"
