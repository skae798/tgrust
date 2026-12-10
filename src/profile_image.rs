//! Profile-photo preparation shared by the legacy and Preview interfaces.
use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};

const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_PIXELS: u64 = 32_000_000;
const SIDE: u32 = 512;

pub fn prepare(path: &Path) -> Result<Vec<u8>> {
    let metadata = path.metadata().context("Не удалось открыть файл")?;
    ensure!(metadata.is_file(), "Выберите файл с фотографией");
    ensure!(metadata.len() <= MAX_BYTES, "Фото должно занимать до 20 МБ");
    let file = File::open(path).context("Не удалось открыть файл")?;
    let metadata = file.metadata().context("Не удалось открыть файл")?;
    ensure!(metadata.is_file(), "Выберите файл с фотографией");
    ensure!(metadata.len() <= MAX_BYTES, "Фото должно занимать до 20 МБ");
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("Не удалось прочитать файл")?;
    prepare_bytes(&bytes)
}

/// Produces the immutable JPEG that will be previewed and, after confirmation, uploaded.
pub fn prepare_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        bytes.len() as u64 <= MAX_BYTES,
        "Фото должно занимать до 20 МБ"
    );
    let format = if bytes.starts_with(b"\xff\xd8\xff") {
        ImageFormat::Jpeg
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else {
        anyhow::bail!("Выберите фото в формате JPEG или PNG");
    };
    let reader = || {
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        // Preserve the old area limit, including narrow panoramas and 16-bit PNG.
        // Allocation is bounded separately; no new per-dimension limit is imposed.
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(512 * 1024 * 1024);
        reader.limits(limits);
        reader
    };
    let (width, height) = reader()
        .into_dimensions()
        .context("Не удалось прочитать изображение")?;
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "Фото должно быть до 32 мегапикселей"
    );
    let mut decoder = reader()
        .into_decoder()
        .context("Не удалось прочитать изображение")?;
    let orientation = decoder
        .orientation()
        .context("Не удалось прочитать ориентацию фото")?;
    let mut decoded =
        DynamicImage::from_decoder(decoder).context("Не удалось прочитать изображение")?;
    decoded.apply_orientation(orientation);
    let (width, height) = (decoded.width(), decoded.height());
    let side = width.min(height);
    let mut rgba = decoded.into_rgba8();
    // Composite before interpolation so invisible RGB does not bleed into the edges.
    for pixel in rgba.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = ((u16::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        }
        pixel[3] = 255;
    }
    let square =
        image::imageops::crop_imm(&rgba, (width - side) / 2, (height - side) / 2, side, side);
    let resized = DynamicImage::ImageRgba8(image::imageops::resize(
        &*square,
        SIDE,
        SIDE,
        FilterType::Triangle,
    ))
    .into_rgb8();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&resized)?;
    Ok(jpeg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgb, RgbImage};

    fn encode(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut output = Cursor::new(Vec::new());
        image.write_to(&mut output, format).unwrap();
        output.into_inner()
    }

    #[test]
    fn crops_centrally_applies_exif_orientation_and_strips_source_metadata() {
        let rgb = RgbImage::from_fn(80, 40, |x, y| {
            Rgb(if !(20..60).contains(&x) {
                [240, 240, 0]
            } else {
                match (x < 40, y < 20) {
                    (true, true) => [240, 0, 0],
                    (false, true) => [0, 240, 0],
                    (true, false) => [0, 0, 240],
                    (false, false) => [240, 240, 240],
                }
            })
        });
        let mut input = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut input, 95);
        encoder.set_exif_metadata(b"II\x2a\x00\x08\x00\x00\x00\x01\x00\x12\x01\x03\x00\x01\x00\x00\x00\x06\x00\x00\x00\x00\x00\x00\x00".to_vec()).unwrap();
        encoder.encode_image(&rgb).unwrap();
        let jpeg = prepare_bytes(&input).unwrap();
        assert!(!jpeg.windows(4).any(|bytes| bytes == b"Exif"));
        let output = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        assert_eq!(output.dimensions(), (512, 512));
        for (x, y, expected) in [
            (64, 64, [0, 0, 240]),
            (448, 64, [240, 0, 0]),
            (64, 448, [240, 240, 240]),
            (448, 448, [0, 240, 0]),
        ] {
            for (actual, expected) in output.get_pixel(x, y).0.into_iter().zip(expected) {
                assert!(i32::from(actual).abs_diff(expected) < 20);
            }
        }
    }

    #[test]
    fn flattens_alpha_on_white_and_accepts_the_existing_panorama_range() {
        let image = image::RgbaImage::from_fn(120, 40, |x, y| {
            image::Rgba(if !(40..80).contains(&x) {
                [255, 0, 0, 255]
            } else if y < 20 {
                [0, 255, 0, 255]
            } else {
                [255, 0, 255, 0]
            })
        });
        let jpeg =
            prepare_bytes(&encode(DynamicImage::ImageRgba8(image), ImageFormat::Png)).unwrap();
        let output = image::load_from_memory(&jpeg).unwrap().to_rgb8();
        let top = output.get_pixel(256, 64).0;
        assert!(top[0] < 10 && top[1] > 245 && top[2] < 10);
        assert!(
            output
                .get_pixel(256, 448)
                .0
                .into_iter()
                .all(|value| value > 245)
        );
        let narrow = encode(DynamicImage::new_rgb8(9000, 1), ImageFormat::Png);
        assert!(prepare_bytes(&narrow).is_ok());
    }

    #[test]
    fn rejects_unsupported_truncated_oversized_and_over_area_inputs() {
        for bytes in [
            b"GIF89a".as_slice(),
            b"<svg onload='invalid'/>",
            b"\xff\xd8\xff",
            b"\x89PNG\r\n\x1a\n",
        ] {
            assert!(prepare_bytes(bytes).is_err());
        }
        assert!(prepare_bytes(&vec![0; MAX_BYTES as usize + 1]).is_err());
        let mut jpeg = encode(DynamicImage::new_rgb8(8, 8), ImageFormat::Jpeg);
        let header = jpeg
            .windows(2)
            .position(|part| part == [0xff, 0xc0])
            .unwrap();
        jpeg[header + 5..header + 7].copy_from_slice(&6000u16.to_be_bytes());
        jpeg[header + 7..header + 9].copy_from_slice(&6000u16.to_be_bytes());
        assert!(
            prepare_bytes(&jpeg)
                .unwrap_err()
                .to_string()
                .contains("32 мегапикселей")
        );
    }

    #[test]
    fn selected_file_becomes_an_immutable_prepared_jpeg() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("fictional.jpg");
        std::fs::write(
            &path,
            encode(DynamicImage::new_rgb8(16, 8), ImageFormat::Png),
        )
        .unwrap();
        let jpeg = prepare(&path).unwrap();
        std::fs::write(&path, b"replaced after selection").unwrap();
        assert!(image::load_from_memory(&jpeg).is_ok());
        assert!(prepare(&path).is_err());
        assert!(prepare(directory.path()).is_err());
    }
}
