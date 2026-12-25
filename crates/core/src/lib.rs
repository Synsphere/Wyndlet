//! Pure desktop policy and hit-testing. No renderer or platform dependencies.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppId {
    Terminal,
    Files,
    Monitor,
    Notes,
}

impl AppId {
    pub const ALL: [Self; 4] = [Self::Terminal, Self::Files, Self::Monitor, Self::Notes];
    pub const fn index(self) -> usize {
        match self {
            Self::Terminal => 0,
            Self::Files => 1,
            Self::Monitor => 2,
            Self::Notes => 3,
        }
    }
    pub const fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Files => "Files",
            Self::Monitor => "Monitor",
            Self::Notes => "Notes",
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
    pub scale: f32,
}
impl Pose {
    pub fn constrained(mut self) -> Self {
        if ![self.x, self.y, self.yaw, self.pitch, self.scale]
            .iter()
            .all(|v| v.is_finite())
        {
            return Self::default();
        }
        self.x = self.x.clamp(-5.0, 5.0);
        self.y = self.y.clamp(-3.0, 3.2);
        self.yaw = self.yaw.clamp(-0.95, 0.95);
        self.pitch = self.pitch.clamp(-0.65, 0.65);
        self.scale = self.scale.clamp(0.55, 1.55);
        self
    }
}
impl Default for Pose {
    fn default() -> Self {
        Self { x: 0.0, y: 0.0, yaw: 0.0, pitch: 0.0, scale: 1.0 }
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
    windows: [WindowState; 4],
    /// Back to front. A fixed-size order prevents unbounded depth accumulation.
    order: [AppId; 4],
    focused: Option<AppId>,
}
impl Default for Desktop {
    fn default() -> Self {
        let windows = std::array::from_fn(|i| WindowState {
            mode: Mode::Normal,
            pose: Pose {
                x: if i % 2 == 0 { -2.48 } else { 2.48 },
                y: if i < 2 { 1.65 } else { -1.42 },
                yaw: if i % 2 == 0 { 0.12 } else { -0.12 },
                pitch: if i < 2 { -0.045 } else { 0.045 },
                scale: 1.0,
            },
        });
        Self { windows, order: AppId::ALL, focused: Some(AppId::Notes) }
    }
}
impl Desktop {
    pub fn window(&self, id: AppId) -> WindowState {
        self.windows[id.index()]
    }
    pub fn focused(&self) -> Option<AppId> {
        self.focused
    }
    pub fn depth(&self, id: AppId) -> f32 {
        let rank = self.order.iter().position(|&entry| entry == id).unwrap_or(0);
        rank as f32 * 0.16
    }
    pub fn displayed_pose(&self, id: AppId) -> Pose {
        let state = self.window(id);
        if state.mode == Mode::Maximised {
            Pose { x: 0.0, y: 0.20, scale: 1.65, ..Pose::default() }
        } else {
            state.pose
        }
    }
    pub fn displayed_depth(&self, id: AppId) -> f32 {
        if self.window(id).mode == Mode::Maximised { 1.15 } else { self.depth(id) }
    }
    pub fn presented(&self, id: AppId) -> bool {
        let maximised = AppId::ALL.into_iter().find(|&candidate| {
            self.window(candidate).mode == Mode::Maximised
        });
        self.window(id).mode.visible() && maximised.is_none_or(|owner| owner == id)
    }
    pub fn set_pose(&mut self, id: AppId, pose: Pose) {
        if self.window(id).mode == Mode::Normal {
            self.windows[id.index()].pose = pose.constrained();
        }
    }
    fn focus(&mut self, id: AppId) {
        if !self.window(id).mode.visible() { return; }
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
    }
    fn choose_focus(&mut self) {
        self.focused = self.order.iter().rev().copied().find(|&id| self.window(id).mode.visible());
    }
    pub fn dispatch(&mut self, id: AppId, action: Action) {
        match action {
            Action::Focus => self.focus(id),
            Action::Restore => {
                if !self.window(id).mode.visible() { self.windows[id.index()].mode = Mode::Normal; }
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
                if self.window(id).mode.visible() {
                    self.windows[id.index()].mode = if action == Action::Minimise {
                        Mode::Minimised
                    } else {
                        Mode::Closed
                    };
                    if self.focused == Some(id) { self.choose_focus(); }
                }
            }
        }
    }
    pub fn cycle_focus(&mut self) {
        let start = self.focused.map_or(3, AppId::index);
        for step in 1..=4 {
            let id = AppId::ALL[(start + step) % 4];
            if self.window(id).mode.visible() { self.focus(id); break; }
        }
    }
}

/// Ray against local box [-half,+half]. Do not normalise a transformed direction:
/// its parameter is still distance along the original world-space ray.
pub fn ray_box(origin: [f32; 3], direction: [f32; 3], half: [f32; 3]) -> Option<f32> {
    if direction.iter().all(|v| v.abs() < 1e-8) { return None; }
    let (mut near, mut far) = (0.0_f32, f32::INFINITY);
    for axis in 0..3 {
        let (o, d, h) = (origin[axis], direction[axis], half[axis]);
        if !o.is_finite() || !d.is_finite() || !h.is_finite() || h <= 0.0 { return None; }
        if d.abs() < 1e-8 {
            if o.abs() > h { return None; }
        } else {
            let a = (-h - o) / d;
            let b = (h - o) / d;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if far < near { return None; }
        }
    }
    near.is_finite().then_some(near)
}

/// Convert local screen-plane coordinates to original pixels (top-left origin).
/// Reserved for the future interactive surface backend.
pub fn surface_pixel(local_x: f32, local_y: f32, width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || !local_x.is_finite() || !local_y.is_finite() { return None; }
    let (u, v) = (local_x + 0.5, 0.5 - local_y);
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) { return None; }
    Some(((u * width as f32) as u32, (v * height as f32) as u32))
        .map(|(x,y)| (x.min(width - 1), y.min(height - 1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn minimise_close_and_reopen_preserve_layout() {
        let mut desktop = Desktop::default();
        let id = AppId::Terminal;
        let pose = Pose { x: 1.2, yaw: 0.4, ..Pose::default() };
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
            for id in AppId::ALL { d.dispatch(id, Action::Focus); }
        }
        assert_eq!(d.focused(), Some(AppId::Notes));
        assert!(d.depth(AppId::Notes) > d.depth(AppId::Files));
        assert!(d.depth(AppId::Notes) < 0.5);
        d.dispatch(AppId::Notes, Action::Minimise);
        d.dispatch(AppId::Notes, Action::Focus);
        assert_ne!(d.focused(), Some(AppId::Notes));
        for id in AppId::ALL { d.dispatch(id, Action::Close); }
        assert_eq!(d.focused(), None);
    }
    #[test]
    fn transformed_rays_keep_the_distance_parameter() {
        assert_eq!(ray_box([0.0,0.0,3.0], [0.0,0.0,-1.0], [0.5;3]), Some(2.5));
        assert_eq!(ray_box([0.0,0.0,6.0], [0.0,0.0,-2.0], [1.0;3]), Some(2.5));
        assert_eq!(ray_box([2.0,0.0,3.0], [0.0,0.0,-1.0], [0.5;3]), None);
        assert_eq!(ray_box([0.0;3], [0.0;3], [0.5;3]), None);
        assert_eq!(ray_box([0.0,0.0,3.0], [0.0,0.0,1.0], [0.5;3]), None);
    }
    #[test]
    fn mapping_and_pose_are_bounded() {
        assert_eq!(surface_pixel(-0.5, 0.5, 960, 560), Some((0,0)));
        assert_eq!(surface_pixel(0.5,-0.5,960,560), Some((959,559)));
        assert_eq!(surface_pixel(0.0,0.0,960,560), Some((480,280)));
        assert_eq!(surface_pixel(0.51,0.0,960,560), None);
        assert_eq!(Pose { scale: 99.0, ..Pose::default() }.constrained().scale, 1.55);
        assert_eq!(Pose { yaw: f32::NAN, ..Pose::default() }.constrained(), Pose::default());
    }
}
