# Design and implementation boundaries

## Rendering model

The root of each window is an ECS entity with a transform and visibility. Its independently named children are a body cuboid (0.26 world units thick), a screen bezel, a textured application plane, a title-bar cuboid, extruded text, button caps, extruded symbols, and a resize handle. Every child participates in normal 3D transform propagation. The content plane is unlit; the chrome uses PBR materials. A small shared cube mesh is instanced with different transforms. Glyphs are actual cuboid geometry batched into one mesh per label. The launcher is a separate physical object.

The view is perspective, with limited camera orbit/zoom to keep the 3D UI navigable. The original static desktop contains four distinct embedded fixture textures and remains available with `--static-demo`. M3.1 adds two independent native app processes and their owned dynamic textures; no desktop screenshot is used. Moving, rotating or resizing a shell does not itself regenerate fixture pixels. No runtime shader or font downloads are needed.

## State and input

`wyndlet-core` owns the authoritative local window states: app identity, mode, normal pose, bounded depth order and focus. The renderer reconciles state into ECS transforms and visibility. Maximise is a temporary presentation pose, preserving the original normal pose. The dock can reopen closed demo windows. All runtime state is in-memory in M1.

Input raycasts through the active camera. Each solid collider is transformed into its own unit-box coordinates using the inverse world transform. The ray's transformed direction is not normalised; this preserves the comparable world-distance parameter, even with scaled windows. The nearest hit wins. A grab owns its input button until release or focus loss. Fully hidden windows are excluded from hit-testing. Moving presentation shells still occlude underlying targets but cannot accept new input until settled. Resizing intersects a fixed plane in the rotated window’s local axes. The normal shell is anchored at its original top-left corner; the root carries position and rotation only. Body, bezel and content geometry are recalculated independently, title height and physical control sizes stay fixed, and the 960 × 560 application surface is aspect-fitted (letterboxed or pillarboxed). Shift held at grab start preserves the starting shell ratio. An actual backend pixel-resolution change remains a separate future operation.

Limitations: picking is analytic bounding-box picking for the intentionally box-shaped chrome, not general arbitrary triangle-mesh picking. Smooth focus colour transitions, additional edge/corner handles, multi-monitor, persistence, accessibility and occlusion policy beyond nearest hit remain future work. Focus moves a window forward in a small bounded Z ordering; real perspective and rotation can still affect occlusion. The camera is constrained, not a free-flight camera.

The [motion contract](m2-motion.md) separates transient presentation from the model, animates minimise/close/restore/maximise, and owns click capture through release. Hover/press offsets move each cap and its extruded symbol together.

## Opt-in acceptance observation

The viewer supports `--acceptance-trace` for disposable graphical test fixtures. In the `Last` schedule it reports changes to the fixed demo window modes, normal poses, focus/grab and button-capture state, animation state, and physical-pixel projections of actual mesh centres. Ordinary launches emit no trace. The test harness uses these projections to click the real controls through OS input events; there is no command channel that can mutate the model or grant privileges. The Linux CI fixture uses a software Vulkan adapter and Xvfb only to exercise Wyndlet's own host window; this is not an application-hosting backend.

## Native application surface boundary (M3.1–M3.3)

See [M3.1 native apps](m3-native-apps.md) for the two process-backed applications, inherited pipe protocol, supervision, lifecycle semantics and evidence gates. The viewer links only the wire protocol, not the app implementations. M3.2 extends this initial adapter with negotiated raster density and bounded rectangular damage. M3.3 adds [connection-scoped surface identities and child-announced auxiliary surfaces](m3-multiple-surfaces.md). [M3.5](m3-dynamic-shells.md) replaces the first reserved role with four dynamically bound, shared generic shells; [M3.6](m3-window-metadata.md) adds immutable per-surface title/icon, normal shell size constraints and parent/child lifetime relationships. [M3.7](m3-async-events.md) adds an ordered, bounded app-originated event stream with independent sequencing; app-owned timers can update existing rasters and announce primary-owned children without a command. [M3.8](m3-recovery.md) repairs lost local pixel baselines with a full-raster command and supports explicit process replacement with fresh connection epochs. [M3.9](m3-surface-interface.md) extracts the transport-neutral connection/surface identity and live directory, shared raster bounds and damage copying, and generic Bevy texture ingress with installed pixel revisions. The native scheduler still owns shell assignment and process control. Elastic shell creation, backend registration, live reattachment to persistent processes, Xpra streams and partial GPU uploads remain future work. [M3.10 spatial Cogs](m3-spatial-cogs.md) adds an opt-in declarative content volume with real solids, extruded labels and image faces from an independent MediaSlide process. The proposed Syn Type-to-Cog association remains a local descriptor until Syn registration and authenticated invocation are implemented. Xpra is deferred.

## Future backend boundary (design only)

The static app screen and the future live content surface share a renderer-facing concept: a stable window identity, original pixel dimensions, an owned texture, and local presentation state. The next increment will replace the bounded role-based shell adapter with a general dynamic shell registry and introduce backend-neutral metadata and event/command contracts. No Xpra implementation exists in this milestone.

Suggested event vocabulary: `WindowOpened`, `WindowMetadataChanged`, `SurfaceFull`, `SurfaceDamage`, `WindowClosed`, `SessionDisconnected`; commands: `SetVisible`, `RequestFullFrame`, `Focus`, `Pointer`, `Button`, `Key`, `Resize`. Every identity must be scoped to workspace/session/connection epoch/window ID/generation. Frame sequence gaps invalidate the baseline and require full refresh. Validate dimensions, crop bounds and byte counts; bound all queues and allocation budgets.

Use Potbot's existing qualified Xpra per-window stream/decoder as the first real transport; test native Syn remote streams later. Native agent streams must retain view-only scope. Input permission must originate from existing server-side lease authority, not renderer UI state. The physical close control detaches/hides; stopping an app remains a separate, explicitly authorised Potbot operation. Do not expose private Xpra sockets, Xauthority, host credentials or service bearers to the scene. Do not introduce a second X server or desktop-capture fallback. Keep existing Potbot clients intact.

Potbot-specific integration should live in a separate adapter crate, not in the core policy or renderer. Pin the server/decoder contract and qualify actual frames and input before changing the Xpra version or porting the decoder to Rust. Keep the upstream GPL Rust client separate unless licensing is explicitly reviewed.

## Roadmap and decision history

The [active v3 development plan](development-plan.md) owns milestone order: static desktop acceptance, local polish, built-in dynamic surfaces, optional read-only Xpra, authorised input, native Rust protocol, and Syn remote workspaces. The [v1 native compositor](plans/01-native-compositor.md) and [v2 Xpra-first](plans/02-xpra-potbot.md) proposals are historical records, not active implementation instructions.

Engine selection: Bevy 0.20.1, because it provides the native Rust ECS, PBR, scene graph, camera and wgpu renderer. Relevant versioned API references: https://docs.rs/bevy/0.20.1/bevy/ and https://bevy.org/news/bevy-0-20/. The build must prove actual API compatibility. Keep the engine-specific code in the viewer so the core can be exercised without a GPU.

## Textured chrome

The window body and title bar can use [nine-slice meshes](nine-slicing.md) on all six faces. Layout uses the source texture's four pixel borders and a physical world-unit pixel scale; the core generates UV rectangles for sliced or tiled mode. The renderer updates its existing mesh asset only when the physical dimensions change. Content textures, solid controls and title lettering remain separate.

## Local themes (M2.4 source candidate)

The [theme contract](m2-themes.md) validates a versioned JSON manifest and local PNGs before creating the Bevy scene. Body/title texture and material selection, geometry, lighting and motion settings are resources. The same geometry parameters feed the visible meshes and analytic picking transforms. A cuboid alternative uses the existing unit mesh. The nine-slice alternative updates its owned mesh in place. Application content and core state do not depend on theme selection. Imported arbitrary meshes and live theme switching are deferred.
