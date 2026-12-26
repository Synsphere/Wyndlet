//! Decoded surface ingress for any admitted adapter. The native process
//! supervisor is the first producer; no remote input or connection is added.
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use std::io;
use wyndlet_surface::{
    Update,
    scene::{RasterBaseline, RasterDecision, RasterUpdate, SurfaceKey},
};

/// A decoded pixel update carries its full connection and surface generation.
/// Physical shell IDs are renderer-local and cannot substitute for this key.
pub(crate) struct SurfacePixels {
    pub key: SurfaceKey,
    pub raster: RasterUpdate,
}

impl SurfacePixels {
    pub fn matches(&self, live: Option<SurfaceKey>) -> bool {
        live == Some(self.key)
    }
}

/// Renderer-side sink. The backend chooses the raster dimensions; Bevy owns
/// the texture. No native density tier, command sequence or PID is needed.
/// Returning NeedFull tells the adapter to request a fresh baseline, never
/// to replay an uncertain command or guess the missing pixels.
pub(crate) fn install(
    baseline: &mut RasterBaseline,
    image: &mut Image,
    raster: RasterUpdate,
) -> io::Result<RasterDecision> {
    let decision = baseline.inspect(&raster);
    if decision != RasterDecision::Apply {
        if decision == RasterDecision::NeedFull {
            baseline.invalidate();
        }
        return Ok(decision);
    }
    let revision = raster.revision();
    let size = raster.size();
    let same_size = image.texture_descriptor.size.width == size.width()
        && image.texture_descriptor.size.height == size.height()
        && image.texture_descriptor.size.depth_or_array_layers == 1
        && image.texture_descriptor.format == TextureFormat::Rgba8UnormSrgb;
    match raster.into_update() {
        Update::Full(pixels) => {
            if same_size {
                image.data = Some(pixels);
            } else {
                *image = Image::new(
                    Extent3d {
                        width: size.width(),
                        height: size.height(),
                        depth_or_array_layers: 1,
                    },
                    TextureDimension::D2,
                    pixels,
                    TextureFormat::Rgba8UnormSrgb,
                    RenderAssetUsages::default(),
                );
            }
        }
        Update::Damage(rect, pixels) => {
            if !same_size {
                baseline.invalidate();
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "stale texture baseline",
                ));
            }
            let Some(dest) = image.data.as_mut() else {
                baseline.invalidate();
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "missing texture baseline",
                ));
            };
            if let Err(error) = size.apply_damage(rect, &pixels, dest) {
                baseline.invalidate();
                return Err(error);
            }
        }
        Update::Unchanged => unreachable!("validated raster excludes unchanged acknowledgements"),
    }
    baseline.installed(revision, size);
    Ok(RasterDecision::Apply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wyndlet_surface::{
        DamageRect,
        scene::{BackendKind, ConnectionKey, RasterSize},
    };

    #[test]
    fn non_native_raster_gaps_and_resize_recover_without_cross_surface_updates() {
        let c = ConnectionKey {
            backend: BackendKind::AdmittedStream,
            source: 18,
            epoch: 1,
        };
        let key = c.surface(700, 1);
        let size = RasterSize::new(713, 307).unwrap();
        let full = |rev, size: RasterSize| {
            RasterUpdate::new(rev, size, Update::Full(vec![0; size.byte_len()])).unwrap()
        };
        let delta = |rev| {
            RasterUpdate::new(
                rev,
                size,
                Update::Damage(
                    DamageRect {
                        x: 1,
                        y: 1,
                        width: 1,
                        height: 1,
                    },
                    vec![1, 2, 3, 255],
                ),
            )
            .unwrap()
        };
        let event = SurfacePixels {
            key,
            raster: full(1, size),
        };
        assert!(event.matches(Some(key)));
        assert!(!event.matches(Some(c.surface(700, 2))));
        assert!(!event.matches(Some(ConnectionKey { epoch: 2, ..c }.surface(700, 1))));
        assert!(
            !event.matches(Some(
                ConnectionKey {
                    backend: BackendKind::LocalProcess,
                    ..c
                }
                .surface(700, 1)
            ))
        );
        let mut image = Image::default();
        let mut baseline = RasterBaseline::default();
        assert_eq!(
            install(&mut baseline, &mut image, event.raster).unwrap(),
            RasterDecision::Apply
        );
        assert_eq!(
            install(&mut baseline, &mut image, delta(2)).unwrap(),
            RasterDecision::Apply
        );
        let offset = (713 + 1) * 4;
        assert_eq!(
            &image.data.as_ref().unwrap()[offset..offset + 4],
            &[1, 2, 3, 255]
        );
        assert_eq!(
            install(&mut baseline, &mut image, delta(4)).unwrap(),
            RasterDecision::NeedFull
        );
        assert_eq!(
            install(&mut baseline, &mut image, delta(3)).unwrap(),
            RasterDecision::NeedFull
        );
        let changed = RasterSize::new(901, 377).unwrap();
        assert_eq!(
            install(&mut baseline, &mut image, full(5, changed)).unwrap(),
            RasterDecision::Apply
        );
        assert_eq!(image.texture_descriptor.size.width, 901);
        assert_eq!(
            install(&mut baseline, &mut image, full(4, size)).unwrap(),
            RasterDecision::IgnoreStale
        );
        assert_eq!(image.texture_descriptor.size.width, 901);
    }
}
