# Spatial Cog wheel and navigation input (WYE1)

WYE1 extends WYC1 activation and WYP1 pointer frames without changing either
wire format. The first consumer is MediaSlide. Timeline and other legacy
processes still receive their existing messages. An explicit non-actionable
`ROOT_INPUT_NODE` in the scene advertises support, so a viewer reattaching to
an older MediaSlide process does not send it an unsupported packet. A viewer
without WYE1 support can ignore the badge and continue to activate controls.

The fixed 32-byte packet carries a revision, discriminant and either a root-
scoped wheel event or a navigation key event. Wheel deltas preserve fractional
pixel/line/page units and DOM sign convention; client coordinates are logical
host-window coordinates. Navigation key codes map to the DOM `key` and `code`
names; the modifier bits are shift, ctrl, alt and meta, and repeat is distinct
from keyup. Only navigation keys are admitted here. This is not a general DOM
KeyboardEvent or WheelEvent implementation (no text, IME, deltaZ, event paths,
keyboard layout mapping, timestamps, or preventDefault yet).

The viewer sends wheel events only to the actual hit Cog and maps its live
MediaSlide node to the tree or gallery region. Region IDs remain meaningful
across row-window changes. Keyboard navigation goes to the focused, visible
MediaSlide Cog only when raster input capture and desktop gestures are inactive.
Desktop shortcuts retain priority; ctrl/alt/meta combinations are not forwarded.
Focused MediaSlide owns arrow keys; Alt+arrow or Alt+wheel overrides for the
camera. The camera ignores wheel input in frames where a Cog consumed it.
Modifier masks currently come from the viewer's keyboard snapshot rather than
per-event modifier state. The host retains one request in flight and a maximum
of 32 queued input events, coalescing compatible adjacent wheel samples. Under
extreme backpressure additional samples may be discarded. Focus loss, hidden
Cogs and connection reset discard pending events. In-flight events cannot be
revoked. A click or a captured slider supersedes queued input when accepted.
The receiver validates the capability marker and revision and rejects root
input while a pointer is held. It does not maintain a held-key table. Root
input updates skip interpolated scene motion to avoid animation restart lag.

MediaSlide scrolls its bounded visible tree rows or advances gallery selection,
including moving into the next page. Pixel deltas accumulate per region until
40 logical units per row/item; line events move in row/item units. Page events
use six units. Arrow keys navigate, Home/End select endpoints, PageUp/PageDown
advance by the current gallery page length, Enter opens, Backspace navigates
up and Space toggles the slideshow in slide mode. Keyup does not activate.
Hidden tree and gallery regions do not accept scroll actions. These are
row/item navigation semantics, not continuous pixel scrolling, and the gallery
wheel currently changes selection rather than scrolling independently of it.

Remaining work: general hover streams and pointer capture for arbitrary
controls, DOM-style focus paths/propagation, independent scroll offsets and
smooth virtualized scrolling, resizable panels, text/IME input, and real
multi-pointer/pen hardware integration. Test with the existing WYC1/WYP1 smoke
fixtures plus the new WYE1 roundtrip and MediaSlide navigation tests.
