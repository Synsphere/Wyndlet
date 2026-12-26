# MediaSlide thumbnail loading

MediaSlide first asks the existing [ThumbMoves](https://github.com/kieransimkin/ThumbMoves)
Python library for an OS-generated, cache-only thumbnail. The native cog uses
`get_cached_thumbnail_image(path, (256, 256))` in a persistent private stdio
helper; it never asks the OS to generate a thumbnail. The Windows and Linux
cache implementations remain in ThumbMoves, not Wyndlet. macOS cache-only
lookups may miss. Other media types can display cached thumbnails even when
Wyndlet has no source decoder for them.

Install the package into a Python 3.10+ environment accessible to the cog:

```powershell
python -m pip install "git+https://github.com/kieransimkin/ThumbMoves.git"
$env:WYNDLET_THUMBMOVES_PYTHON = (Get-Command python).Source
```

On Unix the default interpreter is `python3`; on Windows it is `python`.
`WYNDLET_THUMBMOVES_PYTHON` may be the absolute path to an existing environment's
interpreter. Set it before launching Wyndlet; restart a persistent MediaSlide
cog after installing ThumbMoves or changing interpreters.

Cache hits and misses are memoized. On a cache miss or absent dependency, the
existing bounded PNG decoder remains the only source-decoding fallback. A
background worker performs both operations, so navigation and input need not
wait for them. A wedged ThumbMoves helper is stopped after two seconds; the
worker continues with the PNG fallback. No paths are sent to the compositor.
The existing status-card refresh sentinel requests new snapshots while visible
thumbnails are pending. Refresh/navigation invalidates previous results by
generation; the worker and cache have fixed queue and entry limits.

The WYS2 scene image edge remains 256 pixels. Hover enlargement therefore uses
the existing gallery image; a separate high-resolution hover reply protocol
is future work, not part of this change.
