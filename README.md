# Wyndlet

**A window into every dimension.**

[![Source checks](https://github.com/Synsphere/Wyndlet/actions/workflows/ci.yml/badge.svg)](https://github.com/Synsphere/Wyndlet/actions/workflows/ci.yml)

Wyndlet is a standalone native Rust windowing environment for the [Synsphere](https://github.com/Synsphere) ecosystem. Its desktop is a genuine three-dimensional scene: a window is a solid spatial object, not a flat desktop screenshot with a visual transform applied. Its title, controls, body and content are independently modelled and rendered.

The long-term goal is an extensible spatial desktop for local and remote Potbot applications via Xpra. The current priority is **native spatial UI interface Cogs for Syn Types**, with independent process-backed applications. The optional Xpra backend is deferred by owner direction.

> **Status:** M3.12 source candidate, not a production release. The initial commit compiled on Linux and Windows in provisional CI. The lockfile repair from the exact M3.2 CI run adds two missing Bevy dependency edges without changing pinned versions; the new locked build still needs qualification. Exact-head locked builds, software-rendered smoke, physical-GPU graphical acceptance and performance measurements remain separate qualification gates. No Potbot, Xpra or Syn service is needed to run the desktop or the local native apps. Building requires a Rust toolchain and dependencies.

## Features in the current source

- Solid 3D window bodies with real depth, separate ECS mesh children and PBR chrome.
- Extruded title lettering and button symbols, independently pickable close, minimise, maximise and resize controls.
- Focus, movement, rotation, independent width/height resizing, minimise, maximise, close and restore.
- Physical 3D dock, switchable perspective and orthographic camera, orbit and zoom controls.
- Sliced/tiled nine-slice chrome, physical hover/press feedback and eased minimise/close/maximise/restore transitions.
- Local versioned theme manifests: separate nine-slice body/title textures, palette, geometry, materials, lights and motion (M2.4 candidate).
- Unlit application textures, separate from material lighting.
- A GPU-independent Rust core for state, transforms and hit-testing.
- Independent native Xeyes and Minesweeper processes, with private bounded surface/input IPC.

### Native spatial Type-interface Cog (M3.10)

MediaSlide is being ported to Rust as a directory browser composed of real 3D nodes, rather than a React page on a flat texture. Run ` .\Run-Wyndlet.cmd --directory "C:\path\to\pictures" ` (Windows) or `./scripts/run.sh --directory "$HOME/Pictures"` (Linux). The approved sibling `wyndlet-mediaslide` process owns the directory view, selection, paging and PNG previews; Wyndlet owns physical geometry, camera and ray picking. The proposed [Cog descriptor](interfaces/mediaslide-directory.json) is available through `--list-interface-cogs`. Live Syn association and invocation are not implemented. See [M3.10 spatial Cogs](docs/m3-spatial-cogs.md) for the protocol, trust boundary, remaining limitations and visual acceptance lane.

Three additional proposed UI interface Cogs reuse a single native Rust 3D timeline: [StemLab, FrameRudiments and TuneMoves](docs/m3-spatial-timelines.md). Invoke with `--stemlab-timeline`, `--framerudiments-timeline` or `--tunemoves-timeline` and an explicit compatible evidence path. They display real solid timeline geometry with read-only inspection, paging and zoom; audio playback, editing and live Syn registration are not yet implemented.

The [hierarchical spatial scene contract](docs/m3-spatial-hierarchy.md) adds nested rigid transforms, validated composed bounds and a genuinely tilted slide filmstrip with independently lifted selected cards. In Slide mode click **TILT** / **FLAT**. The updated viewer can still display a reattached flat-scene MediaSlide process; close and reopen that application explicitly to use the new scene features.

The [retained spatial renderer](docs/m3-spatial-retention.md) keeps existing meshes and unchanged previews across scene revisions. TILT/FLAT and selection interpolate local poses with the theme transition duration while retaining the child hierarchy; each intermediate pose must stay inside the content volume. No IPC or executable protocol change is needed.

### Native applications (M3.1–M3.9)

| App | Behaviour |
| --- | --- |
| Xeyes (`wyndlet-xeyes`) | Two pupils follow the pointer within the spatial desktop, including when it is over another window. |
| Minesweeper (`wyndlet-minesweeper`) | Playable 9×9 board, ten mines, safe first reveal, flood fill, right-click flags, win/loss, New Game and a separately owned Help window. |

Each runs in its own native child process and draws its own pixels; the compositor owns only its local window geometry, input routing and texture. Minimise preserves the child and app state, Close stops the owned child, and reopening launches a fresh one. These original implementations need no X11 application server or Xpra. Fresh desktops open the two native apps. Press 5 or 6 to launch them from an existing layout. M3.2 negotiates standard/2× raster density and sends changed rectangles rather than complete pixels for every input. M3.3 multiplexes independent surfaces on one application connection. M3.5 assigns child-announced windows from a shared four-slot pool. Click Help in Minesweeper or right-click Xeyes to create auxiliary windows; closing one does not close its siblings or owner. See [shared dynamic native shells](docs/m3-dynamic-shells.md) for the limits and acceptance criteria. M3.6 uses [application-provided titles, icons, normal size constraints and nonmodal parent/child ownership](docs/m3-window-metadata.md); right-click an Xeyes About window to create a nested About, then close its parent to retire the branch. M3.7 adds [app-driven events](docs/m3-async-events.md): click an Xeyes pupil to toggle autonomous animation; click Delayed About to open a child window after one second, even with the pointer stationary. Right-click still opens About immediately. M3.8 adds [surface refresh and explicit process recovery](docs/m3-recovery.md): **F10** refreshes the focused native surface; **Shift+F10** restarts its owning process while keeping the primary shell. Release app input capture first. Restart discards in-memory app state; refresh does not. M3.9 extracts the [decoded surface boundary](docs/m3-surface-interface.md): scoped identities, shared lifecycle validation, bounded arbitrary-size raster ingress and installed pixel revisions. The native wire format and controls are unchanged; no Xpra connection is implemented. See [native app architecture and acceptance](docs/m3-native-apps.md).

### Static regression fixtures

The four initial built-in applications remain available as **static demo surfaces** (`--static-demo` or dock/keys 1–4):

| App | Demonstrates |
| --- | --- |
| Terminal | Monospace text-heavy content |
| Files | List, icon and navigation layout |
| Monitor | Graphs and dashboard layout |
| Notes | Document-like content and legibility |

Their embedded PNG pixels are illustrative. They do not execute shell commands, read the filesystem, report real telemetry or edit notes. These four fixtures launch no child processes.

## Architecture

```text
Wyndlet desktop (Bevy / wgpu)
  ├─ scene, camera, lighting, dock
  ├─ window root (local pose and visibility)
  │   ├─ body and bezel meshes
  │   ├─ title-bar and extruded title meshes
  │   ├─ close / minimise / maximise meshes
  │   ├─ app surface mesh + owned texture (embedded fixture or child frame)
  │   └─ resize handle mesh
  ├─ wyndlet-core (pure Rust window state / input policy)
  ├─ supervisor ↔ private pipes ↔ wyndlet-xeyes (own process)
  └─ supervisor ↔ private pipes ↔ wyndlet-minesweeper (own process)
```

Analytic ray-box picking compares hits in world-ray distance even with scaled objects. The viewer has constrained native perspective/orthographic camera modes, a fixed-size demo registry and in-memory state. Maximise is a temporary presentation pose; normal pose is retained. For static fixtures, closing and minimising only change local visibility; for the two primary native windows, close stops that child while minimise retains it. An auxiliary close releases only its own raster and shell. Future remote window close remains a local detach. The initial title font is restricted bitmap-derived extruded geometry, not a general Unicode text engine.

| Layer | Technology |
| --- | --- |
| Language | Rust 1.97.1, edition 2024 (repository pin) |
| Scene and rendering | Bevy 0.20.1 / wgpu (repository pin) |
| Local policy | wyndlet-core |
| Desktop executable | wyndlet |
| Native app surfaces | WYM7 commands/replies and WYE7 app-driven events (WYAP/4 raster messages, independent sequences, full-baseline resync) |
| Native apps | Independent Rust executable targets in wyndlet-native-apps |
| Future live surfaces | Elastic shell allocation, reconnect/resync, GPU partial uploads and backend-neutral events/commands |
| Future Potbot adapter | Existing scoped Xpra decoder/transport, later native Rust |
| Future remote workspaces | Existing Syn routes and admission controls |

Exact engine/toolchain/API compatibility is subject to compilation. The [architecture](docs/architecture.md) explains current limitations. No new native compositor, desktop capture overlay or replacement sandbox is needed for the planned integration.

## Getting started

### One-command launch from a fresh checkout

Windows (PowerShell or double-click the CMD file):

```powershell
.\Run-Wyndlet.cmd
```

Linux:

```sh
bash scripts/run.sh
```

The launchers locate the checkout relative to the script, require its committed Cargo.lock and automatically prepare the build environment. They reuse existing Rustup installations, including Cargo's standard directory when PATH is stale; install Rustup from the official Rust distribution with its SHA-256 checksum if absent; and select the exact Rust pin from `rust-toolchain.toml`. They do not switch an existing global default toolchain. Windows tests a real Rust/MSVC link and installs missing Visual Studio C++ Build Tools and Windows SDK using Microsoft's signed installer (approve UAC if prompted). Linux checks native development libraries and installs missing prerequisites using apt, dnf, pacman or zypper. An existing working environment skips package installation. The first build needs network access and sufficient storage; the resulting desktop and native apps run offline.

Supported bootstrap targets are native 64-bit Windows and glibc Linux (x86-64/ARM64; ARM64 remains unqualified). Linux requires Bash, a supported package manager or existing prerequisites, an active X11/Wayland display, and a working graphics driver. Other distributions, headless systems and managed machines with restricted installation policies may require manual setup. GPU drivers are not replaced. A pending OS restart, failed installation or invalid checksum stops the launcher explicitly.

See [bootstrap details and recovery](docs/bootstrap.md). Set `WYNDLET_NO_BOOTSTRAP=1` to prohibit prerequisite installation, or `WYNDLET_BOOTSTRAP_ONLY=1` to prepare/verify without starting the GUI. These are process environment options, not persistent machine settings. Neither launcher regenerates Cargo.lock, modifies Potbot, or requires Python at runtime.

### Manual build / development

```sh
git clone https://github.com/Synsphere/Wyndlet.git
cd Wyndlet
rustup show
cargo test -p wyndlet-core --locked
cargo check --workspace --all-targets --locked
cargo build --workspace --release --locked
cargo run -p wyndlet --release --locked
```

Run the bootstrap first if necessary. If the current Windows terminal has not inherited Rustup's new user PATH, start a new terminal or prepend `$env:USERPROFILE\.cargo\bin` (or `$env:CARGO_HOME\bin`). The launcher refreshes its own PATH automatically. See [M1 evidence](docs/m1-qualification.md) for lockfile provenance. Python 3.10+ is optional for development scripts; demo texture generation may require Pillow. Neither is a runtime dependency.

Use the wgpu backend selection (e.g. `WGPU_BACKEND=vulkan` or `WGPU_BACKEND=dx12`) to diagnose adapter/driver issues. Prefer a host-native Windows build before testing WSL graphics.

### Themes and lighting (M2.4–M2.5 source candidates)

Choose a theme without recompiling:

```sh
cargo run --release --locked -- --theme themes/aurora.json
cargo run --release --locked -- --theme themes/quiet.json
cargo run --release --locked -- --theme themes/studio.json
cargo run --release --locked -- --check-theme themes/aurora.json
```

The existing launch wrappers also forward `--theme` and `--check-theme`. Aurora has separate custom textures and deeper shells; Quiet uses reduced motion and simpler body geometry. Omitting the option selects the original default. The headless theme check validates the manifest, bounded PNG assets and maximum nine-slice mesh budgets before creating the scene. See [theme format and examples](docs/m2-themes.md). This feature is awaiting a real rendered screenshot and remains a draft until visual evidence is available.

Studio adds warm/cool directional lighting, a shadow-receiving stage, adjustable material highlights, clearcoat and a small local environment map. Press F8 to compare the same scene with shadows on and off. These are opt-in settings; the default retains the previous lights and materials. See [M2.5 lighting](docs/m2-lighting.md). Scene-to-scene mirror reflections and physical GPU performance remain unqualified.

### Controls

| Input | Action |
| --- | --- |
| Left-drag title bar | Move/focus selected window(s); a linked member recalls its group |
| Right-drag normal window | Rotate in 3D |
| Left-click window | Focus/select; recalls its linked group when not already selected |
| Drag lower-right plus handle | Resize width and height independently |
| Hold Shift at start of resize | Preserve starting shell aspect ratio |
| Shift + drag title | Snap projected shell edges/centres; show alignment guides |
| Ctrl + arrow | Dock focused normal window in desk-plane half; same slot toggles restore |
| Ctrl + Home | Restore pre-dock floating pose |
| Ctrl + left-click title or body/content | Toggle one normal window in the selection |
| Ctrl + A / Escape | Select all presented normal windows / clear selection |
| Ctrl + G / Ctrl + Shift + G | Link selected windows / dissolve groups touched by selection |
| Ctrl + T / Ctrl + Shift + T | Tile / cascade the selected normal windows |
| Minimise button or M | Minimise |
| Square button or F | Maximise / restore |
| X button or Delete | Close local view |
| Dock entry or 1–6 | Reopen / restore / focus |
| Minesweeper content left / right click | Reveal / flag cell |
| Native app title right drag | Rotate shell |
| Tab / Shift + Tab | Cycle visible windows forward / backward |
| Alt + arrow | Move focused window (or linked selection) in bounded steps |
| Alt + Shift + arrow | Resize focused window, independently on each axis |
| Alt + Ctrl + arrow | Rotate focused window |
| Alt + Home | Face focused window forward |
| F1 | Open the high-contrast keyboard desk |
| Arrow keys | Orbit camera |
| Scroll or +/- | Zoom |
| F7 | Switch between perspective and orthographic views |
| R | Reset camera to perspective and reset windows |
| F8 | Toggle key-light shadows without changing window layout |

Maximising temporarily hides other windows; selecting another restores the maximised one. Title-bar and dock buttons depress and activate on release over the same control; release elsewhere cancels. The dock remains usable when all demo windows are closed. See [M2 motion](docs/m2-motion.md) for the presentation/input contract.

F7 changes only the camera, preserving normal poses, dimensions, focus and dock state. A short dolly-and-zoom transition preserves focal-plane scale, then switches to Bevy’s true parallel-ray orthographic projection. Each mode remembers its own orbit; zoom is shared. Camera motion pauses during a captured drag or control press; F7 during a grab is ignored. Quiet switches immediately. See [M2.6 camera modes](docs/m2-camera.md) for limitations and qualification.

Spatial snapping is opt-in: hold Shift while dragging a title bar to align desk-plane shell edges and centres with nearby visible windows or the desktop bounds. Release Shift while holding the mouse to resume the raw drag. Ctrl+arrow places the focused window in a bounded desk-plane half; repeating that slot or Ctrl+Home restores its floating pose. Other windows remain where they were. See [M2.7 spatial alignment and docking](docs/m2-spatial.md).

Ctrl-click selects individual windows; amber physical outlines identify the current selection and matching title badges identify linked groups. Ctrl+G links two or more selected windows. Drag a selected title to translate the set rigidly in desk XY; Ctrl+T tiles and Ctrl+Shift+T cascades the selected windows. A normal click on an unselected group member recalls its visible group. Escape clears selection without unlinking. Hidden members retain links but are not moved, and close/minimise/maximise and rotation/resize remain individual. Shift snapping remains available for single-window moves; group drags are unsnapped. See [M2.8 groups and arrangements](docs/m2-groups.md).

### Keyboard desk and accessibility (M2.10 source candidate)

F1 opens a non-spatial, high-contrast command desk with application targets, Window / Geometry / Groups pages, visible focus, state-labelled buttons and disabled-command feedback. Tab or the arrow keys navigate, Shift+Tab reverses, Enter/Space activates, and Escape/F1 returns to the scene. It also accepts mouse clicks and exposes AccessKit button names, focus and actions through the native window integration. The modal desk blocks underlying scene input. Direct keyboard manipulation remains available with Alt-modified arrows when the desk is closed. See [M2.10 keyboard desk](docs/m2-accessibility.md) for qualification and current limitations.

### Persistent layouts (M2.9 source candidate)

The desktop automatically remembers positions, rotations, dimensions, modes, stacking/focus, dock slots and their original floating poses, linked groups and both camera orbits/zoom. Saves run off the rendering thread after a 500 ms idle debounce. Use `--layout <file.json>` for a named layout or `--no-layout` for a temporary desktop. R resets the desktop and camera; the reset is persisted. Invalid layout files are preserved and the desktop falls back to defaults without overwriting them. See [M2.9 persistence and recovery](docs/m2-layouts.md) for locations, locking and visual acceptance.


Direct drag, rotation and resizing consume ordered native pointer events. Press and release retain their own logical cursor coordinates even when a fast gesture arrives in a single update; ordinary motion is applied without waiting for an animation. The presentation queue requests a one-frame latency hint while retaining vsync. Leaving the host window or losing focus cancels capture. See [pointer responsiveness](docs/pointer-responsiveness.md) for the regression tests, evidence requirements and performance limitations.

## Repository layout

```text
Cargo.toml                 Standalone Rust workspace and dependency pins
rust-toolchain.toml        Exact toolchain and components
crates/core/               Window model, focus/depth policy, transforms, ray maths
crates/viewer/             Bevy scene, chrome geometry, controls and input
crates/viewer/assets/      Embedded static demo textures
crates/surface/            Native app pixel/input protocol
crates/native-apps/        Separate Xeyes and Minesweeper binaries
themes/                    Example local theme manifests and PNG assets
docs/                      Architecture, active/historical plans and acceptance
scripts/                   Launchers, checks and sample asset generator
.github/workflows/         Linux/Windows source qualification
```

## Development and qualification

```sh
python -B -m unittest discover -s scripts -p test_check.py
python -B scripts/check.py --scope core
python -B scripts/check.py --scope workspace
cargo fmt --all -- --check
```

PowerShell: `.\scripts\check.ps1 -Scope workspace`. The check runner verifies LF/binary and lockfile policy, allocates unique scratch, probes read/write/rename/delete, passes child-only temp variables, uses locked Cargo gates and cleans only its own scratch. Strict release checks also require formatting, warning-free Clippy and an optimised build: `python -B scripts/check.py --scope release`.

CI has pinned actions, minimal permissions, required tracked-lockfile and formatting gates, separate Windows/Linux source and release-build checks, and a Linux software-rendered graphical smoke. If formatting is not normalised, the formatting job fails and retains an exact `rustfmt.patch` for review. See [M1 qualification](docs/m1-qualification.md), [repository practices](docs/repository-practices.md) and [contributing](CONTRIBUTING.md).

Source checks are not visual acceptance. Run the [real-device checklist](docs/acceptance.md) on the target hardware. Record exact commit, OS, driver, adapter/backend, frame timings and VRAM rather than assuming performance.

## Native keyboard and wheel input (M3.4 candidate)

Focus a native app and press **F6** to capture keyboard and wheel input. Escape, F6, a click or focus loss releases capture. In Minesweeper, arrows/wheel move a highlighted cell, Space/Enter reveals, F flags, N resets the game and H opens Help. All game state remains in the native process. The compositor's own shortcuts are suppressed during capture. See [native input](docs/m3-native-input.md) for protocol and qualification limits. Rebuild the entire workspace; The current WYM7/WYE7 / WYAP v4 protocol requires rebuilding all executables together.

## Development roadmap

The [active v3 plan](docs/development-plan.md) owns milestone order:

1. Qualify standalone static desktop on real hosts.
2. Polish manipulation, transitions, resizing, materials, layout persistence and accessibility.
3. Independent native apps (Xeyes/Minesweeper first), dynamic identities and backend-neutral damage tests.
4. Read-only Xpra integration using existing Potbot path.
5. Authorised input, popup handling, reconnect and failure recovery.
6. Compatible native Rust Xpra, efficient texture updates and measured performance.
7. Spatial grouping and Syn remote workspace integration.

Historical research remains in the repository:

- [v1 — native compositor / Smithay (superseded)](docs/plans/01-native-compositor.md)
- [v2 — Xpra-first Potbot design (superseded ordering)](docs/plans/02-xpra-potbot.md)
- [v3 — standalone static-first (active)](docs/development-plan.md)

See the [documentation index](docs/README.md) for the complete design history and contributor material.

## Boundaries and licensing

Independent repository; existing Potbot installations and clients remain intact. Future integration must preserve workspace identity, read-only agents, server-side input leases, lifecycle authority and authenticated Syn routes. Local Close never implies remote process termination. No upstream Xpra Rust client code is incorporated. Project license and public crate publication remain owner decisions (`publish = false`); visibility alone does not imply redistribution permission. Preserve third-party notices for any future distribution.

Repository: [Synsphere/Wyndlet](https://github.com/Synsphere/Wyndlet).

### Native application reconnect and build isolation

The supported launchers build into a separate cache and run a complete immutable
sibling-executable generation. This avoids replacing live executables on Windows.
Native applications launched in a normal profile can survive viewer exit and
reattach on the next launch, preserving their primary application state. See
[Native process launch and recovery](docs/native-launch-recovery.md) for
profile isolation, explicit restart/close, the two-hour detached idle limit,
legacy stdio limitations, and current qualification status.

### Concurrent native Cogs and timeline transport

See [M3.14](docs/m3-cog-transport.md) for up to four independent spatial invocations, shared play/pause and local scratch cues. Explicit WAV audition is not source-verified. Source edits and visual qualification remain outstanding.
