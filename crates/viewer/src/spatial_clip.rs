//! CPU clipping of retained meshes in the Cog's canvas. The same local-space
//! half spaces feed the ray test. No fragment-shader or depth-order tricks.
use bevy::{
    asset::RenderAssetUsages, camera::visibility::NoFrustumCulling, mesh::VertexAttributeValues,
    prelude::*, render::render_resource::PrimitiveTopology,
};
use wyndlet_core::WindowLayout;
use wyndlet_surface::spatial_clip::{self as clip, ClipRect, Plane, Vertex};

#[derive(Component, Clone, Copy)]
pub(crate) struct ClipCollider {
    planes: Option<[Plane; 4]>,
}
impl ClipCollider {
    pub(crate) fn new(rect: ClipRect, transform: &Transform, layout: WindowLayout) -> Self {
        Self {
            planes: planes(rect, transform, layout),
        }
    }
    pub(crate) fn ray(self, origin: Vec3, direction: Vec3) -> Option<f32> {
        clip::ray_cube(
            origin.to_array(),
            direction.to_array(),
            self.planes.as_ref()?,
        )
    }
}
fn planes(rect: ClipRect, t: &Transform, layout: WindowLayout) -> Option<[Plane; 4]> {
    if rect.empty() {
        return None;
    }
    let unit = (layout.content_width / 1000.).min(layout.content_height / 560.);
    if !unit.is_finite() || unit <= 0. {
        return None;
    }
    let x = |p: u16| layout.center_x + (f32::from(p) - 500.) * unit;
    let y = |p: u16| layout.screen_y() + (280. - f32::from(p)) * unit;
    let make = |normal: Vec3, bias: f32| {
        let local = (t.rotation.inverse() * normal) * t.scale;
        Plane::new(local.to_array(), normal.dot(t.translation) + bias)
    };
    Some([
        make(Vec3::X, -x(rect.min[0]))?,
        make(Vec3::NEG_X, x(rect.max[0]))?,
        make(Vec3::Y, -y(rect.max[1]))?,
        make(Vec3::NEG_Y, y(rect.min[1]))?,
    ])
}

fn mesh(vertices: Vec<Vertex>) -> Mesh {
    let positions = vertices.iter().map(|v| v.position).collect::<Vec<_>>();
    let normals = vertices.iter().map(|v| v.normal).collect::<Vec<_>>();
    let uvs = vertices.iter().map(|v| v.uv).collect::<Vec<_>>();
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

/// Preserve the original material and local transform. An entirely contained
/// mesh keeps its shared handle; an empty mesh keeps a valid handle but is
/// hidden. Source handles are never overwritten (many nodes share them).
fn clipped_mesh(
    meshes: &mut Assets<Mesh>,
    source: &Handle<Mesh>,
    collider: ClipCollider,
    solid: bool,
) -> (Handle<Mesh>, Visibility) {
    let hidden = || (source.clone(), Visibility::Hidden);
    let Some(planes) = collider.planes else {
        return hidden();
    };
    let Some(original) = meshes.get(source) else {
        return hidden();
    };
    let Some(VertexAttributeValues::Float32x3(positions)) =
        original.attribute(Mesh::ATTRIBUTE_POSITION)
    else {
        return hidden();
    };
    if positions.is_empty() {
        return hidden();
    }
    // Reject a wholly excluded mesh, or reuse an entirely enclosed source.
    if planes
        .iter()
        .any(|p| positions.iter().all(|&v| p.distance(v) < 0.))
    {
        return hidden();
    }
    if positions
        .iter()
        .all(|&v| planes.iter().all(|p| p.distance(v) >= 0.))
    {
        return (source.clone(), Visibility::Inherited);
    }
    let vertices = if solid {
        clip::clip_cube(&planes)
    } else {
        let Some(VertexAttributeValues::Float32x3(normals)) =
            original.attribute(Mesh::ATTRIBUTE_NORMAL)
        else {
            return hidden();
        };
        let Some(VertexAttributeValues::Float32x2(uvs)) = original.attribute(Mesh::ATTRIBUTE_UV_0)
        else {
            return hidden();
        };
        if normals.len() != positions.len() || uvs.len() != positions.len() {
            return hidden();
        }
        let indices: Vec<usize> = original
            .indices()
            .map_or_else(|| (0..positions.len()).collect(), |i| i.iter().collect());
        if indices.len() % 3 != 0 || indices.iter().any(|&i| i >= positions.len()) {
            return hidden();
        }
        let v = |i: usize| Vertex {
            position: positions[i],
            normal: normals[i],
            uv: uvs[i],
        };
        let mut out = Vec::new();
        for tri in indices.chunks_exact(3) {
            clip::clip_triangle([v(tri[0]), v(tri[1]), v(tri[2])], &planes, &mut out);
        }
        out
    };
    if vertices.is_empty() {
        return hidden();
    }
    (meshes.add(mesh(vertices)), Visibility::Inherited)
}

pub(crate) fn apply(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    entity: Entity,
    source: &Handle<Mesh>,
    transform: Transform,
    layout: WindowLayout,
    rect: Option<ClipRect>,
    solid: bool,
) {
    if let Some(rect) = rect {
        let mut collider = ClipCollider::new(rect, &transform, layout);
        let (handle, visibility) = clipped_mesh(meshes, source, collider, solid);
        if visibility == Visibility::Hidden {
            collider.planes = None;
        }
        commands
            .entity(entity)
            .insert((Mesh3d(handle), visibility, NoFrustumCulling));
        // Hit only belongs to the solid. Labels/previews have identical planes
        // in their own local coordinates, but do not introduce extra hitboxes.
        if solid {
            commands.entity(entity).insert(collider);
        }
    } else {
        commands
            .entity(entity)
            .insert((Mesh3d(source.clone()), Visibility::Inherited));
        if solid {
            commands.entity(entity).remove::<ClipCollider>();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipped_cube_and_collider_share_the_cut_plane() {
        let mut meshes = Assets::<Mesh>::default();
        let cube = meshes.add(Cuboid::new(1., 1., 1.));
        let planes = [
            Plane::new([1., 0., 0.], 0.).unwrap(),
            Plane::new([-1., 0., 0.], 1.).unwrap(),
            Plane::new([0., 1., 0.], 1.).unwrap(),
            Plane::new([0., -1., 0.], 1.).unwrap(),
        ];
        let collider = ClipCollider {
            planes: Some(planes),
        };
        let (handle, visibility) = clipped_mesh(&mut meshes, &cube, collider, true);
        assert_eq!(visibility, Visibility::Inherited);
        assert_ne!(handle, cube);
        let mesh = meshes.get(&handle).unwrap();
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing vertices");
        };
        assert!(!positions.is_empty() && positions.iter().all(|v| v[0] >= -1e-6));
        assert!(
            collider
                .ray(Vec3::new(-0.25, 0., 2.), Vec3::NEG_Z)
                .is_none()
        );
        assert_eq!(
            collider.ray(Vec3::new(0.25, 0., 2.), Vec3::NEG_Z),
            Some(1.5)
        );
    }
}
