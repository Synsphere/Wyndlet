//! Opt-in observation of the actual desktop model and projected mesh centres.
//! The smoke runner drives the normal OS input path, not synthetic model calls.
//! This mode grants no input privileges and changes no desktop behaviour.
use super::camera_view::View;
use super::presentation::{Feedback, Presentation};
use super::{DesktopCamera, Hit, Interaction, KeyLight, Model, Part};
use bevy::{prelude::*, window::PrimaryWindow};
use std::io::{self, Write};
use wyndlet_core::AppId;

#[derive(Resource)]
pub(crate) struct Trace {
    enabled: bool,
    last: String,
}

impl Trace {
    pub(crate) fn from_args() -> Self {
        Self {
            enabled: std::env::args_os().any(|arg| arg == "--acceptance-trace"),
            last: String::new(),
        }
    }
}

/// Runs after camera and transform updates. The trace is only emitted when
/// the snapshot changes; all names are fixed demo identifiers, not user data.
pub(crate) fn trace_scene(
    mut trace: ResMut<Trace>,
    model: Res<Model>,
    interaction: Res<Interaction>,
    presentation: Res<Presentation>,
    feedback: Res<Feedback>,
    windows: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform, &Projection), With<DesktopCamera>>,
    view: Res<View>,
    desk: Res<crate::keyboard_desk::KeyboardDesk>,
    apps: Res<crate::native_apps::NativeApps>,
    spatial: Res<crate::spatial_app::SpatialApp>,
    capture: Res<crate::app_input::Capture>,
    content: Query<(&crate::WindowPiece, &GlobalTransform)>,
    hits: Query<(&Hit, &GlobalTransform)>,
    light: Query<&DirectionalLight, With<KeyLight>>,
) {
    if !trace.enabled {
        return;
    }
    let Ok(window) = windows.single() else { return };
    let Ok((camera, transform, projection)) = camera.single() else {
        return;
    };
    let mut states = Vec::new();
    let mut points = Vec::new();
    for id in AppId::ALL {
        let state = model.0.window(id);
        let pose = state.pose;
        let visual = presentation.window(id);
        let dock = model
            .0
            .docked_slot(id)
            .map_or_else(|| "null".to_owned(), |slot| format!("\"{slot:?}\""));
        states.push(format!(
            "{{\"id\":{},\"mode\":\"{:?}\",\"dockSlot\":{dock},\"presented\":{},\"animating\":{},\"drawn\":{},\"visualScale\":{:.5},\"pose\":[{:.5},{:.5},{:.5},{:.5},{:.5},{:.5}]}}",
            id.index(), state.mode, model.0.presented(id), visual.animating(), visual.drawn(), visual.current.transform.scale.x, pose.x, pose.y, pose.yaw, pose.pitch, pose.width_scale, pose.height_scale,
        ));
        for part in [
            Part::Title,
            Part::Surface,
            Part::Minimise,
            Part::Maximise,
            Part::Close,
            Part::Resize,
            Part::Dock,
        ] {
            if part == Part::Dock && id.is_auxiliary() && state.mode == wyndlet_core::Mode::Closed {
                continue;
            }
            if part != Part::Dock && !visual.interactive() {
                continue;
            }
            if let Some((_, global)) = hits
                .iter()
                .find(|(hit, _)| hit.app == id && hit.part == part)
            {
                if let Ok(point) = camera.world_to_viewport(transform, global.translation()) {
                    // world_to_viewport returns logical pixels; X11 automation
                    // addresses physical client-window coordinates.
                    let point = point * window.scale_factor() as f32;
                    if point.is_finite() {
                        points.push(format!(
                            "\"{}:{:?}\":[{:.0},{:.0}]",
                            id.index(),
                            part,
                            point.x,
                            point.y
                        ));
                    }
                }
            }
        }
    }
    for (hit, global) in &hits {
        if spatial.enabled_for(hit.app) && presentation.window(hit.app).interactive() {
            if let Part::Spatial { node, .. } = hit.part {
                if let Ok(point) = camera.world_to_viewport(transform, global.translation()) {
                    let point = point * window.scale_factor() as f32;
                    if point.is_finite() {
                        points.push(format!(
                            "\"{}:spatial-{node}\":[{:.0},{:.0}]",
                            hit.app.index(),
                            point.x,
                            point.y
                        ));
                    }
                }
            }
        }
    }
    // Named points inside the real content mesh support native input tests.
    for (piece, global) in &content {
        if !piece.app.is_native()
            || !matches!(piece.kind, crate::PieceKind::Content)
            || !presentation.window(piece.app).interactive()
        {
            continue;
        }
        let samples: &[(&str, f32, f32)] = match piece.app {
            AppId::Minesweeper => &[
                ("cell00", 138.5, 56.5),
                ("cell88", 338.5, 256.5),
                ("new", 418.0, 25.0),
                ("help", 418.0, 249.0),
            ],
            AppId::Xeyes => &[
                ("left-eye", 141.0, 142.0),
                ("right-eye", 339.0, 142.0),
                ("delayed-about", 370.0, 261.0),
            ],
            _ => &[],
        };
        for &(label, x, y) in samples {
            let world = global.affine().transform_point3(Vec3::new(
                x / wyndlet_surface::WIDTH as f32 - 0.5,
                0.5 - y / wyndlet_surface::HEIGHT as f32,
                0.0,
            ));
            if let Ok(point) = camera.world_to_viewport(transform, world) {
                let point = point * window.scale_factor() as f32;
                if point.is_finite() {
                    points.push(format!(
                        "\"{}:{label}\":[{:.0},{:.0}]",
                        piece.app.index(),
                        point.x,
                        point.y
                    ));
                }
            }
        }
    }
    if points.is_empty() {
        return;
    }
    let focused = model.0.focused().map_or(-1, |id| id.index() as i32);
    let grabbed = interaction.grab.map_or(-1, |grab| grab.app.index() as i32);
    let control = |hit: Option<Hit>| {
        hit.map_or_else(
            || "null".to_owned(),
            |h| format!("\"{}:{:?}\"", h.app.index(), h.part),
        )
    };
    let pressed = control(interaction.press.held());
    let hovered = control(interaction.hovered);
    let depression = interaction
        .press
        .held()
        .map_or(0.0, |hit| feedback.get(hit).press);
    let settled = AppId::ALL
        .into_iter()
        .all(|id| !presentation.window(id).animating())
        && !view.transitioning();
    let shadows = light.single().is_ok_and(|light| light.shadow_maps_enabled);
    let mode = match projection {
        Projection::Perspective(_) => "Perspective",
        Projection::Orthographic(_) => "Orthographic",
        Projection::Custom(_) => "Custom",
    };
    let guide_value = |guide: Option<wyndlet_core::spatial::Guide>| {
        guide.map_or_else(
            || "null".to_owned(),
            |g| format!("[{:.5},{:.5},{:.5}]", g.coordinate, g.start, g.end),
        )
    };
    let guide_x = guide_value(interaction.guides.x);
    let guide_y = guide_value(interaction.guides.y);
    let orbit = view.orbit();
    let ids = |set: wyndlet_core::groups::WindowSet| {
        set.iter()
            .map(|id| id.index().to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let selection = ids(model.0.selection());
    let groups = AppId::ALL
        .into_iter()
        .map(|id| format!("[{}]", ids(model.0.group_members(id))))
        .collect::<Vec<_>>()
        .join(",");
    let order = model.0.snapshot().order.map(AppId::index);
    let orbits = view.saved_orbits();
    let desk_open = desk.open();
    let desk_app = desk.target().index();
    let desk_page = desk.page_name();
    let desk_focus = serde_json::to_string(&desk.focused_label(&model.0)).expect("JSON string");
    let native = serde_json::to_string(&apps.report()).expect("native process trace");
    let connections =
        serde_json::to_string(&apps.connection_report()).expect("native connection trace");
    let surfaces = serde_json::to_string(&apps.surface_report()).expect("native surface trace");
    let auxiliary =
        serde_json::to_string(&apps.auxiliary_report()).expect("auxiliary surface trace");
    let auxiliaries =
        serde_json::to_string(&apps.auxiliaries_report()).expect("all auxiliary surfaces");
    let metadata = serde_json::to_string(&apps.metadata_report()).expect("window metadata trace");
    let denied = serde_json::to_string(&apps.denied_report()).expect("denied surface count");
    let app_input = capture.target().map_or(-1, |app| app.index() as i32);
    let spatial_instances =
        serde_json::to_string(&spatial.all_traces()).expect("spatial instances trace");
    let spatial_state = serde_json::to_string(&spatial.trace()).expect("spatial process trace");
    let spatial_nodes = serde_json::to_string(&spatial.node_trace()).expect("spatial nodes trace");
    let spatial_groups =
        serde_json::to_string(&spatial.group_trace()).expect("spatial group trace");
    let spatial_render =
        serde_json::to_string(&spatial.render_trace()).expect("spatial render trace");
    let line = format!(
        "{{\"spatialInstances\":{spatial_instances},\"spatialApp\":{spatial_state},\"spatialNodes\":{spatial_nodes},\"spatialGroups\":{spatial_groups},\"spatialRender\":{spatial_render},\"appInput\":{app_input},\"nativeSurfaces\":{surfaces},\"nativeMetadata\":{metadata},\"nativeAuxiliary\":{auxiliary},\"nativeAuxiliaries\":{auxiliaries},\"nativeDenied\":{denied},\"nativeApps\":{native},\"nativeConnections\":{connections},\"deskOpen\":{desk_open},\"deskApp\":{desk_app},\"deskPage\":\"{desk_page}\",\"deskFocus\":{desk_focus},\"focused\":{focused},\"order\":{order:?},\"cameraOrbits\":{orbits:?},\"grabbed\":{grabbed},\"selection\":[{selection}],\"groups\":[{groups}],\"snapGuides\":[{guide_x},{guide_y}],\"pressed\":{pressed},\"hovered\":{hovered},\"depression\":{depression:.5},\"settled\":{settled},\"keyShadows\":{shadows},\"cameraMode\":\"{mode}\",\"cameraTarget\":\"{:?}\",\"cameraTransition\":{},\"cameraFlatten\":{:.5},\"cameraOrbit\":[{:.5},{:.5}],\"cameraZoom\":{:.5},\"windowFocused\":{},\"windows\":[{}],\"points\":{{{}}}}}",
        view.target(),
        view.transitioning(),
        view.flatten(),
        orbit.x,
        orbit.y,
        view.radius(),
        window.focused,
        states.join(","),
        points.join(","),
    );
    if trace.last != line {
        println!("WYNDLET_TRACE {line}");
        io::stdout().flush().expect("acceptance trace output");
        trace.last = line;
    }
}
