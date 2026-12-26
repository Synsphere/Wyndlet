//! Reusable bounded logical controls for native spatial cogs. No renderer or
//! OS input dependency. Includes discrete and continuous logical scrolling.
use crate::spatial_ui::Preview;
use std::ops::Range;

/// A bounded, pointer-anchored menu in logical canvas coordinates. Prefer
/// the lower/right side of the anchor, flip at edges, then clamp. The caller
/// supplies a foreground transform and allocates one solid per action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopupMenu3D {
    rect: [u16; 4],
    row_height: u16,
    gap: u16,
    rows: u16,
}
impl PopupMenu3D {
    pub fn place(
        anchor: [f32; 2],
        viewport: [u16; 4],
        item: [u16; 2],
        rows: u16,
        gap: u16,
    ) -> Option<Self> {
        let [x, y, w, h] = viewport;
        let [width, row_height] = item;
        if anchor.iter().any(|v| !v.is_finite()) || rows == 0 || width < 10 || row_height < 10 {
            return None;
        }
        let height = row_height
            .checked_mul(rows)?
            .checked_add(gap.checked_mul(rows - 1)?)?;
        let right = x.checked_add(w)?;
        let bottom = y.checked_add(h)?;
        if width > w || height > h {
            return None;
        }
        let place_axis = |p: f32, low: u16, high: u16, size: u16| {
            let p = p.clamp(f32::from(low), f32::from(high));
            let size_f = f32::from(size);
            let start = if p + 8. + size_f <= f32::from(high) {
                p + 8.
            } else {
                p - 8. - size_f
            };
            start.round().clamp(f32::from(low), f32::from(high - size)) as u16
        };
        Some(Self {
            rect: [
                place_axis(anchor[0], x, right, width),
                place_axis(anchor[1], y, bottom, height),
                width,
                height,
            ],
            row_height,
            gap,
            rows,
        })
    }
    pub fn bounds(self) -> [u16; 4] {
        self.rect
    }
    pub fn row(self, index: u16) -> Option<[u16; 4]> {
        if index >= self.rows {
            return None;
        }
        let [x, y, w, _] = self.rect;
        let offset = u32::from(index) * (u32::from(self.row_height) + u32::from(self.gap));
        Some([
            x,
            u16::try_from(u32::from(y) + offset).ok()?,
            w,
            self.row_height,
        ])
    }
    /// Place a child next to a parent row without overlapping the parent.
    /// Prefer right, flip left, and clamp only the vertical axis. Return None
    /// when neither side fits, so callers can use a single-panel submenu.
    pub fn beside(
        self,
        row: u16,
        viewport: [u16; 4],
        item: [u16; 2],
        rows: u16,
        gap: u16,
    ) -> Option<Self> {
        let [vx, vy, vw, vh] = viewport;
        let right = vx.checked_add(vw)?;
        let bottom = vy.checked_add(vh)?;
        let [px, py, pw, ph] = self.bounds();
        let pr = px.checked_add(pw)?;
        if px < vx || py < vy || pr > right || py.checked_add(ph)? > bottom {
            return None;
        }
        let [_, row_y, _, _] = self.row(row)?;
        let mut child = Self::place([f32::from(vx), f32::from(vy)], viewport, item, rows, gap)?;
        let [_, _, cw, ch] = child.bounds();
        let x = if pr
            .checked_add(8)
            .and_then(|x| x.checked_add(cw))
            .is_some_and(|end| end <= right)
        {
            pr + 8
        } else {
            px.checked_sub(8)?.checked_sub(cw).filter(|&x| x >= vx)?
        };
        child.rect[0] = x;
        child.rect[1] = row_y.clamp(vy, bottom - ch);
        Some(child)
    }
}

/// Single-panel placement for passive tooltips and other popovers. The
/// supplied logical rectangle is bounded by the same policy as menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Popover3D {
    rect: [u16; 4],
}
impl Popover3D {
    pub fn place(anchor: [f32; 2], viewport: [u16; 4], size: [u16; 2]) -> Option<Self> {
        Some(Self {
            rect: PopupMenu3D::place(anchor, viewport, size, 1, 0)?.bounds(),
        })
    }
    pub fn bounds(self) -> [u16; 4] {
        self.rect
    }
}

/// Revision/identity-aware hover intent. Motion outside the screen-space
/// slop restarts dwell; absent, invalid or replaced targets clear it.
/// The caller supplies a monotonic clock, making this independently testable.
pub struct HoverDwell3D<K> {
    candidate: Option<(K, [f32; 2], std::time::Instant)>,
}
impl<K> Default for HoverDwell3D<K> {
    fn default() -> Self {
        Self { candidate: None }
    }
}
impl<K: Copy + Eq> HoverDwell3D<K> {
    pub fn clear(&mut self) {
        self.candidate = None;
    }
    pub fn observe(
        &mut self,
        target: Option<(K, [f32; 2])>,
        now: std::time::Instant,
        delay: std::time::Duration,
        slop: f32,
    ) -> bool {
        let Some((key, point)) = target.filter(|(_, p)| p.iter().all(|x| x.is_finite())) else {
            self.clear();
            return false;
        };
        if !slop.is_finite() || slop < 0. {
            self.clear();
            return false;
        }
        if self.candidate.is_none_or(|(old, origin, since)| {
            old != key || now < since || (point[0] - origin[0]).hypot(point[1] - origin[1]) > slop
        }) {
            self.candidate = Some((key, point, now));
        }
        self.candidate
            .is_some_and(|(_, _, since)| now.saturating_duration_since(since) >= delay)
    }
}

/// Keyboard focus for a popup, dropdown or submenu. Disabled rows never
/// receive focus; an empty menu has no active row. No scene or OS dependency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MenuFocus3D {
    row: Option<usize>,
}
impl MenuFocus3D {
    /// Start at the current value of a dropdown, falling back to an enabled row.
    pub fn focus(&mut self, row: usize, enabled: &[bool]) {
        self.row = enabled.get(row).copied().unwrap_or(false).then_some(row);
        self.row = self.selected(enabled);
    }
    pub fn selected(self, enabled: &[bool]) -> Option<usize> {
        self.row
            .filter(|&i| enabled.get(i) == Some(&true))
            .or_else(|| enabled.iter().position(|&ok| ok))
    }
    pub fn first(&mut self, enabled: &[bool]) {
        self.row = enabled.iter().position(|&ok| ok);
    }
    pub fn last(&mut self, enabled: &[bool]) {
        self.row = enabled.iter().rposition(|&ok| ok);
    }
    /// Wrap through enabled rows, even when the old row was removed.
    pub fn step(&mut self, enabled: &[bool], forward: bool) {
        let Some(current) = self.selected(enabled) else {
            self.row = None;
            return;
        };
        self.row = if forward {
            ((current + 1)..enabled.len())
                .chain(0..=current)
                .find(|&i| enabled[i])
        } else {
            (0..current)
                .rev()
                .chain((current..enabled.len()).rev())
                .find(|&i| enabled[i])
        };
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;
    #[test]
    fn hover_dwell_restarts_on_motion_revision_and_exit() {
        use std::time::{Duration, Instant};
        let t = Instant::now();
        let delay = Duration::from_millis(450);
        let mut hover = HoverDwell3D::default();
        let a = Some(((1u64, 1u64, 100u16), [20., 20.]));
        let b = Some(((1, 2, 100), [20., 20.]));
        assert!(!hover.observe(a, t, delay, 4.));
        assert!(!hover.observe(a, t + Duration::from_millis(449), delay, 4.));
        assert!(hover.observe(a, t + delay, delay, 4.));
        let moved = Some(((1, 1, 100), [25., 20.]));
        assert!(!hover.observe(moved, t + delay, delay, 4.));
        assert!(hover.observe(moved, t + delay * 2, delay, 4.));
        assert!(!hover.observe(b, t + delay * 2, delay, 4.));
        assert!(!hover.observe(None, t + delay * 3, delay, 4.));
        assert!(!hover.observe(b, t + delay * 3, delay, 4.));
        assert!(!hover.observe(
            Some(((1, 2, 100), [f32::NAN, 0.])),
            t + delay * 4,
            delay,
            4.
        ));
    }
    #[test]
    fn popover_bounds_and_invalid_geometry() {
        for x in [-1000., 0., 10., 500., 989., 1000., 10000.] {
            for y in [-1000., 0., 8., 280., 549., 560., 10000.] {
                let [x, y, w, h] = Popover3D::place([x, y], [10, 8, 980, 542], [340, 228])
                    .unwrap()
                    .bounds();
                assert!(x >= 10 && y >= 8 && x + w <= 990 && y + h <= 550);
                assert_eq!([w, h], [340, 228]);
            }
        }
        assert!(Popover3D::place([0., 0.], [0, 0, 100, 100], [101, 20]).is_none());
        assert!(Popover3D::place([f32::INFINITY, 0.], [0, 0, 100, 100], [20, 20]).is_none());
    }
    #[test]
    fn cascading_menu_flips_and_never_overlaps_parent() {
        let viewport = [10, 8, 980, 542];
        for x in (0..=1000).step_by(10) {
            for y in (0..=560).step_by(10) {
                let parent =
                    PopupMenu3D::place([x as f32, y as f32], viewport, [214, 36], 4, 4).unwrap();
                let child = parent.beside(2, viewport, [214, 36], 8, 4).unwrap();
                let [px, _, pw, _] = parent.bounds();
                let [cx, cy, cw, ch] = child.bounds();
                assert!(cx >= 10 && cx + cw <= 990 && cy >= 8 && cy + ch <= 550);
                assert!(cx >= px + pw + 8 || cx + cw + 8 <= px);
                assert_eq!(child.row(7).unwrap()[1] + 36, cy + ch);
            }
        }
        let narrow = [0, 0, 300, 500];
        let parent = PopupMenu3D::place([20., 20.], narrow, [214, 36], 4, 4).unwrap();
        assert!(parent.beside(2, narrow, [214, 36], 8, 4).is_none());
        assert!(parent.beside(4, narrow, [20, 20], 1, 0).is_none());
    }
    #[test]
    fn dropdown_focus_initializes_to_current_value() {
        let mut focus = MenuFocus3D::default();
        focus.focus(2, &[true, false, true]);
        assert_eq!(focus.selected(&[true, false, true]), Some(2));
        focus.focus(1, &[true, false, true]);
        assert_eq!(focus.selected(&[true, false, true]), Some(0));
        focus.focus(99, &[]);
        assert_eq!(focus.selected(&[]), None);
    }
    #[test]
    fn menu_focus_wraps_skips_disabled_and_handles_replacement() {
        let mut focus = MenuFocus3D::default();
        let enabled = [false, true, false, true];
        assert_eq!(focus.selected(&enabled), Some(1));
        focus.step(&enabled, true);
        assert_eq!(focus.selected(&enabled), Some(3));
        focus.step(&enabled, true);
        assert_eq!(focus.selected(&enabled), Some(1));
        focus.step(&enabled, false);
        assert_eq!(focus.selected(&enabled), Some(3));
        focus.first(&enabled);
        assert_eq!(focus.selected(&enabled), Some(1));
        focus.last(&enabled);
        assert_eq!(focus.selected(&enabled), Some(3));
        assert_eq!(focus.selected(&[true]), Some(0));
        focus.step(&[false, false], true);
        assert_eq!(focus.selected(&[]), None);
        focus.last(&[]);
        assert_eq!(focus.selected(&[]), None);
        focus.step(&[true], false);
        assert_eq!(focus.selected(&[true]), Some(0));
    }
    #[test]
    fn popup_flips_clamps_and_rows_remain_inside_viewport() {
        for x in [-1000., 0., 10., 500., 989., 1000., 10000.] {
            for y in [-1000., 0., 8., 280., 549., 560., 10000.] {
                let p = PopupMenu3D::place([x, y], [10, 8, 980, 542], [214, 36], 3, 4).unwrap();
                let [x, y, w, h] = p.bounds();
                assert!(x >= 10 && y >= 8 && x + w <= 990 && y + h <= 550);
                assert_eq!(h, 116);
                for i in 0..3 {
                    assert_eq!(p.row(i), Some([x, y + i * 40, w, 36]));
                }
                assert_eq!(p.row(3), None);
            }
        }
        assert_eq!(
            PopupMenu3D::place([20., 20.], [10, 8, 980, 542], [214, 36], 3, 4)
                .unwrap()
                .bounds(),
            [28, 28, 214, 116]
        );
        assert_eq!(
            PopupMenu3D::place([980., 540.], [10, 8, 980, 542], [214, 36], 3, 4)
                .unwrap()
                .bounds(),
            [758, 416, 214, 116]
        );
        assert!(PopupMenu3D::place([f32::NAN, 0.], [0, 0, 100, 100], [20, 20], 3, 4).is_none());
        assert!(PopupMenu3D::place([0., 0.], [0, 0, 100, 100], [20, 20], u16::MAX, 4).is_none());
        assert!(PopupMenu3D::place([0., 0.], [0, 0, 100, 100], [20, 20], 0, 4).is_none());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollView3D {
    pub total: usize,
    pub visible: usize,
    pub offset: usize,
}
impl ScrollView3D {
    pub fn new(total: usize, visible: usize, offset: usize) -> Self {
        let visible = visible.max(1);
        Self {
            total,
            visible,
            offset: offset.min(total.saturating_sub(visible)),
        }
    }
    pub fn max_offset(self) -> usize {
        self.total.saturating_sub(self.visible)
    }
    pub fn scroll(self, delta: isize) -> Self {
        Self::new(
            self.total,
            self.visible,
            self.offset.saturating_add_signed(delta),
        )
    }
    pub fn at(self, offset: usize) -> Self {
        Self::new(self.total, self.visible, offset)
    }
    pub fn window(self) -> VirtualList3D {
        VirtualList3D {
            range: self.offset..self.offset.saturating_add(self.visible).min(self.total),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualList3D {
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}
#[derive(Clone, Copy, Debug)]
pub struct ScrollBar3D {
    view: ScrollView3D,
    axis: Axis,
    pixels: [u16; 2],
    origin: f32,
    length: f32,
    fractional_offset: f64,
}
impl ScrollBar3D {
    /// Match the compositor's preview placement: 90% width, 68% height,
    /// centered horizontally, vertically raised by 10% of the solid height.
    pub fn new(view: ScrollView3D, axis: Axis, width: u16, height: u16) -> Self {
        let w = f32::from(width.max(1));
        let h = f32::from(height.max(1));
        let aspect = w * 0.9 / (h * 0.68);
        let pixels = if aspect >= 1. {
            [256, (256. / aspect).round().clamp(1., 256.) as u16]
        } else {
            [(256. * aspect).round().clamp(1., 256.) as u16, 256]
        };
        let ratio = f32::from(pixels[0]) / f32::from(pixels[1]);
        let ih = (h * 0.68).min(w * 0.9 / ratio);
        let iw = ih * ratio;
        let (origin, length) = match axis {
            Axis::Horizontal => ((w - iw) * 0.5, iw),
            Axis::Vertical => (h * 0.4 - ih * 0.5, ih),
        };
        Self {
            view,
            axis,
            pixels,
            origin,
            length,
            fractional_offset: view.offset as f64,
        }
    }
    pub fn with_offset(mut self, offset: f64) -> Self {
        self.fractional_offset = SmoothScroll3D::bounded(offset, self.view.max_offset() as f64);
        self
    }
    pub fn thumb(self) -> (f32, f32) {
        let size = if self.view.total == 0 {
            1.
        } else {
            (self.view.visible as f32 / self.view.total as f32).clamp(0.04, 1.)
        };
        let start = if self.view.max_offset() == 0 {
            0.
        } else {
            (self.fractional_offset / self.view.max_offset() as f64) as f32 * (1. - size)
        };
        (start, size)
    }
    /// Preserve the relative grab position when pressing the thumb; pressing
    /// the track instead centers the thumb under the pointer.
    pub fn grab(self, coordinate: f32) -> f32 {
        let (start, size) = self.thumb();
        let t = (coordinate - self.origin) / self.length;
        if t.is_finite() && t >= start && t <= start + size {
            t - start
        } else {
            size * 0.5
        }
    }
    pub fn offset_at_fractional(self, coordinate: f32, grab: f32) -> f64 {
        let (_, size) = self.thumb();
        if !coordinate.is_finite() || !grab.is_finite() || size >= 1. {
            return self.fractional_offset;
        }
        let t = (((coordinate - self.origin) / self.length - grab) / (1. - size)).clamp(0., 1.);
        f64::from(t) * self.view.max_offset() as f64
    }
    pub fn offset_at(self, coordinate: f32, grab: f32) -> usize {
        (self.offset_at_fractional(coordinate, grab).round() as usize).min(self.view.max_offset())
    }
    pub fn preview(self) -> Preview {
        let [w, h] = self.pixels.map(usize::from);
        let (start, size) = self.thumb();
        let mut rgba = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            for x in 0..w {
                let (major, minor, major_len, minor_len) = match self.axis {
                    Axis::Horizontal => (x, y, w, h),
                    Axis::Vertical => (y, x, h, w),
                };
                let t = (major as f32 + 0.5) / major_len as f32;
                let edge = minor_len >= 5 && (minor == 0 || minor + 1 == minor_len);
                rgba.extend_from_slice(if edge {
                    &[23, 36, 52, 255]
                } else if t >= start && t <= start + size {
                    &[100, 213, 198, 255]
                } else {
                    &[61, 78, 94, 255]
                });
            }
        }
        Preview {
            width: self.pixels[0],
            height: self.pixels[1],
            rgba,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct SplitPane3D {
    initial: u16,
    min: u16,
    max: u16,
    reversed: bool,
}
impl SplitPane3D {
    pub fn new(initial: u16, min: u16, max: u16, reversed: bool) -> Self {
        let max = max.max(min);
        Self {
            initial: initial.clamp(min, max),
            min,
            max,
            reversed,
        }
    }
    pub fn resized(self, delta: f32) -> u16 {
        if !delta.is_finite() {
            return self.initial;
        }
        let signed = if self.reversed { -delta } else { delta };
        (f32::from(self.initial) + signed)
            .round()
            .clamp(f32::from(self.min), f32::from(self.max)) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_windows_and_scrollbar_endpoints() {
        for total in [0, 1, 7, 100, 8192] {
            for visible in [1, 7, 12] {
                let v = ScrollView3D::new(total, visible, usize::MAX);
                assert!(v.window().range.end <= total);
                assert_eq!(v.scroll(isize::MIN).offset, 0);
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    let b = ScrollBar3D::new(v, axis, 120, 18);
                    assert_eq!(b.offset_at(-10000., 0.), 0);
                    assert_eq!(b.offset_at(10000., 0.), v.max_offset());
                    let p = b.preview();
                    assert_eq!(
                        p.rgba.len(),
                        usize::from(p.width) * usize::from(p.height) * 4
                    );
                    assert!(p.width <= 256 && p.height <= 256);
                }
            }
        }
    }
    #[test]
    fn grab_preserves_value_and_resize_uses_press_anchor() {
        let b = ScrollBar3D::new(ScrollView3D::new(100, 10, 40), Axis::Vertical, 14, 350);
        let (start, size) = b.thumb();
        let coordinate = b.origin + b.length * (start + size * 0.3);
        assert_eq!(b.offset_at(coordinate, b.grab(coordinate)), 40);
        let pane = SplitPane3D::new(252, 220, 300, false);
        assert_eq!(pane.resized(20.), 272);
        assert_eq!(pane.resized(999.), 300);
        assert_eq!(pane.resized(-999.), 220);
        assert_eq!(pane.resized(f32::NAN), 252);
        assert_eq!(SplitPane3D::new(180, 140, 200, true).resized(30.), 150);
    }
}

/// Continuous scroll position in logical cell units. Using cell units rather
/// than physical pixels preserves the viewport position when its pitch changes.
/// The host supplies elapsed time; there is no clock or platform dependency.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SmoothScroll3D {
    position: f64,
    target: f64,
}
impl SmoothScroll3D {
    pub fn new(position: f64, max: f64) -> Self {
        let position = Self::bounded(position, max);
        Self {
            position,
            target: position,
        }
    }
    fn bounded(value: f64, max: f64) -> f64 {
        if !value.is_finite() || !max.is_finite() {
            return 0.;
        }
        value.clamp(0., max.max(0.))
    }
    pub fn position(self) -> f64 {
        self.position
    }
    pub fn target(self) -> f64 {
        self.target
    }
    pub fn active(self) -> bool {
        self.position != self.target
    }
    pub fn stop(&mut self) {
        self.target = self.position;
    }
    pub fn constrain(&mut self, max: f64) {
        self.position = Self::bounded(self.position, max);
        self.target = Self::bounded(self.target, max);
    }
    pub fn nudge(&mut self, delta: f64, max: f64) {
        self.constrain(max);
        if delta.is_finite() {
            self.target = Self::bounded(self.target + delta, max);
        }
    }
    /// Exponential approach has the same response for different frame rates.
    /// Snap only when sub-pixel in ordinary viewport sizes, avoiding idle polls.
    pub fn advance(&mut self, seconds: f64, max: f64) {
        self.constrain(max);
        if !seconds.is_finite() || seconds <= 0. {
            return;
        }
        self.position += (self.target - self.position) * (1. - (-18. * seconds).exp());
        if (self.target - self.position).abs() < 0.0005 {
            self.position = self.target;
        }
    }
}

/// A bounded uniform virtual strip (row or column). At most visible+1 cells
/// intersect the viewport; cell starts are signed so the leading cell can be
/// partially outside it. Gap and rectangle clipping happen separately.
#[derive(Clone, Copy, Debug)]
pub struct VirtualStrip3D {
    total: usize,
    visible: usize,
    pitch: u16,
    position: f64,
}
impl VirtualStrip3D {
    pub fn new(total: usize, visible: usize, pitch: u16, position: f64) -> Self {
        let visible = visible.max(1);
        let position = SmoothScroll3D::bounded(position, total.saturating_sub(visible) as f64);
        Self {
            total,
            visible,
            pitch: pitch.max(1),
            position,
        }
    }
    pub fn cells(self) -> impl Iterator<Item = (usize, i32)> {
        let first = self.position.floor() as usize;
        let end = first
            .saturating_add(self.visible)
            .saturating_add(if self.position.fract() > 0. { 1 } else { 0 })
            .min(self.total);
        (first..end).map(move |index| {
            let start = ((index as f64 - self.position) * f64::from(self.pitch)).round() as i32;
            (index, start)
        })
    }
}

/// Axis-aligned clipping of a logical solid before it reaches the renderer.
/// The resulting rectangle is also the hit volume, so clipped-away geometry
/// cannot accept a pointer. A true oriented-mesh clip is a renderer concern.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClippedRect3D {
    pub rect: [u16; 4],
    /// Visible normalized source rectangle: left, top, right, bottom.
    pub source: [f32; 4],
}
impl ClippedRect3D {
    pub fn partial(self) -> bool {
        self.source != [0., 0., 1., 1.]
    }
    pub fn clip(rect: [i32; 4], viewport: [u16; 4]) -> Option<Self> {
        let [x, y, w, h] = rect.map(i64::from);
        let [vx, vy, vw, vh] = viewport.map(i64::from);
        if w <= 0 || h <= 0 || vx + vw > 1000 || vy + vh > 560 {
            return None;
        }
        let left = x.max(vx);
        let top = y.max(vy);
        let right = (x + w).min(vx + vw);
        let bottom = (y + h).min(vy + vh);
        // WYS2 requires both dimensions to be at least ten logical units.
        if right - left < 10 || bottom - top < 10 {
            return None;
        }
        Some(Self {
            rect: [
                left as u16,
                top as u16,
                (right - left) as u16,
                (bottom - top) as u16,
            ],
            source: [
                (left - x) as f32 / w as f32,
                (top - y) as f32 / h as f32,
                (right - x) as f32 / w as f32,
                (bottom - y) as f32 / h as f32,
            ],
        })
    }
    /// Crop the preview's source pixels instead of squeezing the full image
    /// into an edge sliver. The compositor still fits the cropped image to the
    /// clipped solid; this is not a shader-based textured-mesh clip.
    pub fn crop_preview(self, image: Preview) -> Preview {
        if !self.partial()
            || image.width == 0
            || image.height == 0
            || image.width > 256
            || image.height > 256
            || image.rgba.len() != usize::from(image.width) * usize::from(image.height) * 4
        {
            return image;
        }
        let [l, t, r, b] = self.source;
        let w = usize::from(image.width);
        let h = usize::from(image.height);
        let x0 = ((l * w as f32).floor() as usize).min(w - 1);
        let y0 = ((t * h as f32).floor() as usize).min(h - 1);
        let x1 = ((r * w as f32).ceil() as usize).clamp(x0 + 1, w);
        let y1 = ((b * h as f32).ceil() as usize).clamp(y0 + 1, h);
        let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            rgba.extend_from_slice(&image.rgba[(y * w + x0) * 4..(y * w + x1) * 4]);
        }
        Preview {
            width: (x1 - x0) as u16,
            height: (y1 - y0) as u16,
            rgba,
        }
    }
}

#[cfg(test)]
mod continuous_tests {
    use super::*;
    #[test]
    fn easing_is_time_based_and_reversible() {
        let mut a = SmoothScroll3D::new(0., 100.);
        a.nudge(12.5, 100.);
        let mut b = a;
        for _ in 0..6 {
            a.advance(1. / 60., 100.);
        }
        b.advance(0.1, 100.);
        assert!((a.position() - b.position()).abs() < 1e-9);
        a.nudge(-999., 100.);
        a.advance(2., 100.);
        assert_eq!(a.position(), 0.);
        a.nudge(f64::NAN, 100.);
        a.advance(f64::NAN, 100.);
        assert_eq!(a.target(), 0.);
    }
    #[test]
    fn partial_cells_are_bounded_and_crop_source() {
        let cells = VirtualStrip3D::new(100, 3, 100, 4.25)
            .cells()
            .collect::<Vec<_>>();
        assert_eq!(cells, vec![(4, -25), (5, 75), (6, 175), (7, 275)]);
        let clip = ClippedRect3D::clip([-25, 20, 100, 40], [0, 0, 300, 100]).unwrap();
        assert_eq!(clip.rect, [0, 20, 75, 40]);
        assert_eq!(clip.source, [0.25, 0., 1., 1.]);
        let preview = clip.crop_preview(Preview {
            width: 4,
            height: 1,
            rgba: (0..16).collect(),
        });
        assert_eq!(preview.width, 3);
        assert_eq!(preview.rgba, (4..16).collect::<Vec<u8>>());
        assert!(ClippedRect3D::clip([-95, 20, 100, 40], [0, 0, 300, 100]).is_none());
        assert!(ClippedRect3D::clip([i32::MAX, 0, 100, 40], [0, 0, 300, 100]).is_none());
        assert_eq!(
            VirtualStrip3D::new(5, 3, 100, 900.)
                .cells()
                .collect::<Vec<_>>(),
            vec![(2, 0), (3, 100), (4, 200)]
        );
    }
}
