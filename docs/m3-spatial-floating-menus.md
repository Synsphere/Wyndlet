# Floating spatial context menus

`PopupMenu3D` places a bounded stack of actions relative to a finite canvas
intersection. It prefers right/below, flips independently at either edge,
and clamps to the requested viewport. Each row has its own solid hit target.

MediaSlide retains its normal toolbar, gallery and tree. Three native menu
solids occupy a translated foreground group; they use the same mesh, material,
raycast and activation infrastructure as other controls. If necessary, the
menu reclaims Open, First and Last footer slots, whose functions remain
available through the menu or keyboard. Background drag controls are disabled
until dismissal. Ordinary outside activations dismiss instead of also
executing their original action; clicking empty space is not yet a dismissal.
Wheel/key input closes the menu, and a new right-click retargets it.

No protocol changes or additional scene budgets are required. Placement is in
Cog rest-space, not screen pixels: perspective may shift its projected anchor.
The native foreground group is not an OS-wide popup, and other windows can
occlude it. Test with `cargo test -p wyndlet-surface popup_tests --locked` and
`cargo test -p wyndlet-native-apps --bin wyndlet-mediaslide --locked`.
