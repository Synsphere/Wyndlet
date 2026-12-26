# Wyndlet

**A window into every dimension.**

[![Source checks](https://github.com/Synsphere/Wyndlet/actions/workflows/ci.yml/badge.svg)](https://github.com/Synsphere/Wyndlet/actions/workflows/ci.yml)

Wyndlet is a standalone native Rust windowing environment for the [Synsphere](https://github.com/Synsphere) ecosystem. Its desktop is a genuine three-dimensional scene: a window is a solid spatial object, not a flat desktop screenshot with a visual transform applied. Its title, controls, body and content are independently modelled and rendered.

The long-term goal is an extensible spatial desktop for local and remote Potbot applications via Xpra. The current priority is **getting the independent desktop working with built-in static applications**, before any external backend is introduced.

> **Status:** milestone 1 source candidate, not a production release. The initial commit compiled on Linux and Windows in provisional CI. The reviewed CI-generated Cargo.lock is retained; exact-head locked builds, software-rendered smoke, physical-GPU graphical acceptance and performance measurements remain separate qualification gates. No Potbot, Xpra or Syn service is needed to run the static prototype. Building requires a Rust toolchain and dependencies.

## Features in the initial source

- Solid 3D window bodies with real depth, separate ECS mesh children and PBR chrome.
- Extruded title lettering and button symbols, independently pickable close, minimise, maximise and resize controls.
- Focus, movement, rotation, independent width/height resizing, minimise, maximise, close and restore.
- Physical 3D dock, perspective camera, orbit and zoom controls.
- Unlit application textures, separate from material lighting.
- A GPU-independent Rust core for state, transforms and hit-testing.

The four initial built-in applications are **static demo surfaces**:

| App | Demonstrates |
| --- | --- |
| Terminal | Monospace text-heavy content |
| Files | List, icon and navigation layout |
| Monitor | Graphs and dashboard layout |
| Notes | Document-like content and legibility |

Their embedded PNG pixels are illustrative. They do not execute shell commands, read the filesystem, report real telemetry or edit notes. No external application processes are launched.

## Architecture

```text
Wyndlet desktop (Bevy / wgpu)
  ├─ scene, camera, lighting, dock
  ├─ window root (local pose and visibility)
  │   ├─ body and bezel meshes
  │   ├─ title-bar and extruded title meshes
  │   ├─ close / minimise / maximise meshes
  │   ├─ app surface mesh + embedded texture
  │   └─ resize handle mesh
  └─ wyndlet-core (pure Rust window state / input policy)
```

Analytic ray-box picking compares hits in world-ray distance even with scaled objects. The viewer has a constrained perspective camera, fixed-size demo registry and in-memory state. Maximise is a temporary presentation pose; normal pose is retained. Closing and minimising change local visibility only. The initial title font is restricted bitmap-derived extruded geometry, not a general Unicode text engine.

| Layer | Technology |
| --- | --- |
| Language | Rust 1.97.1, edition 2024 (repository pin) |
| Scene and rendering | Bevy 0.20.1 / wgpu (repository pin) |
| Local policy | wyndlet-core |
| Desktop executable | wyndlet |
| Future live surfaces | Backend-neutral events and commands |
| Future Potbot adapter | Existing scoped Xpra decoder/transport, later native Rust |
| Future remote workspaces | Existing Syn routes and admission controls |

Exact engine/toolchain/API compatibility is subject to compilation. The [architecture](docs/architecture.md) explains current limitations. No new native compositor, desktop capture overlay or replacement sandbox is needed for the planned integration.

## Getting started

### Requirements

- Native Windows or Linux development host with suitable GPU drivers; Git and [Rustup](https://rustup.rs/).
- Windows: Visual Studio Build Tools with Desktop development with C++ / MSVC and Windows SDK.
- Linux: system development dependencies, e.g. Ubuntu:

```sh
sudo apt-get update
sudo apt-get install -y --no-install-recommends build-essential pkg-config libudev-dev libx11-dev libxi-dev libxkbcommon-dev libwayland-dev libvulkan1 mesa-vulkan-drivers
```

Python 3.10+ is optional for development check scripts. The existing demo asset generator also uses Pillow. Neither is an app runtime dependency.

### Build and run

```sh
git clone https://github.com/Synsphere/Wyndlet.git
cd Wyndlet
rustup show
```

The pinned toolchain is selected by `rust-toolchain.toml`. `Cargo.lock` is committed from the initial Ubuntu CI resolution (see [M1 evidence](docs/m1-qualification.md)); every normal check and build uses `--locked`. Dependency changes require an explicit reviewed update; a missing lockfile is a failure.

```sh
cargo test -p wyndlet-core --locked
cargo check --workspace --all-targets --locked
cargo run --release --locked
```

Windows PowerShell:

```powershell
.\scripts\run.ps1
```

Or `Run-Wyndlet.cmd`, which honours the installed PowerShell execution policy. Linux:

```sh
bash scripts/run.sh
```

Wrappers locate the repository relative to their own location, require the lockfile, pass app arguments and report failures. No elevation, background service or Potbot installation change. The first build downloads crates and compiles Bevy. Once built, the static demo has embedded assets and needs no internet. Diagnose adapter/driver issues with the appropriate wgpu backend setting (e.g. `WGPU_BACKEND=vulkan` or `WGPU_BACKEND=dx12`), subject to actual qualification. Prefer a host-native Windows build before testing WSL graphics.

### Controls

| Input | Action |
| --- | --- |
| Left-drag title bar | Move and focus |
| Right-drag normal window | Rotate in 3D |
| Left-click window | Focus |
| Drag lower-right plus handle | Resize width and height independently |
| Hold Shift at start of resize | Preserve starting shell aspect ratio |
| Minimise button or M | Minimise |
| Square button or F | Maximise / restore |
| X button or Delete | Close local view |
| Dock entry or 1–4 | Reopen / restore / focus |
| Tab | Cycle visible windows |
| Arrow keys | Orbit camera |
| Scroll or +/- | Zoom |
| R | Reset camera and windows |

Maximising temporarily hides other windows; selecting another restores the maximised one. The dock remains usable when all demo windows are closed.

## Repository layout

```text
Cargo.toml                 Standalone Rust workspace and dependency pins
rust-toolchain.toml        Exact toolchain and components
crates/core/               Window model, focus/depth policy, transforms, ray maths
crates/viewer/             Bevy scene, chrome geometry, controls and input
crates/viewer/assets/      Embedded static demo textures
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

## Development roadmap

The [active v3 plan](docs/development-plan.md) owns milestone order:

1. Qualify standalone static desktop on real hosts.
2. Polish manipulation, transitions, resizing, materials, layout persistence and accessibility.
3. Interactive built-ins and backend-neutral dynamic surfaces with synthetic damage tests.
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
