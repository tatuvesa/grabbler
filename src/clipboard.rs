use crate::{
    draft::{self, Draft},
    preview,
};
use gtk::{gdk, gio, glib, prelude::*};
use std::{path::Path, time::Duration};

const MAX_BYTES: usize = 48 * 1024 * 1024;
const READ_ERROR: &str = "Couldn’t read the clipboard. Copy a PNG image and try again.";
const SAVE_ERROR: &str = "Couldn’t save the temporary image. Check your cache directory.";
const INVALID: &str = "The clipboard does not contain a complete PNG image.";

pub struct Image {
    pub draft: Draft,
    pub thumbnail: gdk::Texture,
    pub dimensions: (u32, u32),
    pub size: u64,
}

fn check_dimensions(w: u32, h: u32) -> Result<(u32, u32), &'static str> {
    if w == 0 || h == 0 {
        return Err(INVALID);
    }
    if w.max(h) > 16384 || w as u64 * h as u64 > 32_000_000 {
        return Err("Image exceeds 32 megapixels or 16,384 pixels per side.");
    }
    Ok((w, h))
}

fn dimensions(header: &[u8]) -> Result<(u32, u32), &'static str> {
    if header.len() < 24 || !header.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return Err(INVALID);
    }
    check_dimensions(
        u32::from_be_bytes(header[16..20].try_into().unwrap()),
        u32::from_be_bytes(header[20..24].try_into().unwrap()),
    )
}

async fn stream(clipboard: &gdk::Clipboard) -> Result<gio::InputStream, &'static str> {
    let formats = clipboard.formats();
    if formats.contain_mime_type("image/png") {
        return clipboard
            .read_future(&["image/png"], glib::Priority::DEFAULT)
            .await
            .map(|(input, _)| input)
            .map_err(|_| READ_ERROR);
    }
    // Only accept an existing texture. Asking GDK to deserialize arbitrary
    // external image formats would bypass the limits before decoding.
    if clipboard.is_local() && formats.contains_type(gdk::Texture::static_type()) {
        let texture = clipboard
            .read_texture_future()
            .await
            .ok()
            .flatten()
            .ok_or(READ_ERROR)?;
        check_dimensions(texture.width() as u32, texture.height() as u32)?;
        let bytes = gio::spawn_blocking(move || texture.save_to_png_bytes())
            .await
            .map_err(|_| READ_ERROR)?;
        return Ok(gio::MemoryInputStream::from_bytes(&bytes).upcast());
    }
    Err("No PNG image on the clipboard. Copy a screenshot and try again.")
}

async fn receive(clipboard: &gdk::Clipboard) -> Result<(Draft, (u32, u32), u64), &'static str> {
    let input = stream(clipboard).await?;
    let draft = Draft::new(&draft::cache(), Path::new("Screenshot.png")).map_err(|_| SAVE_ERROR)?;
    let priority = glib::Priority::DEFAULT;
    let output = gio::File::for_path(&draft.path)
        .create_future(gio::FileCreateFlags::PRIVATE, priority)
        .await
        .map_err(|_| SAVE_ERROR)?;
    let mut header = Vec::with_capacity(24);
    let mut tail = [0; 12];
    let mut size = 0;
    loop {
        let bytes = input
            .read_bytes_future(65536, priority)
            .await
            .map_err(|_| READ_ERROR)?;
        if bytes.is_empty() {
            break;
        }
        size += bytes.len();
        if size > MAX_BYTES {
            return Err("Clipboard image exceeds 48 MiB.");
        }
        if header.len() < 24 {
            header.extend_from_slice(&bytes[..bytes.len().min(24 - header.len())]);
            if header.len() == 24 {
                dimensions(&header)?;
            }
        }
        let n = bytes.len().min(12);
        tail.rotate_left(n);
        tail[12 - n..].copy_from_slice(&bytes[bytes.len() - n..]);
        if !matches!(
            output.write_all_future(bytes, priority).await,
            Ok((_, _, None))
        ) {
            return Err(SAVE_ERROR);
        }
    }
    output
        .close_future(priority)
        .await
        .map_err(|_| SAVE_ERROR)?;
    if &tail != b"\0\0\0\0IEND\xaeB\x60\x82" {
        return Err(INVALID);
    }
    Ok((draft, dimensions(&header)?, size as u64))
}

pub async fn read(clipboard: &gdk::Clipboard) -> Result<Image, &'static str> {
    let (draft, dimensions, size) =
        glib::future_with_timeout(Duration::from_secs(12), receive(clipboard))
            .await
            .map_err(|_| "Clipboard timed out. Copy the image again.")??;
    let thumbnail = preview::clipboard_thumbnail(&draft.path)
        .await
        .map_err(|_| "Couldn’t preview this PNG. Check the image and glycin installation.")?;
    Ok(Image {
        draft,
        dimensions,
        size,
        thumbnail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_invalid_or_oversized_headers() {
        let header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x0f\0\0\0\x08\x70";
        assert_eq!(dimensions(header), Ok((3840, 2160)));
        assert!(dimensions(&header[..20]).is_err());
        assert!(dimensions(&[0; 24]).is_err());
        for (w, h) in [(0, 1), (u32::MAX, u32::MAX), (8192, 8192), (16385, 1)] {
            assert!(check_dimensions(w, h).is_err());
        }
    }
}
