//! Visual presentation is transient. Desktop remains the authoritative model.
use super::{Hit, Interaction, Model, Part, pose_transform};
use crate::theme::{MotionSettings, ThemeConfig};
use bevy::prelude::*;
use wyndlet_core::{
    APP_COUNT, AppId, Desktop, Mode, WindowLayout,
    motion::{Progress, approach, smoothstep},
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Sample {
    pub transform: Transform,
    pub layout: WindowLayout,
}

impl Sample {
    fn target(model: &Desktop, app: AppId) -> Self {
        let mut transform = pose_transform(model, app);
        if !model.presented(app) {
            // Collapse into the corresponding physical dock button. The model
            // retains the full normal layout and pose, even after closing.
            transform = Transform::from_xyz(super::dock_x(app), -3.43 + super::dock_y(app), 1.68)
                .with_scale(Vec3::splat(0.12));
        }
        Self {
            transform,
            layout: model.layout(app),
        }
    }

    fn interpolate(self, target: Self, t: f32) -> Self {
        if t <= 0.0 {
            return self;
        }
        if t >= 1.0 {
            return target;
        }
        let a = self.layout;
        let b = target.layout;
        let lerp = |x: f32, y: f32| x + (y - x) * t;
        // Each layout field is interpolated independently. Both endpoint
        // content rectangles have the same aspect and fit the available area,
        // so their interpolated rectangles also fit without distortion.
        Self {
            transform: Transform {
                translation: self
                    .transform
                    .translation
                    .lerp(target.transform.translation, t),
                rotation: self.transform.rotation.slerp(target.transform.rotation, t),
                scale: self.transform.scale.lerp(target.transform.scale, t),
            },
            layout: WindowLayout {
                width: lerp(a.width, b.width),
                height: lerp(a.height, b.height),
                center_x: lerp(a.center_x, b.center_x),
                center_y: lerp(a.center_y, b.center_y),
                screen_width: lerp(a.screen_width, b.screen_width),
                screen_height: lerp(a.screen_height, b.screen_height),
                content_width: lerp(a.content_width, b.content_width),
                content_height: lerp(a.content_height, b.content_height),
            },
        }
    }
}

#[derive(Clone, Copy)]
struct Transition {
    start: Sample,
    progress: Progress,
}

pub(crate) struct VisualWindow {
    pub current: Sample,
    target: Sample,
    mode: Mode,
    presented: bool,
    transition: Option<Transition>,
}

impl VisualWindow {
    fn new(model: &Desktop, app: AppId) -> Self {
        let target = Sample::target(model, app);
        Self {
            current: target,
            target,
            mode: model.window(app).mode,
            presented: model.presented(app),
            transition: None,
        }
    }

    pub fn animating(&self) -> bool {
        self.transition.is_some()
    }

    pub fn drawn(&self) -> bool {
        self.presented || self.animating()
    }

    pub fn interactive(&self) -> bool {
        self.presented && !self.animating()
    }

    fn update(&mut self, model: &Desktop, app: AppId, delta: f32, motion: &MotionSettings) {
        let target = Sample::target(model, app);
        let mode = model.window(app).mode;
        let presented = model.presented(app);
        let changed_mode = self.mode != mode || self.presented != presented;
        // Retarget from the currently displayed sample on interrupted motion.
        // Direct manipulation of settled normal windows remains immediate.
        if changed_mode || (self.animating() && target != self.target) {
            self.transition = if (self.drawn() || presented) && self.current != target {
                Some(Transition {
                    start: self.current,
                    progress: Progress::new(motion.transition_seconds),
                })
            } else {
                None
            };
        }
        self.mode = mode;
        self.presented = presented;
        self.target = target;
        if let Some(mut transition) = self.transition {
            transition.progress.advance(delta);
            self.current = transition
                .start
                .interpolate(target, smoothstep(transition.progress.fraction()));
            if transition.progress.finished() {
                self.current = target;
                self.transition = None;
            } else {
                self.transition = Some(transition);
            }
        } else {
            self.current = target;
        }
    }
}

#[derive(Resource)]
pub(crate) struct Presentation([VisualWindow; APP_COUNT]);

impl Default for Presentation {
    fn default() -> Self {
        Self::new(&Desktop::default())
    }
}

impl Presentation {
    pub fn new(model: &Desktop) -> Self {
        Self(std::array::from_fn(|i| {
            VisualWindow::new(model, AppId::ALL[i])
        }))
    }

    pub fn window(&self, app: AppId) -> &VisualWindow {
        &self.0[app.index()]
    }

    fn advance(&mut self, model: &Desktop, delta: f32, motion: &MotionSettings) {
        for app in AppId::ALL {
            self.0[app.index()].update(model, app, delta, motion);
        }
    }
}

pub(crate) fn animate_windows(
    model: Res<Model>,
    time: Res<Time>,
    settings: Res<ThemeConfig>,
    mut view: ResMut<Presentation>,
) {
    view.advance(&model.0, time.delta_secs(), &settings.motion);
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ButtonFeedback {
    pub hover: f32,
    pub press: f32,
}

impl ButtonFeedback {
    pub fn offset(self, motion: &MotionSettings) -> f32 {
        // Small physical displacement along the local front-face normal.
        self.hover * motion.hover_distance - self.press * motion.press_distance
    }
}

#[derive(Resource, Default)]
pub(crate) struct Feedback([[ButtonFeedback; 5]; APP_COUNT]);

impl Feedback {
    pub fn get(&self, hit: Hit) -> ButtonFeedback {
        hit.part
            .control_slot()
            .map_or(ButtonFeedback::default(), |slot| {
                self.0[hit.app.index()][slot]
            })
    }
}

pub(crate) fn animate_controls(
    interaction: Res<Interaction>,
    time: Res<Time>,
    settings: Res<ThemeConfig>,
    mut feedback: ResMut<Feedback>,
) {
    let delta = time.delta_secs();
    for app in AppId::ALL {
        for part in [
            Part::Minimise,
            Part::Maximise,
            Part::Close,
            Part::Resize,
            Part::Dock,
        ] {
            let hit = Hit { app, part };
            let over = interaction.hovered == Some(hit);
            let pressed = interaction.press.held() == Some(hit) && over;
            let state = &mut feedback.0[app.index()][part.control_slot().expect("control")];
            state.hover = approach(
                state.hover,
                if over { 1.0 } else { 0.0 },
                delta,
                settings.motion.hover_seconds,
            );
            state.press = approach(
                state.press,
                if pressed { 1.0 } else { 0.0 },
                delta,
                settings.motion.press_seconds,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wyndlet_core::{Action, Pose};

    fn finish(visual: &mut Presentation, model: &Desktop) {
        for _ in 0..30 {
            visual.advance(model, 1.0 / 60.0, &MotionSettings::default());
        }
    }

    #[test]
    fn minimise_and_restore_preserve_layout_and_gate_input() {
        let mut model = Desktop::default();
        let app = AppId::Terminal;
        let mut view = Presentation::new(&model);
        let original = model.window(app).pose;
        model.dispatch(app, Action::Minimise);
        view.advance(&model, 0.02, &MotionSettings::default());
        assert!(view.window(app).drawn());
        assert!(view.window(app).animating());
        assert!(!view.window(app).interactive());
        assert!(view.window(app).current.transform.scale.x < 1.0);
        finish(&mut view, &model);
        assert!(!view.window(app).drawn());
        model.dispatch(app, Action::Restore);
        view.advance(&model, 0.02, &MotionSettings::default());
        assert!(view.window(app).drawn());
        assert!(!view.window(app).interactive());
        finish(&mut view, &model);
        assert!(view.window(app).interactive());
        assert_eq!(view.window(app).current.layout, model.layout(app));
        assert_eq!(model.window(app).pose, original);
    }

    #[test]
    fn interrupted_animation_continues_from_displayed_pose() {
        let mut model = Desktop::default();
        let app = AppId::Terminal;
        let mut view = Presentation::new(&model);
        model.dispatch(app, Action::Minimise);
        view.advance(&model, 0.05, &MotionSettings::default());
        let intermediate = view.window(app).current;
        model.dispatch(app, Action::Restore);
        view.advance(&model, 0.0, &MotionSettings::default());
        assert!(view.window(app).current == intermediate);
        finish(&mut view, &model);
        assert!(view.window(app).interactive());
        assert_eq!(
            view.window(app).current.transform,
            pose_transform(&model, app)
        );
    }

    #[test]
    fn zero_duration_transitions_settle_in_one_update() {
        let mut model = Desktop::default();
        let mut view = Presentation::new(&model);
        let app = AppId::Terminal;
        let motion = MotionSettings {
            transition_seconds: 0.0,
            ..Default::default()
        };
        model.dispatch(app, Action::Minimise);
        view.advance(&model, 0.0, &motion);
        assert!(!view.window(app).drawn());
        assert!(!view.window(app).animating());
        model.dispatch(app, Action::Restore);
        view.advance(&model, 0.0, &motion);
        assert!(view.window(app).interactive());
    }

    #[test]
    fn normal_drag_and_resize_do_not_lag() {
        let mut model = Desktop::default();
        let app = AppId::Notes;
        let mut view = Presentation::new(&model);
        model.set_pose(
            app,
            Pose {
                x: 2.0,
                width_scale: 1.4,
                ..Pose::default()
            },
        );
        view.advance(&model, 0.0, &MotionSettings::default());
        assert!(view.window(app).interactive());
        assert_eq!(view.window(app).current.layout, model.layout(app));
        assert_eq!(
            view.window(app).current.transform,
            pose_transform(&model, app)
        );
    }

    #[test]
    fn maximise_animates_geometry_and_suppresses_peers() {
        let mut model = Desktop::default();
        let app = AppId::Terminal;
        let mut view = Presentation::new(&model);
        let initial_width = model.layout(app).width;
        model.dispatch(app, Action::ToggleMaximise);
        view.advance(&model, 0.05, &MotionSettings::default());
        let layout = view.window(app).current.layout;
        assert!(initial_width < layout.width && layout.width < model.layout(app).width);
        assert!((layout.content_width / layout.content_height - 960.0 / 560.0).abs() < 1e-5);
        assert!(!view.window(AppId::Files).interactive());
        finish(&mut view, &model);
        assert!(view.window(app).interactive());
        assert!(!view.window(AppId::Files).drawn());
    }
}
