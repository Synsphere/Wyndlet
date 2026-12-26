# M3.1 — Independent native Xeyes and Minesweeper

**Decision: 26 December 2026. Source candidate; real screenshots and video pending.** Start M3 with two independent native executables before adding more built-ins. The earlier mock terminal, files, monitor and notes stay as static fixtures, not host command or filesystem clients.

## Process model

```
wyndlet (Bevy compositor)
  ├─ native surface supervisor ─ private stdio ─ wyndlet-xeyes
  └─ native surface supervisor ─ private stdio ─ wyndlet-minesweeper
```

The two applications are original Rust implementations of classic Xeyes-style pointer following and Minesweeper, not the historical X11 binaries. They are cross-platform native child processes, with no Bevy dependency or OS window of their own. Each holds its own application state and renders its own RGBA pixels into a bounded byte buffer. The viewer links `wyndlet-surface` (protocol only), not `wyndlet-native-apps` (game/eye drawing logic). Windows and Linux launchers build the complete locked workspace and run the viewer. The viewer discovers only two fixed sibling executable names relative to its own path; it does not execute user-controlled shell strings or programs from PATH.

- Fresh layouts: Xeyes and Minesweeper appear by default. Keys **5** and **6** reopen or focus them. Keys 1–4 and the dock expose the original fixtures. `--static-demo` starts the original four-window fixture and disables ordinary persistent layout loading unless a private `--layout` is specified. Existing layout/1 files migrate with their four window identities, focus, groups, docking and camera data preserved; the two new IDs begin closed. M3.5 migrates profiles 1–3 to layout/4; live child-owned auxiliary IDs are never persisted. See [shared dynamic native shells](m3-dynamic-shells.md).
- Minimise/occlusion pauses new gaze or click traffic and preserves the live child and game state. Restore does not restart the process. Close stops only the owned child; reopening starts a new one. Reset restarts app state. On renderer shutdown, supervisors stop their children; hard termination closes inherited pipes, allowing these apps to exit on EOF/broken pipe. This is not detached persistent service hosting.
- No display capture, X server, Xpra, port listener, user credentials, shell execution, external service or host cursor hook. The processes run under the current user's normal OS permissions; process separation is **not a security sandbox**. Future arbitrary/untrusted applications require separate admission and sandbox policy.

## Protocol: WYAP version 3 (historical M3.2/M3.4; current [WYAP/4](m3-recovery.md))

Little-endian, no serde or network dependency. A 20-byte command contains magic `WYAP`, version 3, a kind byte, two zero reserved bytes, a nonzero u32 sequence, and two signed i32 fields. A reply has a 40-byte header: the same 12-byte prefix, u32 surface width and height, rectangle x/y/width/height, and payload length. Pixels are RGBA8, row-major with a top-left origin. The logical application coordinate space stays 480×280; the raster is negotiated at 480×280 or 960×560. The first command must be Configure; each Configure returns a complete baseline even if the density has not changed. A size change without Configure or a delta before a valid baseline is rejected. All dimensions, bounds, lengths and sequence numbers are validated before allocation or application.

| Command/reply | Kind | Payload |
| --- | --- | --- |
| Render | 1 | zero, zero |
| Pointer | 2 | bounded logical X/Y, including outside the content |
| PointerGone | 3 | zero, zero |
| Left | 4 | in-bounds logical X/Y |
| Right | 5 | in-bounds logical X/Y |
| Configure | 6 | requested physical width and height |
| Full | 128 | full rectangle and pixels |
| Damage | 129 | bounded changed rectangle and pixels |
| Unchanged | 130 | empty rectangle and zero payload |

One command and reply remain outstanding at a time; intermediate deltas are never intentionally discarded. A five-second frame deadline and bounded reply/input queues remain in force. The child retains its prior raster, draws into a second reusable buffer and sends a conservative bounding rectangle of changed pixels. It sends no pixel payload when nothing changed. The compositor applies damage into the existing CPU texture and leaves an unchanged texture untouched. Bevy still uploads the complete changed image: partial **GPU** uploads are not yet implemented. The maximum complete frame is 2,150,400 bytes at 2× density. Actual bandwidth and latency must be measured, not inferred from the maximum or the damage algorithm.

The compositor chooses density using projected physical content dimensions, with hysteresis (upgrade above 560×330 on either axis; downgrade below 420×245 on both axes). Negotiation is deferred during window/button/surface captures and camera transitions. Resizing does not restart the child or alter logical click coordinates. Both native executables must be rebuilt together with the viewer when changing protocol versions. M3.3 wraps these bounded raster messages in a multiplexed envelope; see [multiple surfaces](m3-multiple-surfaces.md). Arbitrary shell allocation, keyboard/text/scroll forwarding and general backend admission remain subsequent increments.

## Apps and input

**Xeyes** receives ray-to-content-plane coordinates from the pointer within the Wyndlet host window, even when hovering a different spatial window. The pupils are constrained to the eye shapes. On focus loss or cursor leave, pupils recentre; no global OS tracking.

**Minesweeper**: 9×9 board, ten mines, first revealed cell and all neighbours safe, flood reveal, number indicators, right-click flags, win/loss state, New Game. A real left/right content click is delivered to the owning process only after release on the same unobscured content (eight logical-pixel motion tolerance). The press's content coordinate is retained even if focusing raises the shell. Ray intersection with the actual content quad accounts for shell rotation, scaling, perspective and orthographic projection; clicking letterbox or chrome does not hit application cells. Right drag on title or body (or Alt+right-drag in content) rotates the shell. Ctrl+click still selects a window for grouping. No raw global keystroke forwarding yet.

## Qualification

```sh
cargo build --workspace --release --locked
python -B scripts/native_apps_smoke.py --bin-dir target/release
cargo run -p wyndlet --release --locked -- --no-layout
```

The display-free smoke launches two actual binaries with distinct PIDs, reconstructs full/damage/unchanged replies independently in Python, checks both density tiers, flags and first reveal surviving negotiation, pupil recentering, and New Game reset. The M3.3 verifier additionally checks a second independent raster baseline, same-PID help lifecycle, ID retirement and stale-ID rejection. Rust tests cover bounded protocol input/output and Minesweeper game rules. Linux GUI CI's `--native-preview` lane captures real screenshots and records a video of the desktop, pointer following, flags/reveal, minimise/restore, rotation, higher-density maximise/restore without state or PID loss, close and fresh PID, and a single-child crash and recovery. The earlier smoke explicitly uses `--static-demo`; it does not accidentally launch native children. The native lane checks the child PID and returned frame sequence via opt-in read-only trace, plus rendered pixel changes; no model mutation by acceptance hooks. Native app protocol smoke runs on Windows and Linux without display. The GUI lane uses Xvfb/software Vulkan only; do not label it physical-GPU qualification.

Under the contribution rule, retain actual screenshot(s) and ideally a recording, exact commit, backend and CI logs. This patch was authored in an environment without the pinned Rust toolchain or usable graphical device. No screenshot, compilation pass or real child execution is claimed until CI/host evidence is available.

M3.4 extends the fixed command fields with focused keyboard, committed Unicode text and wheel events. See [native input](m3-native-input.md).
