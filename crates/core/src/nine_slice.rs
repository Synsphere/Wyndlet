//! Backend-independent nine-slice layout. Texture coordinates and destination
//! rectangles use a top-left origin. No renderer, texture or GPU dependency.

use std::fmt;

/// Cap the work per face, even when a tiled centre is only one texel wide.
pub const MAX_AXIS_SEGMENTS: usize = 64;
pub const MAX_QUADS: usize = MAX_AXIS_SEGMENTS * MAX_AXIS_SEGMENTS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceMode {
    Sliced,
    Tiled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Borders {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl Borders {
    pub const fn uniform(pixels: u32) -> Self {
        Self {
            left: pixels,
            top: pixels,
            right: pixels,
            bottom: pixels,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NineSlice {
    pub texture: [u32; 2],
    pub borders: Borders,
    /// Physical size of one source pixel in world units; independent of window size.
    pub units_per_pixel: f32,
    pub mode: SliceMode,
}

/// One quad: normalized [left, top, right, bottom] destination and source UVs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SliceQuad {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliceError {
    InvalidTexture,
    InvalidBorders,
    InvalidScale,
    InvalidTarget,
    TileBudgetExceeded,
}

impl fmt::Display for SliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidTexture => "texture must have positive dimensions",
            Self::InvalidBorders => "opposing borders must leave at least one centre texel",
            Self::InvalidScale => "units per pixel must be finite and positive",
            Self::InvalidTarget => "target dimensions must be finite and positive",
            Self::TileBudgetExceeded => {
                "nine-slice tile budget exceeded; use sliced mode or larger tiles"
            }
        })
    }
}
impl std::error::Error for SliceError {}

#[derive(Clone, Copy)]
struct Segment {
    start: f64,
    end: f64,
    uv_start: f64,
    uv_end: f64,
}

impl NineSlice {
    /// Build exact coverage of the face. Opposing borders proportionally shrink
    /// only if the target is too small to contain them; they never overlap.
    /// Tiled mode clips the last repeat in each axis instead of stretching it.
    pub fn quads(self, size: [f32; 2]) -> Result<Vec<SliceQuad>, SliceError> {
        let [width, height] = self.texture;
        let b = self.borders;
        if width == 0 || height == 0 {
            return Err(SliceError::InvalidTexture);
        }
        if b.left.checked_add(b.right).is_none_or(|sum| sum >= width)
            || b.top.checked_add(b.bottom).is_none_or(|sum| sum >= height)
        {
            return Err(SliceError::InvalidBorders);
        }
        if !self.units_per_pixel.is_finite() || self.units_per_pixel <= 0.0 {
            return Err(SliceError::InvalidScale);
        }
        if size.iter().any(|value| !value.is_finite() || *value <= 0.0) {
            return Err(SliceError::InvalidTarget);
        }
        let x = axis(
            width,
            b.left,
            b.right,
            size[0],
            self.units_per_pixel,
            self.mode,
        )?;
        let y = axis(
            height,
            b.top,
            b.bottom,
            size[1],
            self.units_per_pixel,
            self.mode,
        )?;
        let mut quads = Vec::with_capacity(x.len() * y.len());
        for row in &y {
            for column in &x {
                let rect = [
                    column.start as f32,
                    row.start as f32,
                    column.end as f32,
                    row.end as f32,
                ];
                // At extreme scales a positive f64 segment can round to a zero
                // f32 segment. Do not emit degenerate triangles in that case.
                if rect[0] < rect[2] && rect[1] < rect[3] {
                    quads.push(SliceQuad {
                        rect,
                        uv: [
                            column.uv_start as f32,
                            row.uv_start as f32,
                            column.uv_end as f32,
                            row.uv_end as f32,
                        ],
                    });
                }
            }
        }
        Ok(quads)
    }
}

fn axis(
    pixels: u32,
    first: u32,
    last: u32,
    target: f32,
    units: f32,
    mode: SliceMode,
) -> Result<Vec<Segment>, SliceError> {
    // f64 intermediates prevent seams accumulating across many repeat tiles.
    let (pixels, first, last, target, units) = (
        f64::from(pixels),
        f64::from(first),
        f64::from(last),
        f64::from(target),
        f64::from(units),
    );
    let border_sum = (first + last) * units;
    let squeezed = border_sum > target;
    let ratio = if squeezed { target / border_sum } else { 1.0 };
    let leading = (first * units * ratio).min(target);
    let trailing = if squeezed {
        leading
    } else {
        (target - last * units).max(leading)
    };
    let uv_first = first / pixels;
    let uv_last = 1.0 - last / pixels;
    let mut segments = Vec::new();
    let mut push = |start: f64, end: f64, uv_start: f64, uv_end: f64| {
        if end > start {
            if segments.len() == MAX_AXIS_SEGMENTS {
                return Err(SliceError::TileBudgetExceeded);
            }
            segments.push(Segment {
                start: start / target,
                end: end / target,
                uv_start,
                uv_end,
            });
        }
        Ok(())
    };
    push(0.0, leading, 0.0, uv_first)?;
    if trailing > leading {
        if mode == SliceMode::Sliced {
            push(leading, trailing, uv_first, uv_last)?;
        } else {
            let tile = (pixels - first - last) * units;
            let span = trailing - leading;
            let count = (span / tile).ceil();
            if count > MAX_AXIS_SEGMENTS as f64 {
                return Err(SliceError::TileBudgetExceeded);
            }
            for index in 0..count as usize {
                let start = leading + index as f64 * tile;
                let end = (leading + (index + 1) as f64 * tile).min(trailing);
                let fraction = ((end - start) / tile).clamp(0.0, 1.0);
                push(
                    start,
                    end,
                    uv_first,
                    uv_first + (uv_last - uv_first) * fraction,
                )?;
            }
        }
    }
    push(trailing, target, uv_last, 1.0)?;
    Ok(segments)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(mode: SliceMode) -> NineSlice {
        NineSlice {
            texture: [100, 80],
            borders: Borders {
                left: 10,
                top: 20,
                right: 30,
                bottom: 10,
            },
            units_per_pixel: 0.01,
            mode,
        }
    }

    fn near(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-5, "{a} != {b}");
    }

    fn assert_coverage(quads: &[SliceQuad]) {
        assert!(!quads.is_empty());
        assert!(quads.len() <= MAX_QUADS);
        let area: f32 = quads
            .iter()
            .map(|q| {
                assert!(
                    q.rect
                        .iter()
                        .chain(q.uv.iter())
                        .all(|v| (0.0..=1.0).contains(v))
                );
                assert!(q.rect[0] < q.rect[2] && q.rect[1] < q.rect[3]);
                assert!(q.uv[0] <= q.uv[2] && q.uv[1] <= q.uv[3]);
                (q.rect[2] - q.rect[0]) * (q.rect[3] - q.rect[1])
            })
            .sum();
        near(area, 1.0);
    }

    #[test]
    fn sliced_corners_keep_physical_dimensions_and_uvs() {
        for [w, h] in [[1.0, 0.8], [4.0, 2.0], [2.0, 5.0]] {
            let q = spec(SliceMode::Sliced).quads([w, h]).unwrap();
            assert_eq!(q.len(), 9);
            assert_coverage(&q);
            near(q[0].rect[2] * w, 0.1);
            near(q[0].rect[3] * h, 0.2);
            near((1.0 - q[8].rect[0]) * w, 0.3);
            near((1.0 - q[8].rect[1]) * h, 0.1);
            assert_eq!(q[0].uv, [0.0, 0.0, 0.1, 0.25]);
            assert_eq!(q[4].uv, [0.1, 0.25, 0.7, 0.875]);
        }
    }

    #[test]
    fn tiled_edges_and_centre_repeat_and_clip_both_axes() {
        let q = spec(SliceMode::Tiled).quads([1.75, 1.45]).unwrap();
        // Interior spans 1.35 x 1.15, nominal tile 0.6 x 0.5.
        // Three repeats per axis, last each 25% and 30% respectively.
        assert_eq!(q.len(), 25);
        assert_coverage(&q);
        near(q[1].rect[2] - q[1].rect[0], 0.6 / 1.75);
        near(q[1].uv[0], q[2].uv[0]);
        near(q[1].uv[2], q[2].uv[2]);
        near(q[3].uv[2], 0.25);
        near(q[18].uv[3], 0.25 + 0.625 * 0.30);
        near(q[24].uv[0], 0.7);
        near(q[24].uv[1], 0.875);
    }

    #[test]
    fn small_target_squeezes_borders_without_overlap() {
        for mode in [SliceMode::Sliced, SliceMode::Tiled] {
            let q = spec(mode).quads([0.2, 0.15]).unwrap();
            assert_eq!(q.len(), 4);
            assert_coverage(&q);
            near(q[0].rect[2], 0.25);
            near(q[0].rect[3], 2.0 / 3.0);
        }
    }

    #[test]
    fn invalid_inputs_and_excessive_repeats_fail_closed() {
        let mut s = spec(SliceMode::Tiled);
        assert_eq!(
            s.quads([1000.0, 1000.0]),
            Err(SliceError::TileBudgetExceeded)
        );
        for size in [[0.0, 1.0], [f32::NAN, 1.0], [1.0, f32::INFINITY]] {
            assert_eq!(s.quads(size), Err(SliceError::InvalidTarget));
        }
        s.borders.left = u32::MAX;
        assert_eq!(s.quads([1.0, 1.0]), Err(SliceError::InvalidBorders));
        s = spec(SliceMode::Sliced);
        s.units_per_pixel = 0.0;
        assert_eq!(s.quads([1.0, 1.0]), Err(SliceError::InvalidScale));
        s.texture[0] = 0;
        assert_eq!(s.quads([1.0, 1.0]), Err(SliceError::InvalidTexture));
    }

    #[test]
    fn zero_insets_produce_a_single_sliced_quad() {
        let mut s = spec(SliceMode::Sliced);
        s.borders = Borders::uniform(0);
        assert_eq!(
            s.quads([1.0, 1.0]).unwrap(),
            vec![SliceQuad {
                rect: [0.0, 0.0, 1.0, 1.0],
                uv: [0.0, 0.0, 1.0, 1.0]
            }]
        );
    }
}
