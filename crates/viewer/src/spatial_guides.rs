//! Two reusable, noninteractive world-space alignment meshes. No texture or
//! mesh allocations during a drag; no shadows or hit-testing for guides.
use crate::{Interaction, Model};
use bevy::{
    light::{NotShadowCaster, NotShadowReceiver},
    prelude::*,
};
use wyndlet_core::spatial::Axis;

#[derive(Component)]
pub(crate) struct AlignmentGuide(Axis);

pub(crate) fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mesh = meshes.add(Cuboid::new(1.0, 1.0, 1.0));
    let material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.18, 0.97, 0.91),
        unlit: true,
        ..default()
    });
    for axis in [Axis::X, Axis::Y] {
        commands.spawn((
            Name::new("Spatial alignment guide"),
            AlignmentGuide(axis),
            Mesh3d(mesh.clone()),
            MeshMaterial3d(material.clone()),
            Transform::default(),
            Visibility::Hidden,
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
}

pub(crate) fn sync(
    interaction: Res<Interaction>,
    model: Res<Model>,
    mut guides: Query<(&AlignmentGuide, &mut Transform, &mut Visibility)>,
) {
    for (guide, mut transform, mut visibility) in &mut guides {
        let active = match guide.0 {
            Axis::X => interaction.guides.x,
            Axis::Y => interaction.guides.y,
        };
        let target = active.and_then(|line| {
            let grab = interaction.grab?;
            let z = model.0.displayed_depth(grab.app) + 0.37;
            let middle = (line.start + line.end) * 0.5;
            let length = (line.end - line.start).max(0.02);
            let (position, size) = match line.axis {
                Axis::X => (
                    Vec3::new(line.coordinate, middle, z),
                    Vec3::new(0.025, length, 0.012),
                ),
                Axis::Y => (
                    Vec3::new(middle, line.coordinate, z),
                    Vec3::new(length, 0.025, 0.012),
                ),
            };
            Some(Transform::from_translation(position).with_scale(size))
        });
        if let Some(target) = target {
            if *transform != target {
                *transform = target;
            }
            if *visibility != Visibility::Visible {
                *visibility = Visibility::Visible;
            }
        } else if *visibility != Visibility::Hidden {
            *visibility = Visibility::Hidden;
        }
    }
}
