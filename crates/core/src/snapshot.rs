//! Renderer-independent, validated desktop snapshots. No file or JSON dependency.
use crate::{
    APP_COUNT, AppId, Desktop, Mode, Pose, WindowState, groups::WindowSet, spatial::DockSlot,
};

#[derive(Debug, Clone, PartialEq)]
pub struct DesktopSnapshot {
    pub windows: [WindowState; APP_COUNT],
    pub order: [AppId; APP_COUNT],
    pub focused: Option<AppId>,
    pub docking: [Option<(DockSlot, Pose)>; APP_COUNT],
    pub groups: [WindowSet; APP_COUNT],
}

impl Desktop {
    pub fn snapshot(&self) -> DesktopSnapshot {
        DesktopSnapshot {
            windows: self.windows,
            order: self.order,
            focused: self.focused,
            docking: self.docking,
            groups: self.groups,
        }
    }

    /// Reject the entire snapshot rather than partially restoring corrupt state.
    /// Selection and pointer capture are deliberately not session state.
    pub fn from_snapshot(snapshot: DesktopSnapshot) -> Result<Self, &'static str> {
        let mut seen = WindowSet::default();
        for id in snapshot.order {
            if seen.contains(id) {
                return Err("window order is not a permutation");
            }
            seen.insert(id);
        }
        if snapshot
            .windows
            .iter()
            .any(|w| w.pose != w.pose.constrained())
        {
            return Err("invalid window pose");
        }
        let maximised =
            WindowSet::from_filter(|id| snapshot.windows[id.index()].mode == Mode::Maximised);
        let expected_focus = snapshot
            .order
            .iter()
            .rev()
            .copied()
            .find(|id| snapshot.windows[id.index()].mode.visible());
        if maximised.len() > 1
            || snapshot.focused != expected_focus
            || (!maximised.is_empty() && !snapshot.focused.is_some_and(|id| maximised.contains(id)))
        {
            return Err("inconsistent focus or maximised state");
        }
        for id in AppId::ALL {
            if let Some((slot, floating)) = snapshot.docking[id.index()] {
                if floating != floating.constrained()
                    || snapshot.windows[id.index()].pose != slot.pose()
                {
                    return Err("inconsistent docking state");
                }
            }
            let group = snapshot.groups[id.index()];
            if !group.is_empty()
                && (group.len() < 2
                    || !group.contains(id)
                    || group
                        .iter()
                        .any(|other| snapshot.groups[other.index()] != group))
            {
                return Err("inconsistent window group");
            }
        }
        Ok(Self {
            windows: snapshot.windows,
            order: snapshot.order,
            focused: snapshot.focused,
            docking: snapshot.docking,
            selection: WindowSet::default(),
            groups: snapshot.groups,
            titles: std::array::from_fn(|_| None),
            limits: [crate::SizeLimits::default(); APP_COUNT],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;

    #[test]
    fn round_trip_retains_modes_order_groups_and_floating_pose() {
        let mut desktop = Desktop::default();
        let terminal = AppId::Terminal;
        let files = AppId::Files;
        let original = desktop.window(terminal).pose;
        desktop.toggle_selection(terminal);
        desktop.toggle_selection(files);
        desktop.group_selection();
        desktop.dock(terminal, DockSlot::Left);
        desktop.dispatch(files, Action::Minimise);
        desktop.dispatch(AppId::Notes, Action::Close);
        desktop.dispatch(terminal, Action::ToggleMaximise);
        let snapshot = desktop.snapshot();
        let mut restored = Desktop::from_snapshot(snapshot.clone()).unwrap();
        assert_eq!(restored.snapshot(), snapshot);
        assert!(restored.selection().is_empty());
        restored.dispatch(terminal, Action::ToggleMaximise);
        restored.undock(terminal);
        assert_eq!(restored.window(terminal).pose, original);
        assert!(restored.group_members(terminal).contains(files));
    }

    #[test]
    fn rejects_bad_order_focus_and_pose() {
        let baseline = Desktop::default().snapshot();
        let mut bad = baseline.clone();
        bad.order[0] = bad.order[1];
        assert!(Desktop::from_snapshot(bad).is_err());
        let mut bad = baseline.clone();
        bad.focused = None;
        assert!(Desktop::from_snapshot(bad).is_err());
        let mut bad = baseline;
        bad.windows[0].pose.x = f32::NAN;
        assert!(Desktop::from_snapshot(bad).is_err());
    }

    #[test]
    fn rejects_asymmetric_groups_invalid_docking_and_two_maximised() {
        let baseline = Desktop::default().snapshot();
        let mut bad = baseline.clone();
        bad.groups[0] = WindowSet::from_filter(|id| id.index() < 2);
        assert!(Desktop::from_snapshot(bad).is_err());
        let mut bad = baseline.clone();
        bad.docking[0] = Some((DockSlot::Right, Pose::default()));
        assert!(Desktop::from_snapshot(bad).is_err());
        let mut bad = baseline;
        bad.windows[0].mode = Mode::Maximised;
        bad.windows[3].mode = Mode::Maximised;
        assert!(Desktop::from_snapshot(bad).is_err());
    }
}
