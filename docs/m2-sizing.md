# M2.1 — Independent spatial window sizing

This source increment can be reviewed while M1's hardware acceptance remains
open. It does not claim M1 or M2 is qualified. No dependencies, Xpra, or Potbot
integration are added.

## Design

- The pure model owns bounded width and height scale factors independently.
  Bounds are 0.75–1.55 in width and 0.55–1.55 in height relative to the default
  shell. The wider minimum preserves title/control clearance. Maximised mode
  has its own centred presentation and never overwrites the normal size.
- The top-left shell corner is fixed in the root's local plane during a
  bottom-right resize. The root retains its position and orientation; the
  children have individually recomputed transforms. Rotation still uses the
  original root pivot. Body thickness, control caps, title height and geometric
  glyph size remain constant. Content fits the original aspect ratio inside
  the available bezel; no texture or application resolution change occurs.
- Input intersects the same rotated plane throughout a grab. Horizontal and
  vertical local displacements determine size. Hold Shift at grab start to
  lock the initial shell ratio, including at either size bound.
- The trace's local pose now has six elements: x, y, yaw, pitch, width factor,
  height factor. The X11 smoke checks both axes and Shift-constrained resize,
  with independent rendered captures. This is a private acceptance format,
  not an external backend contract.

## Evidence and gates

At inspection, [M1 CI for c85bc16](https://github.com/Synsphere/Wyndlet/actions/runs/51867937270)
passed the repository-policy job and failed the format job; the two compile
lanes were running. The CI rustfmt correction archive (artifact 17880571756,
SHA-256 944010d5c5b5bc395e1c8d4299af91936a58cade1ed63e4a7b8b3fddfb12b3a2)
was the formatting baseline for this increment. Run `cargo fmt --all` and
`cargo fmt --all -- --check` on the new code before committing.

Run the locked core tests (independent sizing, anchored bounds, aspect
constraint and maximise/restore), workspace compilation and tests, and actual
software-rendered smoke. On real hardware, check the handle in a rotated
window, text and button clearance at minimum width, screen letterboxing,
focus/restore and DPI. Keep [M1 acceptance](acceptance.md) open until measured.
Neither a helper test nor a screenshot from a separate commit proves this
increment qualified.

Next M2 increments: hover/press and window transitions, theme abstraction,
keyboard/window navigation, snapping and persistence. Do not start the Xpra
adapter until standalone desktop and dynamic surface milestones are ready.
