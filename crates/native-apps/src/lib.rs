//! Tiny dependency-free raster helpers used only by native child binaries.
use wyndlet_surface::Resolution;

pub type Rgb = [u8; 3];
pub struct Canvas<'a> {
    pixels: &'a mut [u8],
    resolution: Resolution,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u8], resolution: Resolution) -> Self {
        assert_eq!(pixels.len(), resolution.byte_len());
        Self { pixels, resolution }
    }
    pub fn clear(&mut self, color: Rgb) {
        for pixel in self.pixels.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[color[0], color[1], color[2], 255]);
        }
    }

    pub fn rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        let scale = self.resolution.scale() as i32;
        self.pixel_rect(x * scale, y * scale, w * scale, h * scale, color);
    }

    fn pixel_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        let width = self.resolution.width() as usize;
        for py in y.max(0)..(y + h).min(self.resolution.height() as i32) {
            for px in x.max(0)..(x + w).min(width as i32) {
                let index = (py as usize * width + px as usize) * 4;
                self.pixels[index..index + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }

    pub fn ellipse(&mut self, cx: i32, cy: i32, rx: i32, ry: i32, color: Rgb) {
        let scale = self.resolution.scale() as i32;
        let (cx, cy, rx, ry) = (cx * scale, cy * scale, rx * scale, ry * scale);
        for dy in -ry..=ry {
            let dx = (rx as f32 * (1.0 - (dy as f32 / ry as f32).powi(2)).max(0.0).sqrt()) as i32;
            self.pixel_rect(cx - dx, cy + dy, 2 * dx + 1, 1, color);
        }
    }

    pub fn text(&mut self, x: i32, y: i32, text: &str, scale: i32, color: Rgb) {
        for (i, c) in text.chars().enumerate() {
            let rows = match c.to_ascii_uppercase() {
                'A' => [14, 17, 17, 31, 17, 17, 17],
                'B' => [30, 17, 17, 30, 17, 17, 30],
                'C' => [14, 17, 16, 16, 16, 17, 14],
                'D' => [30, 17, 17, 17, 17, 17, 30],
                'E' => [31, 16, 16, 30, 16, 16, 31],
                'F' => [31, 16, 16, 30, 16, 16, 16],
                'G' => [14, 17, 16, 23, 17, 17, 15],
                'H' => [17, 17, 17, 31, 17, 17, 17],
                'I' => [31, 4, 4, 4, 4, 4, 31],
                'J' => [7, 2, 2, 2, 18, 18, 12],
                'K' => [17, 18, 20, 24, 20, 18, 17],
                'L' => [16, 16, 16, 16, 16, 16, 31],
                'M' => [17, 27, 21, 21, 17, 17, 17],
                'N' => [17, 25, 21, 19, 17, 17, 17],
                'O' => [14, 17, 17, 17, 17, 17, 14],
                'P' => [30, 17, 17, 30, 16, 16, 16],
                'Q' => [14, 17, 17, 17, 21, 18, 13],
                'R' => [30, 17, 17, 30, 20, 18, 17],
                'S' => [15, 16, 16, 14, 1, 1, 30],
                'T' => [31, 4, 4, 4, 4, 4, 4],
                'U' => [17, 17, 17, 17, 17, 17, 14],
                'V' => [17, 17, 17, 17, 17, 10, 4],
                'W' => [17, 17, 17, 21, 21, 27, 17],
                'X' => [17, 17, 10, 4, 10, 17, 17],
                'Y' => [17, 17, 10, 4, 4, 4, 4],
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
                '-' => [0, 0, 0, 31, 0, 0, 0],
                ':' => [0, 4, 4, 0, 4, 4, 0],
                '!' => [4, 4, 4, 4, 4, 0, 4],
                _ => [0; 7],
            };
            for (row, bits) in rows.into_iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        self.rect(
                            x + (i as i32 * 6 + col) * scale,
                            y + row as i32 * scale,
                            scale,
                            scale,
                            color,
                        );
                    }
                }
            }
        }
    }
}

pub mod timeline_transport;
