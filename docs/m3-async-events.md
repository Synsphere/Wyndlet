# M3.7 — Asynchronous application-owned surface events

**Source candidate.** Xeyes and Minesweeper remain independent executables. A native app may update its raster or request a new auxiliary window without waiting for a compositor input. Xeyes is the initial opt-in demonstration: click either eye to toggle a continuous pupil orbit, then click again to resume following the local pointer. The Delayed About button schedules an About announcement approximately one second later. Right-click opens About immediately as before. Minesweeper remains input-driven.

## Protocol and ownership

Rebuild the viewer and both app executables together. The 12-byte envelope remains little-endian: four ASCII bytes, u32 target ID, u32 opened ID (zero if absent). Requests and acknowledgements use `WYM6`; unsolicited messages use `WYE6`. The inner WYAP/3 command, metadata marker/fields and bounded pixel frame remain unchanged. The inner frame sequence is a command correlation number for WYM6 and a separate connection-wide increasing event number for WYE6 (both start at one). Events never acknowledge a command or extend its deadline. Configure still produces a complete pixel baseline and immutable metadata. Every event requires an existing configured surface with the same density, no metadata, and a nonempty pixel update or a valid announcement. All pixel damage is applied in stream order; no event can revive a retired ID. The existing connection/owner isolation and shared pool caps apply equally to both streams.

Timer-created children are owned by the primary surface only in this revision. Input-correlated nested windows remain supported. This deliberate restriction avoids announcing descendants of an auxiliary while its CloseSurface command is in flight. Closing a primary still stops the whole process. A full or busy pool may deny a timer announcement and retire the unused ID through the existing acknowledgement path.

## Scheduling and backpressure

The child has one raster owner and stdout writer. The opt-in `serve_multi_timed` interface receives `Some(input)` for a mandatory reply or `None` on a timer tick. On a tick it may skip rendering, or repaint the scratch raster and request a new child. Only configured rasters receive ticks. The bounded stdin reader queue has one slot. Missed ticks are skipped, not replayed. Xeyes uses a 120 ms interval and skips inactive animation ticks. The supervisor validates messages off the renderer thread, drains incoming messages even with no command outstanding, and maintains one in-flight command. The existing bounded frame queues and five-second deadlines impose backpressure rather than dropping ordered damage. The renderer drains at most three supervisor messages per frame. The command and event counters are tracked separately in the acceptance trace (`nativeSurfaces[].eventUpdates`, `eventSeq`).

## Qualification

- `cargo test -p wyndlet-surface --locked` exercises deterministic timer ticks, independent sequences, rejection before configuration and after retirement, and shared damage baselines.
- `python -B -m unittest discover -s scripts -p test_native_apps_smoke.py` exercises the independent decoder, including interleaved acknowledgements and events, duplicate or skipped sequences, unknown surfaces and empty events.
- `python -B scripts/native_apps_smoke.py --bin-dir target/release` runs the actual native executables on Windows/Linux. It holds the input pipe idle while receiving two autonomous frames, changes density during animation, requests delayed About, configures and retires that window, verifies stream reconstruction, and closes stdin for clean exit.
- The existing isolated X11 `--native-preview --record` lane retains `12-native-timed-animation.png`, `13-native-timed-animation-later.png`, `14-native-timer-created-about.png`, actual screen recording and trace. It checks a stationary pointer, unchanged command counter, increasing event counter and consistent owner PID. This is not a mock-up or a claim of physical GPU qualification.

No Rust build or new rendered evidence is supplied with this draft. Reconnection, explicit baseline resynchronisation after transport loss, app-initiated closure, timer-created nested children, visibility throttling and partial GPU uploads remain future work. Native children are local trusted workspace binaries, not a security sandbox or a network transport.
