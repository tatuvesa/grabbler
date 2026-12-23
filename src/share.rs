mod batch;
pub use batch::{BatchItem, batch_page};

use crate::draft::{Draft, cache};
use crate::settings::{row, section};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gio, glib,
    prelude::*,
};
use std::{
    cell::RefCell,
    fs::File,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
#[cfg(test)]
use std::{fs, os::unix::fs::PermissionsExt};

#[derive(Clone, Copy, Default)]
struct Options {
    random: bool,
    strip: bool,
    quality: Option<u8>,
    limit: Option<u32>,
}

impl Options {
    fn encode(self) -> bool {
        self.strip || self.quality.is_some() || self.limit.is_some()
    }
    fn name(self, source: &Path) -> PathBuf {
        let mut name = if self.random {
            let mut random = PathBuf::from(glib::uuid_string_random().as_str());
            if let Some(ext) = source.extension() {
                random.set_extension(ext);
            }
            random
        } else {
            PathBuf::from(source.file_name().unwrap())
        };
        if self.quality.is_some() {
            name.set_extension("jpg");
        }
        name
    }
}

struct Prepared {
    draft: Draft,
    size: u64,
    quality: Option<u8>,
}

impl Prepared {
    fn deliver(self) -> gio::File {
        self.draft.deliver()
    }
}

fn is_image_mime(mime: &str) -> bool {
    matches!(mime, "image/jpeg" | "image/png")
}

fn prepare_into(file: &Path, source: &Path, mime: &str, opts: Options) -> Result<u64, String> {
    let io = |e: std::io::Error| e.to_string();
    let mut input = File::open(source).map_err(io)?;
    if !input.metadata().map_err(io)?.is_file() {
        return Err("Select a regular file".into());
    }
    let mut output = File::create_new(file).map_err(io)?;
    if opts.encode() && is_image_mime(mime) {
        // Pin both codecs and stream via file descriptors so filenames cannot be
        // interpreted as ImageMagick options, delegates or frame selectors.
        let format = match mime {
            "image/jpeg" => "jpeg:-",
            "image/png" => "png:-",
            _ => return Err("Choose a JPEG or PNG image".into()),
        };
        let mut cmd = Command::new("magick");
        cmd.stdin(input).stdout(output).stderr(Stdio::null()).args([
            "-limit",
            "thread",
            "1",
            "-limit",
            "memory",
            "48MiB",
            "-limit",
            "map",
            "64MiB",
            "-limit",
            "disk",
            "512MiB",
            "-limit",
            "time",
            "25",
            format,
            "-auto-orient",
            "-colorspace",
            "sRGB",
            "-strip",
        ]);
        if let Some(edge) = opts.limit {
            cmd.args(["-resize", &format!("{edge}x{edge}>")]);
        }
        if let Some(q) = opts.quality {
            cmd.args([
                "-background",
                "white",
                "-alpha",
                "remove",
                "-alpha",
                "off",
                "-quality",
                &q.to_string(),
                "jpeg:-",
            ]);
        } else if mime == "image/png" {
            cmd.args(["-define", "png:exclude-chunk=all", "png:-"]);
        } else {
            cmd.args(["-quality", "95", "jpeg:-"]);
        }
        let status = cmd
            .status()
            .map_err(|_| "Install ImageMagick for image processing")?;
        if !status.success() {
            return Err("Image conversion failed. No file was shared.".into());
        }
    } else if opts.encode() {
        return Err("Choose a JPEG or PNG image".into());
    } else {
        std::io::copy(&mut input, &mut output).map_err(io)?;
    }
    let size = file.metadata().map_err(io)?.len();
    if opts.encode() && size == 0 {
        return Err("Empty image output".into());
    }
    Ok(size)
}

fn prepare(
    root: &Path,
    source: &Path,
    mime: &str,
    opts: Options,
    name: &Path,
) -> Result<Prepared, String> {
    let io = |e: std::io::Error| e.to_string();
    let draft = Draft::new(root, name).map_err(io)?;
    let size = prepare_into(&draft.path, source, mime, opts)?;
    Ok(Prepared {
        draft,
        size,
        quality: opts.quality,
    })
}

// Parse the decimal limit directly in bytes, without floating-point rounding.
fn bytes(text: &str, mb: bool) -> Option<u64> {
    let text = text.trim().replace(',', ".");
    let (whole, frac) = text.split_once('.').unwrap_or((&text, ""));
    let digits = if mb { 6 } else { 3 };
    if frac.len() > digits
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let value = format!("{whole}{frac:0<digits$}").parse::<u64>().ok()?;
    (value > 0).then_some(value)
}

// Always encode from the original. Keep the actual winning file so the size
// checked here is the size handed to the receiving application.
fn fit<T>(limit: u64, mut encode: impl FnMut(u8) -> Result<(u64, T), String>) -> Result<T, String> {
    let mut best = None;
    let (mut low, mut high) = (1, 100);
    while low <= high {
        let q = if high == 100 {
            100
        } else {
            low + (high - low) / 2
        };
        let (size, candidate) = encode(q)?;
        if size <= limit {
            best = Some(candidate);
            low = q + 1;
        } else {
            high = q - 1;
        }
    }
    best.ok_or_else(|| {
        "Too small for this image. Increase the target or reduce the dimensions.".into()
    })
}

pub enum Source<'a> {
    File(&'a gio::FileInfo),
    Clipboard(crate::clipboard::Image),
}

struct Paste {
    draft: RefCell<Option<Draft>>,
    format: crate::clipboard::Format,
    name: gtk::Entry,
    extension: gtk::Label,
}

impl Paste {
    fn new(body: &gtk::Box, image: crate::clipboard::Image) -> Self {
        let (w, h) = image.dimensions;
        let summary = gtk::Box::new(Horizontal, 16);
        summary.add_css_class("paste-summary");
        let picture = gtk::Picture::for_paintable(&image.thumbnail);
        picture.set_size_request(144, 90);
        picture.set_content_fit(gtk::ContentFit::Contain);
        summary.append(&picture);
        let fields = gtk::Box::new(Vertical, 6);
        fields.set_valign(gtk::Align::Center);
        fields.append(
            &gtk::Label::builder()
                .label(format!(
                    "{w} × {h} px   ·   {}   ·   {}",
                    image.format.label(),
                    glib::format_size(image.size)
                ))
                .xalign(0.)
                .css_classes(["setting-name"])
                .build(),
        );
        let line = gtk::Box::new(Horizontal, 6);
        let name = gtk::Entry::builder()
            .text(&image.stem)
            .hexpand(true)
            .max_length(250)
            .build();
        name.update_property(&[gtk::accessible::Property::Label("Image name")]);
        let extension = gtk::Label::new(Some(&format!(".{}", image.format.extension())));
        line.append(&name);
        line.append(&extension);
        fields.append(&line);
        summary.append(&fields);
        body.append(&summary);
        Self {
            draft: RefCell::new(Some(image.draft)),
            format: image.format,
            name,
            extension,
        }
    }

    fn filename(
        &self,
        random: bool,
        jpeg: bool,
        filter: Option<&gtk::FileFilter>,
    ) -> Option<PathBuf> {
        self.name.set_sensitive(!random);
        let text = self.name.text();
        let stem = if random {
            glib::uuid_string_random().to_string()
        } else {
            text.trim().to_owned()
        };
        if stem.is_empty()
            || stem.contains('/')
            || matches!(stem.as_str(), "." | "..")
            || stem.len() > 250
        {
            return None;
        }
        let suffix = if jpeg || self.format == crate::clipboard::Format::Jpeg {
            if matches_filter(filter, Path::new(&format!("{stem}.jpg")), "image/jpeg") {
                ".jpg".to_owned()
            } else {
                ".jpeg".to_owned()
            }
        } else {
            format!(".{}", self.format.extension())
        };
        self.extension.set_text(&suffix);
        Some(PathBuf::from(format!("{stem}{suffix}")))
    }
}

fn matches_filter(filter: Option<&gtk::FileFilter>, name: &Path, mime: &str) -> bool {
    filter.is_none_or(|f| {
        let candidate = gio::FileInfo::new();
        candidate.set_display_name(&name.to_string_lossy());
        candidate.set_content_type(mime);
        f.match_(&candidate)
    })
}

struct Editor {
    paste: Option<Paste>,
    source: PathBuf,
    mime: String,
    size: u64,
    filter: Option<gtk::FileFilter>,
    random: gtk::Switch,
    strip: gtk::Switch,
    mode: gtk::DropDown,
    target_row: gtk::Box,
    target: gtk::Entry,
    units: gtk::DropDown,
    quality: gtk::Scale,
    limit: gtk::DropDown,
    status: gtk::Label,
    confirm: gtk::Button,
    generation: Arc<AtomicU64>,
    prepared: RefCell<Option<Prepared>>,
    send: Box<dyn Fn(gio::File)>,
}

impl Editor {
    fn options(&self) -> Options {
        Options {
            random: self.random.is_active(),
            strip: self.strip.is_active(),
            quality: (self.mode.selected() != 0).then(|| self.quality.value() as u8),
            limit: match self.limit.selected() {
                1 => Some(1920),
                2 => Some(1280),
                3 => Some(800),
                _ => None,
            },
        }
    }

    fn update(self: &Rc<Self>, confirm: bool) {
        if confirm && let Some(copy) = self.prepared.take() {
            (self.send)(copy.deliver());
            return;
        }
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        self.prepared.take();
        let opts = self.options();
        let targeted = self.mode.selected() == 2;
        self.quality.set_visible(self.mode.selected() == 1);
        self.target_row.set_visible(targeted);
        self.confirm.set_sensitive(false);
        let target = if targeted {
            let Some(limit) = bytes(&self.target.text(), self.units.selected() == 1) else {
                self.status.set_text("Enter a positive size in kB or MB.");
                return;
            };
            Some(limit)
        } else {
            None
        };
        let forced = opts.limit.is_some() || opts.quality.is_some();
        self.strip.set_sensitive(!forced);
        if forced && !opts.strip {
            self.strip.set_active(true);
            return;
        }
        let jpeg = opts.quality.is_some();
        let mime = if jpeg { "image/jpeg" } else { &self.mime };
        let filter = self.filter.as_ref();
        let name = if let Some(paste) = &self.paste {
            let Some(name) = paste.filename(opts.random, jpeg, filter) else {
                self.status
                    .set_text("Enter a single file name without the extension.");
                return;
            };
            name
        } else {
            opts.name(&self.source)
        };
        if !matches_filter(filter, &name, mime) {
            self.status.set_text(if self.paste.is_some() && !jpeg && self.mode.is_sensitive() {
                "PNG isn’t accepted. Choose JPEG compression to flatten transparency onto white."
            } else {
                "The new filename or format doesn’t match the active file filter."
            });
            return;
        }
        if let Some(paste) = &self.paste
            && !opts.encode()
        {
            if confirm {
                let Some(mut draft) = paste.draft.take() else {
                    return;
                };
                if draft.rename(&name).is_err() {
                    paste.draft.replace(Some(draft));
                    self.status
                        .set_text("Couldn’t rename the image. Try another name.");
                    self.confirm.set_sensitive(true);
                    return;
                }
                (self.send)(draft.deliver());
            } else {
                self.status.set_text(&format!(
                    "Original {} and metadata retained",
                    paste.format.label()
                ));
                self.confirm.set_sensitive(true);
            }
            return;
        }
        if !opts.encode() && !confirm {
            self.confirm.set_sensitive(opts.random);
            self.status.set_text(if opts.random {
                "Original content and metadata retained"
            } else {
                "Choose at least one change"
            });
            return;
        }
        self.status.set_text(if confirm {
            "Copying…"
        } else if targeted {
            "Finding the best JPEG quality…"
        } else {
            "Calculating size…"
        });
        let weak = Rc::downgrade(self);
        // Debounce slider motion and serialize expensive conversions. Never
        // publish an old result after an option changed or the page closed.
        glib::spawn_future_local(async move {
            if !confirm {
                glib::timeout_future(Duration::from_millis(300)).await;
            }
            let decoder = crate::preview::decoder();
            let _slot = decoder.lock().await;
            let Some(editor) = weak.upgrade() else { return };
            if editor.generation.load(Ordering::Relaxed) != generation {
                return;
            }
            let source = editor.source.clone();
            let mime = editor.mime.clone();
            let current = editor.generation.clone();
            drop(editor);
            let result = gio::spawn_blocking(move || {
                let root = cache();
                if let Some(limit) = target {
                    fit(limit, |q| {
                        if current.load(Ordering::Relaxed) != generation {
                            return Err("Cancelled".into());
                        }
                        let copy = prepare(
                            &root,
                            &source,
                            &mime,
                            Options {
                                quality: Some(q),
                                ..opts
                            },
                            &name,
                        )?;
                        Ok((copy.size, copy))
                    })
                } else {
                    prepare(&root, &source, &mime, opts, &name)
                }
            })
            .await;
            let Some(editor) = weak.upgrade() else { return };
            if editor.generation.load(Ordering::Relaxed) != generation {
                return;
            }
            match result.unwrap_or_else(|_| Err("Could not prepare file".into())) {
                Ok(copy) if confirm => (editor.send)(copy.deliver()),
                Ok(copy) => {
                    let delta = 100. * copy.size as f64 / editor.size.max(1) as f64 - 100.;
                    let detail = match (target, copy.quality) {
                        (Some(_), Some(q)) => format!("JPEG quality {q}%"),
                        _ => "Metadata stripped".to_owned(),
                    };
                    editor.status.set_text(&format!(
                        "{}  →  {} ({delta:+.0}%)  ·  {detail}",
                        glib::format_size(editor.size),
                        glib::format_size(copy.size)
                    ));
                    editor.prepared.replace(Some(copy));
                    editor.confirm.set_sensitive(true);
                }
                Err(message) => editor.status.set_text(&message),
            }
        });
    }
}

pub fn page(
    input: Source,
    copy: bool,
    filter: Option<&gtk::FileFilter>,
    send: impl Fn(gio::File) + 'static,
) -> gtk::Box {
    let body = gtk::Box::new(Vertical, 8);
    body.add_css_class("preferences");
    let (source, mime, size, title, paste) = match input {
        Source::File(info) => (
            crate::picker::file(info).path().unwrap(),
            info.content_type().unwrap_or_default().to_string(),
            info.size() as u64,
            info.display_name().to_string(),
            None,
        ),
        Source::Clipboard(image) => (
            image.draft.path.clone(),
            image.format.mime().to_owned(),
            image.size,
            "Sharing options".to_owned(),
            Some(Paste::new(&body, image)),
        ),
    };
    let image = matches!(mime.as_str(), "image/jpeg" | "image/png");
    let random = gtk::Switch::builder().active(paste.is_none()).build();
    let strip = gtk::Switch::new();
    let mode = gtk::DropDown::from_strings(&["Off", "Quality", "Target size"]);
    let target_row = gtk::Box::new(Horizontal, 8);
    let target = gtk::Entry::builder()
        .text("10")
        .width_chars(8)
        .max_width_chars(12)
        .input_purpose(gtk::InputPurpose::Number)
        .max_length(15)
        .build();
    target.update_property(&[gtk::accessible::Property::Label("Maximum file size")]);
    let units = gtk::DropDown::from_strings(&["kB", "MB"]);
    units.set_selected(1);
    units.set_tooltip_text(Some("1 kB = 1,000 bytes. 1 MB = 1,000,000 bytes."));
    target_row.append(
        &gtk::Label::builder()
            .label("Maximum file size")
            .hexpand(true)
            .xalign(0.)
            .build(),
    );
    target_row.append(&target);
    target_row.append(&units);
    target_row.set_margin_start(58);
    target_row.set_margin_end(14);
    target_row.set_margin_bottom(12);
    let quality = gtk::Scale::with_range(Horizontal, 1., 100., 1.);
    quality.set_value(82.);
    quality.set_draw_value(true);
    quality.set_value_pos(gtk::PositionType::Right);
    quality.set_format_value_func(|_, q| format!("{q:.0}%"));
    let limit = gtk::DropDown::from_strings(&["Original", "1920 px", "1280 px", "800 px"]);
    let group = section(
        &body,
        &if paste.is_some() {
            title
        } else {
            format!("{title}   ·   {}", glib::format_size(size))
        },
    );
    row(
        &group,
        "edit-rename-symbolic",
        "lavender",
        "Random filename",
        "Replace the name only on the copy",
        &random,
    );
    if image {
        row(
            &group,
            "edit-clear-symbolic",
            "mint",
            "Strip metadata",
            "Re-encode without tags, profiles or comments",
            &strip,
        );
        row(
            &group,
            "zoom-fit-best-symbolic",
            "blue",
            "Resize and strip metadata",
            "Maximum edge, no upscaling",
            &limit,
        );
        let allowed = matches_filter(filter, Path::new("image.jpg"), "image/jpeg")
            || (paste.is_some() && matches_filter(filter, Path::new("image.jpeg"), "image/jpeg"));
        mode.set_sensitive(allowed);
        let note = if !allowed {
            "The current filter excludes JPEG"
        } else if mime == "image/png" {
            "Strips metadata and flattens transparency onto white"
        } else {
            "Strips metadata and keeps the selected dimensions"
        };
        row(
            &group,
            "image-x-generic-symbolic",
            "orange",
            "JPEG compression",
            note,
            &mode,
        );
        quality.set_margin_start(16);
        quality.set_margin_end(16);
        quality.set_margin_bottom(8);
        group.append(&quality);
        group.append(&target_row);
    }
    let action = gtk::Button::with_label(if copy {
        "Copy file"
    } else if paste.is_some() {
        "Use image"
    } else {
        "Use copy"
    });
    action.set_css_classes(&["confirm", "suggested-action"]);
    let status = gtk::Label::builder()
        .xalign(0.)
        .wrap(true)
        .hexpand(true)
        .css_classes(["secondary"])
        .build();
    let footer = gtk::Box::new(Horizontal, 12);
    footer.add_css_class("share-footer");
    footer.append(&status);
    footer.append(&action);
    let note = gtk::Label::builder()
        .xalign(0.)
        .wrap(true)
        .css_classes(["secondary"])
        .label("Grabbler returns a local copy. Copies are cleaned up on the next launch after 24 hours.")
        .build();
    body.append(&note);
    let page = gtk::Box::new(Vertical, 0);
    page.append(
        &gtk::ScrolledWindow::builder()
            .child(&body)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    );
    page.append(&footer);
    let editor = Rc::new(Editor {
        source,
        mime,
        size,
        paste,
        filter: filter.cloned(),
        random,
        strip,
        mode,
        target,
        target_row,
        units,
        quality,
        limit,
        status,
        confirm: action,
        generation: Default::default(),
        prepared: Default::default(),
        send: Box::new(send),
    });
    if let Some(paste) = &editor.paste {
        paste.name.connect_changed(glib::clone!(
            #[weak]
            editor,
            move |_| editor.update(false)
        ));
        paste.name.connect_activate(glib::clone!(
            #[weak]
            editor,
            move |_| {
                if editor.confirm.is_sensitive() {
                    editor.confirm.emit_clicked();
                }
            }
        ));
        page.connect_map(glib::clone!(
            #[weak]
            editor,
            move |_| {
                if editor.confirm.is_sensitive() {
                    editor.confirm.grab_focus();
                } else {
                    editor.mode.grab_focus();
                }
            }
        ));
    }
    for switch in [&editor.random, &editor.strip] {
        switch.connect_active_notify(glib::clone!(
            #[weak]
            editor,
            move |_| editor.update(false)
        ));
    }
    for menu in [&editor.limit, &editor.mode, &editor.units] {
        menu.connect_selected_notify(glib::clone!(
            #[weak]
            editor,
            move |_| editor.update(false)
        ));
    }
    editor.target.connect_changed(glib::clone!(
        #[weak]
        editor,
        move |_| editor.update(false)
    ));
    editor.quality.connect_value_changed(glib::clone!(
        #[weak]
        editor,
        move |_| editor.update(false)
    ));
    editor.confirm.connect_clicked(glib::clone!(
        #[weak]
        editor,
        move |_| editor.update(true)
    ));
    editor.update(false);
    page.connect_destroy(move |_| {
        editor.generation.fetch_add(1, Ordering::Relaxed);
        editor.prepared.take();
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prepare(root: &Path, source: &Path, mime: &str, opts: Options) -> Result<Prepared, String> {
        super::prepare(root, source, mime, opts, &opts.name(source))
    }

    #[test]
    fn size_input_is_decimal_and_exact() {
        assert_eq!(bytes("10", true), Some(10_000_000));
        assert_eq!(bytes(" 0,125 ", true), Some(125_000));
        assert_eq!(bytes(".001", false), Some(1));
        for value in [
            "",
            "0",
            "-1",
            "1.0001",
            "2.3.1",
            "NaN",
            "18446744073709551615",
        ] {
            assert_eq!(bytes(value, false), None);
        }
    }

    #[test]
    fn search_honours_exact_limits_and_stops_on_error() {
        for n in 0..=101u64 {
            let mut attempts = 0;
            let result = fit(n, |q| {
                attempts += 1;
                Ok((u64::from(q), q))
            });
            assert!(attempts <= 8);
            assert_eq!(result.ok(), (n > 0).then_some(n.min(100) as u8));
        }
        assert!(fit::<()>(10, |_| Err("cancelled".into())).is_err());
    }

    #[test]
    fn target_delivers_the_measured_jpeg_and_discards_other_attempts() {
        if Command::new("magick").arg("-version").output().is_err() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.png");
        assert!(
            Command::new("magick")
                .args(["-size", "640x480", "gradient:"])
                .arg(&source)
                .status()
                .unwrap()
                .success()
        );
        let original = fs::read(&source).unwrap();
        let encode = |q| {
            let opts = Options {
                quality: Some(q),
                random: true,
                ..Default::default()
            };
            let copy = prepare(root.path(), &source, "image/png", opts)?;
            Ok((copy.size, copy))
        };
        let maximum = encode(60).unwrap().0;
        assert!(encode(100).unwrap().0 > maximum);
        let copy = fit(maximum, encode).unwrap();
        assert!(copy.size <= maximum);
        let expected = copy.size;
        let output = copy.deliver().path().unwrap();
        assert_eq!(output.metadata().unwrap().len(), expected);
        assert!(fs::read(output).unwrap().starts_with(&[0xff, 0xd8]));
        assert!(fit(1, encode).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
        assert_eq!(fs::read(source).unwrap(), original);
    }

    #[test]
    fn random_copy_is_private_and_discarded_on_back() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("Personal info.txt");
        fs::write(&file, b"local text").unwrap();
        let opts = Options {
            random: true,
            ..Default::default()
        };
        let result = prepare(root.path(), &file, "text/plain", opts).unwrap();
        let path = result.draft.path.clone();
        assert_ne!(path.file_name(), file.file_name());
        assert_eq!(path.extension().unwrap(), "txt");
        assert_eq!(fs::read(&path).unwrap(), fs::read(&file).unwrap());
        assert_eq!(
            fs::metadata(result.draft.path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o077,
            0
        );
        drop(result);
        assert!(!path.exists());
        assert!(file.exists());
    }

    #[test]
    fn invalid_image_never_falls_back_to_original() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("broken.jpg");
        fs::write(&file, b"PRIVATE").unwrap();
        assert!(
            prepare(
                root.path(),
                &file,
                "image/jpeg",
                Options {
                    strip: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn image_size_matches_delivered_copy_and_comments_are_removed() {
        if Command::new("magick").arg("-version").output().is_err() {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        for ext in ["jpeg", "png"] {
            let path = root.path().join(format!("photo.{ext}"));
            assert!(
                Command::new("magick")
                    .args([
                        "-size",
                        "96x48",
                        "gradient:",
                        "-set",
                        "comment",
                        "PRIVATE NOTE"
                    ])
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success()
            );
            let original = fs::read(&path).unwrap();
            assert!(original.windows(12).any(|s| s == b"PRIVATE NOTE"));
            for quality in [None, Some(1), Some(100)] {
                let opts = Options {
                    strip: true,
                    random: true,
                    limit: Some(48),
                    quality,
                };
                let prepared = prepare(root.path(), &path, &format!("image/{ext}"), opts).unwrap();
                let expected = prepared.size;
                let output = prepared.deliver().path().unwrap();
                let data = fs::read(&output).unwrap();
                assert!(!data.windows(12).any(|s| s == b"PRIVATE NOTE"));
                assert_eq!(expected, data.len() as u64);
                let dims = Command::new("magick")
                    .args(["identify", "-format", "%wx%h"])
                    .arg(output)
                    .output()
                    .unwrap();
                assert_eq!(dims.stdout, b"48x24");
                assert_eq!(fs::read(&path).unwrap(), original);
            }
        }
    }
}
