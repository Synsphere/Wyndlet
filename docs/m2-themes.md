# M2.4 — Local desktop themes

**Status: source candidate / visual evidence outstanding.** The existing standalone desktop, its four static applications and its window state model remain independent of any backend. This change does not qualify rendering, and it is not merge-ready under the visual-evidence rule until a screenshot of the actual running theme is available.

## Select a theme

```sh
cargo run --release --locked -- --theme themes/aurora.json
cargo run --release --locked -- --theme themes/quiet.json
cargo run --release --locked -- --check-theme themes/aurora.json
```

No theme argument retains the built-in configuration. Launch wrappers forward these arguments. A missing or invalid theme produces an explicit diagnostic and nonzero exit rather than silently substituting another look. Reloading currently requires restarting the viewer; no settings are written or persisted.

## Manifest format

JSON profile `wyndlet.theme/1` permits partial overrides of defaults. Unknown keys fail validation. See the checked-in [Aurora](../themes/aurora.json) and [Quiet](../themes/quiet.json) examples. Palette arrays are sRGB triples in [0,1]. Each app's active title accent is independent; `idle_title_factor` scales its inactive colour.

| Group | Parameters and semantics |
| --- | --- |
| `palette` | Background, grid, chrome, text, button/close normal/hover/press colours, four title accents and dock colours |
| `material` | `roughness` (0.089–1), `metallic` (0–1) |
| `lighting` | `ambient` (0–2000), `key_lux` and `fill_lux` (0–20000), `fill_colour` |
| `geometry` | `body_depth` (0.12–0.60), `button_width` (0.24–0.32), `button_height` (0.22–0.30), world units |
| `motion` | `transition_seconds` (0–1.5), `hover_seconds` and `press_seconds` (0–1), `hover_distance` (0–0.02), `press_distance` (0–0.045) |
| `body_texture`, `title_texture` | Each selects `source`, `geometry`, `mode`, `borders` (left, top, right, bottom in pixels) and `units_per_pixel` (0.001–1) |

A texture source is `embedded` or a PNG path relative to the manifest directory. For `geometry`, select `nine-slice` (physical corners/edges; `mode` can be `sliced` or `tiled`) or `cuboid` (ordinary UV mapping). The physical shell front stays aligned with the content and controls; larger depth extends rearward. Title and button sizes do not stretch with manual resize. Quiet sets motion duration and displacement to zero but retains button colour states and local input ownership. Application surface imagery stays unlit and aspect-correct.

## Boundaries and validation

Manifests are at most 64 KiB, PNG files at most 8 MiB and dimensions 1–2048 pixels. Paths must stay within the manifest directory after canonicalisation; network URLs, drive paths and parent traversal are rejected. Files are decoded before scene startup; the PNG dimensions are checked before and after decoding. Validate borders, physical pixel scale and the per-solid quad budget (2048) against the largest presentation dimensions, including maximise. The existing per-axis tiling bounds still apply. The same validated layout drives rendered geometry and box picking. No arbitrary code, shaders, mesh imports, remote downloads or theme-specific application permissions.

The lockfile's existing exact serde and serde_json versions are reused as direct viewer dependencies. Core remains independent of Bevy and Serde. Tests cover default settings, partial overrides, invalid ranges and paths, oversized PNGs, mesh budgets, both example themes, CLI selection and instant motion. Source compilation and graphics verification remain separate.

## Required evidence

The Linux disposable X11 software-Vulkan smoke captures the default scene, loads Aurora through normal startup, captures the themed scene, compares real rendered pixels and exercises an actual resize. Both platform jobs run headless manifest validation. The smoke can additionally use `--record` to capture the actual Wyndlet window with FFmpeg in the isolated display; bounded MP4 recordings are preferred evidence and any recording failure is reported separately. CI retains screenshots, logs, result metadata and available video in `wyndlet-software-rendered-smoke`. Review actual screenshots before accepting the UI change. See [acceptance](acceptance.md); record physical GPU/driver evidence separately. A manifest or generated texture alone is not a screenshot of the implementation.

## Deferred

[M2.5 lighting](m2-lighting.md) extends the same manifest with optional shadows, specular and clearcoat controls and simple environment lighting. Runtime theme switching, arbitrary glTF/GLB shell geometry and mesh picking, custom shaders/material maps, dynamic scene reflections, transparency, theme editor and persistent selection remain later increments. No Xpra or Potbot integration is introduced.
