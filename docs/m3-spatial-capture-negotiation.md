# CAP1: application-controlled capture for stable controls

MediaSlide advertises a root-owned, inert WYS2 group (`0x50000000`). A zero
pivot means released; `[low, high, 1]` represents a little-endian 16-bit offset
from `DRAG_CONTROL_BASE`. Translation and rotation must be zero. The marker
cannot own children. Admission requires a live actionable reserved control.
It costs one existing group slot and no visible nodes, pixels or wire version.
Older viewers treat the marker as an ordinary unused identity transform.

The host starts a primary-mouse reserved-control gesture with Over, Enter and
Down, without granting capture for CAP1 children. The matching scene response
may request capture for that exact press target. The host processes its grant
or release before routing a subsequent buffered sample. Movement is coalesced
while the ordered lifecycle requests are in flight; the final release is
retained. Unknown or mismatched intent cancels the stream. Release outside an
uncaptured stable target ends this bridge's gesture; arbitrary cross-target
routing and multi-pointer capture are separate future work.

MediaSlide requests capture only after its control handler accepts a press
and establishes a valid anchor. Release, cancellation, lost capture and
ordinary activation clear its intent. Reattachment begins without capture.
Legacy children without CAP1 retain the existing automatic capture behavior.
A child cannot capture a different application, ordinary recycled slot, or
another pointer through this protocol.

Tests: `cargo test -p wyndlet-surface capture_intent --locked` and
`cargo test -p wyndlet spatial_drag --locked`. Rebuild both viewer and child.
