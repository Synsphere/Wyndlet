# M1 — locked source and graphical qualification

This record accompanies the first standalone-desktop qualification increment. All four apps remain built-in static fixtures. No Potbot, Xpra, external application process, native compositor or host capture backend is introduced.

## Observed evidence before this increment

- Published source `1b5331a401da82bf9706c6c75910c3ed5fd372bf`: [initial CI run 51865336473](https://github.com/Synsphere/Wyndlet/actions/runs/51865336473). Ubuntu core tests, renderer compilation and workspace tests succeeded. Windows core tests and renderer compilation succeeded at inspection; the Windows workspace test was still running. Dependencies were resolved in CI because the initial source lacked a lockfile.
- Repository foundation `bb5030be45864815ac6fd64c3c1441a68b96deb2`: [CI run 51866923247](https://github.com/Synsphere/Wyndlet/actions/runs/51866923247). Repository helper tests succeeded; the tracked lockfile gate failed as intended. At inspection the platform checks were still in progress.
- Exact dependency snapshot: [Ubuntu bootstrap artifact 17879113720](https://github.com/Synsphere/Wyndlet/actions/runs/51866923247/artifacts/17879113720), produced from the foundation commit. The downloaded ZIP's SHA-256 matched GitHub's recorded digest `a9b2479d33556781e7c529b210d6dd18648753c1294380c07a22e90aa2a80ff6`. It contains exactly one Cargo.lock, version 4, with 574 package records, Bevy 0.20.1, wgpu 30.0.2, and the two local workspace crates. External sources are crates.io registry entries with checksums. The lockfile is included byte-for-byte, not manually assembled or re-resolved. This is a provenance/structure check, not a security audit of dependencies.

## New source gates

- Missing/untracked lockfiles fail; bootstrap resolution is removed from the runner and CI.
- Formatting is mandatory. If the pinned rustfmt detects drift, an independent failed format job retains `wyndlet-rustfmt-correction` containing a `git apply` patch for that source. Review and apply it (or run `cargo fmt --all` locally) before considering formatting qualified.
- Both Windows and Ubuntu run locked core/workspace tests and compile the optimised application. The graphical smoke runs on Ubuntu after its build, separately from the format lane so a formatting failure cannot obscure renderer evidence.
- The viewer clears a pending grab and defers further pointer hit-testing on keyboard actions that change local window state, avoiding selection using stale world transforms. Unfocused host windows do not respond to camera controls.

## Graphical smoke fixture

The test starts Wyndlet on a fresh, isolated display, launches the real renderer, locates the exact child process's visible X11 window, focuses it and reads opt-in `WYNDLET_TRACE` messages. The trace uses the ordinary model and actual camera/global-transform projections. It cannot drive the application or issue commands. The test uses `xdotool` to send normal mouse and key events to the disposable display; it verifies state transitions and captures actual screenshots with ImageMagick.

On Ubuntu with the required build dependencies, install `xvfb xauth xdotool imagemagick python3-pil mesa-vulkan-drivers` (see CI for complete dependencies). Then, in a disposable shell:

```sh
cargo build --release --locked -p wyndlet
icd=$(find /usr/share/vulkan/icd.d -maxdepth 1 -type f -name 'lvp_icd*.json' -print -quit)
test -n "$icd"
VK_DRIVER_FILES="$icd" VK_ICD_FILENAMES="$icd" WGPU_BACKEND=vulkan \
  LIBGL_ALWAYS_SOFTWARE=1 env -u WAYLAND_DISPLAY \
  xvfb-run -a -s '-screen 0 1600x1000x24 -nolisten tcp' \
  /usr/bin/python3 -B scripts/gui_smoke.py --disposable-display \
  --binary target/release/wyndlet --out artifacts/gui-smoke
```

The output directory must not already exist. Keep the screenshot and trace artifacts together with `result.json`, exact source commit and workflow URL. The smoke must fail if the process exits early, the window fails to appear, a real input transition does not occur, or the screenshots lack sufficient visual content/change. The harness owns only its launched viewer and the output it creates; the surrounding xvfb-run owns its temporary display. It does not terminate existing desktop applications.

Expected screenshots: initial four windows; moved; rotated; independently resized wide and tall; Shift-constrained resized; minimised; maximised; dock-only; reset. The runner also verifies restoring the original pose and reopening closed windows through the dock. Screenshot diversity and change thresholds are coarse smoke checks, not image-perfect comparisons or proof of text readability.

## Physical GPU acceptance still required

Run the real-host [acceptance checklist](acceptance.md), ideally Windows native on the intended workstation and Linux. Record actual GPU/driver/backend, resolution/DPI, screenshot(s), focus and drag capture, overlapping/occluded targets, UI readability, resize constraints, idle/interaction frame times and GPU memory. Software Vulkan on Xvfb is a genuine graphical execution lane but is neither hardware acceleration nor a representative GPU benchmark. No qualification is claimed until the exact new source completes the applicable checks.
