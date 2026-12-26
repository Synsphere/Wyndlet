//! Xeyes-style native application. No Bevy, X server, host cursor hook or
//! shared desktop state. It receives only Wyndlet-local pointer samples.
use wyndlet_native_apps::Canvas;
use wyndlet_surface::{Input, multiplex::serve_multi};

fn pupil(center: (i32, i32), pointer: Option<(i32, i32)>) -> (i32, i32) {
    let Some((x, y)) = pointer else {
        return center;
    };
    let dx = (x - center.0) as f32;
    let dy = (y - center.1) as f32;
    // Elliptical travel constraint leaves the whole pupil inside the sclera.
    let distance = ((dx / 42.0).powi(2) + (dy / 56.0).powi(2)).sqrt().max(1.0);
    (
        center.0 + (dx / distance) as i32,
        center.1 + (dy / distance) as i32,
    )
}

fn main() -> std::io::Result<()> {
    let mut pointer = None;
    serve_multi(|_, input, resolution, pixels| {
        match input {
            Input::Pointer(x, y) => pointer = Some((x, y)),
            Input::PointerGone => pointer = None,
            _ => {}
        }
        let mut c = Canvas::new(pixels, resolution);
        c.clear([16, 29, 46]);
        c.text(18, 14, "XEYES", 3, [130, 225, 220]);
        for center in [(141, 142), (339, 142)] {
            c.ellipse(center.0, center.1, 91, 102, [5, 9, 17]);
            c.ellipse(center.0, center.1, 83, 94, [249, 250, 244]);
            let (x, y) = pupil(center, pointer);
            c.ellipse(x, y, 32, 33, [39, 80, 107]);
            c.ellipse(x, y, 22, 23, [7, 14, 25]);
            c.ellipse(x - 7, y - 9, 7, 7, [248, 251, 255]);
        }
        c.text(90, 258, "FOLLOW THE DESKTOP POINTER", 2, [156, 184, 207]);
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pupils_stay_inside_eyes() {
        assert_eq!(pupil((141, 142), None), (141, 142));
        let (x, y) = pupil((141, 142), Some((1000, 142)));
        assert!((182..=183).contains(&x) && y == 142);
        for target in [(-1920, -1120), (1920, 1120), (141, 142)] {
            let (x, y) = pupil((141, 142), Some(target));
            assert!(((x - 141) as f32 / 42.0).powi(2) + ((y - 142) as f32 / 56.0).powi(2) <= 1.0);
        }
    }
}
