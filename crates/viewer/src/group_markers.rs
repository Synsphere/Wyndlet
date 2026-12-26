//! Physical selection outlines and group badges. They are decoration only:
//! no pick targets, app pixels, shadow passes or per-frame mesh allocation.
use crate::presentation::Presentation;
use crate::{Model, box_part};
use bevy::{
    light::{NotShadowCaster, NotShadowReceiver},
    prelude::*,
};
use wyndlet_core::{APP_COUNT, AppId};

#[derive(Resource)]
pub(crate) struct MarkerMaterials {
    selection: Handle<StandardMaterial>,
    groups: [Handle<StandardMaterial>; APP_COUNT],
}

impl MarkerMaterials {
    pub fn new(materials: &mut Assets<StandardMaterial>) -> Self {
        let mut unlit = |rgb: [f32; 3]| {
            materials.add(StandardMaterial {
                base_color: Color::srgb(rgb[0], rgb[1], rgb[2]),
                unlit: true,
                ..default()
            })
        };
        Self {
            selection: unlit([0.98, 0.84, 0.30]),
            groups: [
                [0.22, 0.92, 0.86],
                [0.72, 0.55, 1.0],
                [1.0, 0.46, 0.62],
                [0.43, 0.75, 1.0],
                [0.98, 0.63, 0.32],
                [0.56, 0.89, 0.42],
                [0.62, 0.75, 0.93],
                [0.99, 0.80, 0.56],
                [0.95, 0.51, 0.89],
                [0.38, 0.85, 0.72],
            ]
            .map(unlit),
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Left,
    Right,
    Top,
    Bottom,
    Badge,
}

#[derive(Component)]
pub(crate) struct Marker {
    app: AppId,
    kind: Kind,
}

pub(crate) fn spawn(
    commands: &mut Commands,
    root: Entity,
    app: AppId,
    cube: &Handle<Mesh>,
    palette: &MarkerMaterials,
) {
    for kind in [
        Kind::Left,
        Kind::Right,
        Kind::Top,
        Kind::Bottom,
        Kind::Badge,
    ] {
        let entity = box_part(
            commands,
            root,
            cube,
            &palette.selection,
            "Selection/group marker",
            Vec3::ZERO,
            Vec3::ONE,
            None,
        );
        commands.entity(entity).insert((
            Marker { app, kind },
            Visibility::Hidden,
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
}

pub(crate) fn sync(
    model: Res<Model>,
    presentation: Res<Presentation>,
    palette: Res<MarkerMaterials>,
    mut markers: Query<(
        &Marker,
        &mut Transform,
        &mut Visibility,
        &mut MeshMaterial3d<StandardMaterial>,
    )>,
) {
    let selected = model.0.selection();
    for (marker, mut transform, mut visibility, mut material) in &mut markers {
        let visual = presentation.window(marker.app);
        let group = model.0.group_members(marker.app);
        let show = visual.drawn()
            && if matches!(marker.kind, Kind::Badge) {
                !group.is_empty()
            } else {
                selected.contains(marker.app) && visual.interactive()
            };
        let visible = if show {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        };
        if *visibility != visible {
            *visibility = visible;
        }
        if !show {
            continue;
        }
        let layout = visual.current.layout;
        let thickness = 0.044;
        let (pos, size) = match marker.kind {
            Kind::Left => (
                Vec3::new(layout.left() + thickness / 2.0, layout.center_y, 0.20),
                Vec3::new(thickness, layout.height, 0.025),
            ),
            Kind::Right => (
                Vec3::new(layout.right() - thickness / 2.0, layout.center_y, 0.20),
                Vec3::new(thickness, layout.height, 0.025),
            ),
            Kind::Top => (
                Vec3::new(layout.center_x, layout.top() - thickness / 2.0, 0.20),
                Vec3::new(layout.width, thickness, 0.025),
            ),
            Kind::Bottom => (
                Vec3::new(layout.center_x, layout.bottom() + thickness / 2.0, 0.20),
                Vec3::new(layout.width, thickness, 0.025),
            ),
            Kind::Badge => (
                Vec3::new(layout.left() + 0.22, layout.title_y(), 0.225),
                Vec3::new(0.15, 0.18, 0.04),
            ),
        };
        let target = Transform::from_translation(pos).with_scale(size);
        if *transform != target {
            *transform = target;
        }
        let colour = if matches!(marker.kind, Kind::Badge) {
            group
                .iter()
                .next()
                .map_or(&palette.selection, |id| &palette.groups[id.index()])
        } else {
            &palette.selection
        };
        if material.0 != *colour {
            material.0 = colour.clone();
        }
    }
}
