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

The WYS2 scene image edge remains 256 pixels. A separately negotiated HPR1
hover lookup uses the same ThumbMoves API at 768 pixels, with a separate
four-entry cache and two pending jobs. Requests name only the current revision
and live gallery/tree node; the cog resolves its path internally. Pending
lookups return immediately and the compositor retries at a bounded cadence.
The WYR1 reply carries an ASCII display name, type/size/date and optional RGBA
preview without changing scene revisions or allocating nodes. Older viewers
and cogs continue to use the original thumbnails. A cache hit may be smaller
than requested; nothing is artificially upscaled by the loader. The existing
bounded PNG fallback remains available for cache misses.
