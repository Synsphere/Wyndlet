# Wyndlet development plan — v3 (active)

**Decision record: 25 December 2026.** Independent Synsphere repository, static-first native Rust desktop. Supersedes the milestone ordering of [v2](plans/02-xpra-potbot.md) and the native compositor premise of [v1](plans/01-native-compositor.md).

## Product intent

A reusable, genuine 3D windowing environment. Each window is a physical assembly of independently interactive geometry: body, bezel, title, application icon, minimise, maximise, close, resize handles and content mesh(es). Initially one native host application, not an OS compositor. Useful without Potbot; eventually host independently scoped local and remote Potbot applications through Xpra.

**Initial non-goals:** no Xpra dependency, external application control, replacement X server, Wayland compositor, framebuffer polling, OS capture, VR requirement, sandbox redesign or production deployment. Sample app content is not actual app behaviour. Do not change Potbot just to qualify the renderer.

## Technical direction

- Rust workspace, pure core model and Bevy/wgpu viewer. Existing pins are source candidates until actual compilation.
- ECS parent-child geometry, material and local transform hierarchy; shared meshes where practical. Physical window dimensions/pose separate from backend pixel resolution.
- Nearest-hit ordering in comparable world-ray distance. Current boxes use analytic intersections; future arbitrary mesh shapes need triangle/UV picking and occlusion.
- Unlit application content and independent texture updates; PBR chrome, optional effects and low-cost defaults. Preserve content readability and bounded resources alongside inference workloads.
- Separate renderer/window policy, built-in application sources, transport and Potbot-specific authority.

## M1 — Standalone static desktop acceptance

Initial source: Terminal, Files, Monitor and Notes static textures, separate window/control geometry, extruded lettering, dock, camera orbit, focus, move/rotate, proportional resize, minimise/maximise and close/restore. Core tests exist; no qualified build yet.

1. Review/commit dependency lockfile, normalise formatting, prove pinned Rust/Bevy APIs on Windows/Linux.
2. Complete repository hygiene: LF and binary policy, scratch isolation, launchers, locked CI and evidence records.
3. Build optimised executable and run on real GPU. Verify window depth, controls, readability, drag/rotate/resize/focus and restore.
4. Measure idle and interaction frame time, GPU/VRAM, memory; record exact commit, host, driver and backend. Exercise overlap, focus loss, DPI and native host resize.
5. Fix compile/visual regressions before marking M1 accepted.

Gate: both platform source checks and actual device/input acceptance per [checklist](acceptance.md).

## M2 — Desktop polish and ergonomics

- Independent width/height, min/max bounds, resize anchors and stable chrome thickness; local sizing does not imply application resolution changes. First source increment implements bottom-right resizing, a fixed local top-left anchor and Shift ratio lock. See [M2 sizing](m2-sizing.md); exact-head graphical acceptance is outstanding.
- Smooth focus/hover/press animations, physical button depression, minimise/maximise transitions; preserve grab ownership during motion. Direct manipulation must preserve native press/motion/release ordering, minimise frame-queue latency and have measured responsive tracking (see [pointer responsiveness](pointer-responsiveness.md)). [M2.3 motion](m2-motion.md) adds physical hover/press and eased mode transitions as a source candidate; focus colour transitions and exact-head acceptance remain open.
- Theme abstraction, replaceable geometry, materials, lighting, shadows, transparency and optional reflections. Improved title typography: compare extruded glyphs and shaped texture text. [M2.4 themes](m2-themes.md) introduces a validated local theme manifest with separate body/title textures, nine-slice and cuboid geometry, bounded shell/control dimensions, materials, lights and motion settings. [M2.5 lighting](m2-lighting.md) adds opt-in bounded key-light shadows, a receiving stage, clearcoat/specular controls and simple static environment lighting. Actual screenshots and render qualification remain outstanding; arbitrary imported meshes, transparency and live scene reflections are later work.
- Orthographic/perspective modes, keyboard navigation, reset/recovery, accessible non-spatial alternatives. [M2.6 camera modes](m2-camera.md) implements a native orthographic/perspective switch, eased focal-plane-matched dolly/zoom, independent orbit memory, shared zoom and frozen camera during pointer capture as a source candidate. The separate camera visual lane must pass before qualification. [M2.10 keyboard desk](m2-accessibility.md) adds a high-contrast non-spatial command surface, keyboard-only geometry manipulation and native AccessKit semantic controls; physical-host and assistive-technology acceptance remain open.
- [M2.7 spatial alignment and docking](m2-spatial.md): modifier-driven desk-plane alignment and non-destructive window slots; pending rendered evidence. [M2.8 spatial groups](m2-groups.md) adds explicit multi-selection and in-memory linked groups, common bounded XY translation, and selected-window tile/cascade commands as a source candidate. [M2.9 persistent layouts](m2-layouts.md) adds validated versioned JSON, per-user storage, a bounded background writer, safe recovery and real restart evidence as a source candidate. General collision/overlap management, arbitrary imported geometry and complete assistive-technology qualification remain open.
- Deterministic visual regression fixtures.

Gate: real GPU usability, predictable focus and restore, no orphaned grabs, safe layout recovery and measured resource use.

## M3 — Interactive built-ins and dynamic surface interface

- **26 December refinement:** start with Xeyes and Minesweeper as separate native processes. [M3.1 native apps](m3-native-apps.md) implements fixed sibling executables, a bounded local stdio pixel/input protocol and process ownership. Keep Terminal, Files, Monitor and Notes as static regression fixtures; later native implementations may follow. No unrestricted host command or filesystem access. Each future native app must run in its own independent process; no app logic in the desktop renderer.
- M3.2 source candidate: [native surface protocol v2](m3-native-apps.md) negotiates two raster densities, validates ordered full/damage/unchanged replies and preserves logical coordinates and app state. Partial GPU uploads remain outstanding.
- M3.3 source candidate: [multiplexed native surfaces](m3-multiple-surfaces.md) separates the app process from its connection-local surface IDs, provides child-announced creation and independent close/resize/damage, and binds the first auxiliary role to a Minesweeper Help shell. General dynamic shell allocation and backend-neutral metadata remain open.
- M3.4 source candidate: [focused native keyboard/text/wheel input](m3-native-input.md) adds explicit surface capture and Minesweeper keyboard controls without changing process ownership. [M3.5 shared dynamic shell pool](m3-dynamic-shells.md) replaces the owner-specific auxiliary slot with up to four concurrently bound generic shells; elastic ECS allocation and metadata remain open.
- M3.6 source candidate: [window metadata and hierarchy](m3-window-metadata.md) adds app-supplied title/icon, normal-mode size limits and nested nonmodal child ownership with leaf-first retirement.
- M3.7 source candidate: [asynchronous native events](m3-async-events.md) separates command acknowledgements from app-driven raster damage and primary-owned auxiliary announcements. Xeyes demonstrates autonomous animation and a delayed About window.
- M3.8 source candidate: [full-baseline refresh and connection recovery](m3-recovery.md) restores an intact app's latest raster without changing its state; explicit restart replaces a failed or running app while preserving its primary shell. Persistent live reattachment is not supported by inherited stdio.
- M3.9 source candidate: [decoded surface boundary](m3-surface-interface.md) shares scoped surface identities, bounded live lifecycle validation, arbitrary bounded RGBA raster sizes and ordered installed revisions between adapters. Native process scheduling and physical shell assignment remain local; the remote adapter and shared backend registration are not implemented.
- **M3.10 owner-directed refinement: defer M4 and introduce native spatial Type-interface Cogs.** [MediaSlide directory browser](m3-spatial-cogs.md) is the first candidate, with separate process ownership, real child geometry and a proposed Syn Type-to-Cog association. Qualify it, then build general scene hierarchy, scoped Syn object invocation and registry support before resuming Xpra.
- M3.11 source candidate: [hierarchical spatial content](m3-spatial-hierarchy.md) adds reusable parented rigid scene groups, independently transformed content nodes, bounded composed geometry and a nested MediaSlide filmstrip. The new viewer reads flat v1 scenes from surviving processes and hierarchical v2 scenes from newly launched processes. Timed animation, custom meshes, retained scene updates and live Syn registration remain open.
- M3.12 source candidate: [retained spatial scenes](m3-spatial-retention.md) reuses existing solid/face entities and unchanged image assets across consecutive scene revisions, animates compatible local transforms before hierarchy composition and validates intermediate bounds. Wire snapshots and process reattachment remain compatible; app-driven animation, custom meshes and scoped Syn object invocation remain open.
- M3.13 owner-directed source candidate: [spatial timeline Cogs](m3-spatial-timelines.md) share one native Rust timeline scene renderer and separate source adapters for StemLab, FrameRudiments and TuneMoves. Read-only explicit local invocation, bounded timing projections and process isolation; live Type discovery, playback, editing and multi-Cog shell allocation remain open.
- Events for open/metadata/close/disconnect/full/damage; commands for visibility, refresh, focus, pointer/button/wheel/key/resize. Support child and popup semantics.
- Synthetic damage generator: dimensions, crop bounds, byte counts, generations, ordered sequences, full refresh on gap/resize/restore/reconnect, bounded queues and allocations.
- Persistent textures and partial uploads; measure cost compared with full copies. Ray-to-surface UV/pixel mapping through rotation/scaling.

Gate: separate app processes and crash isolation, deterministic dynamic surfaces, resync, stale-ID rejection, transformed input and bounded memory/upload. Real screenshots and ideally video required. No Xpra prerequisite.

- M3.14 source candidate: [Cog collections and transport](m3-cog-transport.md). Four independently admitted spatial invocations, explicit PCM WAV audition and local scratch cues. Authoritative editing and live Syn invocation remain open.

## M4 — Optional read-only Potbot Xpra adapter (deferred)

- Separate crate/module; preserve standalone demo. Connect only via existing admitted per-window transport and pinned decoder initially.
- Reuse session discovery, scoped tickets and viewer bridge; no service bearer, host socket, Xauthority or custody credentials in scene.
- Scope keys by workspace/session/epoch/window ID/generation; respect single-viewer restrictions and read-only agent streams.
- Validated metadata and damage crops → independent textures. No desktop screenshot, PNG polling, alternative X server or unconfined app launch.
- Physical close, hide and minimise remain local view operations.

Gate: actual Xpra windows update independently; reconnect, resize, gap, restore, multiple scopes and read-only isolation verified. Existing Potbot clients intact.

## M5 — Authorised interaction

- Forward pointer/key/focus/resize only through existing permitted backend and confirmed current server-side authority. Map coordinates, key layout/modifiers/wheel, capture, popups and focus loss. Release held keys on revoke/disconnect, never replay uncertain input.
- Read-only windows remain locally movable and rotatable. Start/stop stays in reviewed Potbot lifecycle API; local close cannot terminate a process.
- Test real input and negative cases: expired grant, read-only, cross-workspace, stale stream and malformed/oversized updates.

Gate: equivalent or stronger existing authority/input behaviour, measured real acceptance, no bypasses.

## M6 — Native Rust Xpra and efficiency

- Compare independent protocol implementation and compatible upstream Rust reference; verify license and versions. Earlier research found Potbot native guard at Xpra 6.5.6, upstream Rust client requiring 7.x; reverify when starting. No backend upgrade or guard bypass without separate qualification.
- Pin actual capabilities, encodings, compression and protocol. Decode off render thread, use incremental GPU texture writes, bounded staging. Hardware decode/GPU handle sharing are optional optimisations, not prerequisites.
- Benchmark 1/5/20 windows across resolutions and update rates; CPU/GPU/VRAM, frame time, decode latency, network, upload volume, idle overhead. Preserve established qualified decoder path as reference if needed, no alternative capture path.

Gate: protocol/codec and failure coverage, cross-platform input/visual acceptance, resource measurements and secure lifecycle.

## M7 — Synsphere spatial workspaces and extensions

- Spatial grouping by workspace, agent, host and session, explicit connection/read-only/approval states.
- Existing authenticated native Syn remote routes and operator admission rather than competing transport. Native Potbot panels; retire PyQt only after equivalent live acceptance, retain the web frontend for remote use.
- Custom glTF containers/curved surfaces, optional physics, multi-monitor, accessibility and OpenXR after desktop ergonomics.

Gate: real two-host remote acceptance, resource budgets, scope isolation, reconnect safety and deployment documentation. VR and arbitrary native OS hosting are optional separately qualified extensions.

## Release discipline

Separate design, implementation, source CI, actual-device acceptance and released artifacts. Follow [repository practices](repository-practices.md) and [M1 acceptance](acceptance.md); exact-head, locked evidence on each supported platform. No production changes or package publication without owner decision. Archived native-compositor research remains an alternative only, and Xpra-first research informs M4–M6 rather than current priority. See [documentation index](README.md).
