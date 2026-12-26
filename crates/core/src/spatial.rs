//! Deterministic desk-plane alignment and docking. No GPU or camera dependency.
use crate::{AppId, MAX_SCALE, Pose, WINDOW_HEIGHT, WINDOW_WIDTH};

pub const DESK_LEFT: f32 = -4.9;
pub const DESK_RIGHT: f32 = 4.9;
pub const DESK_BOTTOM: f32 = -3.0;
pub const DESK_TOP: f32 = 3.2;
const SNAP_DISTANCE: f32 = 0.20;
const NEIGHBOUR_GAP: f32 = 0.65;
const DOCK_GAP: f32 = 0.24;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
    pub top: f32,
}

impl Bounds {
    pub const DESK: Self = Self {
        left: DESK_LEFT,
        right: DESK_RIGHT,
        bottom: DESK_BOTTOM,
        top: DESK_TOP,
    };

    /// Bounds of the rotated shell's front rectangle projected onto desktop
    /// XY, not screen pixels and not a collision hull. The top-left anchor is
    /// retained even for nonuniform dimensions. This matches YXZ rotation
    /// with zero roll in the viewer. Shell thickness/raised chrome are excluded.
    pub fn for_pose(pose: Pose) -> Self {
        let pose = pose.constrained();
        let left = -WINDOW_WIDTH / 2.0;
        let right = left + WINDOW_WIDTH * pose.width_scale;
        let top = WINDOW_HEIGHT / 2.0;
        let bottom = top - WINDOW_HEIGHT * pose.height_scale;
        let (sy, cy) = pose.yaw.sin_cos();
        let (sp, cp) = pose.pitch.sin_cos();
        let mut bounds = Self {
            left: f32::INFINITY,
            right: f32::NEG_INFINITY,
            bottom: f32::INFINITY,
            top: f32::NEG_INFINITY,
        };
        for x in [left, right] {
            for y in [bottom, top] {
                // R_yaw * R_pitch * [x,y,0].
                let world_x = pose.x + cy * x + sy * sp * y;
                let world_y = pose.y + cp * y;
                bounds.left = bounds.left.min(world_x);
                bounds.right = bounds.right.max(world_x);
                bounds.bottom = bounds.bottom.min(world_y);
                bounds.top = bounds.top.max(world_y);
            }
        }
        bounds
    }

    fn x_points(self) -> [f32; 3] {
        [self.left, (self.left + self.right) / 2.0, self.right]
    }

    fn y_points(self) -> [f32; 3] {
        [self.bottom, (self.bottom + self.top) / 2.0, self.top]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Guide {
    pub axis: Axis,
    pub coordinate: f32,
    pub start: f32,
    pub end: f32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Guides {
    pub x: Option<Guide>,
    pub y: Option<Guide>,
}

#[derive(Clone, Copy)]
struct Candidate {
    delta: f32,
    coordinate: f32,
    target: Bounds,
}

fn gap(a_min: f32, a_max: f32, b_min: f32, b_max: f32) -> f32 {
    (a_min - b_max).max(b_min - a_max).max(0.0)
}

fn consider(
    best: &mut Option<Candidate>,
    moving: [f32; 3],
    targets: [f32; 3],
    bounds: Bounds,
    position: f32,
    min: f32,
    max: f32,
) {
    for from in moving {
        for to in targets {
            let delta = to - from;
            if delta.abs() <= SNAP_DISTANCE
                && (min..=max).contains(&(position + delta))
                && best.is_none_or(|previous| delta.abs() < previous.delta.abs())
            {
                *best = Some(Candidate {
                    delta,
                    coordinate: to,
                    target: bounds,
                });
            }
        }
    }
}

/// Snap a *raw* drag pose, never the previous snapped pose. Disabling the
/// modifier therefore restores direct manipulation, with no accumulated
/// displacement or time-based smoothing. X and Y may snap independently.
/// The caller supplies visible, settled neighbouring shells in stable order.
pub fn align(raw: Pose, neighbours: impl IntoIterator<Item = (AppId, Pose)>) -> (Pose, Guides) {
    let mut pose = raw.constrained();
    let moving = Bounds::for_pose(pose);
    let mut x = None;
    let mut y = None;
    // Desk edges and centre are always available; nearest candidate wins.
    let mut target = |bounds: Bounds, is_desk: bool| {
        if is_desk || gap(moving.bottom, moving.top, bounds.bottom, bounds.top) <= NEIGHBOUR_GAP {
            consider(
                &mut x,
                moving.x_points(),
                bounds.x_points(),
                bounds,
                pose.x,
                -5.0,
                5.0,
            );
        }
        if is_desk || gap(moving.left, moving.right, bounds.left, bounds.right) <= NEIGHBOUR_GAP {
            consider(
                &mut y,
                moving.y_points(),
                bounds.y_points(),
                bounds,
                pose.y,
                -3.0,
                3.2,
            );
        }
    };
    target(Bounds::DESK, true);
    for (_, other) in neighbours {
        target(Bounds::for_pose(other), false);
    }
    if let Some(candidate) = x {
        pose.x += candidate.delta;
    }
    if let Some(candidate) = y {
        pose.y += candidate.delta;
    }
    let snapped = Bounds::for_pose(pose);
    let guides = Guides {
        x: x.map(|candidate| Guide {
            axis: Axis::X,
            coordinate: candidate.coordinate,
            start: snapped.bottom.min(candidate.target.bottom) - 0.12,
            end: snapped.top.max(candidate.target.top) + 0.12,
        }),
        y: y.map(|candidate| Guide {
            axis: Axis::Y,
            coordinate: candidate.coordinate,
            start: snapped.left.min(candidate.target.left) - 0.12,
            end: snapped.right.max(candidate.target.right) + 0.12,
        }),
    };
    (pose, guides)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockSlot {
    Left,
    Right,
    Top,
    Bottom,
}

impl DockSlot {
    /// Physical desk-plane slots. Centre a size-bounded shell in the chosen
    /// half, rather than stretching beyond the existing resize constraints.
    /// Other windows do not move. The resulting window faces the desk plane.
    pub fn pose(self) -> Pose {
        let desk = Bounds::DESK;
        let middle_x = (desk.left + desk.right) / 2.0;
        let middle_y = (desk.bottom + desk.top) / 2.0;
        let bounds = match self {
            Self::Left => Bounds {
                right: middle_x - DOCK_GAP / 2.0,
                ..desk
            },
            Self::Right => Bounds {
                left: middle_x + DOCK_GAP / 2.0,
                ..desk
            },
            Self::Top => Bounds {
                bottom: middle_y + DOCK_GAP / 2.0,
                ..desk
            },
            Self::Bottom => Bounds {
                top: middle_y - DOCK_GAP / 2.0,
                ..desk
            },
        };
        let width = (bounds.right - bounds.left).min(WINDOW_WIDTH * MAX_SCALE);
        let height = (bounds.top - bounds.bottom).min(WINDOW_HEIGHT * MAX_SCALE);
        let left = (bounds.left + bounds.right - width) / 2.0;
        let top = (bounds.bottom + bounds.top + height) / 2.0;
        Pose {
            x: left + WINDOW_WIDTH / 2.0,
            y: top - WINDOW_HEIGHT / 2.0,
            width_scale: width / WINDOW_WIDTH,
            height_scale: height / WINDOW_HEIGHT,
            ..Pose::default()
        }
        .constrained()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} != {b}");
    }

    #[test]
    fn resized_bounds_keep_top_left_and_account_for_rotation() {
        let pose = Pose {
            x: 1.0,
            y: 0.4,
            width_scale: 1.4,
            height_scale: 0.8,
            ..Pose::default()
        };
        let b = Bounds::for_pose(pose);
        near(b.left, pose.x - WINDOW_WIDTH / 2.0);
        near(b.top, pose.y + WINDOW_HEIGHT / 2.0);
        near(b.right - b.left, WINDOW_WIDTH * 1.4);
        let rotated = Bounds::for_pose(Pose {
            yaw: 0.6,
            pitch: 0.3,
            ..pose
        });
        near(
            rotated.right - rotated.left,
            WINDOW_WIDTH * 1.4 * 0.6_f32.cos()
                + WINDOW_HEIGHT * 0.8 * 0.6_f32.sin() * 0.3_f32.sin(),
        );
        near(
            rotated.top - rotated.bottom,
            WINDOW_HEIGHT * 0.8 * 0.3_f32.cos(),
        );
    }

    #[test]
    fn aligns_nearby_edge_and_reports_real_guide() {
        let other = Pose {
            x: 2.5,
            y: 0.0,
            ..Pose::default()
        };
        let raw = Pose {
            x: 2.5 - WINDOW_WIDTH - 0.08,
            y: 0.0,
            ..Pose::default()
        };
        let (snapped, guides) = align(raw, [(AppId::Files, other)]);
        near(
            Bounds::for_pose(snapped).right,
            Bounds::for_pose(other).left,
        );
        near(guides.x.unwrap().coordinate, Bounds::for_pose(other).left);
        assert_eq!(snapped.width_scale, raw.width_scale);
    }

    #[test]
    fn no_snap_outside_threshold_or_to_distant_neighbour() {
        let raw = Pose {
            x: -1.2,
            y: -2.0,
            ..Pose::default()
        };
        let other = Pose {
            x: -1.25,
            y: 3.1,
            ..Pose::default()
        };
        let (_, guides) = align(raw, [(AppId::Files, other)]);
        assert!(guides.x.is_none());
    }

    #[test]
    fn bounded_slots_fit_desktop_halves() {
        for slot in [
            DockSlot::Left,
            DockSlot::Right,
            DockSlot::Top,
            DockSlot::Bottom,
        ] {
            let pose = slot.pose();
            assert_eq!(pose, pose.constrained());
            let b = Bounds::for_pose(pose);
            assert!(b.left >= DESK_LEFT - 1e-5 && b.right <= DESK_RIGHT + 1e-5);
            assert!(b.bottom >= DESK_BOTTOM - 1e-5 && b.top <= DESK_TOP + 1e-5);
            match slot {
                DockSlot::Left => assert!(b.right < 0.0),
                DockSlot::Right => assert!(b.left > 0.0),
                DockSlot::Top => assert!(b.bottom > 0.1),
                DockSlot::Bottom => assert!(b.top < 0.1),
            }
        }
    }
}
