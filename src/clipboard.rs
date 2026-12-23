use crate::{
    draft::{self, Draft},
    preview,
};
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_BYTES: usize = 48 * 1024 * 1024;
const MAX_URI_LIST_BYTES: usize = 64 * 1024;
const READ_ERROR: &str = "Couldn’t read the clipboard. Copy an image and try again.";
const SAVE_ERROR: &str = "Couldn’t save the temporary image. Check your cache directory.";
const INVALID: &str = "The clipboard does not contain a complete supported image.";
const NO_IMAGE: &str = "No supported image on the clipboard. Copy an image and try again.";
const IMAGE_MIMES: [(Format, &str); 4] = [
    (Format::Png, "image/png"),
    (Format::Jpeg, "image/jpeg"),
    (Format::Webp, "image/webp"),
    (Format::Bmp, "image/bmp"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
    Bmp,
}

impl Format {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Bmp => "image/bmp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Png => "PNG",
            Self::Jpeg => "JPEG",
            Self::Webp => "WebP",
            Self::Bmp => "BMP",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Bmp => "bmp",
        }
    }

    fn sniff(header: &[u8]) -> Option<Self> {
        if header.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if header.starts_with(&[0xff, 0xd8]) {
            Some(Self::Jpeg)
        } else if header.len() >= 12 && &header[..4] == b"RIFF" && &header[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if header.starts_with(b"BM") {
            Some(Self::Bmp)
        } else {
            None
        }
    }
}

pub struct Image {
    pub draft: Draft,
    pub thumbnail: gdk::Texture,
    pub dimensions: (u32, u32),
    pub size: u64,
    pub format: Format,
    pub stem: String,
}

pub fn has_direct_image(clipboard: &gdk::Clipboard) -> bool {
    let formats = clipboard.formats();
    IMAGE_MIMES
        .iter()
        .any(|(_, mime)| formats.contain_mime_type(mime))
        || (clipboard.is_local() && formats.contains_type(gdk::Texture::static_type()))
}

pub fn has_files(formats: &gdk::ContentFormats) -> bool {
    formats.contains_type(gdk::FileList::static_type())
        || formats.contain_mime_type("text/uri-list")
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

fn png_dimensions(header: &[u8]) -> Result<(u32, u32), &'static str> {
    if header.len() < 24 || !header.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR") {
        return Err(INVALID);
    }
    check_dimensions(
        u32::from_be_bytes(header[16..20].try_into().unwrap()),
        u32::from_be_bytes(header[20..24].try_into().unwrap()),
    )
}

fn webp_dimensions(header: &[u8]) -> Result<(u32, u32), &'static str> {
    if header.len() < 20 || &header[..4] != b"RIFF" || &header[8..12] != b"WEBP" {
        return Err(INVALID);
    }
    let (w, h) = match &header[12..16] {
        b"VP8 " => {
            if header.len() < 30 || header[23..26] != [0x9d, 0x01, 0x2a] {
                return Err(INVALID);
            }
            (
                u32::from(u16::from_le_bytes(header[26..28].try_into().unwrap()) & 0x3fff),
                u32::from(u16::from_le_bytes(header[28..30].try_into().unwrap()) & 0x3fff),
            )
        }
        b"VP8L" => {
            if header.len() < 25 || header[20] != 0x2f {
                return Err(INVALID);
            }
            let bits = u32::from_le_bytes(header[21..25].try_into().unwrap());
            ((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1)
        }
        b"VP8X" => {
            if header.len() < 30 {
                return Err(INVALID);
            }
            (
                u32::from_le_bytes([header[24], header[25], header[26], 0]) + 1,
                u32::from_le_bytes([header[27], header[28], header[29], 0]) + 1,
            )
        }
        _ => return Err(INVALID),
    };
    check_dimensions(w, h)
}

fn bmp_dimensions(header: &[u8]) -> Result<(u32, u32), &'static str> {
    if header.len() < 22 || !header.starts_with(b"BM") {
        return Err(INVALID);
    }
    let dib = u32::from_le_bytes(header[14..18].try_into().unwrap());
    let (w, h) = if dib == 12 {
        (
            u32::from(u16::from_le_bytes(header[18..20].try_into().unwrap())),
            u32::from(u16::from_le_bytes(header[20..22].try_into().unwrap())),
        )
    } else if dib >= 40 && header.len() >= 26 {
        let w = i32::from_le_bytes(header[18..22].try_into().unwrap());
        let h = i32::from_le_bytes(header[22..26].try_into().unwrap());
        if w <= 0 || h == 0 {
            return Err(INVALID);
        }
        (w as u32, h.unsigned_abs())
    } else {
        return Err(INVALID);
    };
    check_dimensions(w, h)
}

fn jpeg_dimensions<R: Read + Seek>(reader: &mut R) -> Result<(u32, u32), &'static str> {
    let mut soi = [0u8; 2];
    reader.read_exact(&mut soi).map_err(|_| INVALID)?;
    if soi != [0xff, 0xd8] {
        return Err(INVALID);
    }
    loop {
        let mut byte = [0u8; 1];
        loop {
            reader.read_exact(&mut byte).map_err(|_| INVALID)?;
            if byte[0] == 0xff {
                break;
            }
        }
        let marker = loop {
            reader.read_exact(&mut byte).map_err(|_| INVALID)?;
            if byte[0] != 0xff {
                break byte[0];
            }
        };
        if marker == 0x00 || marker == 0x01 || (0xd0..=0xd8).contains(&marker) {
            continue;
        }
        if marker == 0xd9 || marker == 0xda {
            return Err(INVALID);
        }
        let mut len_bytes = [0u8; 2];
        reader.read_exact(&mut len_bytes).map_err(|_| INVALID)?;
        let len = u16::from_be_bytes(len_bytes) as usize;
        if len < 2 {
            return Err(INVALID);
        }
        let payload = len - 2;
        if matches!(
            marker,
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf
        ) {
            if payload < 5 {
                return Err(INVALID);
            }
            let mut sof = [0u8; 5];
            reader.read_exact(&mut sof).map_err(|_| INVALID)?;
            let h = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
            let w = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
            return check_dimensions(w, h);
        }
        reader
            .seek(SeekFrom::Current(payload as i64))
            .map_err(|_| INVALID)?;
    }
}

fn validate_file(path: &Path, format: Format) -> Result<(u32, u32), &'static str> {
    let mut file = File::open(path).map_err(|_| INVALID)?;
    let len = file.metadata().map_err(|_| INVALID)?.len();
    if len == 0 || len > MAX_BYTES as u64 {
        return Err(if len > MAX_BYTES as u64 {
            "Clipboard image exceeds 48 MiB."
        } else {
            INVALID
        });
    }
    match format {
        Format::Png => {
            let mut header = [0u8; 24];
            file.read_exact(&mut header).map_err(|_| INVALID)?;
            let dims = png_dimensions(&header)?;
            if len < 36 {
                return Err(INVALID);
            }
            file.seek(SeekFrom::End(-12)).map_err(|_| INVALID)?;
            let mut tail = [0u8; 12];
            file.read_exact(&mut tail).map_err(|_| INVALID)?;
            if &tail != b"\0\0\0\0IEND\xaeB\x60\x82" {
                return Err(INVALID);
            }
            Ok(dims)
        }
        Format::Jpeg => jpeg_dimensions(&mut file),
        Format::Webp => {
            let mut header = [0u8; 30];
            let n = file.read(&mut header).map_err(|_| INVALID)?;
            webp_dimensions(&header[..n])
        }
        Format::Bmp => {
            let mut header = [0u8; 26];
            let n = file.read(&mut header).map_err(|_| INVALID)?;
            bmp_dimensions(&header[..n])
        }
    }
}

fn parse_uri_list(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| {
            let (path, host) = glib::filename_from_uri(uri).ok()?;
            host.is_none_or(|h| h.eq_ignore_ascii_case("localhost"))
                .then_some(path)
        })
        .collect()
}

fn clean_stem(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .unwrap_or("");
    if stem.is_empty() || stem.contains('/') || matches!(stem, "." | "..") || stem.len() > 250 {
        "Screenshot".into()
    } else {
        stem.to_owned()
    }
}

struct Received {
    draft: Draft,
    format: Format,
    dimensions: (u32, u32),
    size: u64,
    stem: String,
}

fn import_file(root: &Path, source: &Path) -> Result<Received, &'static str> {
    let mut input = File::open(source).map_err(|_| "Couldn’t open the copied file.")?;
    let meta = input
        .metadata()
        .map_err(|_| "Couldn’t read the copied file.")?;
    if !meta.is_file() {
        return Err("Copy an image file, not a folder.");
    }
    if meta.len() > MAX_BYTES as u64 {
        return Err("Clipboard image exceeds 48 MiB.");
    }
    let mut probe = [0u8; 30];
    let n = input.read(&mut probe).map_err(|_| INVALID)?;
    let format = Format::sniff(&probe[..n])
        .ok_or("Copied file is not a supported PNG, JPEG, WebP, or BMP image.")?;
    let stem = clean_stem(source);
    let draft = Draft::new(
        root,
        Path::new(&format!("Screenshot.{}", format.extension())),
    )
    .map_err(|_| SAVE_ERROR)?;
    let mut output = File::create_new(&draft.path).map_err(|_| SAVE_ERROR)?;
    output.write_all(&probe[..n]).map_err(|_| SAVE_ERROR)?;
    let mut size = n as u64;
    let mut buf = [0u8; 65536];
    loop {
        let read = input.read(&mut buf).map_err(|_| READ_ERROR)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        if size > MAX_BYTES as u64 {
            return Err("Clipboard image exceeds 48 MiB.");
        }
        output.write_all(&buf[..read]).map_err(|_| SAVE_ERROR)?;
    }
    drop(output);
    let dimensions = validate_file(&draft.path, format)?;
    Ok(Received {
        draft,
        format,
        dimensions,
        size,
        stem,
    })
}

async fn read_files(clipboard: &gdk::Clipboard) -> Result<Vec<PathBuf>, &'static str> {
    let formats = clipboard.formats();
    if formats.contains_type(gdk::FileList::static_type()) {
        let value = clipboard
            .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
            .await
            .map_err(|_| READ_ERROR)?;
        let list = value.get::<gdk::FileList>().map_err(|_| READ_ERROR)?;
        return Ok(list.files().into_iter().filter_map(|f| f.path()).collect());
    }
    let (input, _) = clipboard
        .read_future(&["text/uri-list"], glib::Priority::DEFAULT)
        .await
        .map_err(|_| READ_ERROR)?;
    let mut raw = Vec::new();
    loop {
        let chunk = input
            .read_bytes_future(8192, glib::Priority::DEFAULT)
            .await
            .map_err(|_| READ_ERROR)?;
        if chunk.is_empty() {
            break;
        }
        if raw.len() + chunk.len() > MAX_URI_LIST_BYTES {
            return Err("Too many files on the clipboard.");
        }
        raw.extend_from_slice(&chunk);
    }
    let text = String::from_utf8(raw).map_err(|_| READ_ERROR)?;
    Ok(parse_uri_list(&text))
}

async fn stream(clipboard: &gdk::Clipboard) -> Result<(Format, gio::InputStream), &'static str> {
    let formats = clipboard.formats();
    for (format, mime) in IMAGE_MIMES {
        if formats.contain_mime_type(mime) {
            return clipboard
                .read_future(&[mime], glib::Priority::DEFAULT)
                .await
                .map(|(input, _)| (format, input))
                .map_err(|_| READ_ERROR);
        }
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
        return Ok((
            Format::Png,
            gio::MemoryInputStream::from_bytes(&bytes).upcast(),
        ));
    }
    Err(NO_IMAGE)
}

async fn receive(clipboard: &gdk::Clipboard) -> Result<Received, &'static str> {
    if !has_direct_image(clipboard) && has_files(&clipboard.formats()) {
        let files = read_files(clipboard).await?;
        let path = match files.as_slice() {
            [] => return Err(NO_IMAGE),
            [only] => only.clone(),
            _ => return Err("Copy a single image file to paste it here."),
        };
        let root = draft::cache();
        return gio::spawn_blocking(move || import_file(&root, &path))
            .await
            .map_err(|_| READ_ERROR)?;
    }
    let (format, input) = stream(clipboard).await?;
    let draft = Draft::new(
        &draft::cache(),
        Path::new(&format!("Screenshot.{}", format.extension())),
    )
    .map_err(|_| SAVE_ERROR)?;
    let priority = glib::Priority::DEFAULT;
    let output = gio::File::for_path(&draft.path)
        .create_future(gio::FileCreateFlags::PRIVATE, priority)
        .await
        .map_err(|_| SAVE_ERROR)?;
    let mut header = Vec::with_capacity(30);
    let mut tail = [0u8; 12];
    let mut dimensions = None;
    let mut size = 0usize;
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
        if header.len() < 30 {
            header.extend_from_slice(&bytes[..bytes.len().min(30 - header.len())]);
            if dimensions.is_none() {
                match format {
                    Format::Png if header.len() >= 24 => {
                        dimensions = Some(png_dimensions(&header)?);
                    }
                    Format::Webp if header.len() >= 30 => {
                        dimensions = Some(webp_dimensions(&header)?);
                    }
                    Format::Bmp if header.len() >= 26 => {
                        dimensions = Some(bmp_dimensions(&header)?);
                    }
                    Format::Jpeg if header.len() >= 2 && !header.starts_with(&[0xff, 0xd8]) => {
                        return Err(INVALID);
                    }
                    _ => {}
                }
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
    let dimensions = match format {
        Format::Png => {
            if size < 36 || &tail != b"\0\0\0\0IEND\xaeB\x60\x82" {
                return Err(INVALID);
            }
            dimensions.ok_or(INVALID)?
        }
        Format::Webp => {
            dimensions.ok_or_else(|| webp_dimensions(&header).err().unwrap_or(INVALID))?
        }
        Format::Bmp => {
            dimensions.ok_or_else(|| bmp_dimensions(&header).err().unwrap_or(INVALID))?
        }
        Format::Jpeg => {
            let path = draft.path.clone();
            gio::spawn_blocking(move || validate_file(&path, Format::Jpeg))
                .await
                .map_err(|_| INVALID)??
        }
    };
    Ok(Received {
        draft,
        format,
        dimensions,
        size: size as u64,
        stem: "Screenshot".into(),
    })
}

pub async fn read(clipboard: &gdk::Clipboard) -> Result<Image, &'static str> {
    let received = glib::future_with_timeout(Duration::from_secs(12), receive(clipboard))
        .await
        .map_err(|_| "Clipboard timed out. Copy the image again.")??;
    let thumbnail = preview::clipboard_thumbnail(&received.draft.path)
        .await
        .map_err(|_| "Couldn’t preview this image. Check the file and glycin installation.")?;
    Ok(Image {
        draft: received.draft,
        dimensions: received.dimensions,
        size: received.size,
        format: received.format,
        stem: received.stem,
        thumbnail,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn reject_invalid_or_oversized_png_headers() {
        let header = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x0f\0\0\0\x08\x70";
        assert_eq!(png_dimensions(header), Ok((3840, 2160)));
        assert!(png_dimensions(&header[..20]).is_err());
        assert!(png_dimensions(&[0; 24]).is_err());
        for (w, h) in [(0, 1), (u32::MAX, u32::MAX), (8192, 8192), (16385, 1)] {
            assert!(check_dimensions(w, h).is_err());
        }
    }

    #[test]
    fn parse_jpeg_webp_and_bmp_headers() {
        // Minimal SOI + APP0 (4 bytes payload) + SOF0 (640x480) + EOI
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0x00, 0x06, 0x4a, 0x46, 0x49, 0x46, 0xff, 0xc0, 0x00, 0x0b,
            0x08, 0x01, 0xe0, 0x02, 0x80, 0x01, 0x01, 0x11, 0x00, 0xff, 0xd9,
        ];
        assert_eq!(jpeg_dimensions(&mut Cursor::new(&jpeg)), Ok((640, 480)));
        assert!(jpeg_dimensions(&mut Cursor::new(&jpeg[..10])).is_err());

        // WebP VP8X (1920x1080 -> 1919 = 0x077f, 1079 = 0x0437)
        let mut webp = [0u8; 30];
        webp[..4].copy_from_slice(b"RIFF");
        webp[8..16].copy_from_slice(b"WEBPVP8X");
        webp[24..27].copy_from_slice(&[0x7f, 0x07, 0x00]);
        webp[27..30].copy_from_slice(&[0x37, 0x04, 0x00]);
        assert_eq!(webp_dimensions(&webp), Ok((1920, 1080)));
        assert!(webp_dimensions(&webp[..16]).is_err());

        // BMP top-down (negative height = -320, width = 200)
        let mut bmp = [0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&200i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-320i32).to_le_bytes());
        assert_eq!(bmp_dimensions(&bmp), Ok((200, 320)));
    }

    #[test]
    fn parse_uri_list_ignores_comments_and_remote_uris() {
        let list = "# comment\nfile:///tmp/One%20Shot.jpg\r\nfile://localhost/tmp/two.png\nhttps://example.org/a.png\nfile://remote/a.png\n";
        assert_eq!(
            parse_uri_list(list),
            vec![
                PathBuf::from("/tmp/One Shot.jpg"),
                PathBuf::from("/tmp/two.png")
            ]
        );
    }

    #[test]
    fn import_copied_file_creates_private_draft_and_keeps_stem() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Holiday Photo.jpg");
        let jpeg = [
            0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0x00, 0x64, 0x00, 0xc8, 0x01, 0x01, 0x11,
            0x00, 0xff, 0xd9,
        ];
        std::fs::write(&path, jpeg).unwrap();
        let cache = dir.path().join("cache");
        let received = import_file(&cache, &path).unwrap();
        assert_eq!(received.format, Format::Jpeg);
        assert_eq!(received.dimensions, (200, 100));
        assert_eq!(received.size, jpeg.len() as u64);
        assert_eq!(received.stem, "Holiday Photo");
        assert_ne!(received.draft.path, path);
        assert_eq!(std::fs::read(&received.draft.path).unwrap(), jpeg);

        let text = dir.path().join("notes.txt");
        std::fs::write(&text, b"not an image").unwrap();
        assert!(import_file(&cache, &text).is_err());
    }
}
