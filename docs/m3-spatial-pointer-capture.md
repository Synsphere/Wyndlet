# Native spatial pointer capture: first live consumer

This change connects the existing `spatial_pointer` router and `WYP1` frames to
live primary-mouse drags in the spatial viewer. MediaSlide's thumbnail size
and spacing controls are the first consumers. It is an incremental native
implementation of the W3C Pointer Events model, not a DOM or a claim of
browser-wide conformance.

## Control contract

- A Cog opts an actionable, stable node into drag delivery by assigning an ID
  in `DRAG_CONTROL_BASE..=DRAG_CONTROL_END` (`0x40000000..=0x4000ffff`). Other
  nodes continue to use `WYC1` activation, including existing timeline Cogs.
  Do not reuse an opt-in ID for a different semantic control during a drag.
- A primary left-button hit on a settled, admitted control starts a gesture.
  The viewer requests capture through the shared router. The captured
  control receives pointerdown, pointermove, pointerup/pointercancel and the
  corresponding boundary and capture lifecycle events from that router.
- The original displayed solid transform defines a fixed drag plane. Its
  inverse maps the camera ray into logical node coordinates and the shared
  front-face projection returns offset, resolved Cog-space position and
  normal. Offsets remain unclamped outside the control. The receiving
  widget decides how to constrain its own value.
- Preserve lifecycle ordering under backpressure. The viewer coalesces only
  adjacent unsent move events; the latest sample replaces the previous one.
  There is one request in flight. Each queued frame is stamped with the
  latest acknowledged scene revision; its target must still be actionable.
  Polls and legacy activations are blocked during the captured stream.
- Focus loss, host-window cursor loss, desktop shortcuts and lost releases
  cancel the active stream. Connection teardown discards capture. The child
  must keep any gesture-local state connection-scoped and clear it if its
  target is removed. No global input hook is used.
- The child still returns a validated scene for every request. The viewer
  suppresses scene easing during the drag to avoid continually restarting an
  animation behind the pointer.

## MediaSlide

Open **VIEW OPTIONS** and drag either slider. Thumbnail size has three
presets and spacing has five, driven by continuous pointer positions. Each
slider is a native spatial solid with a rendered track and handle. Dragging
outside the track clamps to its first/last preset. Size changes repage around
the selected item without changing its identity. An old activation-only
viewer can still cycle the presets by activating the new control.

## Verification

```sh
cargo test -p wyndlet-surface -p wyndlet-native-apps --locked
cargo test -p wyndlet --locked spatial_drag
cargo build --workspace --release --locked
```

Run `wyndlet --directory <path>` with the rebuilt viewer and native apps.
Check a slow drag, a fast press/move/release, release beyond either end,
focus-loss cancellation and ordinary legacy navigation. The native tests
exercise the mixed WYC1/WYP1 stream, clamping, selection preservation and
rejection of stale or unsupported targets. The viewer tests exercise queued
lifecycle events and movement coalescing.

## Not yet implemented by this bridge

Uncaptured hover streams, arbitrary child-initiated capture requests, DOM
ancestor propagation, mouse-button chords in the live adapter, touch/pen
hardware, wheel/keyboard delivery to spatial Cogs, browser click synthesis,
and batched/delta scene responses are later milestones. The underlying
router already models device and button fields independently of this initial
primary-mouse adapter. Capture currently ends if the OS stops delivering the
host window's cursor stream. No real hardware or visual validation is
claimed by the headless tests alone.
