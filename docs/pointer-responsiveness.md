# Direct manipulation responsiveness

**Scope:** M2 corrective work following a report that window dragging was smooth once started, but slow to respond to input. This is a source candidate, not measured hardware acceptance. No additional backend, dependencies, or visual theme changes.

## Identified input-path defect

The old system used `Window::cursor_position()` (the final cursor snapshot for the current update) together with `ButtonInput::just_pressed()`. When a native press and subsequent movement arrived in the same update, the final cursor position became the grab anchor instead of the position at press. The initial displacement could be lost. A down/move/up batch could also discard the grab before applying its last position. Existing automated dragging waited for capture before moving, so it did not exercise these cases.

The new pointer timeline consumes the ordered `bevy::window::WindowEvent` message stream. This preserves logical cursor positions at both button transitions, while coalescing intermediate motion. Button press establishes the grab and any subsequent movement in that update is immediately applied using the existing absolute plane/rotation/resize maths. Release applies its final sample before clearing capture. Motion after release is hover only. The final button snapshot is only a safety net for missed releases. Focus loss and leaving the host window cancel capture. Keyboard-driven window actions still invalidate outstanding captures; no stale input is replayed. Mouse motion is not eased or delayed behind the window animation state. Lifecycle transitions still block interaction with moving shells to avoid click-through.

## Presentation queue

The pinned Bevy version defaults to continuous focused updates and a surface latency hint of two queued frames. Wyndlet now requests `desired_maximum_frame_latency = 1` while retaining the existing present mode/vsync. This is a backend/driver hint, not a guaranteed frame count or latency improvement. Pipelined rendering remains enabled, and no refresh rate is forced. Unchanged camera transforms are no longer written every idle frame.

References: [Bevy 0.20.1 ordered window events](https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_window/src/event.rs), [winit event forwarding](https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_winit/src/state.rs), [window surface configuration](https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_window/src/window.rs), and [update mode](https://github.com/bevyengine/bevy/blob/v0.20.1/crates/bevy_winit/src/winit_config.rs).

## Evidence and acceptance

- Rust unit tests cover press/motion/release in a single batch, immediate post-press motion, cancellation on focus/leave, stationary cursor after focus recovery, and first/final direct movement samples.
- The Linux disposable X11 smoke sends chained native `mousedown`, `mousemove`, `mouseup` commands without waiting for the grab, checks persistent movement and rotation after release, and captures `01b-rapid-drag.png` and `01c-rapid-rotation.png`. It retains the before/after pose and command-to-model observation times as `pointerBursts` in `result.json`. The optional MP4 records the real viewer.
- The command-to-model duration includes input injection and trace polling, and does not measure input-to-photon latency. It is diagnostic only; no timing pass threshold is asserted on shared software-rendering CI.
- On Dragon or another physical GPU host, compare old/new launches with the same window size, default theme, driver, backend, refresh rate and build mode. Try quick short drags, long drags, right-button rotation, release in motion and refocus. For real display latency measure an external high-frame-rate capture of input and screen response (or equivalent instrumented input/presentation). If needed compare renderer/backend and shadow settings in a controlled run. A smooth high FPS does not by itself establish low input latency.

Until actual rendering and host tests pass, keep this change in draft per the [visual evidence contribution rule](../CONTRIBUTING.md). The reported lag could have additional GPU/compositor/driver causes; the source fix removes a definite input-ordering problem but is not proof that the observed symptom is fully resolved.
