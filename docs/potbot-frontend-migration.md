# Potbot frontend migration (M4/M5)

**Decision: 26 December 2026.** Replace the operator-facing Python/Qt
desktop with the Wyndlet spatial window manager in staged, verified increments.
Keep the existing Qt desktop only as an interim fallback until parity is
demonstrated. Do not replace the Potbot Python service/controller, Syn routing
or sandbox admission system. Standalone Wyndlet remains available.

## First slice: admitted Xpra window directory

`wyndlet-surface::admitted_xpra` consumes the existing pinned Potbot Xpra
bridge's decoded window identities, metadata and RGBA8 full/damage frames.
Each popup/window has its own connection-scoped incarnation, metadata,
raster baseline, local visibility and focus; repeated metadata does not
allocate a new physical surface. A close retires exactly that window,
without ending the browser or its siblings. An expired/mismatched owner
input receipt, hidden/stale window or disconnected stream rejects input
locally. The existing server-side owner lease must still authorize every
real input packet. The directory never grants authority.

The current bridge offers no parent/transient ID. Treat every announced
window independently; do not infer a parent from a title or geometry.
Preserve the original raw ID and generation until the transport sends
an event. The limits match the existing decoder (1920x1200, 32 windows)
and add a bounded 128 MiB per-session decoded surface budget. A bounded
queue and aggregate GPU/staging budget are required in the renderer.
Full snapshots recover lost damage; stale packets cannot target reused IDs.
The renderer acknowledges a revision only after installing its pixels.

This first slice is GPU-independent. The included regression creates a
main browser and Google sign-in popup, installs independent pixels, moves
focus, and retires just the popup. It is **not** a live Google sign-in or
graphical acceptance. The next integration must connect the actual
pinned decoder and Wyndlet shells, not paint a desktop screenshot.

## Sign-in and profile ownership

The operator signs in to the **sandbox browser**, not to Wyndlet or the
host browser. All windows and tabs belonging to that sandbox browser
session share the same browser context/profile and its authenticated
session, including OAuth popups. Do not export cookies, passwords or
passkeys to the Wyndlet scene, other sandboxes or host browsers. Existing
separate browser instances must converge on that sandbox-owned session,
rather than copy credential state into independent processes.

A single sign-in authorization covers the declared relying-party and
identity-provider transaction, including legitimate secondary windows
and required challenge resources. It is not a new approval for every
window or redirect. The operator has full mouse/keyboard control in the
admitted browser while agent inspection is paused. The backend must still
fence the transaction to its declared origins, scope and lifetime; do not
grant unrestricted cross-origin access or replay a form. After independent
account verification, release operator input, seal login submissions and
return the authenticated session to the sandbox. Potbot's current
single-bound-page HTTPS handler must be extended for same-context popup
lineage, provider routes and verified redirects; Wyndlet alone cannot
make an OAuth network flow work.

## Delivery gates

1. Connect the maintained Potbot decoder over an authenticated, local
   scoped adapter; route all windows (including secondary ones) into
   Wyndlet's independent shell allocation and raster sink. No new X server,
   global desktop capture or browser credential access.
2. Native operator input: scoped focus, mouse, wheel, keyboard, blur and
   release keys; confirm exact original browser lease, keep other sessions
   read-only, and disconnect on revoke or expiry. Qualify real multi-window
   input and resizing; capture visual evidence using synthetic pages only.
3. Replace Qt operator approval inbox and foreground notification path
   with Wyndlet's native review UI, retaining exact decision payloads.
   Include workspace and agent selection, chat, graph, applications,
   model settings, approvals, errors and reconnection before removing
   the fallback frontend.
4. Run local synthetic OAuth popup end-to-end, then operator-led
   DistroKid/Google sign-in; verify both original and secondary windows
   inherit the same session without broadening unrelated scope. Check
   authenticated read, task completion and audit receipts separately.

Production startup should remain unchanged until the replacement is
qualified; no backend image, live grant or installation changes are
part of this source-only patch.
