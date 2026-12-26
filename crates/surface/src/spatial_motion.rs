//! Retained scene motion, shared by native hosts without a GPU dependency.
//! Sample local poses before composing the hierarchy. Intermediate poses must
//! obey the same solid-volume boundary as complete wire scenes.
use crate::spatial_graph::{self as graph, Group, Rigid};
use crate::spatial_ui::{Node, Scene};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub center: [f32; 3],
    pub orientation: Rigid,
    pub extent: [f32; 3],
}
impl Pose {
    pub fn from_node(node: &Node, parent: Rigid) -> Self {
        let (center, orientation, extent) = node.placed(parent);
        Self {
            center,
            orientation,
            extent,
        }
    }
    fn enclosed(self) -> bool {
        graph::encloses(self.center, self.orientation, self.extent)
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Leaf {
    id: u32,
    parent: u32,
    rect: [u16; 4],
    depth: u16,
    elevation: u16,
    yaw: i8,
}
impl From<&Node> for Leaf {
    fn from(node: &Node) -> Self {
        Self {
            id: node.id,
            parent: node.parent,
            rect: node.rect,
            depth: node.depth,
            elevation: node.elevation,
            yaw: node.yaw,
        }
    }
}
impl Leaf {
    fn sample(self, target: Self, parent: Rigid, t: f32) -> Pose {
        let [x, y, w, h] = target.rect.map(f32::from);
        let depth = lerp(f32::from(self.depth), f32::from(target.depth), t);
        let elevation = lerp(f32::from(self.elevation), f32::from(target.elevation), t);
        let yaw = lerp(f32::from(self.yaw), f32::from(target.yaw), t);
        Pose {
            center: parent.point(graph::canvas_point(
                x + w / 2.,
                y + h / 2.,
                elevation + depth / 2.,
            )),
            orientation: parent.compose(Rigid::rotation_degrees([yaw, 0., 0.])),
            extent: [w / 2., h / 2., depth / 2.],
        }
    }
}

/// Motion is only defined between consecutive, validated snapshots with the
/// same leaf IDs, parents and rest rectangles and the same group topology and
/// pivots. Structural/layout changes install atomically instead. The plan
/// contains geometry only, not duplicate image or text data.
#[derive(Debug)]
pub struct SceneMotion {
    groups: Vec<(Group, Group)>,
    leaves: Vec<(Leaf, Leaf)>,
}
impl SceneMotion {
    pub fn between(from: &Scene, to: &Scene) -> Option<Self> {
        // Clipped scroll snapshots carry their own fractional motion. Never
        // interpolate virtual poses with the legacy unsigned motion sampler.
        if from
            .groups
            .iter()
            .chain(&to.groups)
            .any(|g| crate::spatial_clip::is_marker(g.id))
        {
            return None;
        }
        if from.revision.checked_add(1) != Some(to.revision)
            || from.validate().is_err()
            || to.validate().is_err()
            || from.groups.len() != to.groups.len()
            || from.nodes.len() != to.nodes.len()
        {
            return None;
        }
        let old_groups = from
            .groups
            .iter()
            .map(|g| (g.id, *g))
            .collect::<BTreeMap<_, _>>();
        let mut groups = Vec::with_capacity(to.groups.len());
        for group in &to.groups {
            let old = *old_groups.get(&group.id)?;
            if old.parent != group.parent || old.pivot != group.pivot {
                return None;
            }
            groups.push((old, *group));
        }
        let old_leaves = from
            .nodes
            .iter()
            .map(|n| (n.id, Leaf::from(n)))
            .collect::<BTreeMap<_, _>>();
        let mut leaves = Vec::with_capacity(to.nodes.len());
        for node in &to.nodes {
            let old = *old_leaves.get(&node.id)?;
            let next = Leaf::from(node);
            if old.parent != next.parent || old.rect != next.rect {
                return None;
            }
            leaves.push((old, next));
        }
        if groups.iter().all(|(a, b)| a == b) && leaves.iter().all(|(a, b)| a == b) {
            return None;
        }
        Some(Self { groups, leaves })
    }

    /// A failed sample is never rendered. The host can atomically install the
    /// already-validated destination. Even legal endpoints can have an illegal
    /// intermediate oriented-box extent near a volume boundary.
    pub fn sample(&self, fraction: f32) -> Option<BTreeMap<u32, Pose>> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
            return None;
        }
        let mut resolved = BTreeMap::from([(0, Rigid::IDENTITY)]);
        for (old, new) in &self.groups {
            let parent = *resolved.get(&new.parent)?;
            let angles = std::array::from_fn(|i| {
                lerp(f32::from(old.angles[i]), f32::from(new.angles[i]), fraction)
            });
            let offset = std::array::from_fn(|i| {
                lerp(
                    f32::from(old.translation[i]),
                    f32::from(new.translation[i]),
                    fraction,
                )
            });
            let [x, y, z] = new.pivot.map(f32::from);
            let local = Rigid::rotation_degrees(angles).at(graph::canvas_point(x, y, z), offset);
            resolved.insert(new.id, parent.compose(local));
        }
        let mut poses = BTreeMap::new();
        for (old, new) in &self.leaves {
            let pose = old.sample(*new, *resolved.get(&new.parent)?, fraction);
            if !pose.enclosed() {
                return None;
            }
            poses.insert(new.id, pose);
        }
        Some(poses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u32, parent: u32, rect: [u16; 4]) -> Node {
        Node {
            id,
            parent,
            rect,
            depth: 20,
            elevation: 30,
            yaw: 0,
            actionable: true,
            colour: [1, 2, 3],
            label: "CARD".into(),
            preview: None,
        }
    }
    fn group(id: u32, parent: u32, pivot: [u16; 3]) -> Group {
        Group {
            id,
            parent,
            pivot,
            translation: [0; 3],
            angles: [0; 3],
        }
    }
    fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
        a.into_iter()
            .zip(b)
            .map(|(x, y)| (x - y) * (x - y))
            .sum::<f32>()
            .sqrt()
    }
    #[test]
    fn fractional_parent_pose_keeps_siblings_rigid_and_child_lift_independent() {
        let start = Scene {
            revision: 1,
            groups: vec![group(10, 0, [500, 280, 40]), group(11, 10, [500, 280, 40])],
            nodes: vec![
                node(1, 10, [350, 230, 100, 100]),
                node(2, 10, [550, 230, 100, 100]),
                node(3, 11, [450, 230, 100, 100]),
            ],
        };
        let mut end = start.clone();
        end.revision = 2;
        end.groups[0].angles = [0, 12, 0];
        end.groups[1].translation = [0, 0, 24];
        end.nodes[2].depth = 32;
        let motion = SceneMotion::between(&start, &end).unwrap();
        for i in 0..=100 {
            let t = i as f32 / 100.;
            let sample = motion.sample(t).unwrap();
            assert!((distance(sample[&1].center, sample[&2].center) - 200.).abs() < 0.001);
            assert!((sample[&3].extent[2] - (10. + 6. * t)).abs() < 0.001);
            let parent = Rigid::rotation_degrees([0., 12. * t, 0.]).at([0., 0., 40.], [0.; 3]);
            assert!(distance(sample[&3].center, parent.point([0., 0., 40. + 30. * t])) < 0.001);
        }
        for (scene, t) in [(&start, 0.), (&end, 1.)] {
            let groups = scene.transforms().unwrap();
            let sample = motion.sample(t).unwrap();
            for n in &scene.nodes {
                assert!(
                    distance(
                        sample[&n.id].center,
                        Pose::from_node(n, groups[&n.parent]).center
                    ) < 0.001
                );
            }
        }
        assert!(motion.sample(f32::NAN).is_none());
        assert!(motion.sample(-0.1).is_none());
        assert!(motion.sample(1.1).is_none());
    }
    #[test]
    fn structural_and_unchanged_geometry_do_not_animate() {
        let start = Scene {
            revision: 1,
            groups: vec![],
            nodes: vec![node(1, 0, [350, 230, 100, 100])],
        };
        let mut end = start.clone();
        end.revision = 2;
        end.nodes[0].colour = [5, 6, 7];
        assert!(SceneMotion::between(&start, &end).is_none());
        end.nodes[0].rect[0] += 50;
        assert!(SceneMotion::between(&start, &end).is_none());
        end.nodes[0].rect[0] -= 50;
        end.nodes[0].yaw = 4;
        end.revision = 3;
        assert!(SceneMotion::between(&start, &end).is_none());
    }
    #[test]
    fn legal_endpoints_do_not_authorize_an_out_of_bounds_intermediate_pose() {
        // Near the right boundary, +/- 25 degrees fit, but the maximum
        // projected half-width occurs at an intermediate yaw (~11 degrees).
        let mut start = Scene {
            revision: 1,
            groups: vec![],
            nodes: vec![node(1, 0, [890, 230, 100, 100])],
        };
        start.nodes[0].depth = 20;
        start.nodes[0].yaw = -25;
        let mut end = start.clone();
        end.revision = 2;
        end.nodes[0].yaw = 25;
        // Move the group near the edge: centre x = 450, maximum half-width
        // 50.99. At either endpoint the half-width is about 49.54.
        let g = Group {
            id: 10,
            parent: 0,
            pivot: [940, 280, 40],
            translation: [10, 0, 0],
            angles: [0; 3],
        };
        start.groups = vec![g];
        end.groups = vec![g];
        start.nodes[0].parent = 10;
        end.nodes[0].parent = 10;
        let motion = SceneMotion::between(&start, &end).unwrap();
        assert!(motion.sample(0.).is_some());
        assert!(motion.sample(1.).is_some());
        assert!(motion.sample(0.72).is_none());
    }
}
