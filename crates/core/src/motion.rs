//! Deterministic, bounded animation and press-capture primitives. No GPU or OS.

/// Smooth start/end without overshoot. Non-finite input fails to the start.
pub fn smoothstep(progress: f32) -> f32 {
    let t = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    t * t * (3.0 - 2.0 * t)
}

/// Time-based progress, independent of frame rate. Cap each step so an
/// unusually long frame cannot skip all visual feedback in one update.
#[derive(Debug, Clone, Copy)]
pub struct Progress {
    elapsed: f32,
    duration: f32,
}

impl Progress {
    pub fn new(seconds: f32) -> Self {
        let duration = if seconds.is_finite() && seconds > 0.0 {
            seconds
        } else {
            0.0
        };
        Self {
            elapsed: 0.0,
            duration,
        }
    }

    pub fn advance(&mut self, delta: f32) {
        if delta.is_finite() && delta > 0.0 {
            self.elapsed = (self.elapsed + delta.min(0.05)).min(self.duration);
        }
    }

    pub fn fraction(self) -> f32 {
        if self.duration == 0.0 {
            1.0
        } else {
            self.elapsed / self.duration
        }
    }

    pub fn finished(self) -> bool {
        self.elapsed >= self.duration
    }
}

/// Approach a bounded feedback target at a fixed speed, without overshoot.
pub fn approach(value: f32, target: f32, delta: f32, seconds: f32) -> f32 {
    let target = if target.is_finite() {
        target.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if !value.is_finite() || !seconds.is_finite() || seconds <= 0.0 {
        return target;
    }
    if !delta.is_finite() || delta <= 0.0 {
        return value.clamp(0.0, 1.0);
    }
    let step = delta.min(0.05) / seconds;
    let value = value.clamp(0.0, 1.0);
    value + (target - value).clamp(-step, step)
}

/// A click is owned by the control pressed, not the control under release.
/// Focus loss, a shortcut, or a missing release can explicitly cancel it.
#[derive(Debug, Clone, Copy)]
pub struct ClickCapture<T> {
    held: Option<T>,
}

impl<T> Default for ClickCapture<T> {
    fn default() -> Self {
        Self { held: None }
    }
}

impl<T: Copy + Eq> ClickCapture<T> {
    pub fn held(&self) -> Option<T> {
        self.held
    }

    pub fn arm(&mut self, control: T) {
        if self.held.is_none() {
            self.held = Some(control);
        }
    }

    pub fn release(&mut self, over: Option<T>) -> Option<T> {
        let held = self.held.take();
        held.filter(|control| Some(*control) == over)
    }

    pub fn cancel(&mut self) {
        self.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_is_bounded_and_monotonic() {
        let values: Vec<_> = (0..=100).map(|i| smoothstep(i as f32 / 100.0)).collect();
        assert_eq!(values[0], 0.0);
        assert_eq!(values[50], 0.5);
        assert_eq!(values[100], 1.0);
        assert!(values.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(smoothstep(f32::NAN), 0.0);
        assert_eq!(smoothstep(3.0), 1.0);
    }

    #[test]
    fn progress_resists_bad_timing_and_completes() {
        let mut progress = Progress::new(0.25);
        progress.advance(f32::NAN);
        progress.advance(-1.0);
        assert_eq!(progress.fraction(), 0.0);
        progress.advance(10.0);
        assert!((progress.fraction() - 0.2).abs() < 1e-6);
        for _ in 0..30 {
            progress.advance(1.0 / 60.0);
        }
        assert!(progress.finished());
        assert_eq!(progress.fraction(), 1.0);
        assert!(Progress::new(0.0).finished());
    }

    #[test]
    fn feedback_moves_towards_both_targets() {
        let mut value = 0.0;
        for _ in 0..10 {
            value = approach(value, 1.0, 0.02, 0.10);
        }
        assert_eq!(value, 1.0);
        assert_eq!(approach(value, 0.0, f32::NAN, 0.10), 1.0);
        for _ in 0..10 {
            value = approach(value, 0.0, 0.02, 0.10);
        }
        assert_eq!(value, 0.0);
    }

    #[test]
    fn only_matching_release_activates_and_capture_is_consumed() {
        let mut capture = ClickCapture::default();
        capture.arm(1);
        capture.arm(2);
        assert_eq!(capture.held(), Some(1));
        assert_eq!(capture.release(Some(2)), None);
        capture.arm(1);
        assert_eq!(capture.release(None), None);
        capture.arm(1);
        capture.cancel();
        assert_eq!(capture.release(Some(1)), None);
        capture.arm(1);
        assert_eq!(capture.release(Some(1)), Some(1));
        assert_eq!(capture.release(Some(1)), None);
    }
}
