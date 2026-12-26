//! Reusable bounded logical controls for native spatial cogs. No renderer or
//! OS input dependency. Scroll offsets are item indices, not pixel animations.
use crate::spatial_ui::Preview;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollView3D {
    pub total: usize,
    pub visible: usize,
    pub offset: usize,
}
impl ScrollView3D {
    pub fn new(total: usize, visible: usize, offset: usize) -> Self {
        let visible = visible.max(1);
        Self { total, visible, offset: offset.min(total.saturating_sub(visible)) }
    }
    pub fn max_offset(self) -> usize { self.total.saturating_sub(self.visible) }
    pub fn scroll(self, delta: isize) -> Self {
        Self::new(self.total, self.visible, self.offset.saturating_add_signed(delta))
    }
    pub fn at(self, offset: usize) -> Self { Self::new(self.total, self.visible, offset) }
    pub fn window(self) -> VirtualList3D {
        VirtualList3D { range: self.offset..self.offset.saturating_add(self.visible).min(self.total) }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualList3D { pub range: Range<usize> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis { Horizontal, Vertical }
#[derive(Clone, Copy, Debug)]
pub struct ScrollBar3D {
    view: ScrollView3D,
    axis: Axis,
    pixels: [u16;2],
    origin: f32,
    length: f32,
}
impl ScrollBar3D {
    /// Match the compositor's preview placement: 90% width, 68% height,
    /// centered horizontally, vertically raised by 10% of the solid height.
    pub fn new(view: ScrollView3D, axis: Axis, width: u16, height: u16) -> Self {
        let w = f32::from(width.max(1)); let h = f32::from(height.max(1));
        let aspect = w * 0.9 / (h * 0.68);
        let pixels = if aspect >= 1. { [256, (256. / aspect).round().clamp(1.,256.) as u16] }
            else { [(256. * aspect).round().clamp(1.,256.) as u16, 256] };
        let ratio = f32::from(pixels[0]) / f32::from(pixels[1]);
        let ih = (h * 0.68).min(w * 0.9 / ratio);
        let iw = ih * ratio;
        let (origin,length) = match axis {
            Axis::Horizontal => ((w-iw)*0.5,iw), Axis::Vertical => (h*0.4-ih*0.5,ih),
        };
        Self { view, axis, pixels, origin, length }
    }
    pub fn thumb(self) -> (f32,f32) {
        let size = if self.view.total == 0 { 1. } else {
            (self.view.visible as f32 / self.view.total as f32).clamp(0.04,1.)
        };
        let start = if self.view.max_offset() == 0 { 0. } else {
            self.view.offset as f32 / self.view.max_offset() as f32 * (1.-size)
        };
        (start,size)
    }
    /// Preserve the relative grab position when pressing the thumb; pressing
    /// the track instead centers the thumb under the pointer.
    pub fn grab(self, coordinate: f32) -> f32 {
        let (start,size) = self.thumb();
        let t = (coordinate-self.origin)/self.length;
        if t.is_finite() && t >= start && t <= start+size { t-start } else { size*0.5 }
    }
    pub fn offset_at(self, coordinate: f32, grab: f32) -> usize {
        let (_,size) = self.thumb();
        if !coordinate.is_finite() || !grab.is_finite() || size >= 1. { return self.view.offset; }
        let t = (((coordinate-self.origin)/self.length-grab)/(1.-size)).clamp(0.,1.);
        ((t as f64 * self.view.max_offset() as f64).round() as usize).min(self.view.max_offset())
    }
    pub fn preview(self) -> Preview {
        let [w,h] = self.pixels.map(usize::from);
        let (start,size) = self.thumb();
        let mut rgba = Vec::with_capacity(w*h*4);
        for y in 0..h { for x in 0..w {
            let (major,minor,major_len,minor_len) = match self.axis {
                Axis::Horizontal => (x,y,w,h), Axis::Vertical => (y,x,h,w),
            };
            let t = (major as f32+0.5)/major_len as f32;
            let edge = minor_len >= 5 && (minor == 0 || minor+1 == minor_len);
            rgba.extend_from_slice(if edge { &[23,36,52,255] }
                else if t >= start && t <= start+size { &[100,213,198,255] }
                else { &[61,78,94,255] });
        }}
        Preview { width:self.pixels[0],height:self.pixels[1],rgba }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct SplitPane3D { initial: u16, min: u16, max: u16, reversed: bool }
impl SplitPane3D {
    pub fn new(initial: u16, min: u16, max: u16, reversed: bool) -> Self {
        let max = max.max(min);
        Self { initial: initial.clamp(min,max), min, max, reversed }
    }
    pub fn resized(self, delta: f32) -> u16 {
        if !delta.is_finite() { return self.initial; }
        let signed = if self.reversed { -delta } else { delta };
        (f32::from(self.initial)+signed).round().clamp(f32::from(self.min),f32::from(self.max)) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn bounded_windows_and_scrollbar_endpoints() {
        for total in [0,1,7,100,8192] { for visible in [1,7,12] {
            let v = ScrollView3D::new(total,visible,usize::MAX);
            assert!(v.window().range.end <= total);
            assert_eq!(v.scroll(isize::MIN).offset,0);
            for axis in [Axis::Horizontal,Axis::Vertical] {
                let b=ScrollBar3D::new(v,axis,120,18);
                assert_eq!(b.offset_at(-10000.,0.),0);
                assert_eq!(b.offset_at(10000.,0.),v.max_offset());
                let p=b.preview(); assert_eq!(p.rgba.len(),usize::from(p.width)*usize::from(p.height)*4);
                assert!(p.width<=256 && p.height<=256);
            }
        }}
    }
    #[test] fn grab_preserves_value_and_resize_uses_press_anchor() {
        let b=ScrollBar3D::new(ScrollView3D::new(100,10,40),Axis::Vertical,14,350);
        let (start,size)=b.thumb(); let coordinate=b.origin+b.length*(start+size*0.3);
        assert_eq!(b.offset_at(coordinate,b.grab(coordinate)),40);
        let pane=SplitPane3D::new(252,220,300,false);
        assert_eq!(pane.resized(20.),272); assert_eq!(pane.resized(999.),300);
        assert_eq!(pane.resized(-999.),220); assert_eq!(pane.resized(f32::NAN),252);
        assert_eq!(SplitPane3D::new(180,140,200,true).resized(30.),150);
    }
}
