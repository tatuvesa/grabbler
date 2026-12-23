use super::*;
use crate::draft::BatchDraft;
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct BatchItem {
    pub path: PathBuf,
    pub name: String,
    pub mime: String,
    pub size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Naming {
    Random,
    Pattern,
    Original,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PatternSpec {
    prefix: String,
    start: u64,
    width: usize,
    suffix: String,
}

fn parse_pattern(input: &str, count: usize) -> Result<PatternSpec, &'static str> {
    let trimmed = input.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\0')
        || matches!(trimmed, "." | "..")
        || trimmed.len() > 200
    {
        return Err("Enter a naming pattern such as holiday-001.");
    }
    if let Some(hash_start) = trimmed.find('#') {
        let hashes = trimmed[hash_start..]
            .bytes()
            .take_while(|&b| b == b'#')
            .count();
        return Ok(PatternSpec {
            prefix: trimmed[..hash_start].to_owned(),
            start: 1,
            width: hashes,
            suffix: trimmed[hash_start + hashes..].to_owned(),
        });
    }
    let digit_len = trimmed
        .bytes()
        .rev()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digit_len > 0 && digit_len < trimmed.len() {
        let split = trimmed.len() - digit_len;
        let digits = &trimmed[split..];
        let start = digits.parse::<u64>().unwrap_or(1);
        return Ok(PatternSpec {
            prefix: trimmed[..split].to_owned(),
            start,
            width: digit_len,
            suffix: String::new(),
        });
    }
    let width = count.max(1).to_string().len().max(3);
    let prefix = if trimmed.ends_with(['-', '_', ' ']) {
        trimmed.to_owned()
    } else {
        format!("{trimmed}-")
    };
    Ok(PatternSpec {
        prefix,
        start: 1,
        width,
        suffix: String::new(),
    })
}

fn unique_name(used: &mut HashSet<String>, stem: &str, ext: &str) -> Result<PathBuf, &'static str> {
    let make = |n: Option<usize>| match n {
        None => format!("{stem}{ext}"),
        Some(n) => format!("{stem}-{n}{ext}"),
    };
    let mut attempt = None;
    loop {
        let candidate = make(attempt);
        let key = candidate.to_lowercase();
        if used.insert(key) {
            let path = PathBuf::from(&candidate);
            if path.file_name() != Some(path.as_os_str()) || candidate.len() > 255 {
                return Err("Generated filename is invalid or too long.");
            }
            return Ok(path);
        }
        attempt = Some(attempt.map_or(2, |n| n + 1));
    }
}

fn plan_names(
    items: &[BatchItem],
    naming: Naming,
    pattern: &str,
    jpeg: bool,
    jpeg_ext: &str,
) -> Result<Vec<PathBuf>, &'static str> {
    let spec = if naming == Naming::Pattern {
        Some(parse_pattern(pattern, items.len())?)
    } else {
        None
    };
    let mut used = HashSet::new();
    let mut names = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        let ext = if jpeg && is_image_mime(&item.mime) {
            jpeg_ext.to_owned()
        } else {
            item.path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| format!(".{e}"))
                .unwrap_or_default()
        };
        let stem = match naming {
            Naming::Random => glib::uuid_string_random().to_string(),
            Naming::Pattern => {
                let s = spec.as_ref().unwrap();
                let num = s.start.saturating_add(idx as u64);
                format!("{}{:0width$}{}", s.prefix, num, s.suffix, width = s.width)
            }
            Naming::Original => item
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("file")
                .to_owned(),
        };
        names.push(unique_name(&mut used, &stem, &ext)?);
    }
    Ok(names)
}

fn prepare_batch_item(
    dest: &Path,
    item: &BatchItem,
    opts: Options,
    target: Option<u64>,
    generation: &AtomicU64,
    expected: u64,
) -> Result<(u64, Option<u8>), String> {
    if generation.load(Ordering::Relaxed) != expected {
        return Err("Cancelled".into());
    }
    if opts.encode() && is_image_mime(&item.mime) {
        if let Some(limit) = target {
            let root = cache();
            let chosen = fit(limit, |q| {
                if generation.load(Ordering::Relaxed) != expected {
                    return Err("Cancelled".into());
                }
                let copy = prepare(
                    &root,
                    &item.path,
                    &item.mime,
                    Options {
                        quality: Some(q),
                        ..opts
                    },
                    dest.file_name().map(Path::new).unwrap(),
                )?;
                Ok((copy.size, copy))
            })?;
            let size = chosen.size;
            let q = chosen.quality;
            std::fs::rename(&chosen.draft.path, dest).map_err(|e| e.to_string())?;
            return Ok((size, q));
        }
        let size = prepare_into(dest, &item.path, &item.mime, opts)?;
        return Ok((size, opts.quality));
    }
    let copy_opts = Options {
        random: false,
        strip: false,
        quality: None,
        limit: None,
    };
    let size = prepare_into(dest, &item.path, &item.mime, copy_opts)?;
    Ok((size, None))
}

struct RowUi {
    target_name: gtk::Label,
    detail: gtk::Label,
}

struct BatchEditor {
    items: Vec<BatchItem>,
    copy: bool,
    filter: Option<gtk::FileFilter>,
    naming: gtk::DropDown,
    pattern_row: gtk::Box,
    pattern: gtk::Entry,
    strip: gtk::Switch,
    mode: gtk::DropDown,
    target_row: gtk::Box,
    target: gtk::Entry,
    units: gtk::DropDown,
    quality: gtk::Scale,
    limit: gtk::DropDown,
    rows: Vec<RowUi>,
    progress: gtk::ProgressBar,
    status: gtk::Label,
    cancel: gtk::Button,
    confirm: gtk::Button,
    generation: Arc<AtomicU64>,
    planned: RefCell<Vec<PathBuf>>,
    prepared: RefCell<Option<BatchDraft>>,
    send: Box<dyn Fn(Vec<gio::File>)>,
}

impl BatchEditor {
    fn naming_mode(&self) -> Naming {
        match self.naming.selected() {
            0 => Naming::Random,
            1 => Naming::Pattern,
            _ => Naming::Original,
        }
    }

    fn options(&self) -> Options {
        let has_image = self.items.iter().any(|i| is_image_mime(&i.mime));
        Options {
            random: self.naming_mode() == Naming::Random,
            strip: has_image && self.strip.is_active(),
            quality: (has_image && self.mode.selected() != 0).then(|| self.quality.value() as u8),
            limit: if has_image {
                match self.limit.selected() {
                    1 => Some(1920),
                    2 => Some(1280),
                    3 => Some(800),
                    _ => None,
                }
            } else {
                None
            },
        }
    }

    fn confirm_label(&self) -> &'static str {
        if self.copy {
            "Copy files"
        } else {
            "Use copies"
        }
    }

    fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.prepared.take();
        self.cancel.set_visible(false);
        self.progress.set_visible(false);
    }

    fn refresh_plan(&self) {
        self.invalidate();
        let naming = self.naming_mode();
        self.pattern_row.set_visible(naming == Naming::Pattern);
        let opts = self.options();
        let targeted = self.mode.selected() == 2;
        self.quality.set_visible(self.mode.selected() == 1);
        self.target_row.set_visible(targeted);

        let forced = opts.limit.is_some() || opts.quality.is_some();
        self.strip.set_sensitive(!forced);
        if forced && !opts.strip {
            self.strip.set_active(true);
            return;
        }
        if targeted && bytes(&self.target.text(), self.units.selected() == 1).is_none() {
            self.confirm.set_sensitive(false);
            self.status.set_text("Enter a positive size in kB or MB.");
            return;
        }

        let jpeg = opts.quality.is_some();
        let filter = self.filter.as_ref();
        let jpeg_ext = if matches_filter(filter, Path::new("image.jpg"), "image/jpeg") {
            ".jpg"
        } else {
            ".jpeg"
        };
        let planned = match plan_names(&self.items, naming, &self.pattern.text(), jpeg, jpeg_ext) {
            Ok(names) => names,
            Err(msg) => {
                self.planned.borrow_mut().clear();
                self.confirm.set_sensitive(false);
                self.status.set_text(msg);
                return;
            }
        };

        let mut incompatible = 0usize;
        for ((item, name), row) in self.items.iter().zip(&planned).zip(&self.rows) {
            row.target_name.set_text(&name.to_string_lossy());
            let out_mime = if jpeg && is_image_mime(&item.mime) {
                "image/jpeg"
            } else {
                &item.mime
            };
            row.detail.remove_css_class("error");
            if !matches_filter(filter, name, out_mime) {
                incompatible += 1;
                row.detail.add_css_class("error");
                row.detail.set_text("Excluded by active file filter");
            } else {
                row.detail
                    .set_text(&format!("{}  ·  Ready", glib::format_size(item.size)));
            }
        }
        self.planned.replace(planned);

        let any_change = naming != Naming::Original || opts.encode();
        if incompatible > 0 {
            self.confirm.set_sensitive(false);
            self.status.set_text(&format!(
                "{incompatible} {} excluded by the active file filter.",
                if incompatible == 1 {
                    "file is"
                } else {
                    "files are"
                }
            ));
            return;
        }
        if !any_change {
            self.confirm.set_sensitive(false);
            self.confirm.set_label(self.confirm_label());
            self.status.set_text("Choose a naming rule or image option");
            return;
        }
        self.confirm.set_sensitive(true);
        if opts.encode() {
            self.confirm.set_label("Prepare copies");
            self.status
                .set_text("Preview ready · Click Prepare copies to process");
        } else {
            self.confirm.set_label(self.confirm_label());
            self.status
                .set_text("Original content and metadata retained");
        }
    }

    fn run_batch(self: &Rc<Self>, deliver_immediately: bool) {
        if let Some(batch) = self.prepared.take() {
            (self.send)(batch.deliver());
            return;
        }
        let opts = self.options();
        let targeted = self.mode.selected() == 2;
        let target = if targeted {
            let Some(limit) = bytes(&self.target.text(), self.units.selected() == 1) else {
                self.status.set_text("Enter a positive size in kB or MB.");
                return;
            };
            Some(limit)
        } else {
            None
        };
        let planned = self.planned.borrow().clone();
        if planned.len() != self.items.len() {
            return;
        }

        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let total = self.items.len();
        self.confirm.set_sensitive(false);
        self.cancel.set_visible(true);
        self.progress.set_visible(true);
        self.progress.set_fraction(0.0);
        self.status.set_text(&format!("Preparing 1 of {total}…"));

        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(mut batch) = BatchDraft::new(&cache()) else {
                if let Some(ed) = weak.upgrade() {
                    ed.cancel.set_visible(false);
                    ed.progress.set_visible(false);
                    ed.status.set_text("Couldn’t create temporary directory.");
                }
                return;
            };
            let mut total_in = 0u64;
            let mut total_out = 0u64;
            let mut failures = 0usize;

            for (index, name) in planned.into_iter().enumerate() {
                let (item, gen_arc) = {
                    let Some(ed) = weak.upgrade() else { return };
                    if ed.generation.load(Ordering::Relaxed) != generation {
                        return;
                    }
                    ed.rows[index].detail.remove_css_class("error");
                    ed.rows[index].detail.set_text("Processing…");
                    ed.status
                        .set_text(&format!("Preparing {} of {total}…", index + 1));
                    (ed.items[index].clone(), ed.generation.clone())
                };
                total_in += item.size;
                let dest = match batch.reserve(&name) {
                    Ok(p) => p,
                    Err(e) => {
                        if let Some(ed) = weak.upgrade() {
                            ed.rows[index].detail.add_css_class("error");
                            ed.rows[index].detail.set_text(&e.to_string());
                        }
                        failures += 1;
                        continue;
                    }
                };
                let decoder = crate::preview::decoder();
                let _slot = decoder.lock().await;
                if gen_arc.load(Ordering::Relaxed) != generation {
                    return;
                }
                let dest_copy = dest.clone();
                let item_copy = item.clone();
                let gen_clone = gen_arc.clone();
                let result = gio::spawn_blocking(move || {
                    prepare_batch_item(&dest_copy, &item_copy, opts, target, &gen_clone, generation)
                })
                .await;

                let Some(ed) = weak.upgrade() else { return };
                if ed.generation.load(Ordering::Relaxed) != generation {
                    return;
                }
                ed.progress.set_fraction((index + 1) as f64 / total as f64);
                match result.unwrap_or_else(|_| Err("Could not prepare file".into())) {
                    Ok((out_size, quality)) => {
                        batch.push(dest);
                        total_out += out_size;
                        let summary = if opts.encode() && is_image_mime(&item.mime) {
                            let delta = 100. * out_size as f64 / item.size.max(1) as f64 - 100.;
                            let tag = match (target, quality) {
                                (Some(_), Some(q)) => format!("JPEG {q}%"),
                                (_, Some(q)) => format!("JPEG {q}%"),
                                _ => "Metadata stripped".to_owned(),
                            };
                            format!(
                                "{} → {} ({delta:+.0}%)  ·  {tag}",
                                glib::format_size(item.size),
                                glib::format_size(out_size)
                            )
                        } else {
                            format!("{}  ·  Copied", glib::format_size(out_size))
                        };
                        ed.rows[index].detail.set_text(&summary);
                    }
                    Err(msg) => {
                        failures += 1;
                        ed.rows[index].detail.add_css_class("error");
                        ed.rows[index].detail.set_text(&msg);
                    }
                }
            }

            let Some(ed) = weak.upgrade() else { return };
            if ed.generation.load(Ordering::Relaxed) != generation {
                return;
            }
            ed.cancel.set_visible(false);
            ed.progress.set_visible(false);
            if failures > 0 {
                ed.confirm.set_sensitive(true);
                ed.confirm.set_label("Prepare copies");
                ed.status.set_text(&format!(
                    "{failures} of {total} failed. Adjust options and try again."
                ));
                return;
            }
            if deliver_immediately {
                (ed.send)(batch.deliver());
                return;
            }
            let delta = 100. * total_out as f64 / total_in.max(1) as f64 - 100.;
            ed.status.set_text(&format!(
                "{total} copies ready  ·  {} → {} ({delta:+.0}%)",
                glib::format_size(total_in),
                glib::format_size(total_out)
            ));
            ed.prepared.replace(Some(batch));
            ed.confirm.set_label(ed.confirm_label());
            ed.confirm.set_sensitive(true);
            ed.confirm.grab_focus();
        });
    }
}

pub fn batch_page(
    items: Vec<BatchItem>,
    copy: bool,
    filter: Option<&gtk::FileFilter>,
    send: impl Fn(Vec<gio::File>) + 'static,
) -> gtk::Box {
    let body = gtk::Box::new(Vertical, 8);
    body.add_css_class("preferences");

    let total_size: u64 = items.iter().map(|i| i.size).sum();
    let any_image = items.iter().any(|i| is_image_mime(&i.mime));
    let mixed = any_image && items.iter().any(|i| !is_image_mime(&i.mime));

    let group = section(
        &body,
        &format!(
            "{} files   ·   {}",
            items.len(),
            glib::format_size(total_size)
        ),
    );
    let naming = gtk::DropDown::from_strings(&[
        "Random filenames",
        "Sequential pattern",
        "Keep original names",
    ]);
    row(
        &group,
        "document-edit-symbolic",
        "lavender",
        "Filenames",
        "Unique names for every copy; originals stay untouched",
        &naming,
    );

    let pattern_row = gtk::Box::new(Horizontal, 8);
    let pattern = gtk::Entry::builder()
        .text("copy-001")
        .placeholder_text("holiday-001")
        .hexpand(true)
        .max_length(180)
        .build();
    pattern.update_property(&[gtk::accessible::Property::Label("Filename pattern")]);
    pattern_row.append(&gtk::Label::builder().label("Pattern").xalign(0.).build());
    pattern_row.append(&pattern);
    pattern_row.set_margin_start(58);
    pattern_row.set_margin_end(14);
    pattern_row.set_margin_bottom(10);
    group.append(&pattern_row);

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
    target.update_property(&[gtk::accessible::Property::Label(
        "Maximum file size per image",
    )]);
    let units = gtk::DropDown::from_strings(&["kB", "MB"]);
    units.set_selected(1);
    target_row.append(
        &gtk::Label::builder()
            .label("Max size per image")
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

    if any_image {
        let scope = if mixed {
            "Applies to JPEG and PNG images only"
        } else {
            "Re-encode without tags, profiles or comments"
        };
        row(
            &group,
            "edit-clear-symbolic",
            "mint",
            "Strip metadata",
            scope,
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
            || matches_filter(filter, Path::new("image.jpeg"), "image/jpeg");
        mode.set_sensitive(allowed);
        let note = if !allowed {
            "The current filter excludes JPEG"
        } else {
            "Strips metadata and flattens PNG transparency onto white"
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

    let review = section(&body, "Files to share");
    let mut rows = Vec::with_capacity(items.len());
    for item in &items {
        let line = gtk::Box::new(Vertical, 2);
        line.add_css_class("setting");
        let names = gtk::Box::new(Horizontal, 6);
        let orig = gtk::Label::builder()
            .label(&item.name)
            .xalign(0.)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["secondary"])
            .build();
        let arrow = gtk::Label::builder()
            .label("→")
            .css_classes(["secondary"])
            .build();
        let target_name = gtk::Label::builder()
            .label(&item.name)
            .xalign(0.)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .css_classes(["setting-name"])
            .build();
        names.append(&orig);
        names.append(&arrow);
        names.append(&target_name);
        let detail = gtk::Label::builder()
            .xalign(0.)
            .wrap(true)
            .css_classes(["secondary"])
            .build();
        line.append(&names);
        line.append(&detail);
        review.append(&line);
        rows.push(RowUi {
            target_name,
            detail,
        });
    }

    let note = gtk::Label::builder()
        .xalign(0.)
        .wrap(true)
        .css_classes(["secondary"])
        .label("Grabbler returns local copies. Copies are cleaned up on the next launch after 24 hours.")
        .build();
    body.append(&note);

    let progress = gtk::ProgressBar::new();
    progress.set_visible(false);
    progress.set_margin_start(22);
    progress.set_margin_end(22);
    progress.set_margin_top(6);

    let status = gtk::Label::builder()
        .xalign(0.)
        .wrap(true)
        .hexpand(true)
        .css_classes(["secondary"])
        .build();
    let cancel = gtk::Button::with_label("Cancel");
    cancel.set_visible(false);
    let confirm = gtk::Button::with_label(if copy { "Copy files" } else { "Use copies" });
    confirm.set_css_classes(&["confirm", "suggested-action"]);

    let footer = gtk::Box::new(Horizontal, 10);
    footer.add_css_class("share-footer");
    footer.append(&status);
    footer.append(&cancel);
    footer.append(&confirm);

    let page = gtk::Box::new(Vertical, 0);
    page.append(
        &gtk::ScrolledWindow::builder()
            .child(&body)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build(),
    );
    page.append(&progress);
    page.append(&footer);

    let editor = Rc::new(BatchEditor {
        items,
        copy,
        filter: filter.cloned(),
        naming,
        pattern_row,
        pattern,
        strip,
        mode,
        target_row,
        target,
        units,
        quality,
        limit,
        rows,
        progress,
        status,
        cancel,
        confirm,
        generation: Default::default(),
        planned: Default::default(),
        prepared: Default::default(),
        send: Box::new(send),
    });

    for menu in [&editor.naming, &editor.limit, &editor.mode, &editor.units] {
        menu.connect_selected_notify(glib::clone!(
            #[weak]
            editor,
            move |_| editor.refresh_plan()
        ));
    }
    editor.strip.connect_active_notify(glib::clone!(
        #[weak]
        editor,
        move |_| editor.refresh_plan()
    ));
    editor.pattern.connect_changed(glib::clone!(
        #[weak]
        editor,
        move |_| editor.refresh_plan()
    ));
    editor.pattern.connect_activate(glib::clone!(
        #[weak]
        editor,
        move |_| {
            if editor.confirm.is_sensitive() {
                editor.confirm.emit_clicked();
            }
        }
    ));
    editor.target.connect_changed(glib::clone!(
        #[weak]
        editor,
        move |_| editor.refresh_plan()
    ));
    editor.quality.connect_value_changed(glib::clone!(
        #[weak]
        editor,
        move |_| editor.refresh_plan()
    ));
    editor.cancel.connect_clicked(glib::clone!(
        #[weak]
        editor,
        move |_| {
            editor.refresh_plan();
            editor.status.set_text("Cancelled");
        }
    ));
    editor.confirm.connect_clicked(glib::clone!(
        #[weak]
        editor,
        move |_| {
            let deliver_now = !editor.options().encode();
            editor.run_batch(deliver_now);
        }
    ));
    editor.refresh_plan();
    page.connect_map(glib::clone!(
        #[weak]
        editor,
        move |_| {
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                editor,
                move || {
                    if editor.confirm.is_sensitive() {
                        editor.confirm.grab_focus();
                    }
                }
            ));
        }
    ));
    page.connect_destroy(move |_| {
        editor.invalidate();
    });
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, mime: &str) -> BatchItem {
        BatchItem {
            path: PathBuf::from(format!("/tmp/{name}")),
            name: name.into(),
            mime: mime.into(),
            size: 100,
        }
    }

    #[test]
    fn sequential_patterns_and_collisions_resolve_cleanly() {
        let items = vec![
            sample("a.jpg", "image/jpeg"),
            sample("b.png", "image/png"),
            sample("notes.txt", "text/plain"),
        ];
        assert_eq!(
            plan_names(&items, Naming::Pattern, "holiday-001", false, ".jpg").unwrap(),
            vec![
                PathBuf::from("holiday-001.jpg"),
                PathBuf::from("holiday-002.png"),
                PathBuf::from("holiday-003.txt"),
            ]
        );
        assert_eq!(
            plan_names(&items, Naming::Pattern, "trip-##-v1", true, ".jpg").unwrap(),
            vec![
                PathBuf::from("trip-01-v1.jpg"),
                PathBuf::from("trip-02-v1.jpg"),
                PathBuf::from("trip-03-v1.txt"),
            ]
        );
        assert_eq!(
            plan_names(&items, Naming::Pattern, "album", false, ".jpg").unwrap(),
            vec![
                PathBuf::from("album-001.jpg"),
                PathBuf::from("album-002.png"),
                PathBuf::from("album-003.txt"),
            ]
        );
        for bad in ["", "   ", "../escape", "a/b", "."] {
            assert!(plan_names(&items, Naming::Pattern, bad, false, ".jpg").is_err());
        }

        // Duplicate basenames across folders get unique suffixes without overwriting.
        let dupes = vec![
            BatchItem {
                path: PathBuf::from("/tmp/one/photo.jpg"),
                name: "photo.jpg".into(),
                mime: "image/jpeg".into(),
                size: 10,
            },
            BatchItem {
                path: PathBuf::from("/tmp/two/photo.jpg"),
                name: "photo.jpg".into(),
                mime: "image/jpeg".into(),
                size: 20,
            },
        ];
        assert_eq!(
            plan_names(&dupes, Naming::Original, "", false, ".jpg").unwrap(),
            vec![PathBuf::from("photo.jpg"), PathBuf::from("photo-2.jpg")]
        );

        let random = plan_names(&dupes, Naming::Random, "", false, ".jpg").unwrap();
        assert_ne!(random[0], random[1]);
        assert_eq!(random[0].extension().unwrap(), "jpg");
    }

    #[test]
    fn batch_draft_prepares_files_and_cleans_up_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let src_a = dir.path().join("a.txt");
        let src_b = dir.path().join("b.txt");
        fs::write(&src_a, b"first").unwrap();
        fs::write(&src_b, b"second").unwrap();
        let cache_dir = dir.path().join("cache");
        let mut batch = BatchDraft::new(&cache_dir).unwrap();
        let generation = AtomicU64::new(1);
        for (src, name) in [(&src_a, "holiday-001.txt"), (&src_b, "holiday-002.txt")] {
            let dest = batch.reserve(Path::new(name)).unwrap();
            let item = BatchItem {
                path: src.clone(),
                name: name.into(),
                mime: "text/plain".into(),
                size: 5,
            };
            prepare_batch_item(&dest, &item, Options::default(), None, &generation, 1).unwrap();
            batch.push(dest);
        }
        let delivered = batch.deliver();
        assert_eq!(delivered.len(), 2);
        assert_eq!(fs::read(delivered[0].path().unwrap()).unwrap(), b"first");
        assert_eq!(fs::read(delivered[1].path().unwrap()).unwrap(), b"second");
        assert_eq!(fs::read(&src_a).unwrap(), b"first");
        assert_eq!(fs::read(&src_b).unwrap(), b"second");

        // Unconfirmed batch cleans up on drop.
        let temp_batch = BatchDraft::new(&cache_dir).unwrap();
        let p = temp_batch.reserve(Path::new("temp.txt")).unwrap();
        fs::write(&p, b"discard").unwrap();
        drop(temp_batch);
        assert!(!p.exists());
    }

    #[test]
    fn batch_image_compression_and_cancellation() {
        if Command::new("magick").arg("-version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let src_a = dir.path().join("one.png");
        let src_b = dir.path().join("two.png");
        for src in [&src_a, &src_b] {
            assert!(
                Command::new("magick")
                    .args(["-size", "320x240", "gradient:"])
                    .arg(src)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let orig_a = fs::read(&src_a).unwrap();
        let cache_dir = dir.path().join("cache");
        let mut batch = BatchDraft::new(&cache_dir).unwrap();
        let generation = AtomicU64::new(7);
        let opts = Options {
            random: false,
            strip: true,
            quality: Some(75),
            limit: Some(160),
        };
        let dest_a = batch.reserve(Path::new("holiday-001.jpg")).unwrap();
        let item_a = BatchItem {
            path: src_a.clone(),
            name: "one.png".into(),
            mime: "image/png".into(),
            size: orig_a.len() as u64,
        };
        let (out_size, q) =
            prepare_batch_item(&dest_a, &item_a, opts, None, &generation, 7).unwrap();
        assert!(out_size > 0);
        assert_eq!(q, Some(75));
        assert!(fs::read(&dest_a).unwrap().starts_with(&[0xff, 0xd8]));
        batch.push(dest_a);

        // Simulated cancellation rejects the next item cleanly.
        let dest_b = batch.reserve(Path::new("holiday-002.jpg")).unwrap();
        let item_b = BatchItem {
            path: src_b.clone(),
            name: "two.png".into(),
            mime: "image/png".into(),
            size: fs::metadata(&src_b).unwrap().len(),
        };
        generation.store(8, Ordering::Relaxed);
        assert!(prepare_batch_item(&dest_b, &item_b, opts, None, &generation, 7).is_err());
        assert_eq!(fs::read(&src_a).unwrap(), orig_a);
    }
}
