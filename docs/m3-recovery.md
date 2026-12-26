# M3.8 — Native surface refresh and connection recovery

**Source candidate.** Xeyes and Minesweeper remain independent native executables. Recovery distinguishes a local raster baseline failure from a broken child connection.

## Controls

- **F10:** request a complete baseline for the focused, configured native surface. No new app process, no input replay, no geometry change, no game reset. Works for primary or auxiliary surfaces.
- **Shift+F10:** explicitly restart the focused native surface's owning process. Its primary shell remains open at the existing pose; its auxiliary surfaces are retired. The peer process remains running. In-memory game state is lost. Use F10 instead when the connection is intact.
- Release native input capture (Escape) first. Recovery shortcuts are ignored during pointer capture, in the keyboard desk, or when the host lacks focus. Existing close/reopen remains available.

## Wire protocol

Rebuild all three executables together. WYM7 and WYE7 preserve the envelope layout of M3.7. The inner WYAP version advances to 4; command kind **12**, Resync, carries two zero i32 fields. It requires a configured, live surface and returns a full frame (kind 128) with the last published pixels at the already negotiated dimensions, no metadata and no auxiliary announcement. Resync never calls the application draw or input handler. It takes one normal command sequence; the independent unsolicited-event counter is unaffected. A subsequent delta references the same raster. Earlier messages, size mismatches, malformed data, stale IDs and impossible event sequences still fail closed.

The renderer tracks a local baseline-loss flag independently of the wire sequence. If a validated delta cannot be applied to its CPU texture, it displays a neutral placeholder and suppresses further deltas for that surface until a complete baseline arrives. A missing texture asset defers refresh until the asset is available. Resync has priority over normal input for that surface, subject to the existing single in-flight request and retirement rules. A validated full frame from Configure or a timed event also restores the baseline. This does not recover OS-level device loss or repair a missing scene entity.

A broken pipe or invalid wire stream still stops only the affected child; existing failure feedback stays visible. Restart retires the old worker and its auxiliary surfaces before spawning a new one, increases its connection epoch, discards stale input and obtains a fresh Configure baseline. This is deliberate process replacement, **not reattachment to a running process**. There is no automatic restart loop, replay of user actions, disk checkpointing or network session.

## Qualification

- A lightweight CI job builds and tests only `wyndlet-surface` and `wyndlet-native-apps`, then executes the display-free Python process smoke. It does not replace the full locked renderer build and graphical tests.
- Rust tests exercise command round-trip, full-baseline validation, timed interleaving, per-surface recovery scheduling, recovery from absent CPU pixels and owner-specific restart identity.
- The independent Python decoder verifies complete and unchanged current pixels for Resync, including an event racing a resync at 2× density, a child surface and an ordinary flagged Minesweeper board. It rejects incomplete, changed or metadata-bearing responses.
- The native X11 preview exercises explicit recovery from a deliberately killed child, keeping its primary pose and the peer's PID, then compares the Minesweeper surface before and after F10. Retain `11-native-recovered.png`, `15-native-before-resync.png`, `16-native-after-resync.png`, trace and MP4 with the tested commit/backend. `nativeConnections` reports `[epoch, explicitRestartCount]` per owner; surface reports contain `resyncs`, `baselineLosses`, `baselineMissing`.

Local Python helper tests and patch application are not graphical evidence. Rust compilation, actual child execution and rendered evidence must be obtained before acceptance. Physical GPU qualification remains separate.
