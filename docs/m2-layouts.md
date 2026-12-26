# M2.9 — Persistent desktop layouts (source candidate)

Wyndlet restores a local desktop automatically across ordinary launches. No database, server, network request, Potbot dependency or Xpra session is involved. Persistence is independent of the renderer and optional.

## Launch and recovery

- Windows default: `%LOCALAPPDATA%\Wyndlet\layout.json`.
- Linux default: `$XDG_STATE_HOME/wyndlet/layout.json`, or `~/.local/state/wyndlet/layout.json` if the XDG variable is absent or not absolute.
- `--layout <file.json>` selects a different file, including a named layout. Relative paths resolve against the process working directory.
- `--no-layout` neither reads nor writes a layout. `--acceptance-trace` also defaults to session-only unless a file is explicitly supplied. `--check-theme` has no persistence side effects.
- Press R to reset the desktop and camera to defaults. That reset is saved when persistence is active and the layout is settled.
- An invalid, oversized, newer-format or unreadable file is kept intact; the viewer opens defaults and disables saving for that run. Check the console diagnostic, close Wyndlet, move the invalid file aside, and relaunch. No automatic migration or overwrite of unknown versions is attempted.
- Concurrent cooperating instances use an OS-level advisory lock on a sibling `.lock` file. If the lock is unavailable, the second opens defaults without saving; use another layout path for a separate persistent session. The empty lock file can remain after exit; the OS releases the actual lock. Do not remove it while another instance may be using it.

Example:

```powershell
.\Run-Wyndlet.cmd --layout "$env:LOCALAPPDATA\Wyndlet\work.json"
.\Run-Wyndlet.cmd --no-layout
```

```sh
bash scripts/run.sh --layout "$HOME/.local/state/wyndlet/work.json"
```

## Versioned storage contract

`wyndlet.layout/1` is UTF-8 JSON, limited to 64 KiB. Window identities are stable strings (`terminal`, `files`, `monitor`, `notes`). Each of the four records contains normal pose `[x, y, yaw, pitch, width_scale, height_scale]`, mode, and optional dock slot with its original floating pose. The snapshot also contains back-to-front order, focused ID, disjoint linked groups, camera mode, each projection's remembered orbit, and shared zoom. Maximised mode retains the normal pose. Selection, hover, pointer capture, animation progress, window textures, theme choice and native host position are not saved.

The pure core validates a complete snapshot before constructing a Desktop. The JSON adapter rejects unknown fields, unsupported profiles, missing/duplicate IDs, invalid bounds, inconsistent docking, focus/order and maximisation, overlapping groups, and out-of-range camera values. Restore uses logical endpoints, not intermediate animation samples. The initial scene uses the restored camera, projection, window layout and visibility. No dependency changes are required.

## I/O and responsiveness

After startup a dedicated writer thread owns the lock and performs file I/O. The render loop compares a bounded in-memory snapshot; no file writes occur in the drag path. It submits the latest logical state only after 500 ms without changes and when pointer capture and presentation transitions are idle. The bounded queue holds at most one waiting snapshot; if full, a later idle frame retries the latest state. A normal resource drop drains the queue and flushes the last observed state. Hard process termination cannot guarantee the most recent unsaved movement.

The writer creates a unique temporary sibling, writes and syncs the complete JSON, closes the file, and replaces the destination with `std::fs::rename`. No delete-then-write sequence is used. Failed writes retain the old file and stop saving for that session. File locking only coordinates cooperating Wyndlet processes; external edits during a running session are not supported. Full power-loss durability and remote/network filesystems are not qualified. No background service remains after the viewer exits normally.

## Acceptance evidence

Core unit tests cover round-trip invariants, invalid order/focus/pose, asymmetric groups and invalid docking. Viewer tests cover JSON replacement, validation, corrupt-file preservation, lock exclusion and final flush. The isolated X11 `--layout-preview` lane changes the desktop using native input, waits for a corresponding on-disk save, captures the before image, relaunches the real binary and compares the logical state and rendered desktop. It then reopens a docked window and verifies its original floating pose. The lane retains screenshots, private synthetic layout JSON, logs and MP4 recordings for each session. No user desktop is captured by CI.

**Status:** source candidate. Exact-head Rust checks, actual screenshots/video and physical-device acceptance remain required. The screenshot requirement is not satisfied by a mock-up or a model-state trace alone.
