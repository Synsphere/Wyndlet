# Development plan v2 — Xpra-first Potbot architecture (superseded milestone order)

Historical decision, 25 December 2026. Reconstructed from revised framework research after the user specified Potbot and Xpra. Replaced by [active v3](../development-plan.md) when the user explicitly required an independent repository and static built-in apps first. Later backend/security direction is retained, not implementation order.

## Revised architecture

A native Rust spatial Xpra frontend. Bevy owns geometry, scene, input and textures; Xpra owns individual application surfaces; Potbot owns admitted workspaces and app lifecycle. No competing Linux compositor, virtual desktop capture, independent X server or remote protocol.

Existing Potbot relay or native Syn route → pinned Xpra protocol/decoder → validated metadata/damage → Rust registry/adapter → persistent wgpu texture per application → physical window mesh. Reuse the existing offline decoder initially rather than rewrite the qualified server or input policy.

## Potbot source contracts examined

- [Seamless Xpra](https://github.com/Synsphere/Potbot/blob/main/docs/ui/xpra-seamless-integration.md): native windows, WebSocket packets, offscreen pinned HTML5 decoder, cropped damage, generations and sequence checks; close hides.
- [Application sessions](https://github.com/Synsphere/Potbot/blob/main/docs/ui/ui11-xpra-application-sessions.md): operator-approved launch, attach, detach, explicit termination.
- [Window contract](https://github.com/Synsphere/Potbot/blob/main/frontend/src/lib/xpra-contract.ts): dimensions, identity, metadata, controls.
- [Agent contract](https://github.com/Synsphere/Potbot/blob/main/frontend/src/lib/agent-xpra-contract.ts): scoped read-only agent streams.
- [Native Xpra guard](https://github.com/Synsphere/Potbot/blob/main/src/potbot/tools/native_xpra_guard.py): 6.5.6 pin, fresh input lease, protocol close/signal forbidden.
- [Native Connect and Use](https://github.com/Synsphere/Potbot/blob/main/docs/implementation/rw04-native-connect-use.md): native Syn transport and separate input authority.
- [Native viewer server](https://github.com/Synsphere/Potbot/blob/main/src/potbot/desktop_remote_viewer_server.py): isolated loopback viewer, offline decoder and tickets.

Reverify exact revisions at implementation. [Xpra-org/rust-xpra](https://github.com/Xpra-org/rust-xpra) was identified as a possible protocol reference. Research indicated Xpra 7.x requirement and GPL-3.0 licensing, while Potbot's native guard was pinned to 6.5.6. Compatibility and license suitability were unqualified. Reuse the existing decoder first; independently qualify a compatible native client later, not a server upgrade to accommodate the renderer.

## Proposed interfaces

Separate reusable desktop core, renderer, window/input policy, themes/materials, optional physics, Xpra protocol/codecs/transport, backend adapter and IPC. Crate count can evolve. Events: create/destroy, metadata, resize, full frame/damage, cursor/focus, disconnect. Commands: visibility, full refresh, focus, pointer, button, wheel, key, authorised resolution resize. Scope identity by workspace/session/epoch/window ID/generation. Validate byte counts, crop dimensions, allocation budgets and queue depth. Refresh full baseline on sequence gap, resize, reconnect or restore.

Local pose, chrome, physical resize and visibility do not grant backend authority. Raycast UV to app pixel coordinates. Forward input only with current authorised scope; handle key release, focus, pointer capture, popups and no replay of uncertain input. Remote Close means local hide/detach, not Xpra protocol termination. Stop remains separately authorised Potbot lifecycle action. Preserve read-only agent sessions and all credentials/socket boundaries.

## Original ordering

1. Bevy desktop with independent mesh controls.
2. Real Xpra windows via existing decoder.
3. Ray-based input and window management.
4. Workspace and agent discovery.
5. Native Rust Xpra 6.5.6 protocol adapter.
6. Incremental GPU texture updates.
7. Native Syn remote workspace streams.
8. Native spatial Potbot panels.
9. Themes, models, shaders and animations.
10. Optional physics and VR.

Performance: persistent window texture, damage uploads, independent render and application rates, unlit content, shared geometry, culling, measured CPU/GPU/network/VRAM. The previous 1920x1200 projection bound is a Potbot contract, not a general desktop limit.

## Why superseded

The user corrected the project scope: own repository from the beginning, get the windowing environment running with built-in static applications first. Xpra and input forwarding come only after static acceptance, local ergonomics and synthetic dynamic surfaces. Existing Potbot clients remain unchanged during this work.
