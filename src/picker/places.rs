use super::*;
use std::{
    collections::HashSet,
    io::Write,
    path::{Path, PathBuf},
};

const BOOKMARK_DRAG_PREFIX: &str = "grabbler-bookmark:";

#[derive(Clone, PartialEq, Eq, Debug)]
enum BookmarkLine {
    Local {
        path: PathBuf,
        label: Option<String>,
    },
    Raw(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Bookmark {
    pub path: PathBuf,
    pub label: Option<String>,
}

impl Bookmark {
    pub fn display_name(&self) -> String {
        self.label
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| folder_title(&self.path))
    }
}

#[derive(Clone, Debug)]
pub(super) struct PlaceEntry {
    pub name: String,
    pub icon: &'static str,
    pub color: &'static str,
    pub path: PathBuf,
}

fn folder_title(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn bookmarks_path() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0/bookmarks")
}

fn parse_bookmarks(text: &str) -> Vec<BookmarkLine> {
    let mut lines = Vec::new();
    let mut seen = HashSet::new();
    for raw in text.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let (uri, rest) = match line.find([' ', '\t']) {
            Some(pos) => (&line[..pos], line[pos + 1..].trim()),
            None => (line, ""),
        };
        if uri.starts_with("file://")
            && let Ok((path, host)) = glib::filename_from_uri(uri)
            && host.is_none_or(|h| h.eq_ignore_ascii_case("localhost"))
        {
            if seen.insert(path.clone()) {
                lines.push(BookmarkLine::Local {
                    path,
                    label: (!rest.is_empty()).then(|| rest.to_owned()),
                });
            }
            continue;
        }
        lines.push(BookmarkLine::Raw(line.to_owned()));
    }
    lines
}

fn format_bookmarks(lines: &[BookmarkLine]) -> String {
    let mut out = String::new();
    for line in lines {
        match line {
            BookmarkLine::Local { path, label } => {
                let uri = gio::File::for_path(path).uri();
                out.push_str(&uri);
                if let Some(name) = label {
                    let clean = name.replace(['\r', '\n'], " ");
                    let clean = clean.trim();
                    if !clean.is_empty() {
                        out.push(' ');
                        out.push_str(clean);
                    }
                }
                out.push('\n');
            }
            BookmarkLine::Raw(raw) => {
                out.push_str(raw);
                out.push('\n');
            }
        }
    }
    out
}

fn load_bookmark_lines(path: &Path) -> Vec<BookmarkLine> {
    std::fs::read_to_string(path)
        .map(|text| parse_bookmarks(&text))
        .unwrap_or_default()
}

fn save_bookmark_lines(path: &Path, lines: &[BookmarkLine]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".bookmarks-")
            .tempfile_in(parent)?;
        temp.write_all(format_bookmarks(lines).as_bytes())?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|e| e.error)?;
        Ok(())
    } else {
        std::fs::write(path, format_bookmarks(lines))
    }
}

fn local_bookmarks(lines: &[BookmarkLine]) -> Vec<Bookmark> {
    lines
        .iter()
        .filter_map(|line| match line {
            BookmarkLine::Local { path, label } => Some(Bookmark {
                path: path.clone(),
                label: label.clone(),
            }),
            BookmarkLine::Raw(_) => None,
        })
        .collect()
}

fn reorder_local(lines: &mut [BookmarkLine], from: usize, to: usize) -> bool {
    let slots: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter_map(|(idx, line)| matches!(line, BookmarkLine::Local { .. }).then_some(idx))
        .collect();
    if from >= slots.len() || to >= slots.len() || from == to {
        return false;
    }
    let mut locals: Vec<BookmarkLine> = slots.iter().map(|&i| lines[i].clone()).collect();
    let item = locals.remove(from);
    locals.insert(to, item);
    for (slot, item) in slots.into_iter().zip(locals) {
        lines[slot] = item;
    }
    true
}

fn set_bookmark_label(lines: &mut [BookmarkLine], path: &Path, label: &str) -> bool {
    let trimmed = label.replace(['\r', '\n'], " ");
    let trimmed = trimmed.trim();
    let default_name = folder_title(path);
    let next = (!trimmed.is_empty() && trimmed != default_name).then(|| trimmed.to_owned());
    for line in lines.iter_mut() {
        if let BookmarkLine::Local {
            path: existing,
            label: slot,
        } = line
            && existing == path
        {
            *slot = next;
            return true;
        }
    }
    false
}

pub(super) fn special_dir(home: &Path, dir: Dir, fallback: Option<&str>) -> Option<PathBuf> {
    if let Some(path) = glib::user_special_dir(dir) {
        if path != home && path.is_dir() {
            return Some(path);
        }
        return None;
    }
    fallback
        .map(|name| home.join(name))
        .filter(|path| path != home && path.is_dir())
}

pub(super) fn xdg_places(home: &Path) -> Vec<PlaceEntry> {
    let mut places = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |name: String, icon: &'static str, color: &'static str, path: PathBuf| {
        if path.is_dir() && seen.insert(path.clone()) {
            places.push(PlaceEntry {
                name,
                icon,
                color,
                path,
            });
        }
    };
    push("Home".into(), "user-home-symbolic", "mint", home.to_owned());
    let pictures = special_dir(home, Dir::Pictures, Some("Pictures"));
    let specs: [(Option<PathBuf>, &'static str, &'static str); 7] = [
        (
            special_dir(home, Dir::Desktop, None),
            "user-desktop-symbolic",
            "blue",
        ),
        (
            special_dir(home, Dir::Downloads, Some("Downloads")),
            "folder-download-symbolic",
            "blue",
        ),
        (
            special_dir(home, Dir::Documents, Some("Documents")),
            "folder-documents-symbolic",
            "orange",
        ),
        (pictures.clone(), "folder-pictures-symbolic", "pink"),
        (
            pictures
                .map(|p| p.join("Screenshots"))
                .filter(|p| p != home && p.is_dir()),
            "camera-photo-symbolic",
            "lavender",
        ),
        (
            special_dir(home, Dir::Music, None),
            "folder-music-symbolic",
            "lavender",
        ),
        (
            special_dir(home, Dir::Videos, Some("Videos")),
            "folder-videos-symbolic",
            "green",
        ),
    ];
    for (path, icon, color) in specs {
        if let Some(path) = path {
            let name = folder_title(&path);
            push(name, icon, color, path);
        }
    }
    places
}

fn is_visible_mount(root: &Path, home: &Path) -> bool {
    root != Path::new("/") && root != home
}

pub(super) fn fallback_folder(
    current: &Path,
    gone: &Path,
    home: &Path,
    has_recent: bool,
    unmounted: bool,
) -> Option<PathBuf> {
    if !unmounted {
        for ancestor in current.ancestors().skip(1) {
            if !ancestor.starts_with(gone) && ancestor.starts_with(home) && ancestor.is_dir() {
                return Some(ancestor.to_owned());
            }
        }
    }
    (!has_recent).then(|| home.to_owned())
}

pub(super) struct Places {
    fixed: RefCell<Vec<(gtk::Button, Option<PathBuf>)>>,
    bookmark_buttons: RefCell<Vec<(gtk::Button, PathBuf)>>,
    drive_buttons: RefCell<Vec<(gtk::Button, PathBuf)>>,
    bookmarks_section: gtk::Box,
    bookmarks_list: gtk::Box,
    drives_section: gtk::Box,
    drives_list: gtk::Box,
    lines: RefCell<Vec<BookmarkLine>>,
    monitor: gio::VolumeMonitor,
    signals: RefCell<Vec<glib::SignalHandlerId>>,
    dir_monitor: RefCell<Option<gio::FileMonitor>>,
}

impl Places {
    pub fn new() -> Self {
        let bookmarks_section = gtk::Box::new(Vertical, 3);
        bookmarks_section.append(&label("BOOKMARKS", "group"));
        let bookmarks_list = gtk::Box::new(Vertical, 3);
        bookmarks_section.append(&bookmarks_list);
        bookmarks_section.set_visible(false);

        let drives_section = gtk::Box::new(Vertical, 3);
        drives_section.append(&label("DRIVES", "group"));
        let drives_list = gtk::Box::new(Vertical, 3);
        drives_section.append(&drives_list);
        drives_section.set_visible(false);

        let lines = load_bookmark_lines(&bookmarks_path());
        Self {
            fixed: Default::default(),
            bookmark_buttons: Default::default(),
            drive_buttons: Default::default(),
            bookmarks_section,
            bookmarks_list,
            drives_section,
            drives_list,
            lines: RefCell::new(lines),
            monitor: gio::VolumeMonitor::get(),
            signals: Default::default(),
            dir_monitor: Default::default(),
        }
    }

    pub fn attach_sections(&self, container: &gtk::Box) {
        container.append(&self.bookmarks_section);
        container.append(&self.drives_section);
    }

    pub fn record_fixed(&self, button: gtk::Button, target: Option<PathBuf>) {
        self.fixed.borrow_mut().push((button, target));
    }

    pub fn sync_active(&self, current: Option<&Path>, detail: bool) {
        for (button, target) in self.fixed.borrow().iter() {
            if !detail && target.as_deref() == current {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
        for (button, target) in self.bookmark_buttons.borrow().iter() {
            if !detail && Some(target.as_path()) == current {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
        for (button, target) in self.drive_buttons.borrow().iter() {
            if !detail && Some(target.as_path()) == current {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
        }
    }

    pub fn clear_active(&self) {
        self.sync_active(None, true);
    }

    pub fn is_pinned(&self, path: &Path) -> bool {
        self.lines.borrow().iter().any(
            |line| matches!(line, BookmarkLine::Local { path: existing, .. } if existing == path),
        )
    }

    pub fn disconnect(&self) {
        for id in self.signals.borrow_mut().drain(..) {
            self.monitor.disconnect(id);
        }
        if let Some(mon) = self.dir_monitor.take() {
            mon.cancel();
        }
    }
}

fn tile_icon(icon: &gio::Icon, color: &str) -> gtk::Image {
    let tile = gtk::Image::from_gicon(icon);
    tile.set_css_classes(&["tile", color]);
    tile
}

fn place_label(text: &str) -> gtk::Label {
    let l = label(text, "");
    l.set_hexpand(true);
    l
}

impl Browser {
    pub(super) fn bind_places(self: &Rc<Self>, win: &gtk::Window) {
        self.rebuild_bookmarks();
        self.rebuild_drives();
        let monitor = &self.places.monitor;
        let mut ids = Vec::new();
        ids.push(monitor.connect_mount_added(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, _| b.rebuild_drives()
        )));
        ids.push(monitor.connect_mount_changed(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, _| b.rebuild_drives()
        )));
        ids.push(monitor.connect_mount_pre_unmount(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, mount| b.on_mount_gone(mount)
        )));
        ids.push(monitor.connect_mount_removed(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, mount| {
                b.on_mount_gone(mount);
                b.rebuild_drives();
            }
        )));
        ids.push(monitor.connect_volume_added(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, _| b.rebuild_drives()
        )));
        ids.push(monitor.connect_volume_removed(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, _| b.rebuild_drives()
        )));
        ids.push(monitor.connect_volume_changed(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, _| b.rebuild_drives()
        )));
        *self.places.signals.borrow_mut() = ids;
        win.connect_destroy(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.places.disconnect()
        ));
    }

    pub(super) fn watch_directory(self: &Rc<Self>, path: Option<&Path>) {
        if let Some(old) = self.places.dir_monitor.take() {
            old.cancel();
        }
        let Some(dir) = path else { return };
        let watched = dir.to_owned();
        if let Ok(monitor) = gio::File::for_path(&watched)
            .monitor_directory(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        {
            monitor.connect_changed(clone!(
                #[weak(rename_to=b)]
                self,
                move |_, changed, _, event| {
                    if matches!(
                        event,
                        gio::FileMonitorEvent::Deleted
                            | gio::FileMonitorEvent::Unmounted
                            | gio::FileMonitorEvent::MovedOut
                    ) && changed.path().as_deref() == Some(watched.as_path())
                    {
                        let unmounted = event == gio::FileMonitorEvent::Unmounted;
                        let note = if unmounted {
                            "Drive was disconnected"
                        } else {
                            "Folder is no longer available"
                        };
                        b.recover_from_removed(&watched, note, unmounted);
                    }
                }
            ));
            self.places.dir_monitor.replace(Some(monitor));
        }
    }

    fn on_mount_gone(self: &Rc<Self>, mount: &gio::Mount) {
        if let Some(root) = mount.root().path() {
            let note = format!("Drive “{}” was disconnected", mount.name());
            self.recover_from_removed(&root, &note, true);
        }
    }

    pub(super) fn recover_from_removed(self: &Rc<Self>, gone: &Path, note: &str, unmounted: bool) {
        let mut recovered = false;
        if let Some((preview_win, path)) = self.preview_state.borrow().clone()
            && path.starts_with(gone)
            && let Some(win) = preview_win.upgrade()
        {
            win.close();
            recovered = true;
        }
        if self
            .detail_path
            .borrow()
            .as_ref()
            .is_some_and(|p| p.starts_with(gone))
        {
            self.back();
            recovered = true;
        }
        let current = self.current.borrow().clone();
        if let Some(cur) = current
            && cur.starts_with(gone)
        {
            let fallback = fallback_folder(
                &cur,
                gone,
                &glib::home_dir(),
                !self.sources.is_empty(),
                unmounted,
            );
            self.cancel_location();
            self.notice.replace(Some(note.to_owned()));
            self.load(fallback);
        } else if recovered {
            self.status.set_text(note);
        }
        self.rebuild_tray();
    }

    pub(super) fn is_pinned(&self, path: &Path) -> bool {
        self.places.is_pinned(path)
    }

    fn persist_bookmarks(&self) -> bool {
        let lines = self.places.lines.borrow();
        if let Err(e) = save_bookmark_lines(&bookmarks_path(), &lines) {
            self.status
                .set_text(&format!("Couldn’t save bookmarks. {e}"));
            return false;
        }
        true
    }

    pub(super) fn toggle_pin(self: &Rc<Self>, path: PathBuf) {
        let name = folder_title(&path);
        let pinned = {
            let mut lines = self.places.lines.borrow_mut();
            if let Some(pos) = lines.iter().position(|line| {
                matches!(line, BookmarkLine::Local { path: existing, .. } if existing == &path)
            }) {
                lines.remove(pos);
                false
            } else {
                lines.push(BookmarkLine::Local {
                    path: path.clone(),
                    label: None,
                });
                true
            }
        };
        if self.persist_bookmarks() {
            self.rebuild_bookmarks();
            self.status.set_text(&if pinned {
                format!("Pinned {name}")
            } else {
                format!("Unpinned {name}")
            });
        }
    }

    fn unpin_bookmark(self: &Rc<Self>, path: &Path) {
        let name = folder_title(path);
        {
            let mut lines = self.places.lines.borrow_mut();
            lines.retain(|line| {
                !matches!(line, BookmarkLine::Local { path: existing, .. } if existing == path)
            });
        }
        if self.persist_bookmarks() {
            self.rebuild_bookmarks();
            self.status.set_text(&format!("Unpinned {name}"));
        }
    }

    fn move_bookmark(self: &Rc<Self>, from: usize, to: usize) {
        let changed = {
            let mut lines = self.places.lines.borrow_mut();
            reorder_local(&mut lines, from, to)
        };
        if changed && self.persist_bookmarks() {
            self.rebuild_bookmarks();
        }
    }

    fn rename_bookmark_page(self: &Rc<Self>, bookmark: Bookmark) {
        let body = gtk::Box::new(Vertical, 12);
        body.add_css_class("panel");
        body.append(&label(&bookmark.path.to_string_lossy(), "secondary"));
        let entry = gtk::Entry::builder()
            .placeholder_text(folder_title(&bookmark.path))
            .text(bookmark.display_name())
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Bookmark name")]);
        body.append(&entry);
        let hint = label("Leave empty to use the folder name.", "secondary");
        body.append(&hint);
        let ok = gtk::Button::with_label("Save");
        ok.set_halign(gtk::Align::End);
        ok.add_css_class("suggested-action");
        body.append(&ok);
        self.detail("Rename bookmark", &body);
        entry.grab_focus();
        entry.select_region(0, -1);
        entry.connect_activate(clone!(
            #[weak]
            ok,
            move |_| ok.emit_clicked()
        ));
        let target = bookmark.path;
        ok.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            #[weak]
            entry,
            move |_| {
                let text = entry.text().to_string();
                let changed = {
                    let mut lines = b.places.lines.borrow_mut();
                    set_bookmark_label(&mut lines, &target, &text)
                };
                if changed && b.persist_bookmarks() {
                    b.rebuild_bookmarks();
                }
                b.back();
            }
        ));
    }

    pub(super) fn rebuild_bookmarks(self: &Rc<Self>) {
        let list = &self.places.bookmarks_list;
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        self.places.bookmark_buttons.borrow_mut().clear();
        let items = local_bookmarks(&self.places.lines.borrow());
        self.places.bookmarks_section.set_visible(!items.is_empty());
        let total = items.len();
        for (index, bookmark) in items.into_iter().enumerate() {
            let available = bookmark.path.is_dir();
            let button = gtk::Button::new();
            button.set_css_classes(if available {
                &["flat", "place"]
            } else {
                &["flat", "place", "missing"]
            });
            button.set_focus_on_click(false);
            let tooltip = if available {
                bookmark.path.display().to_string()
            } else {
                format!("{} (unavailable)", bookmark.path.display())
            };
            button.set_tooltip_text(Some(&tooltip));
            let row = gtk::Box::new(Horizontal, 10);
            let tile = gtk::Image::from_icon_name("folder-symbolic");
            tile.set_css_classes(&["tile", "orange"]);
            row.append(&tile);
            row.append(&place_label(&bookmark.display_name()));
            button.set_child(Some(&row));

            let dest = bookmark.path.clone();
            button.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| {
                    if dest.is_dir() {
                        b.navigate(Some(dest.clone()));
                    } else {
                        b.status.set_text("Folder unavailable");
                    }
                }
            ));

            // Drag source & drop target for reordering bookmarks directly in the sidebar.
            let drag = gtk::DragSource::new();
            drag.set_actions(gdk::DragAction::MOVE);
            drag.connect_prepare(move |_, _, _| {
                let payload = format!("{BOOKMARK_DRAG_PREFIX}{index}");
                Some(gdk::ContentProvider::for_value(&payload.to_value()))
            });
            button.add_controller(drag);

            let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
            drop.connect_enter(clone!(
                #[weak]
                button,
                #[upgrade_or]
                gdk::DragAction::empty(),
                move |_, _, _| {
                    button.add_css_class("drop-target");
                    gdk::DragAction::MOVE
                }
            ));
            drop.connect_leave(clone!(
                #[weak]
                button,
                move |_| button.remove_css_class("drop-target")
            ));
            drop.connect_drop(clone!(
                #[weak(rename_to=b)]
                self,
                #[weak]
                button,
                #[upgrade_or]
                false,
                move |_, value, _, _| {
                    button.remove_css_class("drop-target");
                    let Ok(payload) = value.get::<String>() else {
                        return false;
                    };
                    let Some(from) = payload
                        .strip_prefix(BOOKMARK_DRAG_PREFIX)
                        .and_then(|s| s.parse::<usize>().ok())
                    else {
                        return false;
                    };
                    if from != index {
                        b.move_bookmark(from, index);
                    }
                    true
                }
            ));
            button.add_controller(drop);

            // Context menu for rename, move up/down and unpin.
            let menu_click = gtk::GestureClick::new();
            menu_click.set_button(3);
            let bm = bookmark.clone();
            menu_click.connect_pressed(clone!(
                #[weak(rename_to=b)]
                self,
                #[weak]
                button,
                move |g, _, _, _| {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    b.bookmark_menu(&button, bm.clone(), index, total);
                }
            ));
            button.add_controller(menu_click);

            self.places
                .bookmark_buttons
                .borrow_mut()
                .push((button.clone(), bookmark.path));
            list.append(&button);
        }
        let detail = self.pages.visible_child_name().as_deref() == Some("detail");
        self.places
            .sync_active(self.current.borrow().as_deref(), detail);
    }

    fn bookmark_menu(
        self: &Rc<Self>,
        anchor: &gtk::Button,
        bookmark: Bookmark,
        index: usize,
        total: usize,
    ) {
        let menu = gtk::Popover::new();
        menu.set_parent(anchor);
        menu.set_has_arrow(false);
        let actions = gtk::Box::new(Vertical, 1);
        menu.set_child(Some(&actions));
        type Action = Box<dyn Fn(&Rc<Browser>)>;
        let add = |title: &str, f: Action| {
            let btn = gtk::Button::with_label(title);
            btn.add_css_class("flat");
            btn.child()
                .and_downcast::<gtk::Label>()
                .unwrap()
                .set_xalign(0.);
            btn.connect_clicked(clone!(
                #[weak]
                menu,
                #[weak(rename_to=b)]
                self,
                move |_| {
                    menu.popdown();
                    f(&b);
                }
            ));
            actions.append(&btn);
        };
        let bm_rename = bookmark.clone();
        add(
            "Rename",
            Box::new(move |b| b.rename_bookmark_page(bm_rename.clone())),
        );
        if index > 0 {
            add(
                "Move up",
                Box::new(move |b| b.move_bookmark(index, index - 1)),
            );
        }
        if index + 1 < total {
            add(
                "Move down",
                Box::new(move |b| b.move_bookmark(index, index + 1)),
            );
        }
        let path = bookmark.path;
        add("Unpin", Box::new(move |b| b.unpin_bookmark(&path)));
        menu.connect_closed(|m| m.unparent());
        menu.popup();
    }

    pub(super) fn rebuild_drives(self: &Rc<Self>) {
        let list = &self.places.drives_list;
        while let Some(child) = list.first_child() {
            list.remove(&child);
        }
        self.places.drive_buttons.borrow_mut().clear();
        let home = glib::home_dir();
        let mut seen = HashSet::new();
        let mut count = 0usize;

        for mount in self.places.monitor.mounts() {
            if mount.is_shadowed() {
                continue;
            }
            let Some(root) = mount.root().path() else {
                continue;
            };
            if !is_visible_mount(&root, &home) || !seen.insert(root.clone()) {
                continue;
            }
            count += 1;
            let name = mount.name().to_string();
            let row_box = gtk::Box::new(Horizontal, 2);
            row_box.add_css_class("drive-row");

            let button = gtk::Button::new();
            button.set_css_classes(&["flat", "place"]);
            button.set_focus_on_click(false);
            button.set_hexpand(true);
            button.set_tooltip_text(Some(&root.display().to_string()));
            let inner = gtk::Box::new(Horizontal, 10);
            let icon = mount.symbolic_icon();
            inner.append(&tile_icon(&icon, "mint"));
            inner.append(&place_label(&name));
            button.set_child(Some(&inner));
            let dest = root.clone();
            button.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| {
                    if dest.is_dir() {
                        b.navigate(Some(dest.clone()));
                    } else {
                        b.status.set_text("Drive unavailable");
                    }
                }
            ));
            row_box.append(&button);

            let can_eject = mount.can_eject();
            let can_unmount = mount.can_unmount();
            if can_eject || can_unmount {
                let eject = gtk::Button::from_icon_name("media-eject-symbolic");
                eject.set_css_classes(&["flat", "eject"]);
                eject.set_focus_on_click(false);
                eject.set_valign(gtk::Align::Center);
                let action_label = if can_eject { "Eject" } else { "Unmount" };
                eject.set_tooltip_text(Some(&format!("{action_label} {name}")));
                eject.update_property(&[gtk::accessible::Property::Label(&format!(
                    "{action_label} {name}"
                ))]);
                let m = mount.clone();
                let root_copy = root.clone();
                eject.connect_clicked(clone!(
                    #[weak(rename_to=b)]
                    self,
                    move |btn| b.eject_mount(m.clone(), root_copy.clone(), btn)
                ));
                row_box.append(&eject);
            }

            self.places.drive_buttons.borrow_mut().push((button, root));
            list.append(&row_box);
        }

        for volume in self.places.monitor.volumes() {
            if volume.get_mount().is_some() || !volume.can_mount() {
                continue;
            }
            count += 1;
            let name = volume.name().to_string();
            let button = gtk::Button::new();
            button.set_css_classes(&["flat", "place", "missing"]);
            button.set_focus_on_click(false);
            button.set_tooltip_text(Some(&format!("Mount {name}")));
            let inner = gtk::Box::new(Horizontal, 10);
            let icon = volume.symbolic_icon();
            inner.append(&tile_icon(&icon, "blue"));
            inner.append(&place_label(&name));
            button.set_child(Some(&inner));
            let vol = volume.clone();
            button.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |btn| b.mount_volume(vol.clone(), btn)
            ));
            list.append(&button);
        }

        self.places.drives_section.set_visible(count > 0);
        let detail = self.pages.visible_child_name().as_deref() == Some("detail");
        self.places
            .sync_active(self.current.borrow().as_deref(), detail);
    }

    fn mount_volume(self: &Rc<Self>, volume: gio::Volume, button: &gtk::Button) {
        let name = volume.name().to_string();
        button.set_sensitive(false);
        self.status.set_text(&format!("Mounting {name}…"));
        let weak = Rc::downgrade(self);
        let btn = button.downgrade();
        glib::spawn_future_local(async move {
            let result = volume
                .mount_future(gio::MountMountFlags::NONE, None::<&gio::MountOperation>)
                .await;
            let Some(b) = weak.upgrade() else { return };
            if let Some(btn) = btn.upgrade() {
                btn.set_sensitive(true);
            }
            match result {
                Ok(()) => {
                    b.rebuild_drives();
                    if let Some(path) = volume.get_mount().and_then(|m| m.root().path()) {
                        b.navigate(Some(path));
                    } else {
                        b.status.set_text(&format!("Mounted {name}"));
                    }
                }
                Err(e) => b.status.set_text(e.message()),
            }
        });
    }

    fn eject_mount(self: &Rc<Self>, mount: gio::Mount, root: PathBuf, button: &gtk::Button) {
        let name = mount.name().to_string();
        let eject = mount.can_eject();
        // Release directory handles and open previews on this mount before ejecting.
        let note = if eject {
            format!("Ejecting {name}…")
        } else {
            format!("Unmounting {name}…")
        };
        self.recover_from_removed(&root, &note, true);
        button.set_sensitive(false);
        self.status.set_text(&note);
        let weak = Rc::downgrade(self);
        let btn = button.downgrade();
        glib::spawn_future_local(async move {
            let result = if eject {
                mount
                    .eject_with_operation_future(
                        gio::MountUnmountFlags::NONE,
                        None::<&gio::MountOperation>,
                    )
                    .await
            } else {
                mount
                    .unmount_with_operation_future(
                        gio::MountUnmountFlags::NONE,
                        None::<&gio::MountOperation>,
                    )
                    .await
            };
            let Some(b) = weak.upgrade() else { return };
            if let Some(btn) = btn.upgrade() {
                btn.set_sensitive(true);
            }
            match result {
                Ok(()) => {
                    b.rebuild_drives();
                    b.status.set_text(&if eject {
                        format!("Ejected {name}")
                    } else {
                        format!("Unmounted {name}")
                    });
                }
                Err(e) => b.status.set_text(e.message()),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gtk_bookmarks_round_trip_preserves_remote_lines_and_custom_labels() {
        let raw = "\
file:///tmp/Work%20files My Work
sftp://example.org/share Remote Server
file:///tmp/Projects
file:///tmp/Work%20files Duplicate Ignored
";
        let mut lines = parse_bookmarks(raw);
        let locals = local_bookmarks(&lines);
        assert_eq!(locals.len(), 2);
        assert_eq!(locals[0].path, PathBuf::from("/tmp/Work files"));
        assert_eq!(locals[0].display_name(), "My Work");
        assert_eq!(locals[1].path, PathBuf::from("/tmp/Projects"));
        assert_eq!(locals[1].display_name(), "Projects");

        assert!(reorder_local(&mut lines, 1, 0));
        assert!(set_bookmark_label(
            &mut lines,
            Path::new("/tmp/Projects"),
            "Code"
        ));
        assert!(set_bookmark_label(
            &mut lines,
            Path::new("/tmp/Work files"),
            ""
        ));

        let saved = format_bookmarks(&lines);
        assert_eq!(
            saved,
            "file:///tmp/Projects Code\nsftp://example.org/share Remote Server\nfile:///tmp/Work%20files\n"
        );
        let reparsed = parse_bookmarks(&saved);
        assert_eq!(reparsed, lines);
    }

    #[test]
    fn bookmark_save_is_atomic_and_reloads_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("gtk-3.0/bookmarks");
        let lines = vec![
            BookmarkLine::Local {
                path: dir.path().join("Alpha Folder"),
                label: Some("Alpha".into()),
            },
            BookmarkLine::Raw("smb://nas.local/media Media".into()),
        ];
        save_bookmark_lines(&file, &lines).unwrap();
        assert_eq!(load_bookmark_lines(&file), lines);
    }

    #[test]
    fn fallback_recovers_to_ancestor_or_recent_when_folder_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let parent = home.join("Projects");
        std::fs::create_dir_all(&parent).unwrap();
        let gone = parent.join("deleted");
        assert_eq!(
            fallback_folder(&gone, &gone, home, true, false),
            Some(parent.clone())
        );
        assert_eq!(fallback_folder(&gone, &gone, home, true, true), None);
        assert_eq!(
            fallback_folder(&gone, &gone, home, false, true),
            Some(home.to_owned())
        );
    }

    #[test]
    fn visible_mounts_exclude_root_and_home() {
        let home = Path::new("/home/user");
        assert!(!is_visible_mount(Path::new("/"), home));
        assert!(!is_visible_mount(home, home));
        assert!(is_visible_mount(Path::new("/run/media/user/USB"), home));
    }
}
