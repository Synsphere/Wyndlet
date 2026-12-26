# M2.3 — Physical control feedback and animated window presentation

Status: implementation candidate. The latest merged source (`103cde75`) passed the repository-policy gate and Linux core tests, but the renderer compile failed with E0596 in `sync_chrome`. This increment includes the compiler's suggested mutable asset guard fix, plus the exact formatting correction retained by [CI run 51870671565](https://github.com/Synsphere/Wyndlet/actions/runs/51870671565). Newly authored Rust, automated rendered smoke and physical GPU acceptance still require execution against the new commit.

## Presentation is not authoritative state

`Desktop` continues to own focus, mode, visibility policy, normal position and dimensions. The viewer's `Presentation` resource tracks a separate transient transform and layout for each of the four demo windows. In normal settled mode dragging, rotation, focus depth changes and resizing remain immediate. Minimise, close and suppression under maximise collapse toward the corresponding dock slot; restore/reopen grows from that slot. Maximisation and return to normal interpolate position, rotation and shell geometry without modifying the saved normal pose. The transition uses smoothstep easing over 280 ms of bounded update time (slow frames can lengthen wall-clock duration). Reversals start at the current presentation rather than snapping to the old endpoint. Reset is immediate.

Physical chrome and texture borders stay independently laid out as the maximised rectangle changes. The entire shell temporarily scales during dock collapse/growth. Body and title nine-slice mesh assets are replaced in place only when their dimensions change. Content remains aspect-correct. No new texture or material is allocated for each animation frame.

## Control feedback and ownership

Title-bar buttons and the dock acquire a left-button capture on press. They activate once, on release over the same control; moving away and releasing cancels. Focus loss and keyboard shortcuts clear the capture; a missing release cancels rather than dispatching. Hover raises the solid cap and symbol slightly; a held press depresses them together in local Z. Shared materials indicate hover/press, with separate close-button colours. The resize handle provides hover feedback but retains its existing immediate drag contract. Camera movement is suspended while a grab or press is active.

A transitioning shell still occludes other hit targets behind it. Its own controls cannot be activated until it reaches the target state. Dock controls remain available unless physically occluded. No application or backend input authority is added.

## Acceptance

- Pure Rust tests for easing, bounded time, feedback movement and capture cancellation/consumption.
- Viewer-side presentation tests: normal drag remains immediate; minimise/restore retains layout; interruption begins from the visible sample; maximise interpolates geometry and suppresses peers.
- Disposable X11 smoke waits for actual button depression, confirms a release outside Close does not close the app, observes animation in the trace and waits for settled presentation before screenshots.
- Real hardware: compare hover and press travel for cap and symbol, including rotated windows. Verify rapid keyboard reversals, minimise/restore, focus loss, overlapping shells, reset, and resizing before/after maximisation. Record frame timing/VRAM for animated nine-slice geometry; no performance claim is made.

No Xpra, Potbot or other backend dependency is introduced. Remaining M2 work includes smoother focus styling, orthographic view, theme configuration, layout persistence, snapping and accessibility.
