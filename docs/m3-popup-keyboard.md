# Modal popup navigation

`MenuFocus3D` is a renderer-independent selection model for menus, dropdowns and
submenus. Focus skips disabled rows, wraps in both directions, and is reconciled
with the current enabled-row list. MediaSlide displays the active row using its
existing active control material; no new render nodes or packet types are needed.

While a context menu is open, arrow keys move focus, Home/End and Page Up/Down
select the first/last enabled action, Enter or Space invokes it once, and
Backspace dismisses it. Wheel dismisses without scrolling the background.
Key releases and repeat activation are ignored. Escape or an empty-canvas click
in the focused MediaSlide schedules the existing close action (323), subject to
revision, connection, and displayed-scene admission. This action does not
navigate or select another item. Other desktop windows retain their normal input.

The close action takes precedence over queued keyboard/wheel input. It is cleared
on connection reset or when the close node no longer exists. No new capability
negotiation is needed; older children with the close node still support Escape.

Actual submenu rendering, tooltip timers and dropdown data binding are separate
future controls. The selection model can be reused by them.
