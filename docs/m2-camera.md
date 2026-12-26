# M2.6 — Native camera modes (source candidate)

## Behaviour

- F7 switches between Bevy's native perspective and orthographic projections. Both contain the same solid 3D windows, controls, materials, backdrop and dock. Orthographic rays are parallel; distance does not change apparent object size.
- The first orthographic view faces the desktop directly. Orbit with the arrow keys in either mode; each remembers its own yaw/pitch. Zoom is shared, and scroll and +/- work in both modes. R resets the camera to the default perspective and restores the initial desktop.
- Switching camera cannot mutate any window pose, dimensions, mode or focus. Native ray picking uses the actual camera projection and transform. Ordered input is processed before the camera controller; camera motion pauses during pointer capture and focus loss. F7 or orbit/zoom input during capture is ignored, not queued. Ordinary window manipulation still has no motion easing.
- The host window title indicates the destination mode and whether a switch is in progress. Rapid repeated F7 retargets the transition from the currently displayed camera, not from a stale endpoint. Theme `motion.transition_seconds` controls duration; zero (Quiet) switches immediately.

## Framing contract

Let `r` be the shared zoom radius (10–19 world units), `f` the default vertical field of view (45 degrees), and `t` the eased flattening fraction from 0 to 1. Use:

```text
q = 1 - t * (1 - 1/32)
distance = r / q
fov = 2 * atan(tan(f / 2) * q)
visible_height_at_focus = 2 * r * tan(f / 2)
```

This is a native perspective dolly/zoom up to the finite limit (32 times the shared radius). The final native orthographic view uses that same vertical span, `ScalingMode::FixedVertical`, and the same camera position/orientation. The two endpoints have identical scale on the focal plane. There is a small remaining parallax difference at other depths when the actual projection switches: this is intentionally not a custom mixed projection or a claim of exact pixel continuity for every depth. The goal is a visually unobtrusive transition, subject to live review. Retaining standard native projections keeps culling, ray mapping and PBR paths supported by the engine.

Camera position is bounded (maximum 608 units); the final orthographic near/far interval is within 32 units either side of the camera's focal plane. The Studio key-light single shadow cascade moves its depth bounds with the dolly distance, preserving the existing desk-relative shadow range instead of leaving the desk outside a fixed 32-unit shadow distance. Actual shadow appearance, culling, texture readability and hardware costs still require qualification. Future large spatial environments should revisit the depth and lighting budget rather than reuse this shallow scene range uncritically.

## Verification and required visual evidence

`camera_view.rs` includes six Rust tests covering the focal-plane invariant, native projection scale and depth invariance, orbit memory/shared zoom, interrupted transitions, reduced motion/reset and shadow bounds. These are source candidates pending Rust CI.

The separate `--camera-preview` lane drives actual X11 mouse and keyboard events against the same built viewer using Studio. It checks actual `Projection` variants, unchanged logical windows and shared zoom at mode switches, intermediate transition samples, camera stability during capture, orthographic drag/rotation/resize, independent orbit restoration and reset. With Studio, it also compares orthographic shadows on/off/restored and checks that unlit content remains unchanged. It retains nine real screenshots (eleven with the Studio shadow comparison) and a bounded MP4 when available, along with exact commit and binary digest, backend, trace and result JSON. A missing or failed rendered capture leaves the UI feature unqualified; the mathematical tests alone cannot satisfy the contribution rule.

For a disposable software-rendered Linux display only, with the pinned locked binary and Mesa's CPU Vulkan ICD selected as in CI:

```sh
xvfb-run -a -s '-screen 0 1600x1000x24 -nolisten tcp' \
  /usr/bin/python3 -B scripts/gui_smoke.py --disposable-display \
  --binary target/release/wyndlet --out artifacts/camera-studio \
  --theme themes/studio.json --camera-preview --record
```

On the intended physical Windows GPU, run `Run-Wyndlet.cmd --theme themes/studio.json`, press F7, test orbit and zoom, drag/resize/rotate, interrupt a switch and return with F7. Record a screenshot and preferably video with the tested commit, GPU, driver and graphics backend. Compare initial drag responsiveness at the same display refresh. Do not equate CPU trace time or software rendering with hardware input-to-photon latency.

No Xpra, external application input or Potbot integration is introduced. M1 hardware acceptance remains open. Next independent feature increment: spatial snapping and docking, then persistent layout storage and accessible keyboard navigation.
