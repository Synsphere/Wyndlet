//! Bounded rigid scene transforms, independent of the compositor and GPU.
//! Rest coordinates are content-centred, right-handed (+X right, +Y up,
//! +Z toward the viewer). Group pivots are specified in canvas coordinates.
use crate::invalid;
use std::{collections::BTreeMap, io};

pub const MAX_GROUPS: usize = 24;
pub const MAX_GROUP_DEPTH: usize = 4;
pub const MAX_DEPTH: f32 = 180.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub id: u32,
    /// Zero is the content root. Parents must precede their children.
    pub parent: u32,
    /// Rest-space pivot: X from left, Y from top, Z from rear of canvas.
    pub pivot: [u16; 3],
    /// Rigid offset in the parent's axes, positive X right/Y up/Z forward.
    pub translation: [i16; 3],
    /// Yaw, pitch, roll in degrees; local rotation is Rz * Ry * Rx.
    pub angles: [i8; 3],
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + b[i])
}
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

/// Column-major orthonormal rotation plus translation; no shear or scaling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rigid {
    pub axes: [[f32; 3]; 3],
    pub offset: [f32; 3],
}
impl Rigid {
    pub const IDENTITY: Self = Self {
        axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        offset: [0.; 3],
    };
    pub fn direction(self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| (0..3).map(|j| self.axes[j][i] * v[j]).sum())
    }
    pub fn point(self, v: [f32; 3]) -> [f32; 3] {
        add(self.direction(v), self.offset)
    }
    /// Parent composed with child, applying child first.
    pub fn compose(self, child: Self) -> Self {
        Self {
            axes: child.axes.map(|axis| self.direction(axis)),
            offset: self.point(child.offset),
        }
    }
    pub fn rotation(angles: [i8; 3]) -> Self {
        Self::rotation_degrees(angles.map(f32::from))
    }
    /// Fractional local angles for validated animation samples.
    pub(crate) fn rotation_degrees(angles: [f32; 3]) -> Self {
        let [yaw, pitch, roll] = angles.map(f32::to_radians);
        let (sy, cy) = yaw.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let (sr, cr) = roll.sin_cos();
        let ry = Self {
            axes: [[cy, 0., -sy], [0., 1., 0.], [sy, 0., cy]],
            ..Self::IDENTITY
        };
        let rx = Self {
            axes: [[1., 0., 0.], [0., cp, sp], [0., -sp, cp]],
            ..Self::IDENTITY
        };
        let rz = Self {
            axes: [[cr, sr, 0.], [-sr, cr, 0.], [0., 0., 1.]],
            ..Self::IDENTITY
        };
        rz.compose(ry).compose(rx)
    }
    pub fn at(mut self, pivot: [f32; 3], offset: [f32; 3]) -> Self {
        self.offset = add(sub(pivot, self.direction(pivot)), offset);
        self
    }
}

/// Convert the wire's top-left canvas coordinates to rest-space coordinates.
pub fn canvas_point(x: f32, y: f32, z: f32) -> [f32; 3] {
    [x - 500., 280. - y, z]
}

pub(crate) fn resolve(groups: &[Group]) -> io::Result<BTreeMap<u32, Rigid>> {
    if groups.len() > MAX_GROUPS {
        return Err(invalid("spatial group budget exceeded"));
    }
    let clips = crate::spatial_clip::ClipSet::from_groups(groups)?;
    let mut transforms = BTreeMap::from([(0, Rigid::IDENTITY)]);
    let mut depths = BTreeMap::from([(0, 0usize)]);
    for group in groups {
        let Some(parent) = transforms.get(&group.parent).copied() else {
            return Err(invalid("spatial parent missing or not ordered"));
        };
        let depth = depths[&group.parent] + 1;
        let [x, y] = crate::spatial_clip::virtual_xy(group.pivot[0], group.pivot[1]);
        let z = f32::from(group.pivot[2]);
        let clipped =
            !crate::spatial_clip::is_marker(group.id) && clips.for_parent(group.id).is_some();
        let xy_valid = if clipped {
            crate::spatial_clip::virtual_point_valid(x as i32, y as i32)
        } else {
            (0. ..=1000.).contains(&x) && (0. ..=560.).contains(&y)
        };
        if group.id == 0
            || transforms.contains_key(&group.id)
            || depth > MAX_GROUP_DEPTH
            || !xy_valid
            || z > MAX_DEPTH
            || group
                .translation
                .iter()
                .any(|&v| !(-128..=128).contains(&v))
            || group.angles.iter().any(|&v| !(-30..=30).contains(&v))
        {
            return Err(invalid("invalid spatial group transform"));
        }
        let local = Rigid::rotation(group.angles)
            .at(canvas_point(x, y, z), group.translation.map(f32::from));
        transforms.insert(group.id, parent.compose(local));
        depths.insert(group.id, depth);
    }
    Ok(transforms)
}

pub(crate) fn encloses(center: [f32; 3], axes: Rigid, extent: [f32; 3]) -> bool {
    // Test all eight actual oriented-box corners, including composed rotations.
    // A small tolerance only absorbs floating point error at volume boundaries.
    for x in [-1., 1.] {
        for y in [-1., 1.] {
            for z in [-1., 1.] {
                let p = add(
                    center,
                    axes.direction([x * extent[0], y * extent[1], z * extent[2]]),
                );
                if !(-500.001..=500.001).contains(&p[0])
                    || !(-280.001..=280.001).contains(&p[1])
                    || !(-0.001..=MAX_DEPTH + 0.001).contains(&p[2])
                {
                    return false;
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn close(a: [f32; 3], b: [f32; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 0.001, "{a:?} != {b:?}");
        }
    }
    #[test]
    fn rotation_preserves_pivot_and_composition_rotates_child_offset() {
        let parent = Rigid::rotation([0, 0, 30]).at([0.; 3], [10., 0., 0.]);
        let child = Rigid::IDENTITY.at([0.; 3], [20., 0., 0.]);
        close(
            parent.compose(child).point([0.; 3]),
            [10. + 20. * 30f32.to_radians().cos(), 10., 0.],
        );
        let pivot = [13., 17., 42.];
        close(
            Rigid::rotation([20, -12, 8])
                .at(pivot, [0.; 3])
                .point(pivot),
            pivot,
        );
    }
    #[test]
    fn reject_missing_parents_duplicates_and_excess_depth() {
        let make = |id, parent| Group {
            id,
            parent,
            pivot: [500, 280, 40],
            translation: [0; 3],
            angles: [0; 3],
        };
        assert!(resolve(&[make(1, 2), make(2, 1)]).is_err());
        assert!(resolve(&[make(1, 0), make(1, 0)]).is_err());
        assert!(resolve(&(1..=5).map(|id| make(id, id - 1)).collect::<Vec<_>>()).is_err());
    }
}
