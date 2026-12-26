# M3.1 — Independent native Xeyes and Minesweeper

**Decision: 26 December 2026. Source candidate; real screenshots and video pending.** Start M3 with two independent native executables before adding more built-ins. The earlier mock terminal, files, monitor and notes stay as static fixtures, not host command or filesystem clients.

## Process model

```
wyndlet (Bevy compositor)
  ├─ native surface supervisor ─ private stdio ─ wyndlet-xeyes
  └─ native surface supervisor ─ private stdio ─ wyndlet-minesweeper
```

The two applications are original Rust implementations of classic Xeyes-style pointer following and Minesweeper, not the historical X11 binaries. They are cross-platform native child processes, with no Bevy dependency or OS window of their own. Each holds its own application state and renders its own RGBA pixels into a bounded byte buffer. The viewer links `wyndlet-surface` (protocol only), not `wyndlet-native-apps` (game/eye drawing logic). Windows and Linux launchers build the complete locked workspace and run the viewer. The viewer discovers only two fixed sibling executable names relative to its own path; it does not execute user-controlled shell strings or programs from PATH.

- Fresh layouts: Xeyes and Minesweeper appear by default. Keys **5** and **6** reopen or focus them. Keys 1–4 and the dock expose the original fixtures. `--static-demo` starts the original four-window fixture and disables ordinary persistent layout loading unless a private `--layout` is specified. Existing layout/1 files migrate with their four window identities, focus, groups, docking and camera data preserved; the two new IDs begin closed. Future saves use layout/2.
- Minimise/occlusion pauses new gaze or click traffic and preserves the live child and game state. Restore does not restart the process. Close stops only the owned child; reopening starts a new one. Reset restarts app state. On renderer shutdown, supervisors stop their children; hard termination closes inherited pipes, allowing these apps to exit on EOF/broken pipe. This is not detached persistent service hosting.
- No display capture, X server, Xpra, port listener, user credentials, shell execution, external service or host cursor hook. The processes run under the current user's normal OS permissions; process separation is **not a security sandbox**. Future arbitrary/untrusted applications require separate admission and sandbox policy.

## Protocol: WYAP version 1

Little-endian, no serde or network dependency. Every command and reply has magic `WYAP`, version byte 1, kind byte, two zero reserved bytes, and a nonzero u32 sequence. Commands are exactly 20 bytes, including two signed i32 coordinates. A reply has a 24-byte header including u32 width, height and byte length, followed by exactly 480×280×4 bytes in RGBA8, row-major top-left origin (537,600 bytes). All dimensions and lengths are checked before allocation; stale/out-of-order replies fail the instance. One command and correlated full frame are outstanding at a time; reply queues and click queues are bounded, pointer motion coalesces to the latest position, and the viewer caps gaze updates at roughly 30 Hz. A five-second frame deadline prevents an unresponsive child blocking the rendering thread. Failed children are reaped, with a dark red placeholder and diagnostic; close/reopen explicitly retries. A peer child is not restarted on failure.

| Command | Kind | Payload |
| --- | --- | --- |
| Render | 1 | zero, zero |
| Pointer | 2 | signed local X/Y, allowed outside the content rectangle, bounded |
| PointerGone | 3 | zero, zero |
| Left | 4 | in-bounds local X/Y |
| Right | 5 | in-bounds local X/Y |
| Frame | 128 | dimensions, byte count, RGBA pixels |

This is an initial **full-frame local surface transport**, not yet the general dynamic window protocol, partial damage or Xpra backend. At most ~16.1 MB/s of pixel payload for 30 Xeyes full frames/second, plus occasional Minesweeper frames; actual throughput/GPU latency is unmeasured. Texture assets remain owned by the compositor and update only on new frames; the scene still renders independently. Future work should add dimensions negotiated per surface, generation/sequence and incremental validated damage, multiple windows per process and a dynamic registry. Window geometry is independent of pixel dimensions. The six-identity registry is still bounded, not arbitrary app discovery.

## Apps and input

**Xeyes** receives ray-to-content-plane coordinates from the pointer within the Wyndlet host window, even when hovering a different spatial window. The pupils are constrained to the eye shapes. On focus loss or cursor leave, pupils recentre; no global OS tracking.

**Minesweeper**: 9×9 board, ten mines, first revealed cell and all neighbours safe, flood reveal, number indicators, right-click flags, win/loss state, New Game. A real left/right content click is delivered to the owning process only after release on the same unobscured content (eight logical-pixel motion tolerance). The press's content coordinate is retained even if focusing raises the shell. Ray intersection with the actual content quad accounts for shell rotation, scaling, perspective and orthographic projection; clicking letterbox or chrome does not hit application cells. Right drag on title or body (or Alt+right-drag in content) rotates the shell. Ctrl+click still selects a window for grouping. No raw global keystroke forwarding yet.

## Qualification

```sh
cargo build --workspace --release --locked
python -B scripts/native_apps_smoke.py --bin-dir target/release
cargo run -p wyndlet --release --locked -- --no-layout
```

The display-free smoke launches two actual binaries with distinct PIDs, uses real binary pipe messages, checks eye recentering, flag and first reveal pixels, and New Game reset. Rust tests cover bounded protocol input/output and Minesweeper game rules. Linux GUI CI's `--native-preview` lane captures real screenshots and records a video of the desktop, pointer following, flags/reveal, minimise/restore, rotation, close and fresh PID, and a single-child crash and recovery. The earlier smoke explicitly uses `--static-demo`; it does not accidentally launch native children. The native lane checks the child PID and returned frame sequence via opt-in read-only trace, plus rendered pixel changes; no model mutation by acceptance hooks. Native app protocol smoke runs on Windows and Linux without display. The GUI lane uses Xvfb/software Vulkan only; do not label it physical-GPU qualification.

Under the contribution rule, retain actual screenshot(s) and ideally a recording, exact commit, backend and CI logs. This patch was authored in an environment without the pinned Rust toolchain or usable graphical device. No screenshot, compilation pass or real child execution is claimed until CI/host evidence is available.
