# Fractional spatial scrolling

This layer extends `spatial_controls` with `SmoothScroll3D`, `VirtualStrip3D`,
and `ClippedRect3D`. It does not change WYS2, WYP1, or the root-input wire format.

- Scroll positions and targets are fractional logical cell units. Pixel wheel
  events convert through the current cell pitch; line and page events use the
  number of cells visible along the scroll axis. The filmstrip is horizontal;
  lists, details, thumbnail grids, and directory trees are vertical.
- The model eases its position using elapsed monotonic time and stops polling
  when the target is reached. OS-supplied trackpad momentum is accepted as wheel
  input; no separate fling-velocity estimator is synthesized.
- The MediaSlide child reuses its non-actionable `POLL_NODE` status marker with
  the `SCROLLING - ` prefix while easing. Updated viewers request at most one
  scroll snapshot every 33 ms and disable their own scene interpolation for
  those replies. Older viewers retain the existing 100 ms polling interval.
  Slideshow and other Cogs' polling cadence are unchanged.
- Tree and gallery offsets are independent of selection. Keyboard navigation
  still reveals selection using the legacy page path. A wheel-scrolled gallery
  uses a revision-bound map from visible node slots to real entry indices.
  Discrete activation stops easing; a captured scrollbar seeks directly.
- The existing scene limits remain in force: 40 nodes, 24 groups, 4 MiB of
  previews. A smooth gallery reserves an overscan row/column, and the tree
  reserves one extra row when it can. A dense filmstrip may display one fewer
  whole column. The tight one-row tree uses rounded cell positions while its
  thumb tracks the fractional position. Partial rectangles smaller than the
  wire's 10-unit minimum are not emitted.

## Clipping contract and limitations

The application intersects each edge card with a logical rectangle before
publishing the solid, and crops its preview source to that fraction. The
compositor's actual solid hitbox therefore cannot extend beyond the clipped
rectangle. Fully visible rotated cards retain the nested pose only if its
oriented bounds fit the viewport; other cards become flat, clipped solids.
This is conservative geometry clipping, not true oriented-mesh or texture-UV
clipping in the renderer. The preview renderer still fits the cropped preview
into the smaller card, and the label is refitted or hidden on tiny edges.
Pixel deltas are treated as logical canvas distances; physical DPI/projection
normalisation and higher-frequency rendering remain future work.

## Tests

```sh
cargo test -p wyndlet-surface spatial_controls --locked
cargo test -p wyndlet-native-apps --bin wyndlet-mediaslide --locked
python scripts/check_spatial_scroll_geometry.py
```

The Python check independently exercises the bounded rectangle layout and
worst-case allocation budgets; it does not execute Rust or prove graphical
correctness. The Rust tests exercise scene validation, oriented bounds, visible
slot mapping, timed scrolling, cropped pixels and selection behaviour.
