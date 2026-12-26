# Native process launch and recovery

Windows locks loaded executable files. Older launchers ran Wyndlet and its
native children directly from `target/release`, preventing Cargo replacing them
when a previous application was still alive. The launcher now builds in
`target/wyndlet-build` and copies the viewer and all three reviewed sibling
executables into an immutable, unique `target/wyndlet-runs/` generation. Cargo
never builds over a running generation; no process is killed by name. The first
build uses a separate cache from the legacy launcher. All four executables
must come from the same successful workspace build. Keep the staging directory
while any of its processes remain alive; remove unused generations manually
when no viewer or app is using them. Direct Cargo invocation is for development
and tests, not the supported concurrent-build launcher.

This repairs the compile-time private `Visual` component in the spatial UI
system as well as executable locking. Legacy stdio children cannot be attached
by a new viewer; never infer ownership from a process name or PID alone.

## Reconnectable native Cogs (attachment profile 1)

Normal runs use a private application profile derived from the selected desktop
layout and, for MediaSlide, the admitted directory root. The existing layout
file contains no connection credentials. Endpoint records live under
`%LOCALAPPDATA%/Wyndlet/native-attachments-v1/` on Windows or the user's
XDG state directory on Linux. An exclusive OS file lease prevents multiple
viewers from attaching to the same profile. The isolated `--no-layout`,
`--static-demo`, and `--acceptance-trace` paths retain inherited stdio for
nonpersistent test sessions. An ordinary `--directory <path>` run can attach
again to the same root without enabling layout persistence.

A newly launched native child binds an ephemeral IPv4 loopback listener and
publishes a fixed-length endpoint record with a 256-bit OS-generated secret.
A random-nonce, role-separated keyed BLAKE3 challenge authenticates both ends
and binds the process ID and attach/quit mode before any native protocol
messages. A token is inherited via the child's environment, never a command
line, trace or Syn object. The server accepts one attachment at a time. Unix
session directories and records are restricted to the owner; Windows uses the
user's LocalAppData directory and rejects reparse-point session directories.
This is local same-user IPC, not a sandbox or a remote transport; it does not
protect against arbitrary software already executing as that user. No public
or LAN socket is opened. Do not publish endpoint files in support reports.

Viewer shutdown detaches live children instead of killing them. A relaunched
viewer prefers an authenticated surviving process and starts a new connection
with fresh wire counters and full baselines. Minesweeper's game, Xeyes's
animation state and MediaSlide's view, directory and selection stay in their
own process. Transient child surfaces, held keys, pending Xeyes About timer and
old damage/revision/input queues are not restored. Detached timers pause.
Children exit after two hours unattached (or 60 seconds if never attached).
An OS restart, application crash, process group termination or protocol
incompatibility can still prevent reattachment. A stale, refused endpoint is
replaced; an endpoint that is busy, malformed or cannot authenticate is retained
and reported instead of risking another process or replaying input.

Closing a live native window explicitly requests authenticated application
shutdown. Shift+F10 explicitly requests a new Xeyes/Minesweeper process and
therefore resets its application state; plain F10 refreshes a live raster or
retries a failed attachment without deliberately terminating a surviving app.
For MediaSlide F10 retries a failed attachment; close/reopen a live Files window
to start fresh. An already disconnected process that cannot be authenticated
may remain until idle expiry; never kill a process by a name or an old PID.
Existing stdio-only executables have no listener and cannot be retroactively
reattached. Launch staging bypasses their file locks without terminating them.
Future incompatible native wire changes must advance the attachment profile
namespace or introduce explicit compatibility negotiation; same-profile
reattachment intentionally prefers preserving state over replacing a running
compatible executable with the newest build.

The original stdio tests remain valid. New Rust tests exercise real detached
Xeyes, Minesweeper and MediaSlide child processes, confirm the same PID/state
on a new authenticated connection and explicitly quit only the test processes.
The mock launcher test checks immutable generations and argument forwarding on
both operating systems. A full renderer restart on the physical Windows host
and the earlier spatial MediaSlide visual evidence remain acceptance gates.
