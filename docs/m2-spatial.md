# M2.7 — Spatial alignment and docking

Status: draft source implementation; source checks and real rendered evidence must be completed on the exact new commit. This is local desktop policy only. No external application/backend/host service is introduced.

## Interaction

- **Free movement**: left-drag the title as before. No new delay, spring, threshold or animation in the ordinary drag path.
- **Alignment**: hold Shift while moving a title. Snap the projected shell edges/centres to the fixed desk rectangle or nearby settled, presented normal windows. Shift is still the existing aspect-lock modifier for corner resizing. Release Shift during a title drag to recover the original raw pointer-derived position; hold it through mouse-up to commit the aligned pose.
- **Ctrl+Left/Right/Up/Down**: dock the focused settled normal window in the left/right/top/bottom desk half respectively. Docking is immediate. Repeat the same slot or use Ctrl+Home to restore the original floating pose, including its rotation and size. Switching slots retains the initial saved pose. Other windows are not moved; slots may overlap other windows, and there is no exclusive allocation or automatic reflow yet.
- Direct manipulation that changes a docked pose clears the docking record, keeping the manipulated result. Clicking without moving retains it. Minimise, close/reopen and maximise/restore preserve the docked pose and its floating restore record. Reset clears it. The record is in memory until the layout persistence milestone.
- Docking only acts on a settled normal window without active pointer/control capture. Ctrl+arrow does not orbit the camera. The existing launcher dock is unchanged.

## Geometry and bounds

`wyndlet-core::spatial` computes the XY projection of each anchored shell's nominal rectangle using the same yaw/pitch rotation order as the viewer. These are **desk-plane reference bounds**, not the screen-space silhouette, raised chrome, physical collision hull or full-depth cuboid. Rotated/resized shells therefore participate without requiring engine queries. Depth and the camera do not change the chosen world-space alignment. Desk rectangle: x [-4.9, 4.9], y [-3.0, 3.2]; engagement radius: 0.20 world units. Neighbours must be within 0.65 world units of the moving rectangle on the other axis. Stable app ordering and nearest candidate distance determine selection, with desk targets first on ties. The two axes are independent; position limits are checked before applying each candidate. Snap only a raw anchor-derived pose, never the previous aligned result; no accumulated offsets or target history. Snap is opt-in rather than sticky by default to protect pointer responsiveness.

Two persistent, unlit cuboid guide meshes indicate the chosen world coordinates, extending along the aligned bounds. They have no `Hit` component and do not participate in shadows. Update transform and visibility only when needed. Perspective/depth can create apparent offsets or hide part of a guide behind a rotated solid; these are not screen-space alignment rulers. Front-on orthographic mode gives the most direct view of the desk-plane geometry.

A dock slot centres the shell inside its half with a 0.24-unit gap between opposite slots and respects the current independent window-size limits. This is a physical desk layout, not OS monitor tiling. The maximum width/height constraints may leave unused area in a slot. Docking stores the original normal pose separately; no backend pixel size changes. Automatic reflow, multi-selection/group manipulation, live persistence and per-theme snapping configuration are deferred.

## Tests and actual evidence

Core tests cover rotated/anchored bounds, neighbour edge alignment, excluded distant neighbours, slot bounds and restoration across mode changes; no Bevy dependency. The real X11 smoke harness has a dedicated `--spatial-preview` mode. It switches to native orthographic projection, moves Notes through native Shift+drag, checks actual guide coordinates against an independent shell projection, releases/re-engages the modifier, commits the placement, exercises all four docking shortcuts, checks unaffected windows and camera, and verifies restore after minimisation. It captures actual rendered PNGs and requests a bounded MP4 of the isolated display. Results are retained under `artifacts/gui-smoke/spatial/` in CI. A rendered guide comparison is required, not just trace state. The fixture does not measure input-to-photon latency or qualify a physical GPU.

The visual-evidence requirement in [CONTRIBUTING.md](../CONTRIBUTING.md) applies. Until there is a real screenshot of the running feature, this remains a draft. Do not substitute a mock-up or source-only test. Capture exact commit, binary digest, renderer/backend and actual test results. Inspect guide legibility at both projections, DPI scaling and normal drag response on the intended host.
