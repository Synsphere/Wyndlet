//! Real extruded lettering: each lit pixel is a tiny cuboid, merged into one
//! mesh per label. No billboard text or 2D UI overlay is used for chrome.
use bevy::{asset::RenderAssetUsages, prelude::*, render::render_resource::PrimitiveTopology};

fn glyph(c: char) -> [u8; 7] {
    match c {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'G' => [14, 17, 16, 23, 17, 17, 14],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'J' => [7, 2, 2, 2, 18, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [14, 16, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 4, 8, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 1, 14],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'I' => [31, 4, 4, 4, 4, 4, 31],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'W' => [17, 17, 17, 21, 21, 27, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        '+' => [0, 4, 4, 31, 4, 4, 0],
        '#' => [0, 31, 17, 17, 17, 31, 0],
        '.' => [0, 0, 0, 0, 0, 12, 12],
        '/' => [1, 2, 2, 4, 8, 8, 16],
        '_' => [0, 0, 0, 0, 0, 0, 31],
        '?' => [14, 17, 1, 2, 4, 0, 4],
        ':' => [0, 4, 4, 0, 4, 4, 0],
        _ => [0; 7],
    }
}

/// A face's tangent vectors have a cross product pointing outward. Emit two
/// CCW triangles for each face, with flat normals and UVs.
fn block(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    uvs: &mut Vec<[f32; 2]>,
    center: Vec3,
    half: Vec3,
) {
    let x = Vec3::X * half.x;
    let y = Vec3::Y * half.y;
    let z = Vec3::Z * half.z;
    for (offset, u, v, normal) in [
        (z, x, y, Vec3::Z),
        (-z, -x, y, Vec3::NEG_Z),
        (x, -z, y, Vec3::X),
        (-x, z, y, Vec3::NEG_X),
        (y, x, -z, Vec3::Y),
        (-y, x, z, Vec3::NEG_Y),
    ] {
        let corners = [
            center + offset - u - v,
            center + offset + u - v,
            center + offset + u + v,
            center + offset - u + v,
        ];
        let tex = [[0., 1.], [1., 1.], [1., 0.], [0., 0.]];
        for index in [0, 1, 2, 0, 2, 3] {
            positions.push(corners[index].to_array());
            normals.push(normal.to_array());
            uvs.push(tex[index]);
        }
    }
}

pub fn lettering(text: &str, pixel: f32, depth: f32) -> Mesh {
    label_mesh(text, [0; 8], pixel, depth)
}

/// Bounded app-supplied monochrome icon and extruded title in one mesh.
/// Shrink glyph pitch to fit fixed chrome, not the title bar hitbox.
pub fn window_badge(text: &str, icon: [u8; 8], max_width: f32, pixel: f32, depth: f32) -> Mesh {
    let cells =
        text.len().saturating_mul(6).saturating_sub(1) + if icon == [0; 8] { 0 } else { 10 };
    label_mesh(
        text,
        icon,
        pixel.min(max_width / cells.max(1) as f32),
        depth,
    )
}

fn label_mesh(text: &str, icon: [u8; 8], pixel: f32, depth: f32) -> Mesh {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    let count = text.chars().count();
    let prefix = if icon == [0; 8] { 0 } else { 10 };
    let left = -((count.saturating_mul(6).saturating_sub(1) + prefix) as f32) * pixel / 2.;
    for (row, bits) in icon.into_iter().enumerate() {
        for column in 0..8 {
            if bits & (1 << (7 - column)) != 0 {
                block(
                    &mut positions,
                    &mut normals,
                    &mut uvs,
                    Vec3::new(
                        left + (column as f32 + 0.5) * pixel,
                        (3.5 - row as f32) * pixel,
                        0.,
                    ),
                    Vec3::new(pixel * 0.47, pixel * 0.47, depth / 2.),
                );
            }
        }
    }
    for (i, c) in text.chars().enumerate() {
        for (row, bits) in glyph(c.to_ascii_uppercase()).into_iter().enumerate() {
            for column in 0..5 {
                if bits & (1 << (4 - column)) == 0 {
                    continue;
                }
                block(
                    &mut positions,
                    &mut normals,
                    &mut uvs,
                    Vec3::new(
                        left + (prefix + i * 6 + column) as f32 * pixel + pixel / 2.,
                        (3. - row as f32) * pixel,
                        0.,
                    ),
                    Vec3::new(pixel * 0.47, pixel * 0.47, depth / 2.),
                );
            }
        }
    }
    Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
}

/// A unit cuboid, with UVs calculated from the *physical* dimensions of each
/// face. Its collider remains a unit box and its transform supplies size.
/// Rotation/translation never affect the slice layout.
pub fn sliced_cuboid(
    size: Vec3,
    spec: wyndlet_core::nine_slice::NineSlice,
) -> Result<Mesh, wyndlet_core::nine_slice::SliceError> {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut uvs = Vec::new();
    // Unit face basis: cross(u, v) points outwards, with v upwards.
    for (normal, u, v) in [
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
        (Vec3::X, Vec3::NEG_Z, Vec3::Y),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::X, Vec3::NEG_Z),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
    ] {
        let face_size = [size.dot(u.abs()), size.dot(v.abs())];
        for quad in spec.quads(face_size)? {
            let [l, t, r, b] = quad.rect;
            let [ul, ut, ur, ub] = quad.uv;
            let corners = [
                (l, b, ul, ub),
                (r, b, ur, ub),
                (r, t, ur, ut),
                (l, t, ul, ut),
            ];
            for i in [0, 1, 2, 0, 2, 3] {
                let (x, y, s, t) = corners[i];
                positions.push((normal * 0.5 + u * (x - 0.5) + v * (0.5 - y)).to_array());
                normals.push(normal.to_array());
                uvs.push([s, t]);
            }
        }
    }
    Ok(Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wyndlet_core::nine_slice::{Borders, NineSlice, SliceMode};

    #[test]
    fn supported_title_glyphs_and_icon_are_nonempty() {
        for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-".chars() {
            assert!(glyph(c).iter().any(|&row| row != 0));
        }
        let title = "Minesweeper Help";
        let plain = window_badge(title, [0; 8], 1.42, 0.020, 0.028);
        let icon = window_badge(title, [0xff; 8], 1.42, 0.020, 0.028);
        assert_eq!(icon.count_vertices(), plain.count_vertices() + 64 * 36);
    }

    #[test]
    fn all_six_faces_accept_thin_and_large_shells() {
        for mode in [SliceMode::Sliced, SliceMode::Tiled] {
            let spec = NineSlice {
                texture: [64, 64],
                borders: Borders::uniform(8),
                units_per_pixel: 0.012,
                mode,
            };
            for size in [
                Vec3::new(3.36, 1.606, 0.26),
                Vec3::new(7.392, 4.818, 0.26),
                Vec3::new(7.282, 0.36, 0.10),
            ] {
                assert!(sliced_cuboid(size, spec).is_ok());
            }
        }
    }
}
