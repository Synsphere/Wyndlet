//! Opt-in observation of the actual desktop model and projected mesh centres.
//! The smoke runner drives the normal OS input path, not synthetic model calls.
//! This mode grants no input privileges and changes no desktop behaviour.
use super::{DesktopCamera, Hit, Interaction, Model, Part};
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
    windows: Query<&Window, With<PrimaryWindow>>,
    camera: Query<(&Camera, &GlobalTransform), With<DesktopCamera>>,
    hits: Query<(&Hit, &GlobalTransform)>,
) {
    if !trace.enabled {
        return;
    }
    let Ok(window) = windows.single() else { return };
    let Ok((camera, transform)) = camera.single() else {
        return;
    };
    let mut states = Vec::new();
    let mut points = Vec::new();
    for id in AppId::ALL {
        let state = model.0.window(id);
        let pose = state.pose;
        states.push(format!(
            "{{\"id\":{},\"mode\":\"{:?}\",\"presented\":{},\"pose\":[{:.5},{:.5},{:.5},{:.5},{:.5},{:.5}]}}",
            id.index(), state.mode, model.0.presented(id), pose.x, pose.y, pose.yaw, pose.pitch, pose.width_scale, pose.height_scale,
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
            if part != Part::Dock && !model.0.presented(id) {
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
    if points.is_empty() {
        return;
    }
    let focused = model.0.focused().map_or(-1, |id| id.index() as i32);
    let grabbed = interaction.grab.map_or(-1, |grab| grab.app.index() as i32);
    let line = format!(
        "{{\"focused\":{focused},\"grabbed\":{grabbed},\"windowFocused\":{},\"windows\":[{}],\"points\":{{{}}}}}",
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
