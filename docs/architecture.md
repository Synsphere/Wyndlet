# Design and implementation boundaries

## Rendering model

The root of each window is an ECS entity with a transform and visibility. Its independently named children are a body cuboid (0.26 world units thick), a screen bezel, a textured application plane, a title-bar cuboid, extruded text, button caps, extruded symbols, and a resize handle. Every child participates in normal 3D transform propagation. The content plane is unlit; the chrome uses PBR materials. A small shared cube mesh is instanced with different transforms. Glyphs are actual cuboid geometry batched into one mesh per label. The launcher is a separate physical object.

The view is perspective, with limited camera orbit/zoom to keep the 3D UI navigable. The default desktop contains four distinct static windows; no screenshot of a desktop is used. All four application textures are embedded, so moving, rotating or resizing windows does not regenerate application pixels. No runtime shader or font downloads are needed.

## State and input

`wyndlet-core` owns the authoritative local window states: app identity, mode, normal pose, bounded depth order and focus. The renderer reconciles state into ECS transforms and visibility. Maximise is a temporary presentation pose, preserving the original normal pose. The dock can reopen closed demo windows. All runtime state is in-memory in M1.

Input raycasts through the active camera. Each solid collider is transformed into its own unit-box coordinates using the inverse world transform. The ray's transformed direction is not normalised; this preserves the comparable world-distance parameter, even with scaled windows. The nearest hit wins. A grab owns its input button until release or focus loss. Hidden windows are excluded from hit-testing. Resize is uniform by design, preserving the aspect ratio; an actual application resolution resize will be a separate operation in the future.

Limitations: picking is analytic bounding-box picking for the intentionally box-shaped chrome, not general arbitrary triangle-mesh picking. Physical hover and button travel, animated layout transitions, independent arbitrary resize, multi-monitor, persistence, accessibility and occlusion policy beyond nearest hit remain future work. Focus moves a window forward in a small bounded Z ordering; real perspective and rotation can still affect occlusion. The camera is constrained, not a free-flight camera.

## Future backend boundary (design only)

The static app screen and the future live content surface share a renderer-facing concept: a stable window identity, original pixel dimensions, an owned texture, and local presentation state. The next milestone will generalise the fixed demo registry to dynamic window identities and introduce a backend event/command contract. No Xpra implementation exists in this milestone.

Suggested event vocabulary: `WindowOpened`, `WindowMetadataChanged`, `SurfaceFull`, `SurfaceDamage`, `WindowClosed`, `SessionDisconnected`; commands: `SetVisible`, `RequestFullFrame`, `Focus`, `Pointer`, `Button`, `Key`, `Resize`. Every identity must be scoped to workspace/session/connection epoch/window ID/generation. Frame sequence gaps invalidate the baseline and require full refresh. Validate dimensions, crop bounds and byte counts; bound all queues and allocation budgets.

Use Potbot's existing qualified Xpra per-window stream/decoder as the first real transport; test native Syn remote streams later. Native agent streams must retain view-only scope. Input permission must originate from existing server-side lease authority, not renderer UI state. The physical close control detaches/hides; stopping an app remains a separate, explicitly authorised Potbot operation. Do not expose private Xpra sockets, Xauthority, host credentials or service bearers to the scene. Do not introduce a second X server or desktop-capture fallback. Keep existing Potbot clients intact.

Potbot-specific integration should live in a separate adapter crate, not in the core policy or renderer. Pin the server/decoder contract and qualify actual frames and input before changing the Xpra version or porting the decoder to Rust. Keep the upstream GPL Rust client separate unless licensing is explicitly reviewed.

## Roadmap

1. Source build and static desktop acceptance (this candidate).
2. Window animations, true independent dimensions, focus/hover feedback, persistence, optional orthographic camera, theme abstraction and visual regression coverage.
3. Dynamic backend-neutral surfaces with a synthetic damage-frame generator and an independent permission-aware command contract.
4. Read-only Potbot Xpra adapter using its existing pinned decoder; real window lifecycle and resync acceptance.
5. Input forwarding, popup/child window routing, input lease and disconnect qualification.
6. Native Rust Xpra protocol qualification; evaluate incremental wgpu texture upload and hardware decoding.
7. Syn remote workspace discovery, spatial workspace layouts and native Potbot panels.

Engine selection: Bevy 0.20.1, because it provides the native Rust ECS, PBR, scene graph, camera and wgpu renderer. Relevant versioned API references: https://docs.rs/bevy/0.20.1/bevy/ and https://bevy.org/news/bevy-0-20/. The build must prove actual API compatibility. Keep the engine-specific code in the viewer so the core can be exercised without a GPU.
