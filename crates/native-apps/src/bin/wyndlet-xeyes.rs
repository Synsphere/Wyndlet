//! Xeyes-style native application. No Bevy, X server, host cursor hook or
//! shared desktop state. It receives only Wyndlet-local pointer samples.
use wyndlet_native_apps::Canvas;
use wyndlet_surface::{
    Input,
    multiplex::{PRIMARY, serve_multi_timed},
};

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
    use std::time::{Duration, Instant};
    let mut pointer = None;
    let mut animated = false;
    let mut phase = 0_usize;
    let mut delayed_about: Option<Instant> = None;
    const ORBIT: [(i32, i32); 8] = [
        (480, 140),
        (440, 280),
        (240, 420),
        (40, 280),
        (0, 140),
        (40, 0),
        (240, -140),
        (440, 0),
    ];
    serve_multi_timed(
        Duration::from_millis(120),
        |surface| wyndlet_surface::metadata::Metadata {
            title: if surface == PRIMARY {
                "Xeyes"
            } else {
                "Xeyes About"
            }
            .into(),
            icon: [0x00, 0x66, 0x99, 0xBD, 0xBD, 0x99, 0x66, 0x00],
            limits: if surface == PRIMARY {
                [75, 155, 55, 155]
            } else {
                [90, 135, 80, 130]
            },
        },
        |surface, input, resolution, pixels| {
            if surface != PRIMARY {
                let input = input?; // auxiliary About content is static
                let mut c = Canvas::new(pixels, resolution);
                c.clear([16, 29, 46]);
                c.text(20, 22, "ABOUT XEYES", 4, [130, 225, 220]);
                c.text(20, 80, "THIS IS A SECOND SURFACE", 3, [227, 237, 245]);
                c.text(
                    20,
                    122,
                    "SAME INDEPENDENT XEYES PROCESS",
                    2,
                    [227, 237, 245],
                );
                c.text(20, 170, &format!("SURFACE {}", surface), 3, [130, 225, 220]);
                c.text(20, 244, "RIGHT CLICK FOR NESTED ABOUT", 2, [156, 184, 207]);
                return Some(matches!(input, Input::Right(..) | Input::Text('h' | 'H')));
            }
            let mut open = false;
            match input {
                Some(Input::Pointer(x, y)) => pointer = Some((x, y)),
                Some(Input::PointerGone) => pointer = None,
                Some(Input::Focus(false)) => {
                    pointer = None;
                    delayed_about = None;
                }
                Some(Input::Left(x, y)) if (270..470).contains(&x) && (246..280).contains(&y) => {
                    delayed_about = Some(Instant::now() + Duration::from_secs(1));
                }
                Some(Input::Left(..)) => {
                    animated = !animated;
                    phase = 0;
                }
                Some(Input::Right(..) | Input::Text('h' | 'H')) => open = true,
                None => {
                    if delayed_about.is_some_and(|deadline| Instant::now() >= deadline) {
                        delayed_about = None;
                        open = true;
                    }
                    if !animated && !open {
                        return None;
                    }
                    if animated {
                        phase = (phase + 1) % ORBIT.len();
                    }
                }
                _ => {}
            }
            let gaze = if animated {
                Some(ORBIT[phase])
            } else {
                pointer
            };
            let mut c = Canvas::new(pixels, resolution);
            c.clear([16, 29, 46]);
            c.text(18, 14, "XEYES", 3, [130, 225, 220]);
            for center in [(141, 142), (339, 142)] {
                c.ellipse(center.0, center.1, 91, 102, [5, 9, 17]);
                c.ellipse(center.0, center.1, 83, 94, [249, 250, 244]);
                let (x, y) = pupil(center, gaze);
                c.ellipse(x, y, 32, 33, [39, 80, 107]);
                c.ellipse(x, y, 22, 23, [7, 14, 25]);
                c.ellipse(x - 7, y - 9, 7, 7, [248, 251, 255]);
            }
            c.text(
                12,
                258,
                if animated {
                    "AUTO ON - CLICK OFF"
                } else {
                    "CLICK EYES FOR AUTO"
                },
                2,
                [156, 184, 207],
            );
            c.rect(270, 246, 200, 32, [45, 100, 110]);
            c.text(
                280,
                256,
                if delayed_about.is_some() {
                    "ABOUT PENDING"
                } else {
                    "DELAYED ABOUT"
                },
                2,
                [227, 237, 245],
            );
            Some(open)
        },
    )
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
