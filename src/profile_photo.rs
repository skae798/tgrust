use std::path::Path;

use anyhow::Result;

pub fn prepare(path: &Path) -> Result<Vec<u8>> {
    tgrust::profile_image::prepare(path)
}

#[cfg(test)]
fn make_square(bytes: &[u8]) -> Result<Vec<u8>> {
    tgrust::profile_image::prepare_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
    use gtk::{gio, glib};

    const SIDE: i32 = 512;

    #[test]
    fn crops_wide_photo_and_composites_transparency() -> Result<()> {
        let image = Pixbuf::new(Colorspace::Rgb, true, 8, 120, 40).unwrap();
        image.fill(0xff0000ff);
        let middle = image.new_subpixbuf(40, 0, 40, 40);
        middle.fill(0x00ff00ff);
        middle.new_subpixbuf(0, 20, 40, 20).fill(0x00000000);
        let jpeg = make_square(&image.save_to_bufferv("png", &[])?)?;
        assert!(jpeg.starts_with(b"\xff\xd8\xff"));
        let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(jpeg));
        let decoded = Pixbuf::from_stream(&stream, gio::Cancellable::NONE)?;
        assert_eq!((decoded.width(), decoded.height()), (SIDE, SIDE));
        let bytes = decoded.read_pixel_bytes();
        let top = (decoded.rowstride() * 8) as usize;
        let bottom = (decoded.rowstride() * (SIDE - 8)) as usize;
        assert!(bytes[top] < 10 && bytes[top + 1] > 245 && bytes[top + 2] < 10);
        assert!(bytes[bottom..bottom + 3].iter().all(|&v| v > 245));
        Ok(())
    }

    #[test]
    fn refuses_unsupported_or_invalid_input() {
        assert!(make_square(b"GIF89a").is_err());
        assert!(make_square(b"\xff\xd8\xff").is_err());
    }
}
