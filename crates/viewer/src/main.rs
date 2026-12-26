//! Wyndlet standalone desktop prototype. All application pixels are embedded
//! synthetic assets. There are no external processes, sockets or Potbot calls.
mod acceptance;
mod geometry;

use bevy::{
    asset::RenderAssetUsages,
    image::{CompressedImageFormats, ImageSampler, ImageType},
    input::mouse::AccumulatedMouseScroll,
    prelude::*,
    window::{PrimaryWindow, WindowResolution},
};
use wyndlet_core::nine_slice::{Borders, NineSlice, SliceMode};
use wyndlet_core::{Action, AppId, Desktop, Mode, Pose, WindowLayout, ray_box};

#[derive(Resource, Default)]
struct Model(Desktop);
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
const BODY_SLICE: NineSlice = NineSlice {
    texture: [64, 64],
    borders: Borders::uniform(8),
    units_per_pixel: 0.012,
    mode: SliceMode::Tiled,
};
const TITLE_SLICE: NineSlice = NineSlice {
    texture: [64, 64],
    borders: Borders::uniform(8),
    units_per_pixel: 0.010,
    mode: SliceMode::Sliced,
};
#[derive(Component)]
struct DesktopCamera;
#[derive(Component)]
struct TitleBar(AppId);
#[derive(Component)]
struct DockButton(AppId);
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
}
#[derive(Component, Clone, Copy)]
struct Hit {
    app: AppId,
    part: Part,
}
#[derive(Clone, Copy)]
enum GrabKind {
    Move { anchor: Vec3, plane_z: f32 },
    Rotate,
    Resize {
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
}
#[derive(Resource)]
struct View {
    yaw: f32,
    pitch: f32,
    radius: f32,
}
impl Default for View {
    fn default() -> Self {
        Self {
            yaw: 0.,
            pitch: 0.04,
            radius: 12.8,
        }
    }
}
#[derive(Resource)]
struct Theme {
    title_active: [Handle<StandardMaterial>; 4],
    title_idle: [Handle<StandardMaterial>; 4],
    dock_active: Handle<StandardMaterial>,
    dock_idle: Handle<StandardMaterial>,
    dock_hidden: Handle<StandardMaterial>,
    dock_closed: Handle<StandardMaterial>,
}

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Wyndlet | Drag title • Right-drag rotate • 1–4 restore • R reset".into(),
                resolution: WindowResolution::new(1440, 900),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::srgb(0.027, 0.048, 0.08)))
        .insert_resource(GlobalAmbientLight {
            brightness: 300.,
            ..default()
        })
        .init_resource::<Model>()
        .init_resource::<Interaction>()
        .init_resource::<View>()
        .insert_resource(acceptance::Trace::from_args())
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                interact,
                camera_controls,
                sync_scene,
                sync_pieces,
                sync_chrome,
                style_scene,
            )
                .chain(),
        )
        .add_systems(Last, acceptance::trace_scene)
        .run();
}

fn colour(
    materials: &mut Assets<StandardMaterial>,
    rgb: [f32; 3],
    unlit: bool,
) -> Handle<StandardMaterial> {
    materials.add(StandardMaterial {
        base_color: Color::srgb(rgb[0], rgb[1], rgb[2]),
        unlit,
        perceptual_roughness: 0.45,
        ..default()
    })
}

fn image_for(id: AppId) -> Image {
    let data: &[u8] = match id {
        AppId::Terminal => include_bytes!("../assets/terminal.png"),
        AppId::Files => include_bytes!("../assets/files.png"),
        AppId::Monitor => include_bytes!("../assets/monitor.png"),
        AppId::Notes => include_bytes!("../assets/notes.png"),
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
    commands.spawn((
        Name::new(name),
        Mesh3d(meshes.add(geometry::lettering(text, pixel, 0.028))),
        MeshMaterial3d(material.clone()),
        Transform::from_translation(pos),
        ChildOf(parent),
    )).id()
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    model: Res<Model>,
) {
    commands.spawn((
        Camera3d::default(),
        DesktopCamera,
        Transform::from_xyz(0., 0.5, 12.8).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 5200.,
            ..default()
        },
        Transform::from_xyz(-4., 7., 8.).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 1100.,
            color: Color::srgb(0.5, 0.7, 1.),
            ..default()
        },
        Transform::from_xyz(5., -2., 2.).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let cube = meshes.add(Cuboid::new(1., 1., 1.));
    let quad = meshes.add(Rectangle::new(1., 1.));
    let frame = colour(&mut materials, [0.16, 0.21, 0.30], false);
    let chrome_texture = images.add(embedded_png(include_bytes!("../assets/chrome.png")));
    let chrome_material = |materials: &mut Assets<StandardMaterial>, tint: [f32; 3]| {
        materials.add(StandardMaterial {
            base_color: Color::srgb(tint[0], tint[1], tint[2]),
            base_color_texture: Some(chrome_texture.clone()),
            perceptual_roughness: 0.45,
            ..default()
        })
    };
    let window_frame = chrome_material(&mut materials, [0.32, 0.39, 0.50]);
    let bezel = colour(&mut materials, [0.043, 0.065, 0.095], false);
    let white = colour(&mut materials, [0.91, 0.96, 1.0], true);
    let button = colour(&mut materials, [0.23, 0.31, 0.42], false);
    let close = colour(&mut materials, [0.65, 0.19, 0.26], false);
    let accents = [
        [0.16, 0.61, 0.58],
        [0.23, 0.43, 0.74],
        [0.74, 0.47, 0.19],
        [0.51, 0.34, 0.75],
    ];
    let title_active = accents.map(|c| chrome_material(&mut materials, c));
    let title_idle = accents.map(|c| chrome_material(&mut materials, c.map(|v| v * 0.64)));
    let dock_active = colour(&mut materials, [0.18, 0.60, 0.58], false);
    let dock_idle = colour(&mut materials, [0.17, 0.27, 0.38], false);
    let dock_hidden = colour(&mut materials, [0.51, 0.37, 0.18], false);
    let dock_closed = colour(&mut materials, [0.25, 0.23, 0.30], false);

    // The backdrop is genuine geometry, not a desktop screenshot.
    let grid = colour(&mut materials, [0.055, 0.095, 0.14], true);
    let backdrop = commands
        .spawn((
            Name::new("Backdrop"),
            Transform::from_xyz(0., 0., -3.5),
            Visibility::Inherited,
        ))
        .id();
    for i in -9..=9 {
        box_part(
            &mut commands,
            backdrop,
            &cube,
            &grid,
            "Vertical grid",
            Vec3::new(i as f32, 0., 0.),
            Vec3::new(0.012, 12., 0.012),
            None,
        );
    }
    for i in -6..=6 {
        box_part(
            &mut commands,
            backdrop,
            &cube,
            &grid,
            "Horizontal grid",
            Vec3::new(0., i as f32, 0.),
            Vec3::new(18., 0.012, 0.012),
            None,
        );
    }

    for id in AppId::ALL {
        let root = commands
            .spawn((
                Name::new(id.title()),
                WindowRoot(id),
                pose_transform(&model.0, id),
                Visibility::Visible,
            ))
            .id();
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
        register_piece(&mut commands, body, id, layout, PieceKind::Body);
        register_chrome(
            &mut commands,
            &mut meshes,
            body,
            layout,
            PieceKind::Body,
            BODY_SLICE,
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
        register_piece(&mut commands, bezel_entity, id, layout, PieceKind::Bezel);
        let surface_mat = materials.add(StandardMaterial {
            base_color_texture: Some(images.add(image_for(id))),
            unlit: true,
            ..default()
        });
        let surface = commands
            .spawn((
                Name::new("Application content surface"),
                Mesh3d(quad.clone()),
                MeshMaterial3d(surface_mat),
                Transform::IDENTITY,
                ChildOf(root),
            ))
            .id();
        register_piece(&mut commands, surface, id, layout, PieceKind::Content);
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
        commands.entity(title).insert(TitleBar(id));
        register_piece(&mut commands, title, id, layout, PieceKind::Title);
        register_chrome(
            &mut commands,
            &mut meshes,
            title,
            layout,
            PieceKind::Title,
            TITLE_SLICE,
        );
        let title_text = label(
            &mut commands,
            &mut meshes,
            root,
            &white,
            "Extruded title text",
            id.title(),
            Vec3::ZERO,
            0.027,
        );
        register_piece(&mut commands, title_text, id, layout, PieceKind::TitleText);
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
            register_piece(&mut commands, cap, id, layout, PieceKind::Button(i));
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
        register_piece(&mut commands, resize, id, layout, PieceKind::Resize);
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
        register_piece(&mut commands, mark, id, layout, PieceKind::ResizeMark);
    }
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
        Vec3::new(7.30, 0.60, 0.28),
        None,
    );
    for id in AppId::ALL {
        let x = (id.index() as f32 - 1.5) * 1.75;
        let entity = box_part(
            &mut commands,
            dock,
            &cube,
            &dock_idle,
            "Launcher button",
            Vec3::new(x, 0., 0.18),
            Vec3::new(1.61, 0.46, 0.16),
            Some(Hit {
                app: id,
                part: Part::Dock,
            }),
        );
        commands.entity(entity).insert(DockButton(id));
        label(
            &mut commands,
            &mut meshes,
            dock,
            &white,
            "Dock label",
            id.title(),
            Vec3::new(x, 0., 0.28),
            0.023,
        );
    }
    commands.insert_resource(Theme {
        title_active,
        title_idle,
        dock_active,
        dock_idle,
        dock_hidden,
        dock_closed,
    });
}

fn pose_transform(model: &Desktop, id: AppId) -> Transform {
    let pose = model.displayed_pose(id);
    Transform::from_xyz(pose.x, pose.y, model.displayed_depth(id))
        .with_rotation(Quat::from_euler(EulerRot::YXZ, pose.yaw, pose.pitch, 0.))
}

fn sync_scene(model: Res<Model>, mut roots: Query<(&WindowRoot, &mut Transform, &mut Visibility)>) {
    if !model.is_changed() {
        return;
    }
    for (root, mut transform, mut visibility) in &mut roots {
        *transform = pose_transform(&model.0, root.0);
        *visibility = if model.0.presented(root.0) {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

fn register_piece(
    commands: &mut Commands,
    entity: Entity,
    app: AppId,
    layout: WindowLayout,
    kind: PieceKind,
) {
    commands.entity(entity).insert((
        WindowPiece { app, kind },
        piece_transform(layout, kind),
    ));
}

fn piece_transform(layout: WindowLayout, kind: PieceKind) -> Transform {
    let button_x = |i: u8| layout.right() - 1.14 + f32::from(i) * 0.365;
    let (position, size) = match kind {
        PieceKind::Body => (
            Vec3::new(layout.center_x, layout.center_y, 0.),
            Vec3::new(layout.width, layout.height, 0.26),
        ),
        PieceKind::Bezel => (
            Vec3::new(layout.center_x, layout.screen_y(), 0.137),
            Vec3::new(layout.screen_width + 0.08, layout.screen_height + 0.08, 0.048),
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
            Vec3::new(0.30, 0.28, 0.10),
        ),
        PieceKind::ButtonText(i) => (
            Vec3::new(button_x(i), layout.title_y(), 0.29),
            Vec3::ONE,
        ),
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

fn sync_pieces(model: Res<Model>, mut pieces: Query<(&WindowPiece, &mut Transform)>) {
    if !model.is_changed() {
        return;
    }
    for (piece, mut transform) in &mut pieces {
        let target = piece_transform(model.0.layout(piece.app), piece.kind);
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
    spec: NineSlice,
) {
    let size = piece_transform(layout, kind).scale;
    let mesh = geometry::sliced_cuboid(size, spec).expect("valid built-in chrome slice layout");
    commands.entity(entity).insert((
        Mesh3d(meshes.add(mesh)),
        SlicedChrome { spec, size },
    ));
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
                if let Some(mesh) = meshes.get_mut(&handle.0) {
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
    mut titles: Query<(&TitleBar, &mut MeshMaterial3d<StandardMaterial>), Without<DockButton>>,
    mut docks: Query<(&DockButton, &mut MeshMaterial3d<StandardMaterial>), Without<TitleBar>>,
) {
    if !model.is_changed() {
        return;
    }
    for (bar, mut material) in &mut titles {
        material.0 = if model.0.focused() == Some(bar.0) {
            theme.title_active[bar.0.index()].clone()
        } else {
            theme.title_idle[bar.0.index()].clone()
        };
    }
    for (dock, mut material) in &mut docks {
        material.0 = match model.0.window(dock.0).mode {
            Mode::Closed => theme.dock_closed.clone(),
            Mode::Minimised => theme.dock_hidden.clone(),
            _ if model.0.focused() == Some(dock.0) => theme.dock_active.clone(),
            _ => theme.dock_idle.clone(),
        };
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

fn interact(
    mut model: ResMut<Model>,
    mut interaction: ResMut<Interaction>,
    buttons: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<DesktopCamera>>,
    hits: Query<(&Hit, &GlobalTransform)>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    if !window.focused {
        interaction.grab = None;
        interaction.hovered = None;
        return;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        model.0 = Desktop::default();
        interaction.grab = None;
        return;
    }
    if keys.just_pressed(KeyCode::Tab) {
        model.0.cycle_focus();
        interaction.grab = None;
        return;
    }
    for (id, key) in AppId::ALL.into_iter().zip([
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
    ]) {
        if keys.just_pressed(key) {
            model.0.dispatch(id, Action::Restore);
            interaction.grab = None;
            return;
        }
    }
    if let Some(id) = model.0.focused() {
        for (key, action) in [
            (KeyCode::KeyF, Action::ToggleMaximise),
            (KeyCode::KeyM, Action::Minimise),
            (KeyCode::Delete, Action::Close),
        ] {
            if keys.just_pressed(key) {
                model.0.dispatch(id, action);
                interaction.grab = None;
                return;
            }
        }
    }
    if let Some(grab) = interaction.grab {
        if !buttons.pressed(grab.button)
            || !model.0.presented(grab.app)
            || model.0.window(grab.app).mode != Mode::Normal
        {
            interaction.grab = None;
        }
    }
    let Some(cursor) = window.cursor_position() else {
        interaction.hovered = None;
        return;
    };
    let Ok((cam, cam_transform)) = camera.single() else {
        return;
    };
    let Ok(ray) = cam.viewport_to_world(cam_transform, cursor) else {
        return;
    };
    let origin = ray.origin;
    let dir = *ray.direction;
    if let Some(grab) = interaction.grab {
        let delta = cursor - grab.cursor;
        let mut pose = grab.initial;
        match grab.kind {
            GrabKind::Move { anchor, plane_z } => {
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
                anchor,
                plane_origin,
                rotation,
                lock_aspect,
            } => {
                if let Some(point) = resize_plane_point(origin, dir, plane_origin, rotation * Vec3::Z)
                {
                    let local_delta = rotation.inverse() * (point - anchor);
                    pose = pose.resized(local_delta.x, -local_delta.y, lock_aspect);
                }
            }
        }
        model.0.set_pose(grab.app, pose);
        return;
    }
    // Hit in each solid mesh's own coordinates; compare the unchanged ray
    // parameter so overlapping or rotated windows select the nearest object.
    let mut nearest: Option<(f32, Hit)> = None;
    for (hit, global) in &hits {
        if hit.part != Part::Dock && !model.0.presented(hit.app) {
            continue;
        }
        let inverse = global.affine().inverse();
        let o = inverse.transform_point3(origin);
        let d = inverse.transform_vector3(dir);
        if let Some(distance) = ray_box(o.to_array(), d.to_array(), [0.5; 3]) {
            if nearest.is_none_or(|(best, _)| distance < best) {
                nearest = Some((distance, *hit));
            }
        }
    }
    interaction.hovered = nearest.map(|(_, h)| h);
    let Some((_, hit)) = nearest else {
        return;
    };
    let left = buttons.just_pressed(MouseButton::Left);
    let right = buttons.just_pressed(MouseButton::Right);
    if !left && !right {
        return;
    }
    if hit.part == Part::Dock {
        if left {
            model.0.dispatch(hit.app, Action::Restore);
        }
        return;
    }
    model.0.dispatch(hit.app, Action::Focus);
    if left {
        let action = match hit.part {
            Part::Minimise => Some(Action::Minimise),
            Part::Maximise => Some(Action::ToggleMaximise),
            Part::Close => Some(Action::Close),
            _ => None,
        };
        if let Some(action) = action {
            model.0.dispatch(hit.app, action);
            return;
        }
    }
    if model.0.window(hit.app).mode != Mode::Normal {
        return;
    }
    let initial = model.0.window(hit.app).pose;
    let kind = if right {
        Some(GrabKind::Rotate)
    } else if hit.part == Part::Resize {
        let rotation = Quat::from_euler(EulerRot::YXZ, initial.yaw, initial.pitch, 0.);
        let plane_origin = Vec3::new(initial.x, initial.y, model.0.displayed_depth(hit.app))
            + rotation * Vec3::new(0., 0., 0.24);
        let lock_aspect = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
        resize_plane_point(origin, dir, plane_origin, rotation * Vec3::Z).map(|anchor| {
            GrabKind::Resize {
                anchor,
                plane_origin,
                rotation,
                lock_aspect,
            }
        })
    } else if hit.part == Part::Title {
        let plane_z = model.0.displayed_depth(hit.app);
        plane_point(origin, dir, plane_z).map(|anchor| GrabKind::Move { anchor, plane_z })
    } else {
        None
    };
    if let Some(kind) = kind {
        interaction.grab = Some(Grab {
            app: hit.app,
            kind,
            initial,
            cursor,
            button: if right {
                MouseButton::Right
            } else {
                MouseButton::Left
            },
        });
    }
}

fn camera_controls(
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    interaction: Res<Interaction>,
    mut view: ResMut<View>,
    mut camera: Query<&mut Transform, With<DesktopCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
) {
    if !windows.single().is_ok_and(|window| window.focused) {
        return;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        *view = View::default();
    }
    if interaction.grab.is_some() {
        return;
    }
    let dt = time.delta_secs().min(0.05);
    let axis =
        |positive, negative| (keys.pressed(positive) as i32 - keys.pressed(negative) as i32) as f32;
    view.yaw =
        (view.yaw + axis(KeyCode::ArrowRight, KeyCode::ArrowLeft) * dt * 0.65).clamp(-0.48, 0.48);
    view.pitch =
        (view.pitch + axis(KeyCode::ArrowUp, KeyCode::ArrowDown) * dt * 0.65).clamp(-0.3, 0.3);
    view.radius = (view.radius
        - scroll.delta.y.clamp(-5., 5.) * 0.28
        - axis(KeyCode::Equal, KeyCode::Minus) * dt * 5.)
        .clamp(10., 19.);
    let pos =
        Quat::from_euler(EulerRot::YXZ, view.yaw, view.pitch, 0.) * Vec3::new(0., 0., view.radius);
    if let Ok(mut transform) = camera.single_mut() {
        *transform = Transform::from_translation(pos).looking_at(Vec3::ZERO, Vec3::Y);
    }
}
