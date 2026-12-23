use super::*;
use std::cmp::Ordering;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    #[default]
    All,
    Images,
    Recordings,
    Documents,
    Archives,
}

const FILTERS: [(Kind, &str, &str, &str); 5] = [
    (Kind::All, "All files", "folder-symbolic", "lavender"),
    (Kind::Images, "Images", "folder-pictures-symbolic", "pink"),
    (
        Kind::Recordings,
        "Recordings",
        "folder-videos-symbolic",
        "green",
    ),
    (
        Kind::Documents,
        "Documents",
        "folder-documents-symbolic",
        "orange",
    ),
    (
        Kind::Archives,
        "Archives",
        "package-x-generic-symbolic",
        "blue",
    ),
];

impl Kind {
    pub(super) fn matches(self, mime: &str) -> bool {
        match self {
            Self::All => true,
            Self::Images => mime.starts_with("image/"),
            Self::Recordings => {
                mime.starts_with("video/")
                    || mime.starts_with("audio/")
                    || mime == "application/ogg"
            }
            Self::Documents => {
                mime.starts_with("text/")
                    || mime.starts_with("application/vnd.oasis.opendocument.")
                    || mime.starts_with("application/vnd.openxmlformats-officedocument.")
                    || matches!(
                        mime,
                        "application/pdf"
                            | "application/rtf"
                            | "application/msword"
                            | "application/vnd.ms-excel"
                            | "application/vnd.ms-powerpoint"
                            | "application/epub+zip"
                    )
            }
            Self::Archives => matches!(
                mime,
                "application/zip"
                    | "application/x-7z-compressed"
                    | "application/vnd.rar"
                    | "application/x-rar"
                    | "application/x-tar"
                    | "application/gzip"
                    | "application/x-xz"
                    | "application/x-bzip"
                    | "application/zstd"
                    | "application/x-compressed-tar"
                    | "application/x-bzip-compressed-tar"
                    | "application/x-xz-compressed-tar"
                    | "application/x-zstd-compressed-tar"
            ),
        }
    }
    pub(super) fn label(self) -> &'static str {
        FILTERS
            .iter()
            .find(|(k, ..)| *k == self)
            .map_or("All files", |(_, name, ..)| *name)
    }
}

pub(super) fn partial(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        ext.eq_ignore_ascii_case("part") || ext.eq_ignore_ascii_case("crdownload")
    })
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Key {
    #[default]
    Automatic,
    Name,
    Modified,
    Size,
    Type,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Sort {
    key: Key,
    descending: bool,
    mix_folders: bool,
}

// Compare numeric runs by significant length, then digits, then leading zeros.
// This works even for numbers too large for machine integers.
fn digits(bytes: &[u8]) -> (usize, &[u8], usize) {
    let len = bytes.iter().take_while(|c| c.is_ascii_digit()).count();
    let zeros = bytes[..len].iter().take_while(|&&c| c == b'0').count();
    (len - zeros, &bytes[zeros..len], len)
}

fn natural(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    while let (Some(left), Some(right)) = (x.first(), y.first()) {
        if left.is_ascii_digit() && right.is_ascii_digit() {
            let dx = digits(x);
            let order = dx.cmp(&digits(y));
            if order != Ordering::Equal {
                return order;
            }
            x = &x[dx.2..];
            y = &y[dx.2..];
        } else if left != right {
            return left.cmp(right);
        } else {
            x = &x[1..];
            y = &y[1..];
        }
    }
    x.len().cmp(&y.len())
}

impl Sort {
    fn icon(self) -> &'static str {
        if self.key != Key::Automatic && self.descending {
            "view-sort-descending-symbolic"
        } else {
            "view-sort-ascending-symbolic"
        }
    }

    pub(super) fn compare(
        self,
        a: &gio::FileInfo,
        b: &gio::FileInfo,
        recent: bool,
        query: &str,
    ) -> Ordering {
        if !query.is_empty() {
            let ma = search::fuzzy_match(&a.display_name(), query);
            let mb = search::fuzzy_match(&b.display_name(), query);
            if let (Some(ma), Some(mb)) = (ma, mb) {
                let tier = mb.tier.cmp(&ma.tier);
                if tier != Ordering::Equal {
                    return tier;
                }
                if self.key == Key::Automatic {
                    let score = mb.score.cmp(&ma.score);
                    if score != Ordering::Equal {
                        return score;
                    }
                }
            }
        }
        if !recent && !self.mix_folders {
            let folders = (b.file_type() == gio::FileType::Directory)
                .cmp(&(a.file_type() == gio::FileType::Directory));
            if folders != Ordering::Equal {
                return folders;
            }
        }
        let (key, descending) = match self.key {
            Key::Automatic if recent => (Key::Modified, true),
            Key::Automatic => (Key::Name, false),
            key => (key, self.descending),
        };
        let names = || natural(&a.display_name(), &b.display_name());
        let order = match key {
            Key::Modified => a
                .attribute_uint64("time::modified")
                .cmp(&b.attribute_uint64("time::modified")),
            Key::Size => a.size().cmp(&b.size()),
            Key::Type => a.content_type().cmp(&b.content_type()),
            _ => {
                return if descending {
                    natural(&b.display_name(), &a.display_name())
                } else {
                    names()
                };
            }
        };
        (if descending { order.reverse() } else { order }).then_with(names)
    }
}

impl Browser {
    pub(super) fn visible(&self, info: &gio::FileInfo) -> bool {
        if !self.hidden.get() && info.is_hidden() {
            return false;
        }
        let name = info.display_name();
        match info.file_type() {
            gio::FileType::Directory if self.current.borrow().is_some() => {}
            gio::FileType::Regular => {
                if !self.hidden.get() && partial(&name) {
                    return false;
                }
                let kind = self.kind.get();
                if kind != Kind::All && !kind.matches(&info.content_type().unwrap_or_default()) {
                    return false;
                }
                if let Some(filter) = self.filters.get(self.active.selected() as usize)
                    && !filter.match_(info)
                {
                    return false;
                }
            }
            _ => return false,
        }
        self.query.borrow().check_info(info).is_ok()
    }

    pub(super) fn exclusion_summary(&self) -> Option<String> {
        let total = self.merged.n_items();
        if total == 0 {
            return None;
        }
        let sample = total.min(500);
        let mut hidden = 0usize;
        let mut quick = 0usize;
        let mut app = 0usize;
        let mut ext = 0usize;
        let mut size = 0usize;
        let mut date = 0usize;
        let mut kind_q = 0usize;
        let mut name = 0usize;
        let query = self.query.borrow();
        let active_filter = self.filters.get(self.active.selected() as usize);
        let qk = self.kind.get();
        let in_folder = self.current.borrow().is_some();

        for i in 0..sample {
            let Some(info) = self.merged.item(i).and_downcast::<gio::FileInfo>() else {
                continue;
            };
            let display = info.display_name();
            if !self.hidden.get()
                && (info.is_hidden()
                    || (info.file_type() == gio::FileType::Regular && partial(&display)))
            {
                hidden += 1;
                continue;
            }
            match info.file_type() {
                gio::FileType::Directory if in_folder => {}
                gio::FileType::Regular => {
                    if qk != Kind::All && !qk.matches(&info.content_type().unwrap_or_default()) {
                        quick += 1;
                        continue;
                    }
                    if let Some(f) = active_filter
                        && !f.match_(&info)
                    {
                        app += 1;
                        continue;
                    }
                }
                _ => continue,
            }
            if let Err(reason) = query.check_info(&info) {
                match reason {
                    search::Exclusion::Ext => ext += 1,
                    search::Exclusion::Size => size += 1,
                    search::Exclusion::Date => date += 1,
                    search::Exclusion::Type => kind_q += 1,
                    search::Exclusion::Name => name += 1,
                }
            }
        }

        let mut parts = Vec::new();
        if ext > 0 {
            parts.push(format!("{ext} excluded by ext filter"));
        }
        if size > 0 {
            parts.push(format!("{size} excluded by size filter"));
        }
        if date > 0 {
            parts.push(format!("{date} excluded by date filter"));
        }
        if kind_q > 0 {
            parts.push(format!("{kind_q} excluded by type filter"));
        }
        if quick > 0 {
            parts.push(format!("{quick} excluded by {} filter", qk.label()));
        }
        if app > 0 {
            let fname = active_filter
                .and_then(|f| f.name())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "file".into());
            parts.push(format!("{app} excluded by {fname} filter"));
        }
        if hidden > 0 {
            parts.push(format!("{hidden} hidden (Ctrl+H)"));
        }
        if parts.is_empty() && name > 0 && !query.text.is_empty() {
            return Some(format!("No names match “{}”", query.text));
        }
        if parts.is_empty() {
            None
        } else {
            Some(format!("No matches · {}", parts.join(", ")))
        }
    }

    pub(super) fn quick_filter(self: &Rc<Self>, index: usize) {
        let (kind, name, icon, _) = FILTERS[index];
        if kind == Kind::All {
            self.view.set_icon_name(self.sort.get().icon());
            self.view.remove_css_class("filtered");
            self.search.set_placeholder_text(Some("Search"));
            self.view
                .set_tooltip_text(Some("Sort and filter (Ctrl+Shift+F)"));
        } else {
            self.view.set_icon_name(icon);
            self.view.add_css_class("filtered");
            self.search.set_placeholder_text(Some(name));
            self.view
                .set_tooltip_text(Some(&format!("{name} only · Alt+0 to clear")));
        }
        if self.kind.replace(kind) != kind {
            self.filter.changed(gtk::FilterChange::Different);
        }
        self.refresh_chips();
        self.view.popdown();
        self.list.grab_focus();
    }

    fn sort_by(&self, sort: Sort) {
        self.sort.set(sort);
        if self.kind.get() == Kind::All {
            self.view.set_icon_name(sort.icon());
        }
        self.sorter.changed(gtk::SorterChange::Different);
    }

    pub(super) fn view_menu(self: &Rc<Self>) -> gtk::Popover {
        let body = gtk::Box::new(Vertical, 3);
        body.add_css_class("view-menu");
        body.append(&label("Quick filters", "section-title"));
        for (index, (kind, name, icon, color)) in FILTERS.into_iter().enumerate() {
            let line = gtk::Box::new(Horizontal, 10);
            let tile = gtk::Image::from_icon_name(icon);
            tile.set_css_classes(&["filter-icon", color]);
            line.append(&tile);
            let title = label(name, "");
            title.set_hexpand(true);
            line.append(&title);
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            line.append(&check);
            line.append(&label(&format!("Alt+{index}"), "secondary"));
            let button = gtk::Button::builder()
                .child(&line)
                .css_classes(["flat"])
                .build();
            button.connect_map(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| check.set_visible(kind == b.kind.get())
            ));
            button.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| b.quick_filter(index)
            ));
            body.append(&button);
        }
        body.append(&gtk::Separator::new(Horizontal));
        body.append(&label("Sort by", "section-title"));
        let line = gtk::Box::new(Horizontal, 6);
        let key = gtk::DropDown::from_strings(&["Automatic", "Name", "Modified", "Size", "Type"]);
        key.set_hexpand(true);
        key.set_tooltip_text(Some(
            "Automatic sorts Recent by newest first and folders by name",
        ));
        let reverse = gtk::ToggleButton::new();
        reverse.set_sensitive(false);
        reverse.set_icon_name("view-sort-ascending-symbolic");
        reverse.set_tooltip_text(Some("Descending order"));
        line.append(&key);
        line.append(&reverse);
        body.append(&line);
        let folders = gtk::CheckButton::with_label("Folders first");
        folders.set_active(true);
        body.append(&folders);
        key.connect_selected_notify(clone!(
            #[weak(rename_to=b)]
            self,
            #[weak]
            reverse,
            move |menu| {
                let key = match menu.selected() {
                    1 => Key::Name,
                    2 => Key::Modified,
                    3 => Key::Size,
                    4 => Key::Type,
                    _ => Key::Automatic,
                };
                reverse.set_sensitive(key != Key::Automatic);
                menu.grab_focus();
                b.sort_by(Sort {
                    key,
                    ..b.sort.get()
                });
            }
        ));
        reverse.connect_toggled(clone!(
            #[weak(rename_to=b)]
            self,
            move |button| {
                let descending = button.is_active();
                button.set_icon_name(if descending {
                    "view-sort-descending-symbolic"
                } else {
                    "view-sort-ascending-symbolic"
                });
                b.sort_by(Sort {
                    descending,
                    ..b.sort.get()
                });
            }
        ));
        folders.connect_toggled(clone!(
            #[weak(rename_to=b)]
            self,
            move |button| {
                b.sort_by(Sort {
                    mix_folders: !button.is_active(),
                    ..b.sort.get()
                });
            }
        ));
        gtk::Popover::builder().child(&body).build()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_runs_are_numeric_and_do_not_overflow() {
        let expected = [
            "A0",
            "A00",
            "A2",
            "A02",
            "A10",
            "A999999999999999999999999",
            "A1000000000000000000000000",
            "Clip 2-3",
            "Clip 2-10",
            "Clip 20-1",
            "Å2",
            "Å10",
        ];
        for (i, a) in expected.iter().enumerate() {
            for (j, b) in expected.iter().enumerate() {
                assert_eq!(natural(a, b), i.cmp(&j));
            }
        }
    }

    fn item(name: &str, size: i64, modified: u64, mime: &str) -> gio::FileInfo {
        let info = gio::FileInfo::new();
        info.set_file_type(gio::FileType::Regular);
        info.set_display_name(name);
        info.set_size(size);
        info.set_attribute_uint64("time::modified", modified);
        info.set_content_type(mime);
        info
    }

    #[test]
    fn automatic_order_and_explicit_sorting() {
        let a = item("file2.txt", 20, 1, "text/plain");
        let b = item("file10.jpg", 5, 2, "image/jpeg");
        assert_eq!(Sort::default().compare(&a, &b, false, ""), Ordering::Less);
        assert_eq!(Sort::default().compare(&a, &b, true, ""), Ordering::Greater);
        for (key, order) in [
            (Key::Name, Ordering::Less),
            (Key::Size, Ordering::Greater),
            (Key::Modified, Ordering::Less),
            (Key::Type, Ordering::Greater),
        ] {
            let mut sort = Sort {
                key,
                ..Default::default()
            };
            assert_eq!(sort.compare(&a, &b, true, ""), order);
            sort.descending = true;
            assert_eq!(sort.compare(&a, &b, false, ""), order.reverse());
        }
        b.set_file_type(gio::FileType::Directory);
        let mut sort = Sort {
            key: Key::Size,
            descending: true,
            mix_folders: false,
        };
        assert_eq!(sort.compare(&a, &b, false, ""), Ordering::Greater);
        sort.mix_folders = true;
        assert_eq!(sort.compare(&a, &b, false, ""), Ordering::Less);
    }

    #[test]
    fn filter_categories_and_download_suffixes() {
        for (kind, mime) in [
            (Kind::Images, "image/webp"),
            (Kind::Recordings, "video/mp4"),
            (Kind::Recordings, "audio/ogg"),
            (Kind::Documents, "application/pdf"),
            (Kind::Documents, "application/vnd.oasis.opendocument.text"),
            (Kind::Archives, "application/x-xz-compressed-tar"),
        ] {
            for (filter, ..) in FILTERS {
                assert_eq!(filter.matches(mime), filter == kind || filter == Kind::All);
            }
        }
        assert!(partial("video.mp4.part"));
        assert!(partial("image.CRDownload"));
        assert!(!partial("file.part.txt"));
        assert!(!partial("part"));
    }
}
