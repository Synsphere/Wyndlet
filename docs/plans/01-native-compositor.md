# Development plan v1 — native compositor research (superseded)

Historical decision, 25 December 2026. Reconstructed from the initial framework research. Superseded by [v2](02-xpra-potbot.md) when Potbot/Xpra was specified, then [active v3](../development-plan.md). Not an implementation mandate.

## Original assumptions and goal

Build a Rust desktop in genuine 3D: a physical block assembled from separate body, title bar and text, icon, close/minimise/maximise, content surface, resize handles and popup meshes. Move/rotate the parent independently from application content. The backend and OS were initially unspecified; Linux was assumed as a native compositor target.

## Framework research

| Framework | Original qualitative assessment (not benchmark) |
| --- | --- |
| Bevy / wgpu | Preferred ECS, camera, meshes, lighting, picking, animation, render passes |
| Fyrox | Traditional scene graph and editor, less straightforward compositor integration |
| wgpu directly | Excellent low-level control, substantial custom scene and input infrastructure |
| Ash / Vulkan | Direct buffer/synchronisation control at high development cost |
| three-d | Lightweight rendering, less complete application infrastructure |
| rend3 | Useful renderer architecture, maintenance status concern |

Proposed stack: Bevy 0.20.1, wgpu/Vulkan, Smithay, optional Ash/HAL, WGSL, glTF/GLB, mesh typography and optional Rapier. Versions were research-time selections, not compiled evidence.

Research references: [Bevy](https://bevy.org/), [wgpu](https://wgpu.rs/), [Fyrox](https://fyrox.rs/), [Smithay](https://github.com/Smithay/smithay), [Stardust XR](https://github.com/StardustXR/server), [Flatland](https://github.com/StardustXR/flatland), [WayVR](https://github.com/wayvr-org/wayvr), [Motorcar](https://github.com/evil0sheep/motorcar). No reference code was incorporated. Stardust's spatial display architecture was particularly relevant; patched graphics interoperability and licensing required review.

## Original native compositor design

Linux apps submit Wayland surfaces to Smithay. Import DMA-BUF textures into Bevy with explicit GPU synchronisation and native output via DRM/KMS/libinput. Evaluate lamco-wgpu, bevy-dmabuf, wgpu-external-frame and low-level Ash as potential bridges; zero-copy and version compatibility were unqualified. Raycast from the camera into application surface geometry, map intersection UV to logical coordinates, account for scaling, subsurfaces, focus and pointer capture. On Windows/macOS evaluate their platform capture/hosting facilities, not equivalent compositor replacement. Provide unlit app surfaces, damage updates, cached geometry, culling, shaped/extruded text, material themes, curved surfaces, physical groups and optional OpenXR.

## Original roadmap

1. Spatial window prototype, independently pickable controls.
2. Window manager: focus, move, rotate, resize, minimise/maximise, close.
3. Nested Smithay compositor and real application textures.
4. DMA-BUF import, explicit sync, zero-copy qualification.
5. Custom geometry, curved surfaces, glTF and typography.
6. Desktop shell, launcher, notifications, taskbar, workspaces.
7. Native display session, DRM/KMS, libinput, XWayland, multi-monitor.
8. Themes, material/shader/animation authoring.
9. Cross-platform hosting adapters.
10. Optional OpenXR and stereoscopic input.

## Why superseded

Potbot is the application host and Xpra is its window backend. A second compositor, DRM/KMS and direct Wayland GPU-buffer import are unnecessary for that integration. Bevy, mesh geometry, ray-to-surface input, texture efficiency and modular backend interfaces remain relevant. Native compositor support is only a separately scoped future alternative.
