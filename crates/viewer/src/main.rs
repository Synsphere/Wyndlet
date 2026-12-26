//! Wyndlet native desktop. Static regression fixtures and independent local
//! native applications share the same window geometry. No Potbot/Xpra calls.
mod acceptance;
mod app_connection;
mod app_input;
mod camera_view;
mod geometry;
mod group_markers;
mod keyboard_desk;
mod native_apps;
mod pointer;
mod presentation;
mod session_layout;
mod spatial_app;
mod spatial_clip;
mod spatial_drag;
mod spatial_guides;
mod surface_scene;
mod theme;

use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    light::{
        CascadeShadowConfigBuilder, DirectionalLightShadowMap, EnvironmentMapLight,
        NotShadowCaster, NotShadowReceiver,
    },
    prelude::*,
    window::{PrimaryWindow, WindowEvent, WindowResolution},
};
use camera_view::View;
use pointer::{PointerAction, PointerTimeline};
use presentation::{Feedback, Presentation};
use theme::{GeometrySettings, MaterialSettings, PreparedChrome, ThemeConfig};
use wyndlet_core::groups::{Arrangement, MoveSet, WindowSet};
use wyndlet_core::motion::ClickCapture;
use wyndlet_core::nine_slice::NineSlice;
use wyndlet_core::spatial::{self, DockSlot, Guides};
use wyndlet_core::{APP_COUNT, Action, AppId, Desktop, Mode, Pose, WindowLayout, ray_box};

#[derive(Resource, Default)]
struct Model(Desktop);
#[derive(Resource)]
struct DemoMode {
    static_demo: bool,
    spatial_titles: [Option<&'static str>; 4],
}
impl DemoMode {
    fn title(&self, id: AppId) -> Option<&'static str> {
        self.spatial_titles.get(id.index()).copied().flatten()
    }
    fn configure(&self, desktop: &mut Desktop) {
        for id in spatial_app::COG_SHELLS.into_iter().rev() {
            if let Some(title) = self.title(id) {
                desktop.dispatch(id, Action::Restore);
                desktop.set_window_metadata(id, title.into(), Default::default());
            }
        }
    }
    fn initial(&self) -> Desktop {
        if self.static_demo {
            Desktop::default()
        } else {
            let mut desktop = Desktop::native_demo();
            self.configure(&mut desktop);
            desktop
        }
    }
}

fn dock_x(id: AppId) -> f32 {
    if id.is_auxiliary() {
        (id.index() as f32 - 7.5) * 1.75
    } else {
        (id.index() as f32 - 2.5) * 1.75
    }
}

fn dock_y(id: AppId) -> f32 {
    if id.is_auxiliary() { -0.56 } else { 0.0 }
}
#[derive(Component)]
struct WindowRoot(AppId);
#[derive(Clone, Copy)]
enum PieceKind {
    Body,
    Bezel,
    Content,
    Title,
    TitleText,
    Button(u8),
    ButtonText(u8),
    Resize,
    ResizeMark,
}
#[derive(Component)]
struct WindowPiece {
    app: AppId,
    kind: PieceKind,
}
/// A dedicated mesh per textured solid; regenerate only if its dimensions change.
#[derive(Component)]
struct SlicedChrome {
    spec: NineSlice,
    size: Vec3,
}
#[derive(Component)]
struct DesktopCamera;
#[derive(Component)]
struct KeyLight;
#[derive(Component)]
struct DockPiece {
    app: AppId,
    rest: Transform,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Body,
    Title,
    Surface,
    Minimise,
    Maximise,
    Close,
    Resize,
    Dock,
    Spatial {
        epoch: u64,
        revision: u64,
        node: u32,
    },
}
impl Part {
    fn control_slot(self) -> Option<usize> {
        match self {
            Self::Minimise => Some(0),
            Self::Maximise => Some(1),
            Self::Close => Some(2),
            Self::Resize => Some(3),
            Self::Dock => Some(4),
            _ => None,
        }
    }

    fn click_action(self) -> Option<Action> {
        match self {
            Self::Minimise => Some(Action::Minimise),
            Self::Maximise => Some(Action::ToggleMaximise),
            Self::Close => Some(Action::Close),
            Self::Dock => Some(Action::Restore),
            _ => None,
        }
    }
}
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    app: AppId,
    part: Part,
}
#[derive(Clone, Copy)]
enum GrabKind {
    Move {
        anchor: Vec3,
        plane_z: f32,
        members: MoveSet,
    },
    Rotate,
    Resize {
        limits: wyndlet_core::SizeLimits,
        anchor: Vec3,
        plane_origin: Vec3,
        rotation: Quat,
        lock_aspect: bool,
    },
}
#[derive(Clone, Copy)]
struct Grab {
    app: AppId,
    kind: GrabKind,
    initial: Pose,
    cursor: Vec2,
    button: MouseButton,
}
#[derive(Resource, Default)]
struct Interaction {
    grab: Option<Grab>,
    hovered: Option<Hit>,
    press: ClickCapture<Hit>,
    pointer: PointerTimeline,
    surface_press: Option<native_apps::SurfacePress>,
    spatial_wheel: bool,
    spatial_press_origin: Option<Vec2>,
    spatial_button: Option<MouseButton>,
    guides: Guides,
}
impl Interaction {
    fn cancel(&mut self) {
        self.grab = None;
        self.hovered = None;
        self.press.cancel();
        self.surface_press = None;
        self.spatial_press_origin = None;
        self.spatial_button = None;
        self.guides = Guides::default();
    }
}
#[derive(Resource)]
struct Theme {
    title_active: [Handle<StandardMaterial>; APP_COUNT],
    title_idle: [Handle<StandardMaterial>; APP_COUNT],
    dock_active: Handle<StandardMaterial>,
    dock_idle: Handle<StandardMaterial>,
    dock_hidden: Handle<StandardMaterial>,
    dock_closed: Handle<StandardMaterial>,
    button: Handle<StandardMaterial>,
    close: Handle<StandardMaterial>,
    button_hover: Handle<StandardMaterial>,
    button_pressed: Handle<StandardMaterial>,
    close_hover: Handle<StandardMaterial>,
    close_pressed: Handle<StandardMaterial>,
}

fn main() {
    let launch = match theme::arguments(std::env::args_os().skip(1)) {
        Ok(launch) => launch,
        Err(error) => {
            eprintln!("Wyndlet: {error}");
            std::process::exit(2);
        }
    };
    let (path, check_only, layout, static_demo, sources) = match launch {
        theme::Launch::ListInterfaceCogs => {
            println!("{}", spatial_app::descriptors());
            return;
        }
        theme::Launch::Help => {
            println!(
                "Wyndlet [--theme <manifest.json>] [--layout <file.json> | --no-layout] [--static-demo | up to four --directory/--stemlab-timeline/--framerudiments-timeline/--tunemoves-timeline <path> options] [--timeline-audio <wav> after a timeline] [--acceptance-trace]\nWyndlet --check-theme <manifest.json>\nWyndlet --list-interface-cogs"
            );
            return;
        }
        theme::Launch::Run(path, layout, static_demo, sources) => {
            (path, false, layout, static_demo, sources)
        }
        theme::Launch::Check(path) => (
            Some(path),
            true,
            session_layout::LayoutChoice::Disabled,
            false,
            Vec::new(),
        ),
    };
    let loaded = match theme::LoadedTheme::load(path.as_deref()) {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("Wyndlet theme: {error}");
            std::process::exit(2);
        }
    };
    if check_only {
        println!("Valid Wyndlet theme: {}", loaded.config.name);
        return;
    }
    let settings = loaded.config;
    let sources = match sources
        .into_iter()
        .map(spatial_app::Source::canonical)
        .collect::<std::io::Result<Vec<_>>>()
    {
        Ok(source) => source,
        Err(error) => {
            eprintln!("Wyndlet spatial Cog: {error}");
            std::process::exit(2);
        }
    };
    let mut spatial_titles = [None; 4];
    for (id, source) in spatial_app::COG_SHELLS.into_iter().zip(&sources) {
        spatial_titles[id.index()] = Some(source.cog.title());
    }
    let demo = DemoMode {
        static_demo,
        spatial_titles,
    };
    let isolated = static_demo
        || std::env::args_os()
            .skip(1)
            .any(|arg| arg == "--no-layout" || arg == "--acceptance-trace");
    let profile = match app_connection::Profile::open(&layout, &sources, isolated) {
        Ok(profile) => profile,
        Err(error) => {
            eprintln!("Wyndlet native app profile: {error}");
            std::process::exit(2);
        }
    };
    let (mut desktop, view, layout_store) =
        session_layout::LayoutStore::open_with_default(layout, demo.initial());
    demo.configure(&mut desktop);
    let presentation = Presentation::new(&desktop);
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: format!(
                    "Wyndlet | {} | {:?} | Drag title • Right-drag rotate • 1–6 restore • R reset • F7 camera • F8 shadows • Shift align • Ctrl+arrows dock • Ctrl+click select • Ctrl+G group • Ctrl+T tile • F1 keyboard desk • F6 app input",
                    settings.name, view.target()
                ),
                resolution: WindowResolution::new(1440, 900),
                // Reduce queued presentation latency without disabling vsync.
                desired_maximum_frame_latency: std::num::NonZeroU32::new(1),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(theme_colour(settings.palette.background)))
        .insert_resource(GlobalAmbientLight {
            brightness: settings.lighting.ambient,
            ..default()
        })
        .insert_resource(DirectionalLightShadowMap {
            size: settings.lighting.shadow_map_size,
        })
        .insert_resource(settings)
        .insert_resource(loaded.chrome)
        .insert_resource(Model(desktop))
        .insert_resource(spatial_app::SpatialApp::new(sources, profile.clone()))
        .insert_resource(demo)
        .insert_resource(native_apps::NativeApps::new(profile))
        .init_resource::<app_input::Capture>()
        .init_resource::<Interaction>()
        .init_resource::<keyboard_desk::KeyboardDesk>()
        .insert_resource(view)
        .insert_resource(presentation)
        .insert_resource(layout_store)
        .init_resource::<Feedback>()
        .insert_resource(acceptance::Trace::from_args())
        .add_systems(Startup, (setup, spatial_guides::setup, keyboard_desk::setup))
        .add_systems(
            Update,
            (
                app_input::route,
                keyboard_desk::controls,
                interact,
                camera_view::controls,
                toggle_shadows,
                (native_apps::update, native_apps::sync_labels, spatial_app::update).chain(),
                presentation::animate_windows,
                presentation::animate_controls,
                sync_scene,
                sync_pieces,
                spatial_app::sync,
                sync_dock,
                sync_chrome,
                style_scene,
                spatial_guides::sync,
                group_markers::sync,
                keyboard_desk::sync,
            )
                .chain(),
        )
        .add_systems(Last, (session_layout::observe, acceptance::trace_scene).chain())
        .run();
}

fn theme_colour(rgb: [f32; 3]) -> Color {
    Color::srgb(rgb[0], rgb[1], rgb[2])
}

fn colour(
    materials: &mut Assets<StandardMaterial>,
    rgb: [f32; 3],
    unlit: bool,
    settings: MaterialSettings,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: theme_colour(rgb),
        unlit,
        perceptual_roughness: settings.roughness,
        metallic: settings.metallic,
        reflectance: settings.reflectance,
        clearcoat: settings.clearcoat,
        clearcoat_perceptual_roughness: settings.clearcoat_roughness,
        ..default()
    })
}

fn image_for(id: AppId) -> Image {
    let data: &[u8] = match id {
        AppId::Terminal => include_bytes!("../assets/terminal.png"),
        AppId::Files => include_bytes!("../assets/files.png"),
        AppId::Monitor => include_bytes!("../assets/monitor.png"),
        AppId::Notes => include_bytes!("../assets/notes.png"),
        AppId::Xeyes
        | AppId::Minesweeper
        | AppId::Auxiliary1
        | AppId::Auxiliary2
        | AppId::Auxiliary3
        | AppId::Auxiliary4 => return native_apps::placeholder(false),
    };
    embedded_png(data)
}

fn embedded_png(data: &[u8]) -> Image {
    Image::from_buffer(
        data,
        ImageType::Extension("png"),
        CompressedImageFormats::NONE,
        true,
        ImageSampler::Default,
        RenderAssetUsages::default(),
    )
    .expect("embedded image must be a valid PNG")
}

fn box_part(
    commands: &mut Commands,
    parent: Entity,
    cube: &Handle<Mesh>,
    material: &Handle<StandardMaterial>,
    name: &'static str,
    pos: Vec3,
    size: Vec3,
    hit: Option<Hit>,
) -> Entity {
    let mut entity = commands.spawn((
        Name::new(name),
        Mesh3d(cube.clone()),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(pos).with_scale(size),
        ChildOf(parent),
    ));
    if let Some(hit) = hit {
        entity.insert(hit);
    }
    entity.id()
}

fn label(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    parent: Entity,
    material: &Handle<StandardMaterial>,
    name: &'static str,
    text: &str,
    pos: Vec3,
    pixel: f32,
) -> Entity {
    commands
        .spawn((
            Name::new(name),
            NotShadowCaster,
            NotShadowReceiver,
            Mesh3d(meshes.add(geometry::lettering(text, pixel, 0.028))),
            MeshMaterial3d(material.clone()),
            Transform::from_translation(pos),
            ChildOf(parent),
        ))
        .id()
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    model: Res<Model>,
    demo: Res<DemoMode>,
    view: Res<View>,
    settings: Res<ThemeConfig>,
    mut chrome: ResMut<PreparedChrome>,
) {
    let p = &settings.palette;
    let geometry = &settings.geometry;
    let surface_material = settings.material;
    let camera = commands
        .spawn((
            Camera3d::default(),
            DesktopCamera,
            view.transform(),
            view.changed_projection(&Projection::default())
                .unwrap_or_default(),
        ))
        .id();
    if let Some(environment) = settings.lighting.environment {
        // A small static environment probe: genuine image-based highlights,
        // not reflections of other live windows or a screen capture.
        let light = EnvironmentMapLight::hemispherical_gradient(
            &mut images,
            theme_colour(environment.top_colour),
            theme_colour(environment.horizon_colour),
            theme_colour(environment.bottom_colour),
        )
        .with_intensity(environment.intensity);
        commands.entity(camera).insert(light);
    }
    let (shadow_near, shadow_far) = view.shadow_bounds();
    commands.spawn((
        Name::new("Desktop key light"),
        KeyLight,
        DirectionalLight {
            illuminance: settings.lighting.key_lux,
            color: theme_colour(settings.lighting.key_colour),
            shadow_maps_enabled: settings.lighting.key_shadows,
            ..default()
        },
        // The desktop is shallow and the camera's orbit radius is bounded.
        // One cascade avoids unnecessary shadow passes for distant scenery.
        CascadeShadowConfigBuilder {
            num_cascades: 1,
            minimum_distance: shadow_near,
            maximum_distance: shadow_far,
            ..default()
        }
        .build(),
        Transform::from_translation(Vec3::from_array(settings.lighting.key_position))
            .looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Name::new("Desktop fill light"),
        DirectionalLight {
            illuminance: settings.lighting.fill_lux,
            color: theme_colour(settings.lighting.fill_colour),
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_translation(Vec3::from_array(settings.lighting.fill_position))
            .looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let cube = meshes.add(Cuboid::new(1., 1., 1.));
    let quad = meshes.add(Rectangle::new(1., 1.));
    let marker_materials = group_markers::MarkerMaterials::new(&mut materials);
    let frame = colour(&mut materials, p.dock_frame, false, surface_material);
    let body = chrome.body.take().expect("prepared body texture");
    let title = chrome.title.take().expect("prepared title texture");
    let body_slice = body.slice;
    let title_slice = title.slice;
    let body_image = images.add(body.image);
    let title_image = images.add(title.image);
    let chrome_material =
        |materials: &mut Assets<StandardMaterial>, tint: [f32; 3], texture: &Handle<Image>| {
            materials.add(StandardMaterial {
                base_color: theme_colour(tint),
                base_color_texture: Some(texture.clone()),
                perceptual_roughness: surface_material.roughness,
                metallic: surface_material.metallic,
                reflectance: surface_material.reflectance,
                clearcoat: surface_material.clearcoat,
                clearcoat_perceptual_roughness: surface_material.clearcoat_roughness,
                ..default()
            })
        };
    let window_frame = chrome_material(&mut materials, p.body, &body_image);
    let bezel = colour(&mut materials, p.bezel, false, surface_material);
    let white = colour(&mut materials, p.lettering, true, surface_material);
    let button = colour(&mut materials, p.button, false, surface_material);
    let close = colour(&mut materials, p.close, false, surface_material);
    // Preserve the four existing theme accent slots; use distinct defaults for
    // the two new application identities without invalidating theme manifests.
    let accents: [[f32; 3]; APP_COUNT] = std::array::from_fn(|i| match i {
        4 => [0.18, 0.65, 0.61],
        5 => [0.68, 0.39, 0.19],
        6..=9 => [0.48, 0.55, 0.72],
        _ => p.accents[i],
    });
    let title_active = accents.map(|c| chrome_material(&mut materials, c, &title_image));
    let title_idle = accents.map(|c| {
        chrome_material(
            &mut materials,
            c.map(|v| v * p.idle_title_factor),
            &title_image,
        )
    });
    let dock_active = colour(&mut materials, p.dock_active, false, surface_material);
    let dock_idle = colour(&mut materials, p.dock_idle, false, surface_material);
    let dock_hidden = colour(&mut materials, p.dock_hidden, false, surface_material);
    let dock_closed = colour(&mut materials, p.dock_closed, false, surface_material);

    // The optional matte stage receives actual shadows behind the 3D windows.
    // It is not pickable and never casts shadows onto the application content.
    if let Some(stage_colour) = settings.lighting.stage_colour {
        commands.spawn((
            Name::new("Shadow receiving stage"),
            NotShadowCaster,
            Mesh3d(quad.clone()),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: theme_colour(stage_colour),
                perceptual_roughness: 1.0,
                metallic: 0.0,
                reflectance: 0.0,
                ..default()
            })),
            Transform::from_xyz(0.0, 0.0, -3.55).with_scale(Vec3::new(36.0, 24.0, 1.0)),
        ));
    }
    // The backdrop is genuine geometry, not a desktop screenshot.
    let grid = colour(&mut materials, p.grid, true, surface_material);
    let backdrop = commands
        .spawn((
            Name::new("Backdrop"),
            Transform::from_xyz(0., 0., -3.5),
            Visibility::Inherited,
        ))
        .id();
    for i in -9..=9 {
        let line = box_part(
            &mut commands,
            backdrop,
            &cube,
            &grid,
            "Vertical grid",
            Vec3::new(i as f32, 0., 0.),
            Vec3::new(0.012, 12., 0.012),
            None,
        );
        commands
            .entity(line)
            .insert((NotShadowCaster, NotShadowReceiver));
    }
    for i in -6..=6 {
        let line = box_part(
            &mut commands,
            backdrop,
            &cube,
            &grid,
            "Horizontal grid",
            Vec3::new(0., i as f32, 0.),
            Vec3::new(18., 0.012, 0.012),
            None,
        );
        commands
            .entity(line)
            .insert((NotShadowCaster, NotShadowReceiver));
    }

    for id in AppId::ALL {
        let root = commands
            .spawn((
                Name::new(id.title()),
                WindowRoot(id),
                pose_transform(&model.0, id),
                if model.0.presented(id) {
                    Visibility::Visible
                } else {
                    Visibility::Hidden
                },
            ))
            .id();
        group_markers::spawn(&mut commands, root, id, &cube, &marker_materials);
        let hit = |part| Some(Hit { app: id, part });
        let layout = model.0.layout(id);
        // Independent meshes receive their real local geometry from the
        // shared layout, not a scaled parent window.
        let body = box_part(
            &mut commands,
            root,
            &cube,
            &window_frame,
            "Window body",
            Vec3::ZERO,
            Vec3::ONE,
            hit(Part::Body),
        );
        register_piece(&mut commands, body, id, layout, PieceKind::Body, geometry);
        register_chrome(
            &mut commands,
            &mut meshes,
            body,
            layout,
            PieceKind::Body,
            body_slice,
            geometry,
        );
        let bezel_entity = box_part(
            &mut commands,
            root,
            &cube,
            &bezel,
            "Screen bezel",
            Vec3::ZERO,
            Vec3::ONE,
            hit(Part::Surface),
        );
        register_piece(
            &mut commands,
            bezel_entity,
            id,
            layout,
            PieceKind::Bezel,
            geometry,
        );
        let surface_image = images.add(if demo.title(id).is_some() {
            native_apps::placeholder(false)
        } else {
            image_for(id)
        });
        let surface_mat = materials.add(StandardMaterial {
            base_color_texture: Some(surface_image.clone()),
            unlit: true,
            ..default()
        });
        let surface = commands
            .spawn((
                Name::new("Application content surface"),
                NotShadowCaster,
                NotShadowReceiver,
                Mesh3d(quad.clone()),
                MeshMaterial3d(surface_mat),
                Transform::IDENTITY,
                ChildOf(root),
            ))
            .id();
        register_piece(
            &mut commands,
            surface,
            id,
            layout,
            PieceKind::Content,
            geometry,
        );
        if id.is_native() {
            commands
                .entity(surface)
                .insert(native_apps::NativeTexture(id, surface_image));
        }
        let title = box_part(
            &mut commands,
            root,
            &cube,
            &title_idle[id.index()],
            "Title bar mesh",
            Vec3::ZERO,
            Vec3::ONE,
            hit(Part::Title),
        );
        register_piece(&mut commands, title, id, layout, PieceKind::Title, geometry);
        register_chrome(
            &mut commands,
            &mut meshes,
            title,
            layout,
            PieceKind::Title,
            title_slice,
            geometry,
        );
        let title_text = label(
            &mut commands,
            &mut meshes,
            root,
            &white,
            "Extruded title text",
            model.0.title(id),
            Vec3::ZERO,
            if demo.title(id).is_some() {
                (1.60 / (model.0.title(id).len().max(1) as f32 * 6.0)).min(0.023)
            } else if id == AppId::Minesweeper || id.is_auxiliary() {
                0.023
            } else {
                0.027
            },
        );
        register_piece(
            &mut commands,
            title_text,
            id,
            layout,
            PieceKind::TitleText,
            geometry,
        );
        if id.is_native() {
            commands
                .entity(title_text)
                .insert(native_apps::NativeLabel::new(id, false));
        }
        for (i, part, symbol, name, mat) in [
            (0, Part::Minimise, "-", "Minimise button", &button),
            (1, Part::Maximise, "#", "Maximise button", &button),
            (2, Part::Close, "X", "Close button", &close),
        ] {
            let cap = box_part(
                &mut commands,
                root,
                &cube,
                mat,
                name,
                Vec3::ZERO,
                Vec3::ONE,
                hit(part),
            );
            register_piece(
                &mut commands,
                cap,
                id,
                layout,
                PieceKind::Button(i),
                geometry,
            );
            let symbol = label(
                &mut commands,
                &mut meshes,
                root,
                &white,
                "Extruded button symbol",
                symbol,
                Vec3::ZERO,
                0.025,
            );
            register_piece(
                &mut commands,
                symbol,
                id,
                layout,
                PieceKind::ButtonText(i),
                geometry,
            );
        }
        let resize = box_part(
            &mut commands,
            root,
            &cube,
            &button,
            "Resize handle",
            Vec3::ZERO,
            Vec3::ONE,
            hit(Part::Resize),
        );
        register_piece(
            &mut commands,
            resize,
            id,
            layout,
            PieceKind::Resize,
            geometry,
        );
        let mark = label(
            &mut commands,
            &mut meshes,
            root,
            &white,
            "Resize mark",
            "+",
            Vec3::ZERO,
            0.018,
        );
        register_piece(
            &mut commands,
            mark,
            id,
            layout,
            PieceKind::ResizeMark,
            geometry,
        );
    }
    commands.insert_resource(marker_materials);
    // A separate physical launcher restores closed/minimised local demo windows.
    let dock = commands
        .spawn((
            Name::new("3D dock"),
            Transform::from_xyz(0., -3.43, 1.5),
            Visibility::Visible,
        ))
        .id();
    box_part(
        &mut commands,
        dock,
        &cube,
        &frame,
        "Dock housing",
        Vec3::ZERO,
        Vec3::new(1.75 * 6.0 + 0.30, 0.60, 0.28),
        None,
    );
    for id in AppId::ALL {
        let x = dock_x(id);
        let y = dock_y(id);
        let entity = box_part(
            &mut commands,
            dock,
            &cube,
            &dock_idle,
            "Launcher button",
            Vec3::new(x, y, 0.18),
            Vec3::new(1.61, 0.46, 0.16),
            Some(Hit {
                app: id,
                part: Part::Dock,
            }),
        );
        commands.entity(entity).insert(DockPiece {
            app: id,
            rest: Transform::from_xyz(x, y, 0.18).with_scale(Vec3::new(1.61, 0.46, 0.16)),
        });
        let text = label(
            &mut commands,
            &mut meshes,
            dock,
            &white,
            "Dock label",
            model.0.title(id),
            Vec3::new(x, y, 0.28),
            if demo.title(id).is_some() {
                (1.35 / (model.0.title(id).len().max(1) as f32 * 6.0)).min(0.020)
            } else if id == AppId::Minesweeper || id.is_auxiliary() {
                0.020
            } else {
                0.023
            },
        );
        if id.is_native() {
            commands
                .entity(text)
                .insert(native_apps::NativeLabel::new(id, true));
        }
        commands.entity(text).insert(DockPiece {
            app: id,
            rest: Transform::from_xyz(x, y, 0.28),
        });
    }
    commands.insert_resource(Theme {
        title_active,
        title_idle,
        dock_active,
        dock_idle,
        dock_hidden,
        dock_closed,
        button,
        close,
        button_hover: colour(&mut materials, p.button_hover, false, surface_material),
        button_pressed: colour(&mut materials, p.button_pressed, false, surface_material),
        close_hover: colour(&mut materials, p.close_hover, false, surface_material),
        close_pressed: colour(&mut materials, p.close_pressed, false, surface_material),
    });
}

fn pose_transform(model: &Desktop, id: AppId) -> Transform {
    let pose = model.displayed_pose(id);
    Transform::from_xyz(pose.x, pose.y, model.displayed_depth(id)).with_rotation(Quat::from_euler(
        EulerRot::YXZ,
        pose.yaw,
        pose.pitch,
        0.,
    ))
}

fn sync_scene(
    presentation: Res<Presentation>,
    mut roots: Query<(&WindowRoot, &mut Transform, &mut Visibility)>,
) {
    for (root, mut transform, mut visibility) in &mut roots {
        let visual = presentation.window(root.0);
        if *transform != visual.current.transform {
            *transform = visual.current.transform;
        }
        let target = if visual.drawn() {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if *visibility != target {
            *visibility = target;
        }
    }
}

fn register_piece(
    commands: &mut Commands,
    entity: Entity,
    app: AppId,
    layout: WindowLayout,
    kind: PieceKind,
    geometry: &GeometrySettings,
) {
    commands.entity(entity).insert((
        WindowPiece { app, kind },
        piece_transform(layout, kind, geometry),
    ));
}

fn piece_transform(
    layout: WindowLayout,
    kind: PieceKind,
    geometry: &GeometrySettings,
) -> Transform {
    let button_x = |i: u8| layout.right() - 1.14 + f32::from(i) * 0.365;
    let (position, size) = match kind {
        PieceKind::Body => (
            Vec3::new(
                layout.center_x,
                layout.center_y,
                0.13 - geometry.body_depth / 2.0,
            ),
            Vec3::new(layout.width, layout.height, geometry.body_depth),
        ),
        PieceKind::Bezel => (
            Vec3::new(layout.center_x, layout.screen_y(), 0.137),
            Vec3::new(
                layout.screen_width + 0.08,
                layout.screen_height + 0.08,
                0.048,
            ),
        ),
        PieceKind::Content => (
            Vec3::new(layout.center_x, layout.screen_y(), 0.164),
            Vec3::new(layout.content_width, layout.content_height, 1.),
        ),
        PieceKind::Title => (
            Vec3::new(layout.center_x, layout.title_y(), 0.15),
            Vec3::new(layout.width - 0.11, 0.36, 0.10),
        ),
        PieceKind::TitleText => (
            Vec3::new(layout.left() + 1.12, layout.title_y(), 0.218),
            Vec3::ONE,
        ),
        PieceKind::Button(i) => (
            Vec3::new(button_x(i), layout.title_y(), 0.222),
            Vec3::new(geometry.button_width, geometry.button_height, 0.10),
        ),
        PieceKind::ButtonText(i) => (Vec3::new(button_x(i), layout.title_y(), 0.29), Vec3::ONE),
        PieceKind::Resize => (
            Vec3::new(layout.right() - 0.13, layout.bottom() + 0.13, 0.19),
            Vec3::new(0.24, 0.24, 0.10),
        ),
        PieceKind::ResizeMark => (
            Vec3::new(layout.right() - 0.13, layout.bottom() + 0.13, 0.257),
            Vec3::ONE,
        ),
    };
    Transform::from_translation(position).with_scale(size)
}

fn sync_pieces(
    presentation: Res<Presentation>,
    feedback: Res<Feedback>,
    settings: Res<ThemeConfig>,
    mut pieces: Query<(&WindowPiece, &mut Transform)>,
) {
    for (piece, mut transform) in &mut pieces {
        let mut target = piece_transform(
            presentation.window(piece.app).current.layout,
            piece.kind,
            &settings.geometry,
        );
        let part = match piece.kind {
            PieceKind::Button(0) | PieceKind::ButtonText(0) => Some(Part::Minimise),
            PieceKind::Button(1) | PieceKind::ButtonText(1) => Some(Part::Maximise),
            PieceKind::Button(2) | PieceKind::ButtonText(2) => Some(Part::Close),
            PieceKind::Resize | PieceKind::ResizeMark => Some(Part::Resize),
            _ => None,
        };
        if let Some(part) = part {
            target.translation.z += feedback
                .get(Hit {
                    app: piece.app,
                    part,
                })
                .offset(&settings.motion);
        }
        if *transform != target {
            *transform = target;
        }
    }
}

fn sync_dock(
    model: Res<Model>,
    feedback: Res<Feedback>,
    settings: Res<ThemeConfig>,
    mut pieces: Query<(&DockPiece, &mut Transform, &mut Visibility)>,
) {
    for (piece, mut transform, mut visibility) in &mut pieces {
        let desired = if piece.app.is_auxiliary() && model.0.window(piece.app).mode == Mode::Closed
        {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        if *visibility != desired {
            *visibility = desired;
        }
        let mut target = piece.rest;
        target.translation.z += feedback
            .get(Hit {
                app: piece.app,
                part: Part::Dock,
            })
            .offset(&settings.motion);
        if *transform != target {
            *transform = target;
        }
    }
}

fn register_chrome(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    entity: Entity,
    layout: WindowLayout,
    kind: PieceKind,
    spec: Option<NineSlice>,
    settings: &GeometrySettings,
) {
    let Some(spec) = spec else { return };
    let size = piece_transform(layout, kind, settings).scale;
    let mesh = geometry::sliced_cuboid(size, spec).expect("validated chrome slice layout");
    commands
        .entity(entity)
        .insert((Mesh3d(meshes.add(mesh)), SlicedChrome { spec, size }));
}

fn sync_chrome(
    mut meshes: ResMut<Assets<Mesh>>,
    mut chrome: Query<(&Transform, &Mesh3d, &mut SlicedChrome), Changed<Transform>>,
) {
    for (transform, handle, mut slice) in &mut chrome {
        let size = transform.scale;
        if size == slice.size {
            continue;
        }
        // Replace the asset in place; do not grow asset storage on every drag.
        // The unit cuboid bounds and collider are unchanged.
        match geometry::sliced_cuboid(size, slice.spec) {
            Ok(updated) => {
                if let Some(mut mesh) = meshes.get_mut(&handle.0) {
                    *mesh = updated;
                    slice.size = size;
                }
            }
            Err(error) => eprintln!("Invalid nine-slice geometry: {error}"),
        }
    }
}

fn style_scene(
    model: Res<Model>,
    theme: Res<Theme>,
    feedback: Res<Feedback>,
    mut caps: Query<(&Hit, &mut MeshMaterial3d<StandardMaterial>)>,
) {
    for (hit, mut material) in &mut caps {
        let state = feedback.get(*hit);
        let normal = match hit.part {
            Part::Title if model.0.focused() == Some(hit.app) => {
                &theme.title_active[hit.app.index()]
            }
            Part::Title => &theme.title_idle[hit.app.index()],
            Part::Dock => match model.0.window(hit.app).mode {
                Mode::Closed => &theme.dock_closed,
                Mode::Minimised => &theme.dock_hidden,
                _ if model.0.focused() == Some(hit.app) => &theme.dock_active,
                _ => &theme.dock_idle,
            },
            Part::Close => &theme.close,
            Part::Minimise | Part::Maximise | Part::Resize => &theme.button,
            _ => continue,
        };
        let target = match hit.part {
            Part::Close if state.press > 0.25 => &theme.close_pressed,
            Part::Close if state.hover > 0.25 => &theme.close_hover,
            Part::Minimise | Part::Maximise | Part::Resize | Part::Dock if state.press > 0.25 => {
                &theme.button_pressed
            }
            Part::Minimise | Part::Maximise | Part::Resize | Part::Dock if state.hover > 0.25 => {
                &theme.button_hover
            }
            _ => normal,
        };
        if material.0 != *target {
            material.0 = target.clone();
        }
    }
}

fn activate_control(model: &mut Desktop, hit: Hit) {
    if let Some(action) = hit.part.click_action() {
        if hit.part != Part::Dock {
            model.dispatch(hit.app, Action::Focus);
        }
        model.dispatch(hit.app, action);
    }
}

fn plane_point(origin: Vec3, dir: Vec3, z: f32) -> Option<Vec3> {
    if dir.z.abs() < 1e-6 {
        return None;
    }
    let t = (z - origin.z) / dir.z;
    (t >= 0. && t.is_finite()).then_some(origin + dir * t)
}

/// Intersect the fixed plane of the rotated window at grab start. Keeping the
/// plane fixed prevents resize feedback from shifting subsequent intersections.
fn resize_plane_point(origin: Vec3, dir: Vec3, plane: Vec3, normal: Vec3) -> Option<Vec3> {
    let denominator = normal.dot(dir);
    if denominator.abs() < 1e-6 {
        return None;
    }
    let t = normal.dot(plane - origin) / denominator;
    (t >= 0. && t.is_finite()).then_some(origin + dir * t)
}

/// Select against the geometry that was actually presented. Animated shells
/// still occlude other windows, but their controls are gated until settled.
fn hit_at(
    cursor: Vec2,
    model: &Desktop,
    presentation: &Presentation,
    camera: (&Camera, &GlobalTransform),
    hits: &Query<(&Hit, &GlobalTransform, Option<&spatial_clip::ClipCollider>)>,
) -> Option<Hit> {
    let ray = camera.0.viewport_to_world(camera.1, cursor).ok()?;
    let mut nearest: Option<(f32, Hit)> = None;
    for (hit, global, clip) in hits {
        if hit.part == Part::Dock
            && hit.app.is_auxiliary()
            && model.window(hit.app).mode == Mode::Closed
        {
            continue;
        }
        if hit.part != Part::Dock && !presentation.window(hit.app).drawn() {
            continue;
        }
        let inverse = global.affine().inverse();
        let o = inverse.transform_point3(ray.origin);
        let d = inverse.transform_vector3(*ray.direction);
        let distance = if let Some(clip) = clip {
            clip.ray(o, d)
        } else {
            ray_box(o.to_array(), d.to_array(), [0.5; 3])
        };
        if let Some(distance) = distance {
            if nearest.is_none_or(|(best, _)| distance < best) {
                nearest = Some((distance, *hit));
            }
        }
    }
    nearest.map(|(_, hit)| hit).filter(|hit| {
        hit.part == Part::Dock
            || (model.presented(hit.app) && presentation.window(hit.app).interactive())
    })
}

fn begin_grab(
    model: &mut Desktop,
    hit: Hit,
    cursor: Vec2,
    button: MouseButton,
    camera: (&Camera, &GlobalTransform),
    lock_aspect: bool,
    allowed: WindowSet,
) -> Option<Grab> {
    if hit.part == Part::Dock {
        return None;
    }
    let ray = camera.0.viewport_to_world(camera.1, cursor).ok()?;
    let (origin, dir) = (ray.origin, *ray.direction);
    model.dispatch(hit.app, Action::Focus);
    if model.window(hit.app).mode != Mode::Normal {
        return None;
    }
    if button == MouseButton::Left && matches!(hit.part, Part::Title | Part::Body | Part::Surface) {
        model.select_for_move(hit.app, allowed);
    } else {
        model.select_single(hit.app);
    }
    let initial = model.window(hit.app).pose;
    let kind = if button == MouseButton::Right {
        Some(GrabKind::Rotate)
    } else if hit.part == Part::Resize {
        let rotation = Quat::from_euler(EulerRot::YXZ, initial.yaw, initial.pitch, 0.);
        let plane_origin = Vec3::new(initial.x, initial.y, model.displayed_depth(hit.app))
            + rotation * Vec3::new(0., 0., 0.24);
        resize_plane_point(origin, dir, plane_origin, rotation * Vec3::Z).map(|anchor| {
            GrabKind::Resize {
                limits: model.size_limits(hit.app),
                anchor,
                plane_origin,
                rotation,
                lock_aspect,
            }
        })
    } else if hit.part == Part::Title {
        let plane_z = model.displayed_depth(hit.app);
        plane_point(origin, dir, plane_z).map(|anchor| GrabKind::Move {
            anchor,
            plane_z,
            members: model.capture_move(hit.app, allowed),
        })
    } else {
        None
    }?;
    Some(Grab {
        app: hit.app,
        kind,
        initial,
        cursor,
        button,
    })
}

fn drag_pose(grab: Grab, cursor: Vec2, origin: Vec3, dir: Vec3) -> Pose {
    let delta = cursor - grab.cursor;
    let mut pose = grab.initial;
    match grab.kind {
        GrabKind::Move {
            anchor, plane_z, ..
        } => {
            if let Some(point) = plane_point(origin, dir, plane_z) {
                pose.x += point.x - anchor.x;
                pose.y += point.y - anchor.y;
            }
        }
        GrabKind::Rotate => {
            pose.yaw -= delta.x * 0.007;
            pose.pitch -= delta.y * 0.007;
        }
        GrabKind::Resize {
            limits,
            anchor,
            plane_origin,
            rotation,
            lock_aspect,
        } => {
            if let Some(point) = resize_plane_point(origin, dir, plane_origin, rotation * Vec3::Z) {
                let local_delta = rotation.inverse() * (point - anchor);
                pose = pose.resized_with_limits(local_delta.x, -local_delta.y, lock_aspect, limits);
            }
        }
    }
    pose
}

fn update_grab(
    model: &mut Desktop,
    presentation: &Presentation,
    grab: Grab,
    cursor: Vec2,
    camera: (&Camera, &GlobalTransform),
    align: bool,
) -> Guides {
    if model.presented(grab.app) && model.window(grab.app).mode == Mode::Normal {
        if let Ok(ray) = camera.0.viewport_to_world(camera.1, cursor) {
            let raw = drag_pose(grab, cursor, ray.origin, *ray.direction);
            if let GrabKind::Move { members, .. } = grab.kind {
                if members.members().len() > 1 {
                    // All members receive exactly one common bounded translation.
                    // Single-window snap guides must not deform a rigid group.
                    model.translate_group(members, raw.x - grab.initial.x, raw.y - grab.initial.y);
                    return Guides::default();
                }
            }
            if align && matches!(grab.kind, GrabKind::Move { .. }) && cursor != grab.cursor {
                let neighbours = AppId::ALL
                    .into_iter()
                    .filter(|&id| {
                        id != grab.app
                            && model.presented(id)
                            && model.window(id).mode == Mode::Normal
                            && presentation.window(id).interactive()
                    })
                    .map(|id| (id, model.window(id).pose));
                let (pose, guides) = spatial::align(raw, neighbours);
                model.set_pose(grab.app, pose);
                return guides;
            }
            model.set_pose(grab.app, raw);
        }
    }
    Guides::default()
}

fn interact(
    mut model: ResMut<Model>,
    mut interaction: ResMut<Interaction>,
    mut presentation: ResMut<Presentation>,
    demo: Res<DemoMode>,
    mut apps: ResMut<native_apps::NativeApps>,
    mut spatial: ResMut<spatial_app::SpatialApp>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    mut native_events: MessageReader<WindowEvent>,
    capture: Res<app_input::Capture>,
    desk: Res<keyboard_desk::KeyboardDesk>,
    windows: Query<(Entity, &Window), With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<DesktopCamera>>,
    hits: Query<(&Hit, &GlobalTransform, Option<&spatial_clip::ClipCollider>)>,
    content: Query<(&WindowPiece, &GlobalTransform)>,
) {
    // Consume the native batch even on a shortcut or focus-loss frame; never
    // replay stale presses or derive a press from the final cursor snapshot.
    interaction.spatial_wheel = false;
    let events: Vec<_> = native_events.read().collect();
    let Ok((primary, window)) = windows.single() else {
        spatial.clear_input();
        interaction.cancel();
        interaction.pointer.reset(false, None);
        return;
    };
    if !window.focused {
        spatial.clear_input();
        interaction.cancel();
        interaction.pointer.reset(false, window.cursor_position());
        return;
    }
    if desk.blocks_scene() {
        spatial.clear_input();
        interaction.cancel();
        interaction.pointer.reset(true, window.cursor_position());
        return;
    }
    let shortcuts = !capture.blocks_shortcuts();
    if !shortcuts {
        spatial.clear_input();
    }
    if shortcuts
        && keys.just_pressed(KeyCode::F10)
        && interaction.grab.is_none()
        && interaction.press.held().is_none()
        && interaction.surface_press.is_none()
        && buttons.get_pressed().next().is_none()
    {
        if let Some(id) = model
            .0
            .focused()
            .filter(|&id| model.0.presented(id) && presentation.window(id).interactive())
        {
            let restart = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
            if spatial.enabled_for(id) {
                if restart {
                    spatial.restart(id);
                } else {
                    spatial.retry(id);
                }
            } else if restart {
                apps.request_restart(id);
            } else {
                apps.request_refresh(id);
            }
        }
        interaction.cancel();
        interaction.pointer.reset(true, window.cursor_position());
        return;
    }
    if shortcuts && keys.just_pressed(KeyCode::KeyR) {
        model.0 = demo.initial();
        apps.reset();
        spatial.reset();
        *presentation = Presentation::new(&model.0);
        interaction.cancel();
        interaction.pointer.reset(true, window.cursor_position());
        return;
    }
    if shortcuts && keys.just_pressed(KeyCode::Tab) {
        model.0.cycle_focus_direction(
            keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight),
        );
        model.0.clear_selection();
        interaction.cancel();
        interaction.pointer.reset(true, window.cursor_position());
        return;
    }
    for (id, key) in AppId::ALL.into_iter().zip([
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
        KeyCode::Digit6,
    ]) {
        if shortcuts && keys.just_pressed(key) {
            model.0.dispatch(id, Action::Restore);
            model.0.clear_selection();
            interaction.cancel();
            interaction.pointer.reset(true, window.cursor_position());
            return;
        }
    }
    if let Some(id) = model.0.focused() {
        for (key, action) in [
            (KeyCode::KeyF, Action::ToggleMaximise),
            (KeyCode::KeyM, Action::Minimise),
            (KeyCode::Delete, Action::Close),
        ] {
            if shortcuts && keys.just_pressed(key) {
                model.0.dispatch(id, action);
                interaction.cancel();
                interaction.pointer.reset(true, window.cursor_position());
                return;
            }
        }
    }
    let ctrl =
        shortcuts && (keys.pressed(KeyCode::ControlLeft) || keys.pressed(KeyCode::ControlRight));
    let align =
        shortcuts && (keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight));
    let allowed = WindowSet::from_filter(|id| presentation.window(id).interactive());
    if shortcuts
        && interaction.grab.is_none()
        && interaction.press.held().is_none()
        && interaction.surface_press.is_none()
    {
        let selection_command = if keys.just_pressed(KeyCode::Escape) {
            if !model
                .0
                .focused()
                .is_some_and(|id| spatial.dismiss_popup(id))
            {
                model.0.clear_selection();
            }
            true
        } else if ctrl && keys.just_pressed(KeyCode::KeyA) {
            model.0.select_all(allowed);
            true
        } else if ctrl && keys.just_pressed(KeyCode::KeyG) {
            if align {
                model.0.ungroup_selection();
            } else {
                model.0.group_selection();
            }
            true
        } else if ctrl && keys.just_pressed(KeyCode::KeyT) {
            let kind = if align {
                Arrangement::Cascade
            } else {
                Arrangement::Tile
            };
            model.0.arrange_selection(kind, allowed);
            true
        } else {
            false
        };
        if selection_command {
            interaction.cancel();
            interaction.pointer.reset(true, window.cursor_position());
            return;
        }
    }
    // Dock shortcuts only affect a settled normal window; never steal capture.
    if ctrl
        && interaction.grab.is_none()
        && interaction.press.held().is_none()
        && interaction.surface_press.is_none()
    {
        if let Some(id) = model
            .0
            .focused()
            .filter(|&id| presentation.window(id).interactive())
        {
            let slot = [
                (KeyCode::ArrowLeft, DockSlot::Left),
                (KeyCode::ArrowRight, DockSlot::Right),
                (KeyCode::ArrowUp, DockSlot::Top),
                (KeyCode::ArrowDown, DockSlot::Bottom),
            ]
            .into_iter()
            .find_map(|(key, slot)| keys.just_pressed(key).then_some(slot));
            if let Some(slot) = slot {
                model.0.dock(id, slot);
                interaction.cancel();
                interaction.pointer.reset(true, window.cursor_position());
                return;
            }
            if keys.just_pressed(KeyCode::Home) {
                model.0.undock(id);
                interaction.cancel();
                interaction.pointer.reset(true, window.cursor_position());
                return;
            }
        }
    }
    if interaction.grab.is_some_and(|grab| {
        !model.0.selectable(grab.app)
            || matches!(grab.kind, GrabKind::Move { members, .. }
                if members.members().iter().any(|id| !model.0.selectable(id)))
    }) {
        interaction.cancel();
    }
    let Ok(camera) = camera.single() else {
        interaction.cancel();
        interaction.pointer.reset(true, window.cursor_position());
        return;
    };
    if !events.iter().any(|event| match event {
        WindowEvent::CursorMoved(event) => event.window == primary,
        WindowEvent::CursorLeft(event) => event.window == primary,
        _ => false,
    }) {
        interaction.pointer.seed_cursor(window.cursor_position());
    }
    for event in events {
        // Native raster keyboard capture and window gestures retain priority.
        // Only an explicitly focused Cog receives keys; wheel follows the ray.
        if shortcuts
            && interaction.grab.is_none()
            && interaction.press.held().is_none()
            && interaction.surface_press.is_none()
        {
            use wyndlet_surface::spatial_pointer_wire::{DeltaMode, NavigationKey};
            let modifiers = spatial_drag::modifiers(&keys);
            if modifiers & 14 == 0 {
                match event {
                    WindowEvent::MouseWheel(e) if e.window == primary => {
                        use bevy::input::mouse::MouseScrollUnit;
                        if let Some(cursor) = interaction.pointer.cursor() {
                            if let Some(hit) =
                                hit_at(cursor, &model.0, &presentation, camera, &hits)
                            {
                                let mode = match e.unit {
                                    MouseScrollUnit::Line => DeltaMode::Line,
                                    MouseScrollUnit::Pixel => DeltaMode::Pixel,
                                };
                                // Bevy is positive up/right; DOM deltas denote
                                // content scrolling in the opposite direction.
                                interaction.spatial_wheel |= spatial.wheel_input(
                                    hit,
                                    mode,
                                    [-e.x, -e.y],
                                    cursor.to_array(),
                                    modifiers,
                                );
                            }
                        }
                    }
                    WindowEvent::KeyboardInput(e) if e.window == primary => {
                        let key = match e.key_code {
                            KeyCode::ArrowLeft => Some(NavigationKey::ArrowLeft),
                            KeyCode::ArrowRight => Some(NavigationKey::ArrowRight),
                            KeyCode::ArrowUp => Some(NavigationKey::ArrowUp),
                            KeyCode::ArrowDown => Some(NavigationKey::ArrowDown),
                            KeyCode::PageUp => Some(NavigationKey::PageUp),
                            KeyCode::PageDown => Some(NavigationKey::PageDown),
                            KeyCode::Home => Some(NavigationKey::Home),
                            KeyCode::End => Some(NavigationKey::End),
                            KeyCode::Enter => Some(NavigationKey::Enter),
                            KeyCode::Space => Some(NavigationKey::Space),
                            KeyCode::Backspace => Some(NavigationKey::Backspace),
                            _ => None,
                        };
                        if let (Some(key), Some(id)) = (key, model.0.focused()) {
                            if model.0.presented(id) && presentation.window(id).interactive() {
                                let down = e.state == bevy::input::ButtonState::Pressed;
                                spatial.key_input(id, key, down, down && e.repeat, modifiers);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        let Some(action) = interaction.pointer.observe(primary, event) else {
            continue;
        };
        match action {
            PointerAction::Cancel => {
                spatial.clear_input();
                if let Some(hit) = interaction.press.held() {
                    spatial.cancel_pointer(hit);
                }
                interaction.cancel();
            }
            PointerAction::Move(cursor) => {
                if interaction
                    .spatial_press_origin
                    .is_some_and(|p| p.distance(cursor) > 4.)
                {
                    interaction.spatial_press_origin = None;
                    interaction.spatial_button = None;
                    interaction.press.cancel();
                }
                if let Some(hit) = interaction
                    .press
                    .held()
                    .filter(|&h| spatial_drag::is_control(h))
                {
                    let over = hit_at(cursor, &model.0, &presentation, camera, &hits);
                    spatial.move_pointer(hit, camera, cursor, spatial_drag::modifiers(&keys), over);
                }
            }
            PointerAction::Press(button, Some(cursor))
                if matches!(button, MouseButton::Left | MouseButton::Right)
                    && interaction.grab.is_none()
                    && interaction.press.held().is_none()
                    && interaction.surface_press.is_none() =>
            {
                let over = hit_at(cursor, &model.0, &presentation, camera, &hits);
                // Empty space has no leaf action for the child to dismiss on.
                // Consume this press rather than starting a background grab.
                if button == MouseButton::Left
                    && shortcuts
                    && !ctrl
                    && model.0.focused().is_some_and(|id| {
                        over.is_none_or(|h| {
                            h.app == id && matches!(h.part, Part::Body | Part::Surface)
                        }) && spatial.dismiss_popup(id)
                    })
                {
                    continue;
                }
                if let Some(hit) = over {
                    let modifiers = spatial_drag::modifiers(&keys);
                    let edges = spatial.mouse_edges_enabled(hit);
                    if matches!(hit.part, Part::Spatial { .. })
                        && (button == MouseButton::Left
                            || (button == MouseButton::Right
                                && edges
                                && shortcuts
                                && modifiers & 14 == 0))
                    {
                        if spatial_drag::is_control(hit) {
                            if hits
                                .iter()
                                .find(|(candidate, _, _)| **candidate == hit)
                                .is_some_and(|(_, solid, _)| {
                                    spatial.begin_pointer(hit, solid, camera, cursor, modifiers)
                                })
                            {
                                interaction.press.arm(hit);
                            }
                        } else {
                            use wyndlet_surface::spatial_pointer_wire::MousePhase;
                            let phase = if button == MouseButton::Left {
                                MousePhase::LeftDown
                            } else {
                                MousePhase::RightDown
                            };
                            let armed = if edges {
                                hits.iter()
                                    .find(|(candidate, _, _)| **candidate == hit)
                                    .is_some_and(|(_, solid, _)| {
                                        spatial.button_control(
                                            hit, solid, camera, cursor, modifiers, phase,
                                        )
                                    })
                            } else {
                                button == MouseButton::Left
                            };
                            if armed {
                                interaction.press.arm(hit);
                                interaction.spatial_press_origin = Some(cursor);
                                interaction.spatial_button = Some(button);
                            }
                        }
                    } else if button == MouseButton::Left && hit.part.click_action().is_some() {
                        interaction.press.arm(hit);
                    } else if button == MouseButton::Left
                        && ctrl
                        && matches!(hit.part, Part::Title | Part::Body | Part::Surface)
                    {
                        if model.0.selectable(hit.app) {
                            model.0.dispatch(hit.app, Action::Focus);
                            model.0.toggle_selection(hit.app);
                        }
                    } else if hit.app.is_native()
                        && hit.part == Part::Surface
                        && (!shortcuts
                            || (!keys.pressed(KeyCode::AltLeft)
                                && !keys.pressed(KeyCode::AltRight)))
                    {
                        // Map to the displayed content quad before raising the window.
                        // The press position, not its later focused depth, owns the click.
                        if let Some(pixel) = content
                            .iter()
                            .find(|(piece, _)| {
                                piece.app == hit.app && matches!(piece.kind, PieceKind::Content)
                            })
                            .and_then(|(_, transform)| {
                                native_apps::coords(camera, transform, cursor, true)
                            })
                        {
                            model.0.dispatch(hit.app, Action::Focus);
                            model.0.clear_selection();
                            if let Some(key) = apps.key(hit.app) {
                                interaction.surface_press = Some(native_apps::SurfacePress {
                                    app: hit.app,
                                    key,
                                    button,
                                    cursor,
                                    pixel,
                                });
                            }
                        }
                    } else {
                        let lock_aspect = align;
                        interaction.grab = begin_grab(
                            &mut model.0,
                            hit,
                            cursor,
                            button,
                            camera,
                            lock_aspect,
                            allowed,
                        );
                    }
                } else if button == MouseButton::Left && !ctrl {
                    model.0.clear_selection();
                }
            }
            PointerAction::Release(button, cursor) => {
                if let Some(press) = interaction
                    .surface_press
                    .filter(|press| press.button == button)
                {
                    interaction.surface_press = None;
                    // A click must release on the same unobscured content, with
                    // a small motion tolerance. No drag or chrome action leaks.
                    if let Some(cursor) =
                        cursor.filter(|cursor| cursor.distance(press.cursor) <= 8.0)
                    {
                        if hit_at(cursor, &model.0, &presentation, camera, &hits)
                            == Some(Hit {
                                app: press.app,
                                part: Part::Surface,
                            })
                            && content
                                .iter()
                                .find(|(piece, _)| {
                                    piece.app == press.app
                                        && matches!(piece.kind, PieceKind::Content)
                                })
                                .and_then(|(_, transform)| {
                                    native_apps::coords(camera, transform, cursor, true)
                                })
                                .is_some()
                        {
                            apps.click(press);
                        }
                    }
                } else if let Some(grab) = interaction.grab.filter(|grab| grab.button == button) {
                    // Apply the final sample before relinquishing capture, even
                    // if down, motion and up all arrived in this update.
                    if let Some(cursor) = cursor {
                        update_grab(&mut model.0, &presentation, grab, cursor, camera, align);
                    }
                    interaction.grab = None;
                    interaction.guides = Guides::default();
                } else if interaction.press.held().is_some()
                    && button == interaction.spatial_button.unwrap_or(MouseButton::Left)
                {
                    let over = cursor
                        .and_then(|cursor| hit_at(cursor, &model.0, &presentation, camera, &hits));
                    if let Some(hit) = interaction
                        .press
                        .held()
                        .filter(|&h| spatial_drag::is_control(h))
                    {
                        // Captured releases belong to the original control even
                        // outside its bounds or after its scene revision changes.
                        let finished = spatial.finish_pointer(
                            hit,
                            camera,
                            cursor,
                            spatial_drag::modifiers(&keys),
                            over,
                        );
                        interaction.press.cancel();
                        if finished {
                            model.0.dispatch(hit.app, Action::Focus);
                            model.0.clear_selection();
                        }
                    } else if let Some(hit) = interaction.press.release(over) {
                        if let Part::Spatial {
                            epoch,
                            revision,
                            node,
                        } = hit.part
                        {
                            let origin = interaction.spatial_press_origin.take();
                            if let Some(cursor) =
                                cursor.filter(|c| origin.is_some_and(|p| p.distance(*c) <= 4.))
                            {
                                use wyndlet_surface::spatial_pointer_wire::MousePhase;
                                let edges = spatial.mouse_edges_enabled(hit);
                                let phase = if button == MouseButton::Left {
                                    MousePhase::LeftUp
                                } else {
                                    MousePhase::RightUp
                                };
                                let modifiers = spatial_drag::modifiers(&keys);
                                let delivered = hits
                                    .iter()
                                    .find(|(candidate, _, _)| **candidate == hit)
                                    .is_some_and(|(_, solid, _)| {
                                        if edges {
                                            spatial.button_control(
                                                hit, solid, camera, cursor, modifiers, phase,
                                            )
                                        } else {
                                            button == MouseButton::Left
                                                && spatial.click_control(
                                                    hit, solid, camera, cursor, modifiers,
                                                )
                                        }
                                    });
                                if delivered
                                    || (!edges
                                        && button == MouseButton::Left
                                        && spatial.activate(hit.app, epoch, revision, node))
                                {
                                    model.0.dispatch(hit.app, Action::Focus);
                                    model.0.clear_selection();
                                }
                            }
                        } else {
                            activate_control(&mut model.0, hit);
                        }
                    }
                    interaction.spatial_button = None;
                    interaction.spatial_press_origin = None;
                }
            }
            _ => {}
        }
    }
    // Apply the newest motion *in the same update as the press*. Intermediate
    // samples can be coalesced safely because a grab is anchored absolutely.
    // The final ButtonInput state is only a lost-release safety net.
    if let Some(grab) = interaction.grab {
        if buttons.pressed(grab.button) {
            if let Some(cursor) = interaction.pointer.cursor() {
                interaction.guides =
                    update_grab(&mut model.0, &presentation, grab, cursor, camera, align);
            } else {
                interaction.guides = Guides::default();
            }
            interaction.hovered = None;
            return;
        }
        interaction.grab = None;
    }
    interaction.guides = Guides::default();
    if interaction
        .surface_press
        .is_some_and(|press| !buttons.pressed(press.button))
    {
        interaction.surface_press = None;
    }
    if !buttons.pressed(interaction.spatial_button.unwrap_or(MouseButton::Left)) {
        interaction.press.cancel();
        interaction.spatial_press_origin = None;
        interaction.spatial_button = None;
    }
    interaction.hovered = interaction
        .pointer
        .cursor()
        .and_then(|cursor| hit_at(cursor, &model.0, &presentation, camera, &hits));
    if shortcuts && interaction.press.held().is_none() && interaction.surface_press.is_none() {
        let hovered = interaction.hovered.and_then(|h| {
            hits.iter()
                .find(|(candidate, _, _)| **candidate == h)
                .map(|(_, solid, _)| (h, solid))
        });
        spatial.hover_control(
            hovered,
            camera,
            interaction.pointer.cursor(),
            spatial_drag::modifiers(&keys),
        );
    }
}

/// Toggle only the shadow map. Camera, materials, local window state and the
/// environment probe stay fixed, allowing an exact same-scene comparison.
fn toggle_shadows(
    keys: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    interaction: Res<Interaction>,
    desk: Res<keyboard_desk::KeyboardDesk>,
    capture: Res<app_input::Capture>,
    mut light: Query<&mut DirectionalLight, With<KeyLight>>,
) {
    if desk.blocks_scene()
        || capture.blocks_shortcuts()
        || !keys.just_pressed(KeyCode::F8)
        || !windows.single().is_ok_and(|window| window.focused)
        || interaction.grab.is_some()
        || interaction.press.held().is_some()
        || interaction.surface_press.is_some()
    {
        return;
    }
    if let Ok(mut light) = light.single_mut() {
        light.shadow_maps_enabled = !light.shadow_maps_enabled;
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;

    #[test]
    fn first_motion_sample_moves_window_without_an_animation_step() {
        let grab = Grab {
            app: AppId::Terminal,
            kind: GrabKind::Move {
                anchor: Vec3::ZERO,
                plane_z: 0.0,
                members: MoveSet::single(AppId::Terminal, Pose::default()),
            },
            initial: Pose::default(),
            cursor: Vec2::new(100.0, 100.0),
            button: MouseButton::Left,
        };
        let first = drag_pose(
            grab,
            Vec2::new(120.0, 110.0),
            Vec3::new(0.25, -0.125, 5.0),
            Vec3::NEG_Z,
        );
        assert_eq!((first.x, first.y), (0.25, -0.125));
        let release = drag_pose(
            grab,
            Vec2::new(140.0, 120.0),
            Vec3::new(0.5, -0.25, 5.0),
            Vec3::NEG_Z,
        );
        assert_eq!((release.x, release.y), (0.5, -0.25));
    }
}
