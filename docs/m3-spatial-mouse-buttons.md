# M3 ordinary mouse button events (MOUSE2)

MOUSE2 extends WYE1 without changing its 32-byte framing. Types 4 and 6
are left/right down notices, 5 and 7 are scene-producing up commands,
and 8 cancels an outstanding press without a scene response. A release
only activates a control when its revision, target, button and client
position match the admitted press (4 logical pixels of slop). A failed
release cannot fall back to a legacy activation on a negotiated MOUSE2
connection. The viewer retries cancellation on backpressure before
allowing another scene-producing command. Mouse1 and older children keep
the earlier activation path.

MediaSlide right-click on a gallery item selects it and exposes Open,
Show Info and Close in the native toolbar, without extra scene nodes.
Alt-right-drag and right-drag on desktop chrome still rotate the window.
This is a context-action toolbar, not a pointer-positioned overlay.
Ordinary drags past the click slop cancel instead of delivering a full
uncaptured drag stream; existing captured sliders and splitters are unchanged.
Middle-button chords, touch/pen, OS click preferences and app-controlled
remote capture remain future work.
