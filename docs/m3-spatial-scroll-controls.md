# Spatial scrollbar and split-pane controls

`wyndlet_surface::spatial_controls` provides renderer-independent logical
`ScrollView3D`, `VirtualList3D`, `ScrollBar3D` and `SplitPane3D` types. These
are bounded item-window and control-geometry primitives, not a new UI scene
format or a clipping renderer. They share the existing WYP1 captured-pointer
transport and work without dependencies on Bevy or the OS input APIs.

MediaSlide now exposes a vertical filesystem scrollbar, a horizontal gallery
and filmstrip scrollbar, and splitters at both side panels. The thumb is
proportional to the visible/total item count (with a 4% minimum). A thumb drag
preserves the grab offset, while a track press centres the thumb. Resizing
uses press-time coordinates, clamps tree edges to 220–300 logical units and
information widths to 140–200 units, and never changes item selection.

Wheel input and the gallery scrollbar can move the visible item window
without selecting a new item or changing the stage. Explicit legacy page
controls, keyboard navigation and size/mode changes retain their existing
selection-following semantics. Manual gallery scrolling stops the slideshow
when the visible window moves. The status card shows an item range for a
freely scrolled window. An older activation-only viewer can still step the
scrollbars or reset a splitter with a click.

To fit the existing 40-node protocol limit, the info pane consolidates its
metadata into a single details card and the tree prioritises visible rows
and its draggable scrollbar over legacy up/down buttons when crowded. No
protocol bounds are increased. The view remains item-granular; animated
pixel scrolling and arbitrary clipped child containers are future work.

## Regression checks

```sh
cargo test -p wyndlet-surface spatial_controls --locked
cargo test -p wyndlet-native-apps --bin wyndlet-mediaslide --locked
cargo test -p wyndlet spatial_drag --locked
cargo build --workspace --release --locked
python3 -B scripts/spatial_app_smoke.py --bin-dir target/release
```

The new native tests cover the empty/short/large windows, thumb endpoints,
press-anchor preservation, splitter limits, cancellation, partial-page
stability, independent scroll positions and a mixed WYP1 wire stream. Existing
layout and pointer tests remain applicable. The native desktop GUI test should
also be used to check live pointer capture and retained rendering.
