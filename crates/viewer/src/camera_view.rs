//! Native perspective/orthographic camera controller. The world stays 3D in
//! both views; camera framing is independent of window poses and dimensions.
use super::{DesktopCamera, Interaction, KeyLight};
use crate::theme::ThemeConfig;
use bevy::{
    camera::ScalingMode, input::mouse::AccumulatedMouseScroll, light::CascadeShadowConfig,
    prelude::*, window::PrimaryWindow,
};
use wyndlet_core::motion::{Progress, smoothstep};

const DEFAULT_RADIUS: f32 = 12.8;
const BASE_FOV: f32 = std::f32::consts::FRAC_PI_4;
// At the end of the dolly/zoom the perspective rays are nearly parallel. A
// bounded finite distance lets us use Bevy's ordinary projections and shadow
// frusta rather than a custom interpolated matrix that PBR shaders may not
// understand. The final switch to native orthographic is exact at z=0 in the
// focal plane; a small residual parallax change elsewhere is intentional.
const DOLLY_FACTOR: f32 = 32.0;
const SHADOW_NEAR: f32 = 0.1;
const SHADOW_FAR: f32 = 32.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CameraMode {
    Perspective,
    Orthographic,
}

impl CameraMode {
    fn index(self) -> usize {
        match self {
            Self::Perspective => 0,
            Self::Orthographic => 1,
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Perspective => Self::Orthographic,
            Self::Orthographic => Self::Perspective,
        }
    }

    fn flatten(self) -> f32 {
        match self {
            Self::Perspective => 0.0,
            Self::Orthographic => 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    // Yaw and pitch, in radians.
    orbit: Vec2,
    flatten: f32,
}

#[derive(Clone, Copy)]
struct Transition {
    start: Sample,
    progress: Progress,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Framing {
    distance: f32,
    fov: f32,
    height: f32,
    orthographic: bool,
}

fn framing(radius: f32, flatten: f32) -> Framing {
    let flatten = flatten.clamp(0.0, 1.0);
    // Interpolate reciprocal camera distance, not distance itself. Perspective
    // distortion therefore fades approximately linearly in the eased sample.
    let reciprocal = 1.0 - flatten * (1.0 - 1.0 / DOLLY_FACTOR);
    let tangent = (BASE_FOV / 2.0).tan();
    Framing {
        distance: radius / reciprocal,
        fov: 2.0 * (tangent * reciprocal).atan(),
        height: 2.0 * radius * tangent,
        orthographic: flatten == 1.0,
    }
}

#[derive(Resource)]
pub(crate) struct View {
    current: Sample,
    target: CameraMode,
    orbits: [Vec2; 2],
    radius: f32,
    transition: Option<Transition>,
}

impl Default for View {
    fn default() -> Self {
        let orbit = Vec2::new(0.0, 0.04);
        Self {
            current: Sample {
                orbit,
                flatten: 0.0,
            },
            target: CameraMode::Perspective,
            // First orthographic view is straight on. Later visits restore
            // that mode's own orbit. Zoom is shared across both modes.
            orbits: [orbit, Vec2::ZERO],
            radius: DEFAULT_RADIUS,
            transition: None,
        }
    }
}

impl View {
    pub(crate) fn target(&self) -> CameraMode {
        self.target
    }

    pub(crate) fn transitioning(&self) -> bool {
        self.transition.is_some()
    }

    pub(crate) fn flatten(&self) -> f32 {
        self.current.flatten
    }

    pub(crate) fn orbit(&self) -> Vec2 {
        self.current.orbit
    }

    pub(crate) fn radius(&self) -> f32 {
        self.radius
    }

    /// Save the intended endpoint, not an intermediate animation frame.
    pub(crate) fn saved_orbits(&self) -> [[f32; 2]; 2] {
        self.orbits.map(|orbit| orbit.to_array())
    }

    pub(crate) fn restored(
        mode: CameraMode,
        orbits: [[f32; 2]; 2],
        radius: f32,
    ) -> Result<Self, &'static str> {
        if !(10.0..=19.0).contains(&radius)
            || orbits.iter().any(|orbit| {
                !(-0.48..=0.48).contains(&orbit[0]) || !(-0.30..=0.30).contains(&orbit[1])
            })
        {
            return Err("invalid camera orbit or zoom");
        }
        let orbits = orbits.map(Vec2::from_array);
        Ok(Self {
            current: Sample {
                orbit: orbits[mode.index()],
                flatten: mode.flatten(),
            },
            target: mode,
            orbits,
            radius,
            transition: None,
        })
    }

    fn destination(&self) -> Sample {
        Sample {
            orbit: self.orbits[self.target.index()],
            flatten: self.target.flatten(),
        }
    }

    fn toggle(&mut self, seconds: f32) {
        self.target = self.target.other();
        let destination = self.destination();
        let progress = Progress::new(seconds);
        // Retarget from the actual intermediate view, not a stale endpoint.
        if progress.finished() || self.current == destination {
            self.current = destination;
            self.transition = None;
        } else {
            self.transition = Some(Transition {
                start: self.current,
                progress,
            });
        }
    }

    fn advance(&mut self, dt: f32) {
        let Some(mut transition) = self.transition else {
            return;
        };
        transition.progress.advance(dt);
        let target = self.destination();
        if transition.progress.finished() {
            self.current = target;
            self.transition = None;
        } else {
            let t = smoothstep(transition.progress.fraction());
            self.current = Sample {
                orbit: transition.start.orbit.lerp(target.orbit, t),
                flatten: transition.start.flatten + (target.flatten - transition.start.flatten) * t,
            };
            self.transition = Some(transition);
        }
    }

    fn rotate(&mut self, delta: Vec2) {
        if self.transitioning() {
            return;
        }
        self.current.orbit =
            (self.current.orbit + delta).clamp(Vec2::new(-0.48, -0.30), Vec2::new(0.48, 0.30));
        self.orbits[self.target.index()] = self.current.orbit;
    }

    fn zoom(&mut self, delta: f32) {
        self.radius = (self.radius + delta).clamp(10.0, 19.0);
    }

    fn framing(&self) -> Framing {
        framing(self.radius, self.current.flatten)
    }

    pub(crate) fn transform(&self) -> Transform {
        let orbit = self.current.orbit;
        let position = Quat::from_euler(EulerRot::YXZ, orbit.x, orbit.y, 0.0)
            * Vec3::new(0.0, 0.0, self.framing().distance);
        Transform::from_translation(position).looking_at(Vec3::ZERO, Vec3::Y)
    }

    pub(crate) fn changed_projection(&self, projection: &Projection) -> Option<Projection> {
        let frame = self.framing();
        if frame.orthographic {
            let reference_height = framing(DEFAULT_RADIUS, 0.0).height;
            let scale = frame.height / reference_height;
            // Bound the depth range around our shallow desktop. The real
            // orthographic camera remains at the end of the dolly, so no
            // camera-position discontinuity accompanies the mode switch.
            let near = (frame.distance - 32.0).max(0.1);
            let far = frame.distance + 32.0;
            if let Projection::Orthographic(current) = projection {
                if current.scale == scale && current.near == near && current.far == far {
                    return None;
                }
            }
            Some(Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::FixedVertical {
                    viewport_height: reference_height,
                },
                scale,
                near,
                far,
                ..OrthographicProjection::default_3d()
            }))
        } else {
            if let Projection::Perspective(current) = projection {
                if current.fov == frame.fov {
                    return None;
                }
            }
            Some(Projection::Perspective(PerspectiveProjection {
                fov: frame.fov,
                ..PerspectiveProjection::default()
            }))
        }
    }

    pub(crate) fn shadow_bounds(&self) -> (f32, f32) {
        // The Studio key light uses one shallow cascade. Moving the camera
        // back must move its depth interval too, or the desk loses shadows.
        // Preserve exactly the prior bounds in ordinary perspective mode.
        let shift = self.framing().distance - self.radius;
        (SHADOW_NEAR + shift, SHADOW_FAR + shift)
    }
}

pub(crate) fn controls(
    keys: Res<ButtonInput<KeyCode>>,
    scroll: Res<AccumulatedMouseScroll>,
    time: Res<Time>,
    interaction: Res<Interaction>,
    desk: Res<crate::keyboard_desk::KeyboardDesk>,
    capture: Res<crate::app_input::Capture>,
    model: Res<crate::Model>,
    spatial: Res<crate::spatial_app::SpatialApp>,
    settings: Res<ThemeConfig>,
    mut view: ResMut<View>,
    mut camera: Query<(&mut Transform, &mut Projection), With<DesktopCamera>>,
    mut cascade: Query<&mut CascadeShadowConfig, With<KeyLight>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut title_state: Local<
        Option<(
            CameraMode,
            bool,
            Option<wyndlet_core::AppId>,
            Option<String>,
        )>,
    >,
) {
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    let title = (view.target(), view.transitioning(), capture.target());
    let label = title.2.map(|id| model.0.title(id));
    if title_state
        .as_ref()
        .is_none_or(|(mode, transitioning, app, old_label)| {
            (*mode, *transitioning, *app) != title || old_label.as_deref() != label
        })
    {
        *title_state = Some((title.0, title.1, title.2, label.map(str::to_owned)));
        let suffix = if title.1 { " (switching)" } else { "" };
        let input = label.map_or_else(
            || "F6 app input".to_owned(),
            |name| format!("APP INPUT: {name} • Esc/F6 release"),
        );
        window.title = format!(
            "Wyndlet | {} | {:?}{} | Drag title • Right-drag rotate • 1–6 restore • R reset • F7 camera • F8 shadows • Shift align • Ctrl+arrows dock • Ctrl+click select • Ctrl+G group • Ctrl+T tile • F1 keyboard desk • {input}",
            settings.name, title.0, suffix
        );
    }
    if !window.focused || desk.blocks_scene() || capture.blocks_shortcuts() {
        return;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        *view = View::default();
    }
    // The pointer handler runs first against the last presented camera. Keep
    // that camera and projection fixed while a drag or click owns input.
    // A mode key pressed during capture is ignored, not queued or replayed.
    if interaction.grab.is_some()
        || interaction.press.held().is_some()
        || interaction.surface_press.is_some()
    {
        return;
    }
    let dt = time.delta_secs().min(0.05);
    if keys.just_pressed(KeyCode::F7) {
        view.toggle(settings.motion.transition_seconds);
    }
    view.advance(dt);
    let axis =
        |positive, negative| (keys.pressed(positive) as i32 - keys.pressed(negative) as i32) as f32;
    // Ctrl+arrow belongs to docking. Focused MediaSlide owns unmodified
    // navigation keys; Alt+arrow explicitly restores camera orbit there.
    let cog_keys = model
        .0
        .focused()
        .is_some_and(|id| model.0.presented(id) && spatial.root_input_enabled(id));
    let alt = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    if !keys.pressed(KeyCode::ControlLeft)
        && !keys.pressed(KeyCode::ControlRight)
        && alt == cog_keys
    {
        view.rotate(
            Vec2::new(
                axis(KeyCode::ArrowRight, KeyCode::ArrowLeft),
                axis(KeyCode::ArrowUp, KeyCode::ArrowDown),
            ) * dt
                * 0.65,
        );
    }
    let wheel = if interaction.spatial_wheel {
        0.
    } else {
        scroll.delta.y.clamp(-5.0, 5.0)
    };
    view.zoom(-wheel * 0.28 - axis(KeyCode::Equal, KeyCode::Minus) * dt * 5.0);
    if let Ok((mut transform, mut projection)) = camera.single_mut() {
        let target = view.transform();
        if *transform != target {
            *transform = target;
        }
        if let Some(target) = view.changed_projection(&projection) {
            *projection = target;
        }
    }
    if let Ok(mut config) = cascade.single_mut() {
        let (near, far) = view.shadow_bounds();
        if config.minimum_distance != near || config.bounds.as_slice() != [far] {
            config.minimum_distance = near;
            config.bounds.clear();
            config.bounds.push(far);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(view: &mut View) {
        for _ in 0..60 {
            view.advance(1.0 / 60.0);
        }
    }

    #[test]
    fn dolly_matches_focal_plane_scale_at_every_step() {
        for radius in [10.0, DEFAULT_RADIUS, 19.0] {
            for i in 0..=100 {
                let frame = framing(radius, i as f32 / 100.0);
                assert!(
                    (2.0 * frame.distance * (frame.fov / 2.0).tan() - frame.height).abs() < 1e-4
                );
                assert!(frame.distance <= 19.0 * DOLLY_FACTOR);
                assert!(frame.fov > 0.0);
                assert_eq!(frame.orthographic, i == 100);
            }
        }
    }

    #[test]
    fn native_projection_preserves_focal_scale_and_orthographic_depth_invariance() {
        let mut view = View::default();
        let mut perspective = Projection::default();
        perspective.update(1440.0, 900.0);
        let p = perspective.get_clip_from_view();
        let focal = p.project_point3(Vec3::new(2.0, 1.0, -DEFAULT_RADIUS));
        view.toggle(0.0);
        let mut orthographic = view.changed_projection(&perspective).expect("mode switch");
        orthographic.update(1440.0, 900.0);
        assert!(!orthographic.is_perspective());
        let o = orthographic.get_clip_from_view();
        let distance = view.framing().distance;
        let at_focal = o.project_point3(Vec3::new(2.0, 1.0, -distance));
        let nearer = o.project_point3(Vec3::new(2.0, 1.0, -distance + 4.0));
        assert!((focal.truncate() - at_focal.truncate()).length() < 1e-5);
        assert!((nearer.truncate() - at_focal.truncate()).length() < 1e-5);
        assert!(nearer.z > at_focal.z);
        assert!(view.changed_projection(&orthographic).is_none());
    }

    #[test]
    fn mode_switch_remembers_independent_orbit_and_shared_zoom() {
        let mut view = View::default();
        view.rotate(Vec2::new(0.2, -0.1));
        let perspective = view.orbit();
        view.toggle(0.28);
        finish(&mut view);
        assert_eq!(view.target(), CameraMode::Orthographic);
        assert_eq!(view.orbit(), Vec2::ZERO);
        assert!(view.framing().orthographic);
        view.rotate(Vec2::new(-0.1, 0.15));
        let orthographic = view.orbit();
        view.zoom(-1.0);
        let radius = view.radius();
        view.toggle(0.28);
        finish(&mut view);
        assert_eq!(view.orbit(), perspective);
        assert_eq!(view.radius(), radius);
        view.toggle(0.28);
        finish(&mut view);
        assert_eq!(view.orbit(), orthographic);
        assert_eq!(view.radius(), radius);
    }

    #[test]
    fn interrupted_switch_starts_at_current_frame_and_returns_to_original() {
        let mut view = View::default();
        let original = view.current;
        view.toggle(0.28);
        view.advance(0.04);
        let intermediate = view.current;
        assert_ne!(intermediate, original);
        view.toggle(0.28);
        assert_eq!(view.current, intermediate);
        finish(&mut view);
        assert_eq!(view.current, original);
        assert!(!view.transitioning());
    }

    #[test]
    fn quiet_theme_switches_immediately_and_reset_is_perspective() {
        let mut view = View::default();
        view.toggle(0.0);
        assert_eq!(view.flatten(), 1.0);
        assert!(!view.transitioning());
        let reset = View::default();
        assert_eq!(reset.target(), CameraMode::Perspective);
        assert_eq!(reset.flatten(), 0.0);
    }

    #[test]
    fn shifted_shadow_interval_keeps_desktop_at_same_relative_depth() {
        let mut view = View::default();
        let initial = view.shadow_bounds();
        let radius = view.radius();
        assert_eq!(initial, (SHADOW_NEAR, SHADOW_FAR));
        view.toggle(0.0);
        let (near, far) = view.shadow_bounds();
        let shift = view.framing().distance - radius;
        assert!((near - shift - initial.0).abs() < 1e-4);
        assert!((far - shift - initial.1).abs() < 1e-4);
    }
}
