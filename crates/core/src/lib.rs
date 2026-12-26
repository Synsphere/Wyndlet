//! Pure desktop policy and hit-testing. No renderer or platform dependencies.

pub mod groups;
pub mod motion;
pub mod nine_slice;
pub mod snapshot;
pub mod spatial;

use groups::WindowSet;
use spatial::DockSlot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppId {
    Terminal,
    Files,
    Monitor,
    Notes,
    Xeyes,
    Minesweeper,
    Auxiliary1,
    Auxiliary2,
    Auxiliary3,
    Auxiliary4,
}

pub const APP_COUNT: usize = 10;

impl AppId {
    pub const STATIC: [Self; 4] = [Self::Terminal, Self::Files, Self::Monitor, Self::Notes];
    pub const NATIVE: [Self; 2] = [Self::Xeyes, Self::Minesweeper];
    pub const ALL: [Self; APP_COUNT] = [
        Self::Terminal,
        Self::Files,
        Self::Monitor,
        Self::Notes,
        Self::Xeyes,
        Self::Minesweeper,
        Self::Auxiliary1,
        Self::Auxiliary2,
        Self::Auxiliary3,
        Self::Auxiliary4,
    ];

    pub const AUXILIARY: [Self; 4] = [
        Self::Auxiliary1,
        Self::Auxiliary2,
        Self::Auxiliary3,
        Self::Auxiliary4,
    ];
    pub const fn is_auxiliary(self) -> bool {
        self.index() >= 6
    }
    pub const fn is_native(self) -> bool {
        self.index() >= 4
    }
    pub const fn index(self) -> usize {
        match self {
            Self::Terminal => 0,
            Self::Files => 1,
            Self::Monitor => 2,
            Self::Notes => 3,
            Self::Xeyes => 4,
            Self::Minesweeper => 5,
            Self::Auxiliary1 => 6,
            Self::Auxiliary2 => 7,
            Self::Auxiliary3 => 8,
            Self::Auxiliary4 => 9,
        }
    }
    pub const fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Files => "Files",
            Self::Monitor => "Monitor",
            Self::Notes => "Notes",
            Self::Xeyes => "Xeyes",
            Self::Minesweeper => "Minesweeper",
            Self::Auxiliary1 => "Surface 1",
            Self::Auxiliary2 => "Surface 2",
            Self::Auxiliary3 => "Surface 3",
            Self::Auxiliary4 => "Surface 4",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Maximised,
    Minimised,
    Closed,
}
impl Mode {
    pub fn visible(self) -> bool {
        matches!(self, Self::Normal | Self::Maximised)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub x: f32,
    pub y: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub width_scale: f32,
    pub height_scale: f32,
}
// World-space dimensions of the original demo window. Resizing changes the
// physical shell, never the application's original pixel dimensions.
pub const WINDOW_WIDTH: f32 = 4.48;
pub const WINDOW_HEIGHT: f32 = 2.92;
pub const MIN_WIDTH_SCALE: f32 = 0.75;
pub const MIN_HEIGHT_SCALE: f32 = 0.55;
pub const MAX_SCALE: f32 = 1.55;
const SURFACE_ASPECT: f32 = 960.0 / 560.0;

/// Application-declared limits for the *normal* physical shell. The desktop's
/// separate maximised presentation is deliberately exempt. Percent units keep
/// the protocol and layout model independent of a renderer or pixel density.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeLimits([u8; 4]);
impl Default for SizeLimits {
    fn default() -> Self {
        Self([75, 155, 55, 155])
    }
}
impl SizeLimits {
    pub fn new(values: [u8; 4]) -> Option<Self> {
        let [min_w, max_w, min_h, max_h] = values;
        (min_w >= 75
            && max_w <= 155
            && min_w <= max_w
            && min_h >= 55
            && max_h <= 155
            && min_h <= max_h)
            .then_some(Self(values))
    }
    pub fn percentages(self) -> [u8; 4] {
        self.0
    }
    fn scales(self) -> [f32; 4] {
        self.0.map(|p| f32::from(p) / 100.0)
    }
    pub fn constrain(self, pose: Pose) -> Pose {
        let mut pose = pose.constrained();
        let [min_w, max_w, min_h, max_h] = self.scales();
        pose.width_scale = pose.width_scale.clamp(min_w, max_w);
        pose.height_scale = pose.height_scale.clamp(min_h, max_h);
        pose
    }
    pub fn accepts(self, pose: Pose) -> bool {
        self.constrain(pose) == pose
    }
}

impl Pose {
    pub fn constrained(mut self) -> Self {
        if ![
            self.x,
            self.y,
            self.yaw,
            self.pitch,
            self.width_scale,
            self.height_scale,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Self::default();
        }
        self.x = self.x.clamp(-5.0, 5.0);
        self.y = self.y.clamp(-3.0, 3.2);
        self.yaw = self.yaw.clamp(-0.95, 0.95);
        self.pitch = self.pitch.clamp(-0.65, 0.65);
        self.width_scale = self.width_scale.clamp(MIN_WIDTH_SCALE, MAX_SCALE);
        self.height_scale = self.height_scale.clamp(MIN_HEIGHT_SCALE, MAX_SCALE);
        self
    }

    /// Resize from the original grab pose, using displacement in the window's
    /// own right/down axes. Aspect lock preserves the starting shell ratio,
    /// including when either axis reaches its size limit.
    pub fn resized(self, right: f32, down: f32, lock_aspect: bool) -> Self {
        self.resized_with_limits(right, down, lock_aspect, SizeLimits::default())
    }

    pub fn resized_with_limits(
        self,
        right: f32,
        down: f32,
        lock_aspect: bool,
        limits: SizeLimits,
    ) -> Self {
        let mut pose = limits.constrain(self);
        let [min_w, max_w, min_h, max_h] = limits.scales();
        if !right.is_finite() || !down.is_finite() {
            return pose;
        }
        let w = pose.width_scale;
        let h = pose.height_scale;
        let dx = right / WINDOW_WIDTH;
        let dy = down / WINDOW_HEIGHT;
        if lock_aspect {
            let x_change = dx / w;
            let y_change = dy / h;
            let change = if x_change.abs() >= y_change.abs() {
                x_change
            } else {
                y_change
            };
            let min = (min_w / w).max(min_h / h);
            let max = (max_w / w).min(max_h / h);
            let factor = (1.0 + change).clamp(min, max);
            pose.width_scale = w * factor;
            pose.height_scale = h * factor;
        } else {
            pose.width_scale = (w + dx).clamp(min_w, max_w);
            pose.height_scale = (h + dy).clamp(min_h, max_h);
        }
        pose
    }
}
impl Default for Pose {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            width_scale: 1.0,
            height_scale: 1.0,
        }
    }
}

/// Local shell geometry, anchored at the default-size top-left corner in
/// normal mode. Maximised presentation has a separate, centred layout.
/// Chrome dimensions are constant; content is fitted without stretching.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowLayout {
    pub width: f32,
    pub height: f32,
    pub center_x: f32,
    pub center_y: f32,
    pub screen_width: f32,
    pub screen_height: f32,
    pub content_width: f32,
    pub content_height: f32,
}
impl WindowLayout {
    fn new(pose: Pose, centred: bool) -> Self {
        let width = WINDOW_WIDTH * pose.width_scale;
        let height = WINDOW_HEIGHT * pose.height_scale;
        let screen_width = width - 0.23;
        let screen_height = height - 0.44;
        let content_width = screen_width.min(screen_height * SURFACE_ASPECT);
        Self {
            width,
            height,
            center_x: if centred {
                0.0
            } else {
                (width - WINDOW_WIDTH) / 2.0
            },
            center_y: if centred {
                0.0
            } else {
                (WINDOW_HEIGHT - height) / 2.0
            },
            screen_width,
            screen_height,
            content_width,
            content_height: content_width / SURFACE_ASPECT,
        }
    }

    pub fn left(self) -> f32 {
        self.center_x - self.width / 2.0
    }
    pub fn right(self) -> f32 {
        self.center_x + self.width / 2.0
    }
    pub fn top(self) -> f32 {
        self.center_y + self.height / 2.0
    }
    pub fn bottom(self) -> f32 {
        self.center_y - self.height / 2.0
    }
    pub fn title_y(self) -> f32 {
        self.top() - 0.20
    }
    pub fn screen_y(self) -> f32 {
        self.center_y - 0.17
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowState {
    pub mode: Mode,
    pub pose: Pose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Focus,
    Restore,
    ToggleMaximise,
    Minimise,
    Close,
}

#[derive(Debug, Clone)]
pub struct Desktop {
    windows: [WindowState; APP_COUNT],
    /// Back to front. A fixed-size order prevents unbounded depth accumulation.
    order: [AppId; APP_COUNT],
    focused: Option<AppId>,
    // A docked window retains its original floating pose across slot changes.
    docking: [Option<(DockSlot, Pose)>; APP_COUNT],
    selection: WindowSet,
    groups: [WindowSet; APP_COUNT],
    // Connection-local policy; never durable layout data.
    titles: [Option<String>; APP_COUNT],
    limits: [SizeLimits; APP_COUNT],
}
impl Default for Desktop {
    fn default() -> Self {
        let windows = std::array::from_fn(|i| WindowState {
            mode: if i < 4 { Mode::Normal } else { Mode::Closed },
            pose: Pose {
                x: if i % 2 == 0 { -2.48 } else { 2.48 },
                y: if i >= 4 {
                    0.4
                } else if i < 2 {
                    1.65
                } else {
                    -1.42
                },
                yaw: if i % 2 == 0 { 0.12 } else { -0.12 },
                pitch: if i < 2 { -0.045 } else { 0.045 },
                width_scale: 1.0,
                height_scale: 1.0,
            },
        });
        Self {
            windows,
            order: [
                AppId::Auxiliary1,
                AppId::Auxiliary2,
                AppId::Auxiliary3,
                AppId::Auxiliary4,
                AppId::Xeyes,
                AppId::Minesweeper,
                AppId::Terminal,
                AppId::Files,
                AppId::Monitor,
                AppId::Notes,
            ],
            focused: Some(AppId::Notes),
            docking: [None; APP_COUNT],
            selection: WindowSet::default(),
            groups: [WindowSet::default(); APP_COUNT],
            titles: std::array::from_fn(|_| None),
            limits: [SizeLimits::default(); APP_COUNT],
        }
    }
}
impl Desktop {
    /// New sessions start with the process-backed apps. The old four-window
    /// default remains a stable synthetic regression fixture.
    pub fn native_demo() -> Self {
        let mut desktop = Self::default();
        for id in AppId::STATIC {
            desktop.dispatch(id, Action::Close);
        }
        for id in AppId::NATIVE {
            desktop.dispatch(id, Action::Restore);
        }
        desktop
    }

    pub fn window(&self, id: AppId) -> WindowState {
        self.windows[id.index()]
    }
    pub fn title(&self, id: AppId) -> &str {
        self.titles[id.index()].as_deref().unwrap_or(id.title())
    }
    pub fn size_limits(&self, id: AppId) -> SizeLimits {
        self.limits[id.index()]
    }
    pub fn set_window_metadata(&mut self, id: AppId, title: String, limits: SizeLimits) {
        let index = id.index();
        self.titles[index] = Some(title);
        self.limits[index] = limits;
        let pose = limits.constrain(self.windows[index].pose);
        if let Some((slot, original)) = self.docking[index] {
            self.docking[index] = limits
                .accepts(slot.pose())
                .then_some((slot, limits.constrain(original)));
        }
        self.windows[index].pose = pose;
    }
    pub fn clear_window_metadata(&mut self, id: AppId) {
        self.titles[id.index()] = None;
        self.limits[id.index()] = SizeLimits::default();
    }
    pub fn focused(&self) -> Option<AppId> {
        self.focused
    }
    pub fn depth(&self, id: AppId) -> f32 {
        let rank = self
            .order
            .iter()
            .copied()
            .filter(|&entry| self.window(entry).mode.visible())
            .position(|entry| entry == id)
            .unwrap_or(0);
        let count = self
            .order
            .iter()
            .filter(|&&entry| self.window(entry).mode.visible())
            .count();
        let step = if count > 7 {
            0.96 / (count - 1) as f32
        } else {
            0.16
        };
        rank as f32 * step
    }
    pub fn displayed_pose(&self, id: AppId) -> Pose {
        let state = self.window(id);
        if state.mode == Mode::Maximised {
            Pose {
                x: 0.0,
                y: 0.20,
                width_scale: 1.65,
                height_scale: 1.65,
                ..Pose::default()
            }
        } else {
            state.pose
        }
    }
    pub fn layout(&self, id: AppId) -> WindowLayout {
        WindowLayout::new(
            self.displayed_pose(id),
            self.window(id).mode == Mode::Maximised,
        )
    }
    pub fn displayed_depth(&self, id: AppId) -> f32 {
        if self.window(id).mode == Mode::Maximised {
            1.15
        } else {
            self.depth(id)
        }
    }
    pub fn presented(&self, id: AppId) -> bool {
        let maximised = AppId::ALL
            .into_iter()
            .find(|&candidate| self.window(candidate).mode == Mode::Maximised);
        self.window(id).mode.visible() && maximised.is_none_or(|owner| owner == id)
    }
    pub fn set_pose(&mut self, id: AppId, pose: Pose) {
        if self.window(id).mode == Mode::Normal {
            let pose = self.size_limits(id).constrain(pose);
            if self.windows[id.index()].pose != pose {
                self.windows[id.index()].pose = pose;
                self.docking[id.index()] = None;
            }
        }
    }
    /// Dock only a normal, visible window. Repeating the same slot restores
    /// the saved floating pose. Changing slots never overwrites that pose.
    pub fn dock(&mut self, id: AppId, slot: DockSlot) {
        if self.window(id).mode != Mode::Normal || !self.presented(id) {
            return;
        }
        if self.docked_slot(id) == Some(slot) {
            self.undock(id);
            return;
        }
        if !self.size_limits(id).accepts(slot.pose()) {
            return;
        }
        let original = self.docking[id.index()].map_or(self.window(id).pose, |(_, pose)| pose);
        self.docking[id.index()] = Some((slot, original));
        self.windows[id.index()].pose = slot.pose();
        self.focus(id);
    }

    pub fn undock(&mut self, id: AppId) {
        if self.window(id).mode == Mode::Normal && self.presented(id) {
            if let Some((_, original)) = self.docking[id.index()].take() {
                self.windows[id.index()].pose = self.size_limits(id).constrain(original);
            }
        }
    }

    pub fn docked_slot(&self, id: AppId) -> Option<DockSlot> {
        self.docking[id.index()].map(|(slot, _)| slot)
    }

    fn focus(&mut self, id: AppId) {
        if !self.window(id).mode.visible() {
            return;
        }
        // Selecting another app restores an existing maximised app.
        for other in AppId::ALL {
            if other != id && self.window(other).mode == Mode::Maximised {
                self.windows[other.index()].mode = Mode::Normal;
            }
        }
        if let Some(i) = self.order.iter().position(|&v| v == id) {
            self.order[i..].rotate_left(1);
        }
        self.focused = Some(id);
        self.prune_selection();
    }
    fn choose_focus(&mut self) {
        self.focused = self
            .order
            .iter()
            .rev()
            .copied()
            .find(|&id| self.window(id).mode.visible());
    }
    /// A supervisor-owned, previously unbound shell. The owner is tracked in
    /// the viewer's process registry, not inferred from the shell index.
    pub fn open_auxiliary(&mut self, id: AppId) -> bool {
        if !id.is_auxiliary() || self.window(id).mode != Mode::Closed {
            return false;
        }
        let offset = (id.index() - 6) as f32;
        self.windows[id.index()] = WindowState {
            mode: Mode::Normal,
            pose: Pose {
                x: -0.85 + offset * 0.55,
                y: 1.65 - offset * 0.40,
                ..Pose::default()
            },
        };
        self.focus(id);
        true
    }

    /// Retire a transient shell, including its docking and group membership.
    pub fn close_auxiliary(&mut self, id: AppId) {
        if !id.is_auxiliary() {
            return;
        }
        self.clear_window_metadata(id);
        self.windows[id.index()] = Desktop::default().window(id);
        self.docking[id.index()] = None;
        for (index, group) in self.groups.iter_mut().enumerate() {
            if group.contains(id) {
                let rest = group.without(id);
                *group = if index != id.index() && rest.len() >= 2 {
                    rest
                } else {
                    WindowSet::default()
                };
            }
        }
        if let Some(index) = self.order.iter().position(|&entry| entry == id) {
            self.order[..=index].rotate_right(1);
        }
        if self.focused == Some(id) {
            self.choose_focus();
        }
        self.prune_selection();
    }

    pub fn close_all_auxiliary(&mut self) {
        for id in AppId::AUXILIARY.into_iter().rev() {
            self.close_auxiliary(id);
        }
    }

    pub fn dispatch(&mut self, id: AppId, action: Action) {
        if id.is_auxiliary() {
            if action == Action::Close {
                self.close_auxiliary(id);
                return;
            }
            if self.window(id).mode == Mode::Closed {
                return;
            }
        }
        match action {
            Action::Focus => self.focus(id),
            Action::Restore => {
                if !self.window(id).mode.visible() {
                    self.windows[id.index()].mode = Mode::Normal;
                }
                self.focus(id);
            }
            Action::ToggleMaximise => {
                if self.window(id).mode == Mode::Maximised {
                    self.windows[id.index()].mode = Mode::Normal;
                } else if self.window(id).mode == Mode::Normal {
                    self.focus(id);
                    self.windows[id.index()].mode = Mode::Maximised;
                }
            }
            Action::Minimise | Action::Close => {
                if self.window(id).mode.visible()
                    || (action == Action::Close && self.window(id).mode == Mode::Minimised)
                {
                    self.windows[id.index()].mode = if action == Action::Minimise {
                        Mode::Minimised
                    } else {
                        Mode::Closed
                    };
                    if self.focused == Some(id) {
                        self.choose_focus();
                    }
                }
            }
        }
        self.prune_selection();
    }
    pub fn cycle_focus(&mut self) {
        self.cycle_focus_direction(false);
    }

    /// Cycle the stable app order, skipping hidden/closed windows in either direction.
    pub fn cycle_focus_direction(&mut self, backward: bool) {
        let start = self
            .focused
            .map_or(if backward { 0 } else { APP_COUNT - 1 }, AppId::index);
        for step in 1..=APP_COUNT {
            let index = if backward {
                (start + APP_COUNT - step) % APP_COUNT
            } else {
                (start + step) % APP_COUNT
            };
            let id = AppId::ALL[index];
            if self.window(id).mode.visible() {
                self.focus(id);
                break;
            }
        }
    }
}

/// Ray against local box [-half,+half]. Do not normalise a transformed direction:
/// its parameter is still distance along the original world-space ray.
pub fn ray_box(origin: [f32; 3], direction: [f32; 3], half: [f32; 3]) -> Option<f32> {
    if direction.iter().all(|v| v.abs() < 1e-8) {
        return None;
    }
    let (mut near, mut far) = (0.0_f32, f32::INFINITY);
    for axis in 0..3 {
        let (o, d, h) = (origin[axis], direction[axis], half[axis]);
        if !o.is_finite() || !d.is_finite() || !h.is_finite() || h <= 0.0 {
            return None;
        }
        if d.abs() < 1e-8 {
            if o.abs() > h {
                return None;
            }
        } else {
            let a = (-h - o) / d;
            let b = (h - o) / d;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if far < near {
                return None;
            }
        }
    }
    near.is_finite().then_some(near)
}

/// Convert local screen-plane coordinates to original pixels (top-left origin).
/// Reserved for the future interactive surface backend.
pub fn surface_pixel(local_x: f32, local_y: f32, width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || !local_x.is_finite() || !local_y.is_finite() {
        return None;
    }
    let (u, v) = (local_x + 0.5, 0.5 - local_y);
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    Some(((u * width as f32) as u32, (v * height as f32) as u32))
        .map(|(x, y)| (x.min(width - 1), y.min(height - 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_focus_skips_hidden_windows_and_wraps() {
        let mut d = Desktop::default();
        d.dispatch(AppId::Monitor, Action::Minimise);
        d.cycle_focus_direction(true);
        assert_eq!(d.focused(), Some(AppId::Files));
        d.cycle_focus_direction(true);
        assert_eq!(d.focused(), Some(AppId::Terminal));
        d.cycle_focus_direction(true);
        assert_eq!(d.focused(), Some(AppId::Notes));
        d.cycle_focus();
        assert_eq!(d.focused(), Some(AppId::Terminal));
    }

    #[test]
    fn docking_restores_original_and_survives_visibility_changes() {
        let mut d = Desktop::default();
        let app = AppId::Notes;
        let original = d.window(app).pose;
        d.dock(app, DockSlot::Left);
        assert_eq!(d.docked_slot(app), Some(DockSlot::Left));
        d.dock(app, DockSlot::Right);
        d.dispatch(app, Action::Minimise);
        d.dispatch(app, Action::Restore);
        d.dispatch(app, Action::ToggleMaximise);
        d.dispatch(app, Action::ToggleMaximise);
        assert_eq!(d.window(app).pose, DockSlot::Right.pose());
        d.dock(app, DockSlot::Right);
        assert_eq!(d.window(app).pose, original);
        assert_eq!(d.docked_slot(app), None);
    }

    #[test]
    fn manual_manipulation_clears_docking_but_click_does_not() {
        let mut d = Desktop::default();
        let app = AppId::Notes;
        let other = d.window(AppId::Terminal);
        d.dock(app, DockSlot::Left);
        let pose = d.window(app).pose;
        d.set_pose(app, pose);
        assert_eq!(d.docked_slot(app), Some(DockSlot::Left));
        d.set_pose(
            app,
            Pose {
                x: pose.x + 0.2,
                ..pose
            },
        );
        assert_eq!(d.docked_slot(app), None);
        d.undock(app);
        assert_eq!(d.window(app).pose.x, pose.x + 0.2);
        assert_eq!(d.window(AppId::Terminal), other);
    }

    #[test]
    fn native_demo_has_two_distinct_visible_applications() {
        let mut desktop = Desktop::native_demo();
        assert!(
            AppId::STATIC
                .into_iter()
                .all(|id| desktop.window(id).mode == Mode::Closed)
        );
        assert!(AppId::NATIVE.into_iter().all(|id| desktop.presented(id)));
        assert_eq!(desktop.focused(), Some(AppId::Minesweeper));
        desktop.cycle_focus();
        assert_eq!(desktop.focused(), Some(AppId::Xeyes));
        let snapshot = desktop.snapshot();
        assert_eq!(
            Desktop::from_snapshot(snapshot.clone()).unwrap().snapshot(),
            snapshot
        );
    }

    #[test]
    fn minimise_close_and_reopen_preserve_layout() {
        let mut desktop = Desktop::default();
        let id = AppId::Terminal;
        let pose = Pose {
            x: 1.2,
            yaw: 0.4,
            ..Pose::default()
        };
        desktop.set_pose(id, pose);
        desktop.dispatch(id, Action::Minimise);
        assert!(!desktop.presented(id));
        desktop.dispatch(id, Action::Restore);
        assert_eq!(desktop.window(id).pose, pose);
        assert_eq!(desktop.focused(), Some(id));
        desktop.dispatch(id, Action::Close);
        assert_eq!(desktop.window(id).mode, Mode::Closed);
        desktop.dispatch(id, Action::Restore);
        assert_eq!(desktop.window(id).mode, Mode::Normal);
    }
    #[test]
    fn maximise_preserves_normal_pose_and_switch_restores() {
        let mut d = Desktop::default();
        let id = AppId::Files;
        let original = d.window(id).pose;
        d.dispatch(id, Action::ToggleMaximise);
        assert_eq!(d.window(id).mode, Mode::Maximised);
        assert!(d.presented(id));
        assert!(!d.presented(AppId::Notes));
        d.set_pose(id, Pose::default());
        d.dispatch(AppId::Notes, Action::Restore);
        assert_eq!(d.window(id).mode, Mode::Normal);
        assert_eq!(d.window(id).pose, original);
        assert!(d.presented(id));
        d.dispatch(id, Action::ToggleMaximise);
        d.dispatch(id, Action::ToggleMaximise);
        assert_eq!(d.displayed_pose(id), original);
    }
    #[test]
    fn focus_depth_is_bounded_and_hidden_windows_cannot_focus() {
        let mut d = Desktop::default();
        for _ in 0..100 {
            for id in AppId::ALL {
                d.dispatch(id, Action::Focus);
            }
        }
        assert_eq!(d.focused(), Some(AppId::Notes));
        assert!(d.depth(AppId::Notes) > d.depth(AppId::Files));
        assert!(d.depth(AppId::Notes) < 0.5);
        d.dispatch(AppId::Notes, Action::Minimise);
        d.dispatch(AppId::Notes, Action::Focus);
        assert_ne!(d.focused(), Some(AppId::Notes));
        for id in AppId::ALL {
            d.dispatch(id, Action::Close);
        }
        assert_eq!(d.focused(), None);
    }
    #[test]
    fn transformed_rays_keep_the_distance_parameter() {
        assert_eq!(
            ray_box([0.0, 0.0, 3.0], [0.0, 0.0, -1.0], [0.5; 3]),
            Some(2.5)
        );
        assert_eq!(
            ray_box([0.0, 0.0, 6.0], [0.0, 0.0, -2.0], [1.0; 3]),
            Some(2.5)
        );
        assert_eq!(ray_box([2.0, 0.0, 3.0], [0.0, 0.0, -1.0], [0.5; 3]), None);
        assert_eq!(ray_box([0.0; 3], [0.0; 3], [0.5; 3]), None);
        assert_eq!(ray_box([0.0, 0.0, 3.0], [0.0, 0.0, 1.0], [0.5; 3]), None);
    }
    #[test]
    fn mapping_and_pose_are_bounded() {
        assert_eq!(surface_pixel(-0.5, 0.5, 960, 560), Some((0, 0)));
        assert_eq!(surface_pixel(0.5, -0.5, 960, 560), Some((959, 559)));
        assert_eq!(surface_pixel(0.0, 0.0, 960, 560), Some((480, 280)));
        assert_eq!(surface_pixel(0.51, 0.0, 960, 560), None);
        assert_eq!(
            Pose {
                width_scale: 99.0,
                ..Pose::default()
            }
            .constrained()
            .width_scale,
            1.55
        );
        assert_eq!(
            Pose {
                yaw: f32::NAN,
                ..Pose::default()
            }
            .constrained(),
            Pose::default()
        );
    }
    #[test]
    fn independent_resize_and_anchor() {
        let mut desktop = Desktop::default();
        let id = AppId::Terminal;
        let initial = desktop.window(id).pose;
        let original = desktop.layout(id);
        let wider = initial.resized(WINDOW_WIDTH * 0.2, 0.0, false);
        assert_eq!(wider.height_scale, initial.height_scale);
        assert!((wider.width_scale - 1.2).abs() < 1e-6);
        desktop.set_pose(id, wider);
        let layout = desktop.layout(id);
        assert!((layout.left() - original.left()).abs() < 1e-6);
        assert!((layout.top() - original.top()).abs() < 1e-6);
        assert!((layout.height - original.height).abs() < 1e-6);
        assert!(layout.width > original.width);
        let taller = wider.resized(0.0, WINDOW_HEIGHT * 0.2, false);
        desktop.set_pose(id, taller);
        let layout = desktop.layout(id);
        assert!((layout.left() - original.left()).abs() < 1e-6);
        assert!((layout.top() - original.top()).abs() < 1e-6);
        assert!(layout.height > original.height);
        assert_eq!(taller.width_scale, wider.width_scale);
        assert_eq!(taller.x, initial.x);
        assert_eq!(taller.y, initial.y);
    }

    #[test]
    fn aspect_lock_preserves_non_square_ratio_at_limits() {
        let initial = Pose {
            width_scale: 1.25,
            height_scale: 0.8,
            ..Pose::default()
        };
        for (dx, dy) in [(1.0, 0.0), (0.0, -1.0), (100.0, 100.0), (-100.0, -100.0)] {
            let resized = initial.resized(dx, dy, true);
            assert!((resized.width_scale / resized.height_scale - 1.25 / 0.8).abs() < 1e-5);
            assert!(resized.width_scale >= MIN_WIDTH_SCALE - 1e-6);
            assert!(resized.height_scale >= MIN_HEIGHT_SCALE - 1e-6);
            assert!(resized.width_scale <= MAX_SCALE + 1e-6);
            assert!(resized.height_scale <= MAX_SCALE + 1e-6);
        }
        assert_eq!(initial.resized(f32::NAN, 1.0, false), initial);
    }

    #[test]
    fn content_letterboxes_and_maximise_restores_independent_size() {
        let mut desktop = Desktop::default();
        let id = AppId::Monitor;
        for (width_scale, height_scale) in [(0.75, 1.55), (1.55, 0.55), (1.0, 1.0)] {
            let pose = Pose {
                width_scale,
                height_scale,
                ..Pose::default()
            };
            desktop.set_pose(id, pose);
            let layout = desktop.layout(id);
            assert!(layout.content_width <= layout.screen_width + 1e-6);
            assert!(layout.content_height <= layout.screen_height + 1e-6);
            assert!((layout.content_width / layout.content_height - SURFACE_ASPECT).abs() < 1e-6);
            assert!(
                layout.screen_y() + layout.screen_height / 2.0 <= layout.title_y() - 0.18 + 1e-6
            );
            desktop.dispatch(id, Action::ToggleMaximise);
            let maximised = desktop.layout(id);
            assert_eq!((maximised.center_x, maximised.center_y), (0.0, 0.0));
            desktop.dispatch(id, Action::ToggleMaximise);
            assert_eq!(desktop.layout(id), layout);
            desktop.dispatch(id, Action::Minimise);
            desktop.dispatch(id, Action::Restore);
            assert_eq!(desktop.window(id).pose, pose);
        }
    }
}

#[cfg(test)]
mod auxiliary_tests {
    use super::*;
    #[test]
    fn auxiliary_shells_are_independent_and_cannot_self_restore() {
        let mut model = Desktop::native_demo();
        let first = AppId::Auxiliary1;
        let second = AppId::Auxiliary2;
        model.dispatch(first, Action::Restore);
        assert_eq!(model.window(first).mode, Mode::Closed);
        assert!(model.open_auxiliary(first));
        assert!(model.open_auxiliary(second));
        assert!(!model.open_auxiliary(first));
        assert!(!model.open_auxiliary(AppId::Minesweeper));
        model.toggle_selection(first);
        model.toggle_selection(second);
        model.group_selection();
        model.dock(first, DockSlot::Left);
        model.dispatch(first, Action::Minimise);
        model.close_auxiliary(first);
        assert_eq!(model.window(first).mode, Mode::Closed);
        assert_eq!(model.window(second).mode, Mode::Normal);
        assert!(model.group_members(second).is_empty());
        assert_eq!(model.docked_slot(first), None);
        model.dispatch(first, Action::Restore);
        assert_eq!(model.window(first).mode, Mode::Closed);
        assert!(model.open_auxiliary(first));
        model.close_all_auxiliary();
        assert!(
            AppId::AUXILIARY
                .into_iter()
                .all(|id| model.window(id).mode == Mode::Closed)
        );
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    #[test]
    fn normal_geometry_respects_policy_and_aspect_lock() {
        let mut desktop = Desktop::native_demo();
        let id = AppId::Auxiliary1;
        assert!(desktop.open_auxiliary(id));
        let limits = SizeLimits::new([90, 135, 80, 130]).unwrap();
        desktop.set_window_metadata(id, "Mine Help".into(), limits);
        assert_eq!(desktop.title(id), "Mine Help");
        let pose = desktop.window(id).pose;
        let max = pose.resized_with_limits(100., 100., true, limits);
        assert!((max.width_scale - 1.3).abs() < 1e-6);
        assert!((max.height_scale - max.width_scale).abs() < 1e-6);
        desktop.set_pose(
            id,
            Pose {
                width_scale: 1.55,
                height_scale: 0.55,
                ..pose
            },
        );
        assert_eq!(desktop.window(id).pose.width_scale, 1.35);
        assert_eq!(desktop.window(id).pose.height_scale, 0.80);
        let before = desktop.window(id).pose;
        desktop.set_window_metadata(
            id,
            "Fixed".into(),
            SizeLimits::new([135, 135, 80, 80]).unwrap(),
        );
        desktop.dock(id, DockSlot::Left);
        assert_eq!(desktop.docked_slot(id), None);
        assert_eq!(desktop.window(id).pose, before);
        desktop.select_single(id);
        let all = WindowSet::from_filter(|_| true);
        assert!(!desktop.can_arrange_selection(groups::Arrangement::Tile, all));
        desktop.arrange_selection(groups::Arrangement::Tile, all);
        assert_eq!(desktop.window(id).pose, before);
        desktop.close_auxiliary(id);
        assert_eq!(desktop.title(id), id.title());
        assert_eq!(desktop.size_limits(id), SizeLimits::default());
    }
}
