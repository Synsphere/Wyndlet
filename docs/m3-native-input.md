# M3.4 — Focused native keyboard, text and wheel input

Each native application continues to run in its own supervised sibling executable. No keyboard hook, global cursor hook, clipboard integration, external input injection, network listener or app logic has been added to the compositor. The application owns the game state and its visual response to input.

## Operation

- Focus a visible native window by clicking its content or restoring it from the dock, then press F6. The window title identifies `APP INPUT` and the target app. Minesweeper draws a gold cell outline and keyboard instructions.
- Within the capture, arrows move the selected cell; Space or Enter reveals; F flags, N starts a new game, H opens Help from the same process. Scrolling moves the selection vertically. These letters are delivered as text rather than inferred from physical key location.
- Esc or F6 releases input. F1 first releases native input; a subsequent F1 opens the keyboard desk. Clicking also releases keyboard capture and performs the ordinary pointer action. Desktop shortcuts are suppressed on the release frame and until held keys are released.
- Capture is revoked on native focus loss, host focus loss, invalid/retired surface identity, an unavailable presentation, worker queue saturation, or a change of focused app. There is no capture persistence across sessions. App commands continue to be sent only to the currently captured surface.

## Wire format

At M3.4 the existing 12-byte WYM3 envelope was unchanged (M3.5 uses WYM4); the inner WYAP version is now **3**. All binaries must be rebuilt together. Each message still has the fixed 20-byte inner command header, no unbounded string payload, and independent negotiated raster baselines. New command kinds encode the following using its two little-endian signed i32 fields:

| Kind | x | y |
|---|---|---|
| 8 | USB HID keyboard usage | bit 0: pressed; bit 1: repeat (requires pressed) |
| 9 | Unicode scalar (non-control) | zero |
| 10 | horizontal wheel displacement | vertical wheel displacement |
| 11 | focus (0 or 1) | zero |

Wheel values are bounded to ±960 in 1/120th-line units (40 logical pixels per line for pixel scroll). Text is transported as a scalar per command, up to 16 scalars per native keyboard event. Physical press/release is separate from layout-derived committed text; the demo consumes the former for navigation, the latter for character commands. Current mapping covers letters, numbers, common punctuation, navigation, modifiers and non-reserved function keys. F1, F6 and Escape are reserved compositor escape controls. This is not full IME composition, clipboard, or arbitrary physical-key support. Unsupported physical keys can still produce committed text. Applications with held-key state must clear it on `Focus(false)`.

Queues retain order within a surface and one outstanding command per process. Press plus text is admitted atomically as a bounded group; queue saturation revokes capture, removes unsent keyboard/wheel commands and reserves a focus-loss command (at most one extra slot). In-flight work cannot be recalled, but an old surface/epoch can never target a new one. Hidden surfaces discard normal queued input but may receive their focus-loss notification. A primary keyboard press or text command can announce an auxiliary window, subject to the existing monotonic-ID and count constraints.

## Qualification

Display-free process smoke tests send the actual child executable focus, physical key down/up, Unicode text, wheel, reveal and Help commands, inspect pixels and assert that unfocused input does not change the board. The Python wire-decoder fixtures additionally reject auxiliary announcements from key release, wheel and focus commands. Rust tests cover protocol bounds, key mapping, wheel conversion, stale epochs, overflow and cancellation, and Minesweeper's keyboard behaviour.

The native graphical lane exercises F6 capture, keyboard flag/reveal, wheel selection, desktop-shortcut isolation and Escape release, with real PNG screenshots and an MP4 recording under the existing visual-evidence policy. The candidate patch contains no fabricated screenshot. Require actual Windows/Linux Rust build and process-test success, a rendered recording, and physical-device input review before qualification. The input capture work is extended by [M3.5](m3-dynamic-shells.md), which adds owner identity to the key and replaces the reserved slot with a shared pool.
