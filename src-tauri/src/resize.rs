use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef, TypedImage, TypedImageRef},
    pixels::F32x4,
};

/// Cada consumidor conserva su escalador y el scratch SIMD entre frames.
#[derive(Default)]
pub(crate) struct RgbaResizer {
    resizer: Resizer,
    float_source: Vec<F32x4>,
    float_destination: Vec<F32x4>,
}

impl RgbaResizer {
    pub(crate) fn resize_into(
        &mut self,
        source: &[u8],
        source_size: (u32, u32),
        destination: &mut [u8],
        destination_size: (u32, u32),
        filter: FilterType,
    ) -> Result<(), String> {
        self.resize_with_geometry(
            source,
            source_size,
            destination,
            destination_size,
            filter,
            false,
        )
    }

    pub(crate) fn cover_into(
        &mut self,
        source: &[u8],
        source_size: (u32, u32),
        destination: &mut [u8],
        destination_size: (u32, u32),
    ) -> Result<(), String> {
        self.resize_with_geometry(
            source,
            source_size,
            destination,
            destination_size,
            FilterType::Lanczos3,
            true,
        )
    }

    fn resize_with_geometry(
        &mut self,
        source: &[u8],
        source_size: (u32, u32),
        destination: &mut [u8],
        destination_size: (u32, u32),
        filter: FilterType,
        cover: bool,
    ) -> Result<(), String> {
        let valid_size = |size: (u32, u32), len: usize| {
            size.0 != 0
                && size.1 != 0
                && (size.0 as usize)
                    .checked_mul(size.1 as usize)
                    .and_then(|pixels| pixels.checked_mul(4))
                    == Some(len)
        };
        if !valid_size(source_size, source.len())
            || !valid_size(destination_size, destination.len())
        {
            return Err("El buffer RGBA de escalado tiene un tamaño inválido".into());
        }
        if filter == FilterType::Lanczos3 && source_size != destination_size {
            return self.resize_float(
                source,
                source_size,
                destination,
                destination_size,
                filter,
                cover,
            );
        }
        let source = ImageRef::new(source_size.0, source_size.1, source, PixelType::U8x4)
            .map_err(|error| error.to_string())?;
        let mut destination = Image::from_slice_u8(
            destination_size.0,
            destination_size.1,
            destination,
            PixelType::U8x4,
        )
        .map_err(|error| error.to_string())?;
        // image::resize filtraba los canales por separado. Mantener ese
        // tratamiento evita cambiar los RGB de fondos PNG transparentes.
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(filter))
            .use_alpha(false);
        let options = if cover {
            options.fit_into_destination(Some((0.5, 0.5)))
        } else {
            options
        };
        self.resizer
            .resize(&source, &mut destination, &options)
            .map_err(|error| format!("No se pudo escalar el frame RGBA: {error}"))
    }

    fn resize_float(
        &mut self,
        source: &[u8],
        source_size: (u32, u32),
        destination: &mut [u8],
        destination_size: (u32, u32),
        filter: FilterType,
        cover: bool,
    ) -> Result<(), String> {
        // Lanczos tiene lóbulos negativos. U8 recorta entre las dos pasadas;
        // F32 conserva esos valores, igual que image::resize, hasta el final.
        self.float_source.resize(source.len() / 4, F32x4::default());
        self.float_destination
            .resize(destination.len() / 4, F32x4::default());
        for (pixel, rgba) in self.float_source.iter_mut().zip(source.chunks_exact(4)) {
            pixel.0 = std::array::from_fn(|channel| rgba[channel] as f32);
        }
        let source = TypedImageRef::new(source_size.0, source_size.1, &self.float_source)
            .map_err(|error| error.to_string())?;
        let mut target = TypedImage::from_pixels_slice(
            destination_size.0,
            destination_size.1,
            &mut self.float_destination,
        )
        .map_err(|error| error.to_string())?;
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(filter))
            .use_alpha(false);
        let options = if cover {
            options.fit_into_destination(Some((0.5, 0.5)))
        } else {
            options
        };
        self.resizer
            .resize_typed(&source, &mut target, &options)
            .map_err(|error| format!("No se pudo escalar el fondo RGBA: {error}"))?;
        for (rgba, pixel) in destination.chunks_exact_mut(4).zip(&self.float_destination) {
            for (component, value) in rgba.iter_mut().zip(pixel.0) {
                *component = value.round().clamp(0.0, 255.0) as u8;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{RgbaImage, imageops};

    #[test]
    fn matches_existing_filters_without_premultiplying_alpha() {
        let source = RgbaImage::from_fn(37, 23, |x, y| {
            image::Rgba([
                (x * 7) as u8,
                (y * 11) as u8,
                ((x * 31 + y * 17) % 256) as u8,
                if x % 2 == 0 { 0 } else { 255 },
            ])
        });
        let mut resizer = RgbaResizer::default();
        for size in [(9, 5), (51, 31), (37, 23)] {
            for (filter, reference_filter) in [
                (FilterType::Bilinear, imageops::FilterType::Triangle),
                (FilterType::Lanczos3, imageops::FilterType::Lanczos3),
            ] {
                let reference = imageops::resize(&source, size.0, size.1, reference_filter);
                let mut destination = vec![0; size.0 as usize * size.1 as usize * 4];
                resizer
                    .resize_into(source.as_raw(), (37, 23), &mut destination, size, filter)
                    .unwrap();
                let maximum_error = destination
                    .iter()
                    .zip(reference.as_raw())
                    .map(|(actual, expected)| actual.abs_diff(*expected))
                    .max()
                    .unwrap();
                assert!(maximum_error <= 2, "{filter:?} {size:?}: {maximum_error}");
            }
        }
    }

    #[test]
    fn cover_crops_both_axes_at_the_center_instead_of_stretching() {
        let mut resizer = RgbaResizer::default();
        for (width, height) in [(6, 2), (2, 6)] {
            let source = RgbaImage::from_fn(width, height, |x, y| {
                let position = if width == 6 { x } else { y };
                image::Rgba([
                    if position == 2 || position == 3 {
                        200
                    } else {
                        0
                    },
                    0,
                    0,
                    255,
                ])
            });
            let mut pixels = vec![0; 2 * 2 * 4];
            resizer
                .cover_into(source.as_raw(), (width, height), &mut pixels, (2, 2))
                .unwrap();
            assert_eq!(pixels, [200, 0, 0, 255].repeat(4));
        }
    }

    #[test]
    fn rejects_invalid_buffers_before_touching_destination() {
        let mut resizer = RgbaResizer::default();
        let mut destination = [42; 4];
        for (source, size) in [(&[0; 3][..], (1, 1)), (&[][..], (0, 1))] {
            assert!(
                resizer
                    .resize_into(source, size, &mut destination, (1, 1), FilterType::Bilinear)
                    .is_err()
            );
            assert_eq!(destination, [42; 4]);
        }
    }
}
