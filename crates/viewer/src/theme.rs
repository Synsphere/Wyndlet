//! Versioned, local-only themes. Validate before creating any GPU resources.
use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    prelude::*,
};
use serde::Deserialize;
use std::{
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Component as PathComponent, Path, PathBuf},
};
use wyndlet_core::nine_slice::{Borders, NineSlice, SliceMode};

const PROFILE: &str = "wyndlet.theme/1";
const MAX_MANIFEST: usize = 64 * 1024;
const MAX_PNG: usize = 8 * 1024 * 1024;
const MAX_DIMENSION: u32 = 2048;
const EMBEDDED: &[u8] = include_bytes!("../assets/chrome.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum MeshStyle {
    NineSlice,
    Cuboid,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Repeat {
    Sliced,
    Tiled,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Texture {
    source: String,
    geometry: MeshStyle,
    mode: Repeat,
    /// Source pixels, in left/top/right/bottom order.
    borders: [u32; 4],
    units_per_pixel: f32,
}

impl Texture {
    fn body() -> Self {
        Self {
            source: "embedded".into(),
            geometry: MeshStyle::NineSlice,
            mode: Repeat::Tiled,
            borders: [8; 4],
            units_per_pixel: 0.012,
        }
    }

    fn title() -> Self {
        Self {
            mode: Repeat::Sliced,
            units_per_pixel: 0.010,
            ..Self::body()
        }
    }

    fn spec(&self, dimensions: [u32; 2]) -> NineSlice {
        let [left, top, right, bottom] = self.borders;
        NineSlice {
            texture: dimensions,
            borders: Borders {
                left,
                top,
                right,
                bottom,
            },
            units_per_pixel: self.units_per_pixel,
            mode: match self.mode {
                Repeat::Sliced => SliceMode::Sliced,
                Repeat::Tiled => SliceMode::Tiled,
            },
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Palette {
    pub background: [f32; 3],
    pub grid: [f32; 3],
    pub dock_frame: [f32; 3],
    pub body: [f32; 3],
    pub bezel: [f32; 3],
    pub lettering: [f32; 3],
    pub button: [f32; 3],
    pub close: [f32; 3],
    pub accents: [[f32; 3]; 4],
    pub idle_title_factor: f32,
    pub dock_active: [f32; 3],
    pub dock_idle: [f32; 3],
    pub dock_hidden: [f32; 3],
    pub dock_closed: [f32; 3],
    pub button_hover: [f32; 3],
    pub button_pressed: [f32; 3],
    pub close_hover: [f32; 3],
    pub close_pressed: [f32; 3],
}

impl Default for Palette {
    fn default() -> Self {
        Self {
            background: [0.027, 0.048, 0.08],
            grid: [0.055, 0.095, 0.14],
            dock_frame: [0.16, 0.21, 0.30],
            body: [0.32, 0.39, 0.50],
            bezel: [0.043, 0.065, 0.095],
            lettering: [0.91, 0.96, 1.0],
            button: [0.23, 0.31, 0.42],
            close: [0.65, 0.19, 0.26],
            accents: [
                [0.16, 0.61, 0.58],
                [0.23, 0.43, 0.74],
                [0.74, 0.47, 0.19],
                [0.51, 0.34, 0.75],
            ],
            idle_title_factor: 0.64,
            dock_active: [0.18, 0.60, 0.58],
            dock_idle: [0.17, 0.27, 0.38],
            dock_hidden: [0.51, 0.37, 0.18],
            dock_closed: [0.25, 0.23, 0.30],
            button_hover: [0.40, 0.57, 0.72],
            button_pressed: [0.12, 0.22, 0.30],
            close_hover: [0.91, 0.32, 0.38],
            close_pressed: [0.48, 0.10, 0.15],
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct MaterialSettings {
    pub roughness: f32,
    pub metallic: f32,
    pub reflectance: f32,
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
}

impl Default for MaterialSettings {
    fn default() -> Self {
        Self {
            roughness: 0.45,
            metallic: 0.0,
            reflectance: 0.5,
            clearcoat: 0.0,
            clearcoat_roughness: 0.5,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct EnvironmentSettings {
    pub intensity: f32,
    pub top_colour: [f32; 3],
    pub horizon_colour: [f32; 3],
    pub bottom_colour: [f32; 3],
}

impl Default for EnvironmentSettings {
    fn default() -> Self {
        Self {
            intensity: 160.0,
            top_colour: [0.8, 0.9, 1.0],
            horizon_colour: [0.45, 0.55, 0.70],
            bottom_colour: [0.16, 0.12, 0.20],
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct LightSettings {
    pub ambient: f32,
    pub key_lux: f32,
    pub fill_lux: f32,
    pub fill_colour: [f32; 3],
    pub key_colour: [f32; 3],
    pub key_position: [f32; 3],
    pub fill_position: [f32; 3],
    pub key_shadows: bool,
    pub shadow_map_size: usize,
    pub stage_colour: Option<[f32; 3]>,
    pub environment: Option<EnvironmentSettings>,
}

impl Default for LightSettings {
    fn default() -> Self {
        Self {
            ambient: 300.0,
            key_lux: 5200.0,
            fill_lux: 1100.0,
            fill_colour: [0.5, 0.7, 1.0],
            key_colour: [1.0, 1.0, 1.0],
            key_position: [-4.0, 7.0, 8.0],
            fill_position: [5.0, -2.0, 2.0],
            key_shadows: false,
            shadow_map_size: 1024,
            stage_colour: None,
            environment: None,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct GeometrySettings {
    /// The front of the shell stays at z=.13; extra depth extends backwards.
    pub body_depth: f32,
    pub button_width: f32,
    pub button_height: f32,
}

impl Default for GeometrySettings {
    fn default() -> Self {
        Self {
            body_depth: 0.26,
            button_width: 0.30,
            button_height: 0.28,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct MotionSettings {
    pub transition_seconds: f32,
    pub hover_seconds: f32,
    pub press_seconds: f32,
    pub hover_distance: f32,
    pub press_distance: f32,
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            transition_seconds: 0.28,
            hover_seconds: 0.10,
            press_seconds: 0.07,
            hover_distance: 0.016,
            press_distance: 0.045,
        }
    }
}

#[derive(Resource, Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct ThemeConfig {
    profile: String,
    pub name: String,
    pub palette: Palette,
    pub material: MaterialSettings,
    pub lighting: LightSettings,
    pub geometry: GeometrySettings,
    pub motion: MotionSettings,
    body_texture: Texture,
    title_texture: Texture,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            profile: PROFILE.into(),
            name: "Wyndlet Default".into(),
            palette: Palette::default(),
            material: MaterialSettings::default(),
            lighting: LightSettings::default(),
            geometry: GeometrySettings::default(),
            motion: MotionSettings::default(),
            body_texture: Texture::body(),
            title_texture: Texture::title(),
        }
    }
}

fn range(label: &str, value: f32, min: f32, max: f32) -> Result<(), String> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(format!("{label} must be between {min} and {max}"));
    }
    Ok(())
}

fn rgb(label: &str, colour: [f32; 3]) -> Result<(), String> {
    for value in colour {
        range(label, value, 0.0, 1.0)?;
    }
    Ok(())
}

/// Directional lights look at the scene origin with +Y up. Reject zero and
/// near-vertical vectors rather than creating a degenerate look-at transform.
fn light_position(label: &str, position: [f32; 3]) -> Result<(), String> {
    for axis in position {
        range(label, axis, -20.0, 20.0)?;
    }
    let [x, _, z] = position;
    if x * x + z * z < 0.04 {
        return Err(format!(
            "{label} must not be zero or parallel to the up axis"
        ));
    }
    Ok(())
}

impl ThemeConfig {
    fn validate(&self) -> Result<(), String> {
        if self.profile != PROFILE {
            return Err(format!("Unsupported theme profile: expected {PROFILE}"));
        }
        if self.name.trim().is_empty()
            || self.name.chars().count() > 64
            || self.name.chars().any(char::is_control)
        {
            return Err("Theme name must contain 1–64 printable characters".into());
        }
        let p = &self.palette;
        for (name, value) in [
            ("background", p.background),
            ("grid", p.grid),
            ("dock_frame", p.dock_frame),
            ("body", p.body),
            ("bezel", p.bezel),
            ("lettering", p.lettering),
            ("button", p.button),
            ("close", p.close),
            ("dock_active", p.dock_active),
            ("dock_idle", p.dock_idle),
            ("dock_hidden", p.dock_hidden),
            ("dock_closed", p.dock_closed),
            ("button_hover", p.button_hover),
            ("button_pressed", p.button_pressed),
            ("close_hover", p.close_hover),
            ("close_pressed", p.close_pressed),
            ("fill_colour", self.lighting.fill_colour),
            ("key_colour", self.lighting.key_colour),
        ] {
            rgb(name, value)?;
        }
        if let Some(colour) = self.lighting.stage_colour {
            rgb("stage_colour", colour)?;
        }
        if let Some(environment) = self.lighting.environment {
            range("environment intensity", environment.intensity, 0.0, 2000.0)?;
            rgb("environment top_colour", environment.top_colour)?;
            rgb("environment horizon_colour", environment.horizon_colour)?;
            rgb("environment bottom_colour", environment.bottom_colour)?;
        }
        light_position("key_position", self.lighting.key_position)?;
        light_position("fill_position", self.lighting.fill_position)?;
        if !matches!(self.lighting.shadow_map_size, 512 | 1024 | 2048 | 4096) {
            return Err("shadow_map_size must be 512, 1024, 2048 or 4096".into());
        }
        for accent in p.accents {
            rgb("accents", accent)?;
        }
        for (name, value, min, max) in [
            ("idle_title_factor", p.idle_title_factor, 0.0, 1.0),
            ("roughness", self.material.roughness, 0.089, 1.0),
            ("metallic", self.material.metallic, 0.0, 1.0),
            ("reflectance", self.material.reflectance, 0.0, 1.0),
            ("clearcoat", self.material.clearcoat, 0.0, 1.0),
            (
                "clearcoat_roughness",
                self.material.clearcoat_roughness,
                0.089,
                1.0,
            ),
            ("ambient", self.lighting.ambient, 0.0, 2000.0),
            ("key_lux", self.lighting.key_lux, 0.0, 20000.0),
            ("fill_lux", self.lighting.fill_lux, 0.0, 20000.0),
            ("body_depth", self.geometry.body_depth, 0.12, 0.60),
            ("button_width", self.geometry.button_width, 0.24, 0.32),
            ("button_height", self.geometry.button_height, 0.22, 0.30),
            (
                "transition_seconds",
                self.motion.transition_seconds,
                0.0,
                1.5,
            ),
            ("hover_seconds", self.motion.hover_seconds, 0.0, 1.0),
            ("press_seconds", self.motion.press_seconds, 0.0, 1.0),
            ("hover_distance", self.motion.hover_distance, 0.0, 0.02),
            ("press_distance", self.motion.press_distance, 0.0, 0.045),
        ] {
            range(name, value, min, max)?;
        }
        Ok(())
    }
}

pub(crate) struct ChromeImage {
    pub image: Image,
    pub slice: Option<NineSlice>,
}

#[derive(Resource)]
pub(crate) struct PreparedChrome {
    pub body: Option<ChromeImage>,
    pub title: Option<ChromeImage>,
}

pub(crate) struct LoadedTheme {
    pub config: ThemeConfig,
    pub chrome: PreparedChrome,
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
        return Err(format!("Not a regular file: {}", path.display()));
    }
    let file = File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err(format!("File exceeds {limit} bytes: {}", path.display()));
    }
    Ok(bytes)
}

fn local_asset(root: &Path, source: &str) -> Result<PathBuf, String> {
    let relative = Path::new(source);
    // Theme asset names are portable relative paths, not URLs or drive paths.
    if source.is_empty()
        || source.contains([':', '\\'])
        || source.chars().any(char::is_control)
        || relative
            .components()
            .any(|part| !matches!(part, PathComponent::Normal(_)))
        || !relative
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err("Theme texture must be a relative PNG path or 'embedded'".into());
    }
    let resolved = root
        .join(relative)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if !resolved.starts_with(root) {
        return Err("Theme texture resolves outside its manifest directory".into());
    }
    Ok(resolved)
}

fn png_dimensions(data: &[u8]) -> Result<[u32; 2], String> {
    // Reject oversized textures before invoking the image decoder.
    if data.len() < 33
        || !data.starts_with(b"\x89PNG\r\n\x1a\n")
        || data[8..16] != *b"\x00\x00\x00\x0dIHDR"
    {
        return Err("Texture must be a PNG with a valid IHDR header".into());
    }
    let width = u32::from_be_bytes(data[16..20].try_into().expect("IHDR width"));
    let height = u32::from_be_bytes(data[20..24].try_into().expect("IHDR height"));
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(format!(
            "Texture dimensions must be 1–{MAX_DIMENSION} pixels"
        ));
    }
    Ok([width, height])
}

fn prepare(
    texture: &Texture,
    root: Option<&Path>,
    max_size: [f32; 3],
) -> Result<ChromeImage, String> {
    let owned;
    let data = if texture.source == "embedded" {
        EMBEDDED
    } else {
        let root = root.ok_or("External texture requires a theme manifest directory")?;
        owned = read_bounded(&local_asset(root, &texture.source)?, MAX_PNG)?;
        &owned
    };
    let dimensions = png_dimensions(data)?;
    range("units_per_pixel", texture.units_per_pixel, 0.001, 1.0)?;
    let spec = texture.spec(dimensions);
    // Maximum dimensions cover normal windows and maximise animation endpoints.
    // The mesh cannot exceed the existing per-axis cap or the tighter total
    // per-solid budget even after a resize. Check the source borders in both modes.
    let mut quads = 0;
    for [a, b] in [[0, 1], [0, 2], [1, 2]] {
        quads += 2 * spec
            .quads([max_size[a], max_size[b]])
            .map_err(|e| format!("Texture {}: {e}", texture.source))?
            .len();
    }
    if texture.geometry == MeshStyle::NineSlice && quads > 2048 {
        return Err("Theme exceeds 2048 nine-slice quads per solid at maximum size".into());
    }
    let image = Image::from_buffer(
        data,
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::Default,
        RenderAssetUsages::default(),
    )
    .map_err(|e| format!("Cannot decode theme PNG: {e}"))?;
    if [image.width(), image.height()] != dimensions {
        return Err("Decoded texture dimensions do not match its header".into());
    }
    Ok(ChromeImage {
        image,
        slice: (texture.geometry == MeshStyle::NineSlice).then_some(spec),
    })
}

impl LoadedTheme {
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        let (config, root) = if let Some(path) = path {
            let path = fs::canonicalize(path).map_err(|e| format!("Cannot resolve theme: {e}"))?;
            let bytes = read_bounded(&path, MAX_MANIFEST)?;
            let config: ThemeConfig = serde_json::from_slice(&bytes)
                .map_err(|e| format!("Invalid theme manifest: {e}"))?;
            (config, path.parent().map(Path::to_path_buf))
        } else {
            (ThemeConfig::default(), None)
        };
        config.validate()?;
        // Wyndlet's maximised layout is 1.65 × the normal shell dimensions.
        let width = wyndlet_core::WINDOW_WIDTH * 1.65;
        let height = wyndlet_core::WINDOW_HEIGHT * 1.65;
        let body = prepare(
            &config.body_texture,
            root.as_deref(),
            [width, height, config.geometry.body_depth],
        )?;
        let title = prepare(
            &config.title_texture,
            root.as_deref(),
            [width - 0.11, 0.36, 0.10],
        )?;
        Ok(Self {
            config,
            chrome: PreparedChrome {
                body: Some(body),
                title: Some(title),
            },
        })
    }
}

pub(crate) enum Launch {
    Run(
        Option<PathBuf>,
        crate::session_layout::LayoutChoice,
        bool,
        Vec<crate::spatial_app::Source>,
    ),
    Check(PathBuf),
    Help,
    ListInterfaceCogs,
}

pub(crate) fn arguments(args: impl IntoIterator<Item = OsString>) -> Result<Launch, String> {
    let mut args = args.into_iter();
    use crate::session_layout::LayoutChoice;
    let mut theme = None;
    let mut check = false;
    let mut layout = LayoutChoice::Default;
    let mut trace = false;
    let mut static_demo = false;
    let mut sources: Vec<crate::spatial_app::Source> = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "--acceptance-trace" {
            trace = true;
        } else if arg == "--static-demo" {
            static_demo = true;
        } else if arg == "--list-interface-cogs" {
            if theme.is_some()
                || check
                || trace
                || static_demo
                || !sources.is_empty()
                || layout != LayoutChoice::Default
                || args.next().is_some()
            {
                return Err("--list-interface-cogs must be used alone".into());
            }
            return Ok(Launch::ListInterfaceCogs);
        } else if let Some(cog) = crate::spatial_app::Cog::from_option(&arg) {
            if sources.len() == crate::spatial_app::COG_SHELLS.len() {
                return Err("At most four spatial Cog invocations".into());
            }
            let path = args.next().ok_or("Spatial Cog option requires a path")?;
            if path.is_empty() || path.to_string_lossy().starts_with("--") {
                return Err("Spatial Cog option requires a path".into());
            }
            sources.push(crate::spatial_app::Source {
                cog,
                path: PathBuf::from(path),
                audio: None,
            });
        } else if arg == "--timeline-audio" {
            let source = sources
                .last_mut()
                .ok_or("--timeline-audio follows a timeline invocation")?;
            if source.cog == crate::spatial_app::Cog::MediaSlide || source.audio.is_some() {
                return Err("One explicit WAV per timeline invocation".into());
            }
            let path = args.next().ok_or("--timeline-audio requires a WAV path")?;
            if path.is_empty() || path.to_string_lossy().starts_with("--") {
                return Err("--timeline-audio requires a WAV path".into());
            }
            source.audio = Some(PathBuf::from(path));
        } else if arg == "--help" || arg == "-h" {
            return Ok(Launch::Help);
        } else if arg == "--theme" || arg == "--check-theme" {
            if theme.is_some() {
                return Err("Select exactly one theme or theme check".into());
            }
            let path = args.next().ok_or("Theme option requires a manifest path")?;
            if path.is_empty() || path.to_string_lossy().starts_with("--") {
                return Err("Theme option requires a manifest path".into());
            }
            check = arg == "--check-theme";
            theme = Some(PathBuf::from(path));
        } else if arg == "--layout" || arg == "--no-layout" {
            if layout != LayoutChoice::Default {
                return Err("Select exactly one layout option".into());
            }
            layout = if arg == "--no-layout" {
                LayoutChoice::Disabled
            } else {
                let path = args.next().ok_or("--layout requires a file path")?;
                if path.is_empty() || path.to_string_lossy().starts_with("--") {
                    return Err("--layout requires a file path".into());
                }
                LayoutChoice::Explicit(PathBuf::from(path))
            };
        } else {
            return Err(format!(
                "Unknown Wyndlet argument: {}",
                arg.to_string_lossy()
            ));
        }
    }
    if check {
        if trace || static_demo || !sources.is_empty() || layout != LayoutChoice::Default {
            return Err("Layout and trace options require a running desktop".into());
        }
        return Ok(Launch::Check(theme.expect("theme check requires path")));
    }
    if static_demo && !sources.is_empty() {
        return Err("Spatial Cog invocation cannot be combined with --static-demo".into());
    }
    // Directory invocations are transient by default; do not persist a path.
    // Ordinary smoke tests never access a user's persistent desktop.
    if (trace || static_demo || !sources.is_empty()) && layout == LayoutChoice::Default {
        layout = LayoutChoice::Disabled;
    }
    Ok(Launch::Run(theme, layout, static_demo, sources))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_theme_keeps_existing_nine_slices() {
        let theme = LoadedTheme::load(None).expect("default theme");
        assert_eq!(theme.config.geometry.body_depth, 0.26);
        assert_eq!(theme.config.motion.transition_seconds, 0.28);
        let body = theme.chrome.body.unwrap().slice.unwrap();
        assert_eq!(body.texture, [64, 64]);
        assert_eq!(body.mode, SliceMode::Tiled);
        assert_eq!(
            theme.chrome.title.unwrap().slice.unwrap().mode,
            SliceMode::Sliced
        );
    }

    #[test]
    fn overrides_and_reduced_motion() {
        let config: ThemeConfig = serde_json::from_str(r#"{"name":"Quiet","motion":{"transition_seconds":0,"hover_seconds":0,"press_seconds":0,"hover_distance":0,"press_distance":0}}"#).unwrap();
        assert!(config.validate().is_ok());
        assert_eq!(config.motion.transition_seconds, 0.0);
        assert_eq!(config.geometry.body_depth, 0.26);
        assert!(serde_json::from_str::<ThemeConfig>(r#"{"palette":{"typo":1}}"#).is_err());
    }

    #[test]
    fn rejects_invalid_ranges_profiles_and_slice_budgets() {
        let mut config = ThemeConfig::default();
        config.geometry.body_depth = -1.0;
        assert!(config.validate().is_err());
        config.geometry = GeometrySettings::default();
        config.profile = "wyndlet.theme/99".into();
        assert!(config.validate().is_err());
        let mut texture = Texture::body();
        texture.borders = [32; 4];
        assert!(prepare(&texture, None, [7.392, 4.818, 0.26]).is_err());
        texture.borders = [8; 4];
        texture.units_per_pixel = 0.001;
        assert!(prepare(&texture, None, [7.392, 4.818, 0.26]).is_err());
    }

    #[test]
    fn validates_png_before_decoding_and_rejects_traversal() {
        assert_eq!(png_dimensions(EMBEDDED).unwrap(), [64, 64]);
        let mut huge = EMBEDDED.to_vec();
        huge[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(png_dimensions(&huge).is_err());
        assert!(png_dimensions(b"not png").is_err());
        for path in [
            "../escape.png",
            "/absolute.png",
            "C:/escape.png",
            "https://x/y.png",
            "a\\b.png",
            "mesh.glb",
        ] {
            assert!(local_asset(Path::new("."), path).is_err(), "{path}");
        }
    }

    #[test]
    fn checked_in_themes_load_and_use_distinct_settings() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes");
        let aurora = LoadedTheme::load(Some(&root.join("aurora.json"))).unwrap();
        assert_eq!(aurora.config.name, "Aurora");
        assert_eq!(
            aurora.chrome.title.unwrap().slice.unwrap().texture,
            [96, 48]
        );
        let quiet = LoadedTheme::load(Some(&root.join("quiet.json"))).unwrap();
        assert!(quiet.chrome.body.unwrap().slice.is_none());
        assert_eq!(quiet.config.motion.transition_seconds, 0.0);
    }

    #[test]
    fn lighting_defaults_preserve_existing_appearance() {
        let config = ThemeConfig::default();
        assert!(!config.lighting.key_shadows);
        assert!(config.lighting.stage_colour.is_none());
        assert!(config.lighting.environment.is_none());
        assert_eq!(config.lighting.key_position, [-4.0, 7.0, 8.0]);
        assert_eq!(config.material.reflectance, 0.5);
        assert_eq!(config.material.clearcoat, 0.0);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn lighting_rejects_invalid_shadow_quality_and_degenerate_directions() {
        let mut config = ThemeConfig::default();
        config.lighting.shadow_map_size = 3000;
        assert!(config.validate().is_err());
        config.lighting = LightSettings::default();
        config.lighting.key_position = [0.0, 4.0, 0.0];
        assert!(config.validate().is_err());
        config.lighting = LightSettings::default();
        config.lighting.fill_position = [f32::NAN, 0.0, 1.0];
        assert!(config.validate().is_err());
        config.lighting = LightSettings::default();
        config.lighting.environment = Some(EnvironmentSettings {
            intensity: -1.0,
            ..EnvironmentSettings::default()
        });
        assert!(config.validate().is_err());
        config.lighting = LightSettings::default();
        config.material.clearcoat = 1.1;
        assert!(config.validate().is_err());
    }

    #[test]
    fn studio_theme_loads_shadow_and_reflection_settings() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/studio.json");
        let studio = LoadedTheme::load(Some(&path)).expect("studio theme");
        assert!(studio.config.lighting.key_shadows);
        assert!(studio.config.lighting.environment.is_some());
        assert!(studio.config.lighting.stage_colour.is_some());
        assert_eq!(studio.config.material.clearcoat, 0.65);
    }

    #[test]
    fn theme_arguments_are_explicit_and_unambiguous() {
        let parse = |args: &[&str]| arguments(args.iter().map(|arg| OsString::from(*arg)));
        assert!(matches!(
            parse(&["--theme", "test.json"]).unwrap(),
            Launch::Run(Some(_), _, false, v) if v.is_empty()
        ));
        assert!(matches!(
            parse(&["--check-theme", "test.json"]).unwrap(),
            Launch::Check(_)
        ));
        assert!(parse(&["--theme"]).is_err());
        assert!(parse(&["--theme", "a", "--theme", "b"]).is_err());
        assert!(parse(&["--check-theme", "a", "--acceptance-trace"]).is_err());
        use crate::session_layout::LayoutChoice;
        assert!(matches!(
            parse(&["--acceptance-trace"]).unwrap(),
            Launch::Run(None, LayoutChoice::Disabled, false, v) if v.is_empty()
        ));
        assert!(matches!(
            parse(&["--acceptance-trace", "--layout", "demo.json"]).unwrap(),
            Launch::Run(None, LayoutChoice::Explicit(_), false, v) if v.is_empty()
        ));
        assert!(
            matches!(parse(&["--directory", "demo"]).unwrap(), Launch::Run(None, LayoutChoice::Disabled, false, v) if v.len() == 1)
        );
        assert!(parse(&["--directory", "demo", "--static-demo"]).is_err());
        assert!(parse(&["--directory"]).is_err());
        assert!(
            matches!(parse(&["--tunemoves-timeline", "snapshot.json"]).unwrap(), Launch::Run(None, LayoutChoice::Disabled, false, v) if v.len() == 1 && v[0].cog == crate::spatial_app::Cog::TuneMoves)
        );
        assert!(
            matches!(parse(&["--stemlab-timeline", "a", "--framerudiments-timeline", "b", "--timeline-audio", "b.wav"]).unwrap(), Launch::Run(_, _, _, v) if v.len()==2 && v[0].audio.is_none() && v[1].audio.as_deref()==Some(std::path::Path::new("b.wav")))
        );
        assert!(parse(&["--timeline-audio", "a.wav"]).is_err());
        assert!(parse(&["--directory", "a", "--timeline-audio", "b.wav"]).is_err());
        assert!(
            parse(&[
                "--directory",
                "a",
                "--directory",
                "b",
                "--directory",
                "c",
                "--directory",
                "d",
                "--directory",
                "e"
            ])
            .is_err()
        );
        assert!(parse(&["--layout"]).is_err());
        assert!(parse(&["--layout", "a", "--no-layout"]).is_err());
        assert!(parse(&["--check-theme", "a", "--layout", "b"]).is_err());
    }
}
