//! Bounded local selection, group membership and desk arrangements.
//! Membership is independent of focus, visibility and renderer resources.
use crate::spatial::Bounds;
use crate::{APP_COUNT, AppId, Desktop, Mode, Pose, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::{MAX_SCALE, MIN_HEIGHT_SCALE, MIN_WIDTH_SCALE};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WindowSet(u16);

impl WindowSet {
    pub const fn one(id: AppId) -> Self {
        Self(1 << id.index())
    }

    pub fn contains(self, id: AppId) -> bool {
        self.0 & Self::one(id).0 != 0
    }

    pub fn insert(&mut self, id: AppId) {
        self.0 |= Self::one(id).0;
    }

    pub fn without(self, id: AppId) -> Self {
        Self(self.0 & !Self::one(id).0)
    }

    pub fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn iter(self) -> impl Iterator<Item = AppId> {
        AppId::ALL.into_iter().filter(move |&id| self.contains(id))
    }

    pub fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub fn from_filter(mut eligible: impl FnMut(AppId) -> bool) -> Self {
        let mut result = Self::default();
        for id in AppId::ALL {
            if eligible(id) {
                result.insert(id);
            }
        }
        result
    }
}

/// A capture-time snapshot. Translation always starts from these poses,
/// never from previously clamped output or a changing group membership.
#[derive(Debug, Clone, Copy)]
pub struct MoveSet {
    origins: [Option<Pose>; APP_COUNT],
}

impl MoveSet {
    pub fn single(id: AppId, pose: Pose) -> Self {
        let mut origins = [None; APP_COUNT];
        origins[id.index()] = Some(pose.constrained());
        Self { origins }
    }

    pub fn members(self) -> WindowSet {
        WindowSet::from_filter(|id| self.origins[id.index()].is_some())
    }

    /// Intersect the permissible displacement of every member. Independent
    /// clamping would deform the group when one window reaches a limit.
    fn bounded_delta(self, x: f32, y: f32) -> Option<(f32, f32)> {
        if !x.is_finite() || !y.is_finite() || self.members().is_empty() {
            return None;
        }
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
        );
        for pose in self.origins.into_iter().flatten() {
            min_x = min_x.max(-5.0 - pose.x);
            max_x = max_x.min(5.0 - pose.x);
            min_y = min_y.max(-3.0 - pose.y);
            max_y = max_y.min(3.2 - pose.y);
        }
        Some((x.clamp(min_x, max_x), y.clamp(min_y, max_y)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrangement {
    Tile,
    Cascade,
}

fn rectangle_pose(left: f32, right: f32, bottom: f32, top: f32) -> Pose {
    let w = ((right - left) / WINDOW_WIDTH).clamp(MIN_WIDTH_SCALE, MAX_SCALE);
    let h = ((top - bottom) / WINDOW_HEIGHT).clamp(MIN_HEIGHT_SCALE, MAX_SCALE);
    // Pose is anchored at the original-size top-left, not the resized centre.
    let actual_left = (left + right - WINDOW_WIDTH * w) / 2.0;
    let actual_top = (bottom + top + WINDOW_HEIGHT * h) / 2.0;
    Pose {
        x: actual_left + WINDOW_WIDTH / 2.0,
        y: actual_top - WINDOW_HEIGHT / 2.0,
        width_scale: w,
        height_scale: h,
        ..Pose::default()
    }
    .constrained()
}

fn arrangement_pose(kind: Arrangement, i: usize, count: usize) -> Pose {
    let desk = Bounds::DESK;
    match kind {
        Arrangement::Tile => {
            let columns = if count > 1 { 2 } else { 1 };
            let rows = count.div_ceil(columns);
            let gap = 0.24;
            let width = (desk.right - desk.left - gap * (columns + 1) as f32) / columns as f32;
            let height = (desk.top - desk.bottom - gap * (rows + 1) as f32) / rows as f32;
            let left = desk.left + gap + (i % columns) as f32 * (width + gap);
            let top = desk.top - gap - (i / columns) as f32 * (height + gap);
            rectangle_pose(left, left + width, top - height, top)
        }
        Arrangement::Cascade => {
            let offset = i as f32 - (count - 1) as f32 / 2.0;
            Pose {
                x: (desk.left + desk.right) / 2.0 + offset * 0.65,
                y: (desk.top + desk.bottom) / 2.0 - offset * 0.38,
                ..Pose::default()
            }
            .constrained()
        }
    }
}

impl Desktop {
    pub fn selectable(&self, id: AppId) -> bool {
        self.presented(id) && self.window(id).mode == Mode::Normal
    }

    pub fn selection(&self) -> WindowSet {
        self.selection
            .intersection(WindowSet::from_filter(|id| self.selectable(id)))
    }

    pub(crate) fn prune_selection(&mut self) {
        self.selection = self.selection();
    }

    pub fn clear_selection(&mut self) {
        self.selection = WindowSet::default();
    }

    pub fn select_all(&mut self, allowed: WindowSet) {
        self.selection = WindowSet::from_filter(|id| self.selectable(id)).intersection(allowed);
    }

    pub fn toggle_selection(&mut self, id: AppId) {
        self.prune_selection();
        if self.selectable(id) {
            self.selection.0 ^= WindowSet::one(id).0;
        }
    }

    pub fn select_single(&mut self, id: AppId) {
        self.selection = WindowSet::from_filter(|app| app == id && self.selectable(app));
    }

    /// A normal click on an already selected member preserves the selection.
    /// A click on an unselected linked member recalls that member's group.
    pub fn select_for_move(&mut self, id: AppId, allowed: WindowSet) {
        self.prune_selection();
        if !self.selectable(id) || !allowed.contains(id) {
            return;
        }
        if !self.selection.contains(id) {
            let group = self.group_members(id);
            self.selection = if group.is_empty() {
                WindowSet::one(id)
            } else {
                group
            };
        }
        self.selection = self.selection().intersection(allowed);
    }

    pub fn group_members(&self, id: AppId) -> WindowSet {
        self.groups[id.index()]
    }

    /// Disband every old group touched by the selection, including its
    /// unselected members. This keeps membership symmetric and disjoint.
    pub fn ungroup_selection(&mut self) {
        let selected = self.selection();
        for group in &mut self.groups {
            if !group.intersection(selected).is_empty() {
                *group = WindowSet::default();
            }
        }
    }

    pub fn group_selection(&mut self) {
        let selected = self.selection();
        if selected.len() < 2 {
            return;
        }
        self.ungroup_selection();
        for id in selected.iter() {
            self.groups[id.index()] = selected;
        }
    }

    pub fn capture_move(&self, leader: AppId, allowed: WindowSet) -> MoveSet {
        let selected = self.selection().intersection(allowed);
        if !selected.contains(leader) {
            return MoveSet::single(leader, self.window(leader).pose);
        }
        let mut origins = [None; APP_COUNT];
        for id in selected.iter() {
            origins[id.index()] = Some(self.window(id).pose);
        }
        MoveSet { origins }
    }

    pub fn translate_group(&mut self, capture: MoveSet, dx: f32, dy: f32) {
        // Do not partially apply a stale capture if any member changed mode.
        if capture.members().iter().any(|id| !self.selectable(id)) {
            return;
        }
        if let Some((dx, dy)) = capture.bounded_delta(dx, dy) {
            for id in capture.members().iter() {
                if let Some(pose) = capture.origins[id.index()] {
                    self.set_pose(
                        id,
                        Pose {
                            x: pose.x + dx,
                            y: pose.y + dy,
                            ..pose
                        },
                    );
                }
            }
        }
    }

    pub fn can_arrange_selection(&self, kind: Arrangement, allowed: WindowSet) -> bool {
        let selected = self.selection();
        if selected.is_empty() || selected.intersection(allowed) != selected {
            return false;
        }
        // Reject the whole transaction when any window would violate its
        // size contract, or the grid cannot fit the minimum-sized shells.
        if kind == Arrangement::Tile && selected.len() > 6 {
            return false;
        }
        self.order
            .into_iter()
            .filter(|&id| selected.contains(id))
            .enumerate()
            .all(|(i, id)| {
                self.size_limits(id)
                    .accepts(arrangement_pose(kind, i, selected.len()))
            })
    }

    pub fn arrange_selection(&mut self, kind: Arrangement, allowed: WindowSet) {
        if !self.can_arrange_selection(kind, allowed) {
            return;
        }
        let selected = self.selection();
        // Back-to-front order makes cascaded title bars deterministic.
        let order = self.order;
        for (i, id) in order
            .into_iter()
            .filter(|&id| selected.contains(id))
            .enumerate()
        {
            self.set_pose(id, arrangement_pose(kind, i, selected.len()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;

    fn all() -> WindowSet {
        WindowSet::from_filter(|_| true)
    }

    fn pair(d: &mut Desktop) {
        d.toggle_selection(AppId::Terminal);
        d.toggle_selection(AppId::Files);
    }

    #[test]
    fn membership_is_disjoint_and_recalls_after_selection_clear() {
        let mut d = Desktop::default();
        pair(&mut d);
        let pair = d.selection();
        d.group_selection();
        d.clear_selection();
        d.select_for_move(AppId::Files, all());
        assert_eq!(d.selection(), pair);
        d.toggle_selection(AppId::Monitor);
        d.toggle_selection(AppId::Terminal);
        d.group_selection();
        assert!(d.group_members(AppId::Terminal).is_empty());
        assert_eq!(
            d.group_members(AppId::Files),
            d.group_members(AppId::Monitor)
        );
        d.select_single(AppId::Monitor);
        d.ungroup_selection();
        assert!(
            AppId::ALL
                .into_iter()
                .all(|id| d.group_members(id).is_empty())
        );
    }

    #[test]
    fn hidden_members_are_not_selected_or_moved() {
        let mut d = Desktop::default();
        pair(&mut d);
        d.group_selection();
        let original = d.window(AppId::Files).pose;
        d.dispatch(AppId::Files, Action::Minimise);
        assert!(!d.selection().contains(AppId::Files));
        let capture = d.capture_move(AppId::Terminal, all());
        assert_eq!(capture.members().len(), 1);
        d.translate_group(capture, 0.5, 0.0);
        assert_eq!(d.window(AppId::Files).pose, original);
        d.dispatch(AppId::Files, Action::Restore);
        assert!(!d.selection().contains(AppId::Files));
        assert_eq!(d.group_members(AppId::Files).len(), 2);
    }

    #[test]
    fn translation_clamps_rigidly_and_never_accumulates_error() {
        let mut d = Desktop::default();
        pair(&mut d);
        let a = d.window(AppId::Terminal).pose;
        let b = d.window(AppId::Files).pose;
        let untouched = d.window(AppId::Monitor);
        let capture = d.capture_move(AppId::Terminal, all());
        d.translate_group(capture, 99.0, 99.0);
        let moved_a = d.window(AppId::Terminal).pose;
        let moved_b = d.window(AppId::Files).pose;
        assert!((moved_b.x - moved_a.x - (b.x - a.x)).abs() < 1e-5);
        assert!((moved_b.y - moved_a.y - (b.y - a.y)).abs() < 1e-5);
        assert_eq!(moved_b.x, 5.0);
        assert_eq!(moved_a.yaw, a.yaw);
        assert_eq!(d.window(AppId::Monitor), untouched);
        d.translate_group(capture, 0.0, 0.0);
        assert_eq!(d.window(AppId::Terminal).pose, a);
        assert_eq!(d.window(AppId::Files).pose, b);
    }

    #[test]
    fn stale_capture_cannot_partially_move_group() {
        let mut d = Desktop::default();
        pair(&mut d);
        let capture = d.capture_move(AppId::Files, all());
        let before = d.window(AppId::Terminal);
        d.dispatch(AppId::Files, Action::Close);
        d.translate_group(capture, 1.0, 1.0);
        assert_eq!(d.window(AppId::Terminal), before);
    }

    #[test]
    fn tile_fits_every_selection_size_and_never_overlaps() {
        for count in 1..=6 {
            let mut d = Desktop::default();
            for id in AppId::NATIVE {
                d.dispatch(id, Action::Restore);
            }
            let selected = WindowSet::from_filter(|id| id.index() < count);
            d.select_all(selected);
            d.arrange_selection(Arrangement::Tile, all());
            let bounds: Vec<_> = selected
                .iter()
                .map(|id| Bounds::for_pose(d.window(id).pose))
                .collect();
            for (i, a) in bounds.iter().enumerate() {
                assert!(a.left >= Bounds::DESK.left && a.right <= Bounds::DESK.right);
                assert!(a.bottom >= Bounds::DESK.bottom && a.top <= Bounds::DESK.top);
                for b in &bounds[i + 1..] {
                    assert!(
                        a.right < b.left
                            || b.right < a.left
                            || a.top < b.bottom
                            || b.top < a.bottom
                    );
                }
            }
        }
    }

    #[test]
    fn over_capacity_tile_is_atomic_and_auxiliary_members_fit_in_bitset() {
        let mut d = Desktop::default();
        for id in AppId::NATIVE {
            d.dispatch(id, Action::Restore);
        }
        for id in AppId::AUXILIARY {
            assert!(d.open_auxiliary(id));
        }
        d.select_all(all());
        assert_eq!(d.selection().len(), APP_COUNT);
        assert!(d.selection().contains(AppId::Auxiliary4));
        let before = d.snapshot();
        d.arrange_selection(Arrangement::Tile, all());
        assert_eq!(d.snapshot(), before);
        d.arrange_selection(Arrangement::Cascade, all());
        assert_ne!(d.snapshot(), before);
    }

    #[test]
    fn arrangement_preserves_unselected_and_hidden_windows() {
        let mut d = Desktop::default();
        pair(&mut d);
        let before = d.window(AppId::Monitor);
        d.arrange_selection(Arrangement::Cascade, all());
        assert_ne!(d.window(AppId::Files).pose, d.window(AppId::Terminal).pose);
        assert_eq!(d.window(AppId::Monitor), before);
        d.dispatch(AppId::Files, Action::Minimise);
        let hidden = d.window(AppId::Files);
        d.select_all(all());
        d.arrange_selection(Arrangement::Tile, all());
        assert_eq!(d.window(AppId::Files), hidden);
    }
}
