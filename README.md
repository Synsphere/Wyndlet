# Wyndlet

**A window into every dimension.**

Wyndlet is Synsphere’s standalone native Rust prototype of a genuinely three-dimensional desktop. It is an independent project, intended for `Synsphere/Wyndlet`, not a Potbot module or a conventional desktop capture overlay.

## Milestone 1: static applications

- One native Bevy/wgpu application window containing a 3D scene.
- Four built-in application surfaces: Terminal, Files, Monitor, Notes. Their pixels are embedded PNG assets; all content is illustrative. There is no shell, filesystem browser, real telemetry, or notes editor yet.
- Each desktop window is a parent entity containing separate solid body, bezel, title bar, extruded title lettering, minimise/maximise/close caps, extruded button symbols, a content mesh and a resize handle.
- Analytic ray-box picking in each object's local coordinates, including transformed windows and nearest-hit ordering.
- Local focus, movement, rotation, proportional resizing, maximise/restore, minimise, close/reopen, and a separate 3D dock.
- No Xpra, Potbot, Syn, network service, OS window capture, native application launching or physics simulation is needed.

This is a source candidate for a first milestone; a Rust build and on-device rendering acceptance are still required. No production qualification is claimed.

## Run

Install [Rust via rustup](https://rustup.rs/) and the platform's graphics drivers. The repository pins Rust 1.97.1 and Bevy 0.20.1. On Windows use the MSVC Rust toolchain with Visual Studio Build Tools (Desktop development with C++). On Linux, install development packages first. Ubuntu example:

```sh
sudo apt-get update
sudo apt-get install -y build-essential pkg-config libudev-dev libx11-dev libxi-dev libxkbcommon-dev libwayland-dev libvulkan1 mesa-vulkan-drivers
```

From the repository root:

```sh
cargo generate-lockfile  # first build: review and commit the lockfile
cargo test -p wyndlet-core --locked
cargo check --workspace --locked
cargo run --release --locked
```

The first compilation downloads crates and builds Bevy. Once built, the sample application requires no internet or external application assets. All four screens are embedded in the binary. If the host has multiple graphics APIs, qualify Vulkan or DX12 as appropriate with `WGPU_BACKEND=vulkan` or `WGPU_BACKEND=dx12` in the launch environment. The choice of a suitable GPU/driver is not tested here.

Windows PowerShell shortcut:

```powershell
.\scripts\run.ps1
```

Linux shortcut:

```sh
bash scripts/run.sh
```

## Controls

| Action | Input |
| --- | --- |
| Move / focus | Left-drag title bar |
| Rotate a window | Right-drag any part of a normal window |
| Focus | Left-click a window |
| Resize proportionally | Left-drag lower-right `+` handle |
| Minimise | Click `-`, or M |
| Maximise / restore | Click square button, or F |
| Close local view | Click X, or Delete |
| Reopen / restore / focus | Click dock label, or 1–4 |
| Next visible window | Tab |
| Orbit camera | Arrow keys |
| Zoom camera | Scroll or +/- |
| Reset windows and camera | R |

Maximising temporarily hides other windows without changing their normal positions. Selecting a different app restores the maximised app. Closing and minimising only affect local visibility; there are no external application processes to terminate. Title geometry is a deliberately simple extruded bitmap-style font, not yet arbitrary Unicode lettering.

## Repository structure

```text
crates/core/             Pure window model, focus/depth policy, transforms, ray math and tests
crates/viewer/           Native Bevy desktop renderer, physical chrome, input and dock
crates/viewer/assets/    Four synthetic demo surfaces embedded at compile time
docs/                    Design, acceptance checklist, future Xpra adapter contract
scripts/                 Launch and reproducible sample texture generation helpers
.github/workflows/       Windows/Linux source check pipeline
```

See [architecture](docs/architecture.md) and [acceptance](docs/acceptance.md). The project deliberately postpones Xpra until its static desktop milestone is accepted. It does not replace or weaken any Potbot component. The next integration will supply independently scoped application surfaces through a backend interface, using Potbot's existing approved transports instead of inventing a second compositor.

## Initial repository setup

The source ZIP contains the initial commit’s tracked files, not Git history or a compiled binary. The companion Git bundle, if used, preserves the single initial commit. After unpacking, generate/review `Cargo.lock` on a connected machine and include it in the initial commit. The initial package names are `wyndlet` (desktop executable) and `wyndlet-core` (window model). Future renderer and backend crates may be split out as `wyndlet-render`, `wyndlet-xpra` and `wyndlet-potbot`. Crate publication and licensing remain decisions for the repository owner; no public crate release or remote repository creation is implied. No upstream Xpra client source has been incorporated.
