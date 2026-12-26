# M2.5 — Studio lighting and shadow quality

**Status: source candidate; draft until actual visual evidence is available.** This increment extends M2.4's local theme manifest and does not add a network, application backend, compositor or capture of the host desktop. No new Rust dependencies or lockfile changes.

## Run and compare

```sh
cargo run --release --locked -- --check-theme themes/studio.json
cargo run --release --locked -- --theme themes/studio.json
```

The launcher forwards `--theme`. Press **F8** to toggle key-light shadow maps on the same scene. While a control is pressed or a window grabbed, or when the native viewer is not focused, the toggle is ignored. No logical window state, hit-test transform, content texture, normal pose, theme file or material changes. Reset (R) restores the desktop layout and camera, not the selected shadow state. The optional stage, environment light and studio materials are selected at startup by the theme. Omitting the manifest retains the original default appearance and starts with shadows disabled.

## Manifest additions

All fields below are optional overrides in `wyndlet.theme/1`; the existing manifests remain valid. Colour arrays are sRGB triples in [0,1]. The exact example is [Studio](../themes/studio.json).

| Group / key | Meaning | Default / bound |
| --- | --- | --- |
| `lighting.key_colour` | Key light tint | white |
| `lighting.key_position`, `lighting.fill_position` | Directional light orientation from this vector towards origin; no attenuation with distance | previous scene directions; coordinates [-20,20], reject zero or near-vertical vectors |
| `lighting.key_shadows` | Initial shadow-map state | false |
| `lighting.shadow_map_size` | Width and height of the single directional shadow cascade | 1024; allowed 512, 1024, 2048, 4096 |
| `lighting.stage_colour` | Optional matte backdrop behind the grid which receives window shadows | null (none) |
| `lighting.environment` | Optional simple local hemispherical environment map | null (none) |
| `environment.intensity` | Intensity multiplier (cd/m² convention in Bevy) | 160; [0,2000] |
| `environment.top_colour`, `horizon_colour`, `bottom_colour` | Top, equator and bottom ambient/specular tints | cool neutral default values |
| `material.reflectance` | Dielectric specular intensity | 0.5; [0,1] |
| `material.clearcoat` | Strength of a secondary varnish-like PBR layer | 0; [0,1] |
| `material.clearcoat_roughness` | Perceptual roughness of the clearcoat layer | 0.5; [0.089,1] |

Use the existing `material.roughness` and `metallic` values for the base layer. The window shell, buttons, bezel, titles and dock use the extended material settings. Content, title glyphs and dock labels stay unlit; they and the grid neither cast nor receive shadows. The optional backing stage never casts or participates in hit testing. This keeps layout controls and content independent of graphics effects.

## Rendering boundaries

Bevy 0.20.1 uses `DirectionalLight::shadow_maps_enabled`, `DirectionalLightShadowMap` and `CascadeShadowConfigBuilder`. Limit this shallow scene to a single key-light cascade with 32 world units of shadow distance; the fill light remains non-shadowing. Shadow-map depth storage alone is approximately 4 MiB at 1024² if represented as a 32-bit depth texture, or 64 MiB at 4096²; actual renderer allocation, frame time and VRAM must be measured. The stage is real geometry, not an image or baked shadow. The static environment map uses `EnvironmentMapLight::hemispherical_gradient` and is generated locally once; it contributes diffuse and specular lighting without a remote texture asset or additional camera. It is not a mirror of live windows, not screen-space ray tracing, and not a high-resolution HDRI. Live reflections, normal/roughness texture maps, transparent/glass materials, custom meshes and renderer quality profiling are separate work. In particular Bevy's screen-space reflection path requires deferred rendering and a separate qualification of material compatibility and GPU overhead.

Versioned API references: [StandardMaterial](https://docs.rs/bevy/0.20.1/bevy/pbr/prelude/struct.StandardMaterial.html), [Bevy light API](https://docs.rs/bevy/0.20.1/bevy/light/index.html), [environment maps](https://docs.rs/bevy/0.20.1/bevy/light/struct.EnvironmentMapLight.html).

## Evidence gate

The isolated X11 CI smoke selects the actual Studio theme, captures `01-shadows-on.png`, sends F8 via the native input path, observes the trace, captures `02-shadows-off.png`, restores shadows and captures `03-shadows-restored.png`, then rotates a real window for `04-studio-rotated.png`. The shadow comparison checks that logical windows and projected points are unchanged, requires nontrivial changed pixels, and verifies the centre of each unlit app remains substantially unchanged. Its optional FFmpeg MP4 records the actual isolated Wyndlet window, not the host desktop. Evidence records include the CI commit, executable SHA-256, requested software Vulkan backend, viewer log and capture metadata. Inspect the viewer log to confirm the actual adapter. The earlier default and Aurora scenarios still run, and all required scenarios must pass even if a failure is recorded in another lane.

Before accepting UI work, inspect at least one actual rendered screenshot and preferably the recording. Software-rendered CI does not establish physical GPU capability or performance. A real-host comparison must additionally measure idle and interacting frame times and VRAM with shadows on/off at the chosen quality. See [acceptance](acceptance.md) and [contribution requirements](../CONTRIBUTING.md). The authoring environment cannot run Rust/wgpu; no generated illustration, synthetic PNG or passing helper test is counted as feature evidence.
