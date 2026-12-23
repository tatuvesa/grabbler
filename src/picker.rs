mod actions;
mod navigation;
mod places;
mod search;
mod tray;
mod view;
use crate::{
    Finish, Request, Selection, preview,
    settings::{self, Settings},
};
use glib::{UserDirectory as Dir, clone};
use gtk::{
    Orientation::{Horizontal, Vertical},
    gdk, gio, glib,
    prelude::*,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};

pub fn style() {
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("style.css"));
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}

pub(super) fn file(info: &gio::FileInfo) -> gio::File {
    info.attribute_object("standard::file")
        .unwrap()
        .downcast()
        .unwrap()
}

// Only materialize icons for recycled list rows, not every file in the directory.
pub(super) fn set_file_icon(icon: &gtk::Image, info: &gio::FileInfo) {
    if let Some(mime) = info.content_type() {
        icon.set_from_gicon(&gio::content_type_get_icon(&mime));
    } else {
        icon.set_icon_name(Some("text-x-generic-symbolic"));
    }
}

fn rows(thumbs: Rc<preview::Thumbnails>, browser: &Rc<Browser>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    let weak = Rc::downgrade(browser);
    factory.connect_setup(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let row = gtk::Box::new(Horizontal, 12);
        let icon = gtk::Image::new();
        icon.set_pixel_size(28);
        row.append(&icon);
        let names = gtk::Box::new(Vertical, 2);
        names.set_hexpand(true);
        names.append(&label("", ""));
        names.append(&label("", "secondary"));
        row.append(&names);
        row.append(&label("", "secondary"));
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        drag.connect_prepare(clone!(
            #[weak]
            item,
            #[strong]
            weak,
            #[upgrade_or]
            None,
            move |_, _, _| {
                let info = item.item().and_downcast::<gio::FileInfo>()?;
                let dragged = file(&info);
                let files = weak
                    .upgrade()
                    .and_then(|b| {
                        let selected = b.selected();
                        let regular: Vec<_> = selected
                            .iter()
                            .filter(|i| i.file_type() == gio::FileType::Regular)
                            .map(file)
                            .collect();
                        (regular.len() > 1
                            && regular.len() == selected.len()
                            && regular.iter().any(|f| f.equal(&dragged)))
                        .then_some(regular)
                    })
                    .unwrap_or_else(|| vec![dragged]);
                let list = gdk::FileList::from_array(&files);
                Some(gdk::ContentProvider::for_value(&list.to_value()))
            }
        ));
        row.add_controller(drag);
        if let Some(b) = weak.upgrade() {
            b.context(&row, Some(item));
        }
        item.set_child(Some(&row));
    });
    browser.track_rows(&factory);
    let recycle = thumbs.clone();
    factory.connect_unbind(move |_, item| {
        if let Some(icon) = item
            .downcast_ref::<gtk::ListItem>()
            .and_then(|i| i.child())
            .and_then(|row| row.first_child())
            .and_downcast::<gtk::Image>()
        {
            recycle.unbind(&icon);
        }
    });
    let bind_weak = Rc::downgrade(browser);
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
        let row = item.child().unwrap();
        let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
        set_file_icon(&icon, &info);
        thumbs.bind(&icon, &info);
        let names = icon.next_sibling().unwrap();
        let title = names.first_child().and_downcast::<gtk::Label>().unwrap();
        let display_name = info.display_name();
        title.set_text(&display_name);
        let (needle, sub_root) = bind_weak
            .upgrade()
            .map(|b| {
                let needle = b.query.borrow().text.clone();
                let root = b
                    .subfolders
                    .active
                    .get()
                    .then(|| b.subfolders.root.borrow().clone())
                    .flatten();
                (needle, root)
            })
            .unwrap_or_default();
        search::apply_highlight(&title, &display_name, &needle);
        let parent_text = if let Some(root) = sub_root
            && let Some(full) = file(&info).path()
            && let Some(rel) = full.parent().and_then(|p| p.strip_prefix(&root).ok())
        {
            if rel.as_os_str().is_empty() {
                root.file_name()
                    .unwrap_or(root.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            } else {
                rel.display().to_string()
            }
        } else {
            file(&info)
                .parent()
                .and_then(|p| p.basename())
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        };
        let date = info
            .modification_date_time()
            .and_then(|d| d.to_local().ok())
            .and_then(|d| d.format("%d %b %Y  %H:%M").ok())
            .unwrap_or_default();
        names
            .last_child()
            .and_downcast::<gtk::Label>()
            .unwrap()
            .set_text(&format!("{parent_text}  ·  {date}"));
        let size = if info.file_type() == gio::FileType::Directory {
            "Folder".into()
        } else {
            glib::format_size(info.size() as u64)
        };
        row.last_child()
            .and_downcast::<gtk::Label>()
            .unwrap()
            .set_text(&size);
    });
    factory
}

struct Browser {
    pages: gtk::Stack,
    pasting: Cell<bool>,
    reading: RefCell<Option<glib::JoinHandle<()>>>,
    list: gtk::ListView,
    sorted: gtk::SortListModel,
    initial_scroll: Cell<bool>,
    dirs: gio::ListStore,
    merged: gtk::FlattenListModel,
    selection: gtk::SelectionModel,
    filter: gtk::CustomFilter,
    sorter: gtk::CustomSorter,
    view: gtk::MenuButton,
    chips_bar: gtk::Box,
    subfolders: search::SubfolderSearch,
    kind: Cell<view::Kind>,
    sort: Cell<view::Sort>,
    current: RefCell<Option<PathBuf>>,
    sources: Vec<PathBuf>,
    places: places::Places,
    tray: tray::Tray,
    nav: navigation::Navigation,
    notice: RefCell<Option<String>>,
    detail_path: RefCell<Option<PathBuf>>,
    preview_state: RefCell<Option<(glib::WeakRef<gtk::Window>, PathBuf)>>,
    status: gtk::Label,
    search: gtk::SearchEntry,
    prev: gtk::Button,
    next: gtk::Button,
    create: gtk::Button,
    add_tray: gtk::Button,
    accept: gtk::Button,
    active: gtk::DropDown,
    filters: Vec<gtk::FileFilter>,
    hidden: Cell<bool>,
    prefs: Cell<Settings>,
    preview: gtk::Button,
    share: gtk::Button,
    query: RefCell<search::Query>,
    copy: bool,
    finish: RefCell<Option<Finish>>,
}

impl Browser {
    fn back(&self) {
        self.pasting.set(false);
        self.detail_path.take();
        if let Some(task) = self.reading.take() {
            task.abort();
        }
        if let Some(page) = self.pages.child_by_name("detail") {
            self.pages.set_visible_child_name("files");
            self.pages.remove(&page);
            self.list.grab_focus();
            self.places
                .sync_active(self.current.borrow().as_deref(), false);
        }
    }

    fn detail(self: &Rc<Self>, title: &str, content: &impl IsA<gtk::Widget>) -> gtk::Box {
        self.cancel_location();
        self.back();
        self.places.clear_active();
        let page = gtk::Box::new(Vertical, 0);
        let head = gtk::Box::new(Horizontal, 10);
        head.add_css_class("detail-head");
        let back = gtk::Button::from_icon_name("go-previous-symbolic");
        back.set_tooltip_text(Some("Back to files (Escape)"));
        back.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.back()
        ));
        head.append(&back);
        head.append(&label(title, "heading"));
        page.append(&head);
        content.set_vexpand(true);
        page.append(content);
        self.pages.add_named(&page, Some("detail"));
        self.pages.set_visible_child(&page);
        back.grab_focus();
        head
    }

    fn share_page(self: &Rc<Self>, win: &gtk::Window, input: crate::share::Source) -> gtk::Box {
        crate::share::page(
            input,
            self.copy,
            self.filters.get(self.active.selected() as usize),
            clone!(
                #[weak(rename_to=b)]
                self,
                #[weak]
                win,
                move |output| {
                    b.back();
                    b.deliver(&win, vec![output]);
                }
            ),
        )
    }

    fn paste(self: &Rc<Self>, win: &gtk::Window) {
        let body = gtk::Box::new(Vertical, 0);
        let message = gtk::Label::builder()
            .label("Reading clipboard…")
            .vexpand(true)
            .wrap(true)
            .build();
        body.append(&message);
        let head = self.detail("Clipboard image", &body);
        self.pasting.set(true);
        let again = gtk::Button::with_label("Paste again");
        again.set_halign(gtk::Align::End);
        again.set_hexpand(true);
        again.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            #[weak]
            win,
            move |_| b.paste(&win)
        ));
        head.append(&again);
        let discard = gtk::Button::with_label("Discard");
        discard.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.back()
        ));
        head.append(&discard);
        let weak = Rc::downgrade(self);
        let window = win.downgrade();
        let clipboard = win.clipboard();
        let task = glib::spawn_future_local(async move {
            let result = crate::clipboard::read(&clipboard).await;
            let (Some(b), Some(win)) = (weak.upgrade(), window.upgrade()) else {
                return;
            };
            b.reading.take();
            match result {
                Ok(image) => {
                    body.remove(&message);
                    body.append(&b.share_page(&win, crate::share::Source::Clipboard(image)));
                }
                Err(error) => {
                    message.set_text(error);
                    again.grab_focus();
                }
            }
        });
        self.reading.replace(Some(task));
    }

    // GTK anchors the first batch while later directories can sort above it.
    fn scroll_after_load(&self) {
        if self.initial_scroll.get()
            && self.sorted.pending() == 0
            && !self.subfolders.scanning.get()
            && self
                .dirs
                .iter::<gio::ListModel>()
                .flatten()
                .filter_map(|m| m.downcast::<gtk::DirectoryList>().ok())
                .all(|d| !d.is_loading())
        {
            self.initial_scroll.set(false);
            self.restore_view();
        }
    }

    fn refresh_highlights(&self) {
        let needle = self.query.borrow().text.clone();
        for item in self.visible_rows() {
            let Some(info) = item.item().and_downcast::<gio::FileInfo>() else {
                continue;
            };
            let Some(title) = item
                .child()
                .and_then(|row| row.first_child())
                .and_then(|icon| icon.next_sibling())
                .and_then(|names| names.first_child())
                .and_downcast::<gtk::Label>()
            else {
                continue;
            };
            search::apply_highlight(&title, &info.display_name(), &needle);
        }
    }

    pub(super) fn refresh_chips(self: &Rc<Self>) {
        let bar = &self.chips_bar;
        while let Some(child) = bar.first_child() {
            bar.remove(&child);
        }
        type Action = Box<dyn Fn(&Rc<Browser>)>;
        let add_chip = |text: &str, tooltip: &str, action: Action| {
            let line = gtk::Box::new(Horizontal, 4);
            line.append(&gtk::Label::new(Some(text)));
            let close = gtk::Image::from_icon_name("window-close-symbolic");
            close.set_pixel_size(12);
            line.append(&close);
            let btn = gtk::Button::builder()
                .child(&line)
                .css_classes(["flat", "chip"])
                .focus_on_click(false)
                .tooltip_text(tooltip)
                .build();
            btn.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| action(&b)
            ));
            bar.append(&btn);
        };
        if self.kind.get() != view::Kind::All {
            let name = self.kind.get().label();
            add_chip(
                name,
                "Clear quick filter (Alt+0)",
                Box::new(|b| b.quick_filter(0)),
            );
        }
        let chips = self.query.borrow().chips.clone();
        for chip in chips {
            let raw = chip.raw.clone();
            add_chip(
                &chip.label,
                "Remove filter",
                Box::new(move |b| {
                    let next = search::remove_token(&b.search.text(), &raw);
                    b.search.set_text(&next);
                }),
            );
        }
        if self.subfolders.active.get() {
            let text = if self.subfolders.scanning.get() {
                "Subfolders · Scanning…"
            } else {
                "Subfolders"
            };
            add_chip(
                text,
                "Stop subfolder search (Alt+S)",
                Box::new(|b| b.stop_subfolder_search(true)),
            );
        } else if self.current.borrow().is_some() && !self.query.borrow().is_empty() {
            let line = gtk::Box::new(Horizontal, 5);
            let icon = gtk::Image::from_icon_name("folder-saved-search-symbolic");
            icon.set_pixel_size(14);
            line.append(&icon);
            line.append(&gtk::Label::new(Some("Search subfolders")));
            let btn = gtk::Button::builder()
                .child(&line)
                .css_classes(["flat", "chip", "action"])
                .focus_on_click(false)
                .tooltip_text("Search inside subfolders (Alt+S)")
                .build();
            btn.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| b.start_subfolder_search()
            ));
            bar.append(&btn);
        }
        bar.set_visible(bar.first_child().is_some());
    }

    fn stop_subfolder_search(self: &Rc<Self>, reload_folder: bool) {
        self.subfolders.stop_worker();
        let was_active = self.subfolders.active.replace(false);
        self.subfolders.skipped_network.set(false);
        self.subfolders.capped.set(false);
        self.subfolders.root.take();
        self.subfolders.store.remove_all();
        if reload_folder && was_active {
            let path = self.current.borrow().clone();
            self.load_dirs(path.as_deref());
            self.refresh_chips();
            self.refresh();
        }
    }

    fn toggle_subfolder_search(self: &Rc<Self>) {
        if self.current.borrow().is_none() {
            return;
        }
        if self.subfolders.active.get() {
            self.stop_subfolder_search(true);
        } else {
            self.start_subfolder_search();
        }
    }

    fn start_subfolder_search(self: &Rc<Self>) {
        let Some(root) = self.current.borrow().clone() else {
            return;
        };
        self.subfolders.stop_worker();
        self.subfolders.active.set(true);
        self.subfolders.scanning.set(true);
        self.subfolders.skipped_network.set(false);
        self.subfolders.capped.set(false);
        self.subfolders.root.replace(Some(root.clone()));
        self.subfolders.store.remove_all();
        self.dirs.remove_all();
        self.dirs.append(&self.subfolders.store);
        self.initial_scroll.set(false);
        self.refresh_chips();
        self.refresh();

        let query = self.query.borrow().clone();
        let hidden = self.hidden.get();
        let cancelled = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.subfolders.cancel.replace(Some(cancelled.clone()));
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel_worker = cancelled.clone();
        gio::spawn_blocking(move || {
            search::walk_subfolders(&root, &query, hidden, &cancel_worker, &tx);
        });

        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local(std::time::Duration::from_millis(35), move || {
            let Some(b) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
                return glib::ControlFlow::Break;
            }
            let mut batch_infos = Vec::new();
            let mut finished = None;
            loop {
                match rx.try_recv() {
                    Ok(search::WalkEvent::Batch(entries)) => {
                        batch_infos.extend(entries.iter().map(search::WalkEntry::to_file_info));
                    }
                    Ok(search::WalkEvent::Done {
                        skipped_network,
                        capped,
                    }) => {
                        finished = Some((skipped_network, capped));
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        finished = Some((false, false));
                        break;
                    }
                }
            }
            if !batch_infos.is_empty() {
                let pos = b.subfolders.store.n_items();
                b.subfolders.store.splice(pos, 0, &batch_infos);
            }
            if let Some((skipped_network, capped)) = finished {
                b.subfolders.scanning.set(false);
                b.subfolders.skipped_network.set(skipped_network);
                b.subfolders.capped.set(capped);
                b.subfolders.timer.take();
                b.refresh_chips();
                b.refresh();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        self.subfolders.timer.replace(Some(id));
    }

    fn load_dirs(self: &Rc<Self>, path: Option<&std::path::Path>) {
        self.dirs.remove_all();
        let paths = path
            .map(|p| vec![p.to_owned()])
            .unwrap_or_else(|| self.sources.clone());
        for p in paths {
            let dir = gtk::DirectoryList::new(
                Some(
                    "standard::name,standard::display-name,standard::type,standard::size,standard::is-hidden,standard::content-type,time::modified",
                ),
                Some(&gio::File::for_path(p)),
            );
            dir.connect_loading_notify(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| {
                    b.refresh();
                    b.scroll_after_load();
                }
            ));
            self.dirs.append(&dir);
        }
    }

    fn load(self: &Rc<Self>, path: Option<PathBuf>) {
        self.stop_subfolder_search(false);
        self.update_path(path.as_deref());
        self.places.sync_active(path.as_deref(), false);
        self.initial_scroll.set(false);
        self.current.replace(path.clone());
        self.watch_directory(path.as_deref());
        self.restore_query();
        self.filter.changed(gtk::FilterChange::Different);
        self.sorter.changed(gtk::SorterChange::Different);
        self.load_dirs(path.as_deref());
        self.initial_scroll.set(true);
        self.refresh_chips();
        self.refresh();
        self.scroll_after_load();
    }

    fn selected(&self) -> Vec<gio::FileInfo> {
        let bits = self.selection.selection();
        (0..bits.size() as u32)
            .filter_map(|i| self.selection.item(bits.nth(i)).and_downcast())
            .collect()
    }

    fn refresh(&self) {
        let selected = self.selected();
        let count = self.selection.n_items();
        let folders = selected
            .iter()
            .filter(|i| i.file_type() == gio::FileType::Directory)
            .count();
        let tray_empty = self.tray.is_empty();
        let tray_issues = self.tray.issue_count();
        self.add_tray
            .set_visible(self.tray.is_enabled() && !selected.is_empty() && folders == 0);
        self.share.set_sensitive(if !tray_empty {
            tray_issues == 0
        } else {
            !selected.is_empty() && folders == 0
        });
        self.preview
            .set_sensitive(selected.len() == 1 && folders == 0);
        self.accept.set_sensitive(if !tray_empty {
            tray_issues == 0
        } else {
            !selected.is_empty() && (folders == 0 || selected.len() == 1)
        });
        if !selected.is_empty() {
            self.notice.take();
        }
        let text = if selected.is_empty()
            && let Some(note) = self.notice.borrow().clone()
        {
            note
        } else if !tray_empty && tray_issues > 0 && selected.is_empty() {
            format!(
                "Resolve {tray_issues} {} in tray before confirming",
                if tray_issues == 1 { "issue" } else { "issues" }
            )
        } else {
            match selected.len() {
                0 if count == 0 => {
                    let dirs: Vec<_> = self
                        .dirs
                        .iter::<gio::ListModel>()
                        .flatten()
                        .filter_map(|m| m.downcast::<gtk::DirectoryList>().ok())
                        .collect();
                    if self.subfolders.scanning.get() {
                        "Searching subfolders…".into()
                    } else if dirs.iter().any(|d| d.is_loading()) {
                        "Loading…".into()
                    } else if let Some(e) = dirs.iter().find_map(|d| d.error()) {
                        e.message().to_string()
                    } else if let Some(reason) = self.exclusion_summary() {
                        reason
                    } else if self.subfolders.active.get() && self.subfolders.skipped_network.get()
                    {
                        "No matches · Skipped network mount".into()
                    } else {
                        "No matching files".into()
                    }
                }
                0 if self.subfolders.active.get() => {
                    let mut text = if self.subfolders.scanning.get() {
                        format!("{count} matches · Searching subfolders…")
                    } else {
                        format!(
                            "{count} {} in subfolders",
                            if count == 1 { "match" } else { "matches" }
                        )
                    };
                    if self.subfolders.skipped_network.get() {
                        text.push_str(" · Skipped network mount");
                    }
                    if self.subfolders.capped.get() {
                        text.push_str(" · Limit reached");
                    }
                    text
                }
                0 => format!("{count} items"),
                1 => selected[0].display_name().to_string(),
                _ if folders > 0 && !tray_empty => format!(
                    "{} in tray",
                    if self.tray.valid_files().len() == 1 {
                        "1 file".into()
                    } else {
                        format!("{} files", self.tray.valid_files().len())
                    }
                ),
                _ if folders > 0 => "Choose files or open one folder".into(),
                n => format!("{n} selected"),
            }
        };
        self.status.set_text(&text);
    }

    fn confirm_selection(self: &Rc<Self>, window: &gtk::Window) {
        if !self.tray.is_empty() {
            self.rebuild_tray();
            if self.tray.issue_count() > 0 {
                self.refresh();
                return;
            }
            let files = self.tray.valid_files();
            if !files.is_empty() {
                self.deliver(window, files);
            }
            return;
        }
        self.choose(window, self.selected());
    }

    fn open_share(self: &Rc<Self>, win: &gtk::Window) {
        if !self.tray.is_empty() {
            self.rebuild_tray();
            if self.tray.issue_count() > 0 {
                self.refresh();
                return;
            }
            let entries = self.tray.entries_snapshot();
            if entries.len() == 1 {
                let path = &entries[0].path;
                if let Ok(info) = gio::File::for_path(path).query_info(
                    "standard::name,standard::display-name,standard::type,standard::size,standard::content-type",
                    gio::FileQueryInfoFlags::NONE,
                    gio::Cancellable::NONE,
                ) {
                    info.set_attribute_object("standard::file", &gio::File::for_path(path));
                    let page = self.share_page(win, crate::share::Source::File(&info));
                    self.detail("Share a copy", &page);
                    self.detail_path.replace(Some(path.clone()));
                }
                return;
            }
            let items: Vec<_> = entries
                .into_iter()
                .map(|e| crate::share::BatchItem {
                    name: e
                        .path
                        .file_name()
                        .unwrap_or(e.path.as_os_str())
                        .to_string_lossy()
                        .into_owned(),
                    path: e.path,
                    mime: e.mime,
                    size: e.size,
                })
                .collect();
            self.open_batch_share(win, items);
            return;
        }
        let selected = self.selected();
        if selected
            .iter()
            .any(|i| i.file_type() != gio::FileType::Regular)
        {
            return;
        }
        match selected.as_slice() {
            [] => {}
            [info] => {
                let path = file(info).path();
                let page = self.share_page(win, crate::share::Source::File(info));
                self.detail("Share a copy", &page);
                self.detail_path.replace(path);
            }
            many => {
                let items: Vec<_> = many
                    .iter()
                    .filter_map(|info| {
                        Some(crate::share::BatchItem {
                            path: file(info).path()?,
                            name: info.display_name().to_string(),
                            mime: info.content_type().unwrap_or_default().to_string(),
                            size: info.size() as u64,
                        })
                    })
                    .collect();
                if items.len() > 1 {
                    self.open_batch_share(win, items);
                }
            }
        }
    }

    fn open_batch_share(self: &Rc<Self>, win: &gtk::Window, items: Vec<crate::share::BatchItem>) {
        let page = crate::share::batch_page(
            items,
            self.copy,
            self.filters.get(self.active.selected() as usize),
            clone!(
                #[weak(rename_to=b)]
                self,
                #[weak]
                win,
                move |outputs| {
                    b.back();
                    b.deliver(&win, outputs);
                }
            ),
        );
        self.detail("Share copies", &page);
    }

    fn choose(self: &Rc<Self>, window: &gtk::Window, items: Vec<gio::FileInfo>) {
        if items.len() == 1 && items[0].file_type() == gio::FileType::Directory {
            self.navigate(file(&items[0]).path());
            return;
        }
        if items.is_empty()
            || items
                .iter()
                .any(|i| i.file_type() != gio::FileType::Regular)
        {
            return;
        }
        self.deliver(window, items.iter().map(file).collect());
    }

    fn deliver(&self, window: &gtk::Window, files: Vec<gio::File>) {
        let result = Selection {
            files,
            filter: self.filters.get(self.active.selected() as usize).cloned(),
            choices: vec![],
        };
        if self.copy {
            let files = gdk::FileList::from_array(&result.files);
            window.clipboard().set(&files);
            self.status
                .set_text(&format!("Copied {} to clipboard", result.files.len()));
            return;
        }
        let done = self.finish.take();
        if let Some(done) = done {
            done(Some(result));
        }
        window.close();
    }

    fn place(
        self: &Rc<Self>,
        rail: &gtk::Box,
        name: &str,
        icon: &str,
        color: &str,
        path: Option<PathBuf>,
    ) {
        let button = gtk::Button::new();
        button.set_css_classes(&["flat", "place"]);
        button.set_focus_on_click(false);
        let row = gtk::Box::new(Horizontal, 10);
        let tile = gtk::Image::from_icon_name(icon);
        if icon == "folder-download-symbolic" {
            // Colloid's folder-download glyph is off-centre. Its simple arrow is symmetric.
            let settings = tile.settings();
            let update = clone!(
                #[weak]
                tile,
                move |s: &gtk::Settings| {
                    let colloid = s
                        .gtk_icon_theme_name()
                        .is_some_and(|name| name.starts_with("Colloid"));
                    tile.set_icon_name(Some(if colloid {
                        "download-symbolic"
                    } else {
                        "folder-download-symbolic"
                    }));
                }
            );
            update(&settings);
            let id = settings.connect_gtk_icon_theme_name_notify(update);
            let id = Cell::new(Some(id));
            tile.connect_destroy(move |_| {
                if let Some(id) = id.take() {
                    settings.disconnect(id);
                }
            });
        }
        tile.set_css_classes(&["tile", color]);
        row.append(&tile);
        let title = label(name, "");
        title.set_hexpand(true);
        row.append(&title);
        button.set_child(Some(&row));
        if let Some(p) = &path {
            button.set_tooltip_text(Some(&p.display().to_string()));
        }
        self.places.record_fixed(button.clone(), path.clone());
        button.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.navigate(path.clone())
        ));
        rail.append(&button);
    }
}

pub fn open(req: Request, finish: Finish) -> gtk::Window {
    let win = gtk::Window::builder()
        .title(&req.title)
        .default_width(850)
        .default_height(560)
        .build();
    win.add_css_class("grabbler");
    crate::draft::expire();
    let prefs = Settings::load();
    prefs.style(&win);
    let root = gtk::Box::new(Horizontal, 0);
    win.set_child(Some(&root));
    let rail = gtk::Box::new(Vertical, 2);
    rail.add_css_class("rail");
    rail.set_hexpand(false);
    rail.set_width_request(184);
    root.append(&rail);
    let rail_items = gtk::Box::new(Vertical, 2);
    let rail_scroll = gtk::ScrolledWindow::builder()
        .child(&rail_items)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_width(false)
        .hexpand(false)
        .vexpand(true)
        .css_classes(["rail-scroll"])
        .build();
    rail.append(&rail_scroll);
    let panel = gtk::Box::new(Vertical, 13);
    panel.add_css_class("panel");
    panel.set_hexpand(true);
    let pages = gtk::Stack::builder()
        .hexpand(true)
        .hhomogeneous(false)
        .vhomogeneous(false)
        .build();
    pages.add_named(&panel, Some("files"));
    root.append(&pages);
    let nav = gtk::Box::new(Horizontal, 5);
    panel.append(&nav);
    let path_bar = gtk::Box::new(Horizontal, 5);
    path_bar.set_hexpand(true);
    nav.append(&path_bar);
    let prev = gtk::Button::from_icon_name("go-previous-symbolic");
    let next = gtk::Button::from_icon_name("go-next-symbolic");
    prev.set_tooltip_text(Some("Back (Alt+Left)"));
    next.set_tooltip_text(Some("Forward (Alt+Right)"));
    let history = gtk::Box::new(Horizontal, 0);
    history.add_css_class("linked");
    history.append(&prev);
    history.append(&next);
    path_bar.append(&history);
    for button in [&prev, &next] {
        button.set_focus_on_click(false);
    }
    let navigation = navigation::Navigation::new();
    path_bar.append(&navigation.crumbs);
    path_bar.append(&navigation.entry);
    let tools = &navigation.tools;
    nav.append(tools);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search"));
    search.set_tooltip_text(Some("Search names, ext:png, size:<10MB, today (Ctrl+F)"));
    search.set_width_chars(6);
    search.set_max_width_chars(15);
    tools.append(&search);
    let view = gtk::MenuButton::builder()
        .icon_name("view-sort-ascending-symbolic")
        .tooltip_text("Sort and filter (Ctrl+Shift+F)")
        .build();
    tools.append(&view);
    let create = gtk::Button::from_icon_name("folder-new-symbolic");
    create.set_tooltip_text(Some("New folder (Ctrl+Shift+N)"));
    tools.append(&create);
    let peek = gtk::Button::from_icon_name("view-reveal-symbolic");
    peek.set_tooltip_text(Some("Preview selection (Space)"));
    tools.append(&peek);
    let config = gtk::Button::from_icon_name("emblem-system-symbolic");
    config.set_tooltip_text(Some("Settings (Ctrl+,)"));
    tools.append(&config);

    let chips_bar = gtk::Box::new(Horizontal, 6);
    chips_bar.add_css_class("chips");
    chips_bar.set_visible(false);
    panel.append(&chips_bar);

    // GIO enumerates each location asynchronously. ListView recycles visible rows.
    let dirs = gio::ListStore::new::<gio::ListModel>();
    let merged = gtk::FlattenListModel::new(Some(dirs.clone()));
    let filter = gtk::CustomFilter::new(|_| true);
    let filtered = gtk::FilterListModel::new(Some(merged.clone()), Some(filter.clone()));
    let sorter = gtk::CustomSorter::new(|_, _| gtk::Ordering::Equal);
    let sorted = gtk::SortListModel::new(Some(filtered), Some(sorter.clone()));
    sorted.set_incremental(true);
    let selection: gtk::SelectionModel = if req.multiple {
        gtk::MultiSelection::new(Some(sorted.clone())).upcast()
    } else {
        gtk::SingleSelection::builder()
            .model(&sorted)
            .autoselect(false)
            .can_unselect(true)
            .build()
            .upcast()
    };
    let thumbs = Rc::new(preview::Thumbnails::default());
    let list = gtk::ListView::new(Some(selection.clone()), None::<gtk::SignalListItemFactory>);
    list.add_css_class("files");
    let scroll = gtk::ScrolledWindow::builder()
        .child(&list)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    // Give the path its own line when the file pane is narrow.
    scroll.hadjustment().connect_page_size_notify(clone!(
        #[weak]
        nav,
        #[weak]
        search,
        move |adj| {
            let narrow = adj.page_size() < 560.;
            nav.set_orientation(if narrow { Vertical } else { Horizontal });
            search.set_hexpand(narrow);
        }
    ));
    thumbs.attach(&scroll, prefs.thumbnails);
    panel.append(&scroll);
    let tray = tray::Tray::new(req.multiple);
    panel.append(&tray.root);
    let footer = gtk::Box::new(Horizontal, 8);
    panel.append(&footer);
    let status = label("", "secondary");
    status.set_hexpand(true);
    footer.append(&status);
    let options: Vec<_> = req
        .filters
        .iter()
        .map(|f| f.name().unwrap_or_default().to_string())
        .collect();
    let active =
        gtk::DropDown::from_strings(&options.iter().map(String::as_str).collect::<Vec<_>>());
    active.set_selected(req.active);
    if !options.is_empty() {
        footer.append(&active);
    }
    let add_tray = gtk::Button::with_label("Add to tray");
    add_tray.set_tooltip_text(Some("Collect selected files across folders (Ctrl+B)"));
    add_tray.set_visible(false);
    footer.append(&add_tray);
    let share = gtk::Button::with_label("Share copy…");
    share.set_tooltip_text(Some("Prepare a temporary copy (Ctrl+Shift+S)"));
    footer.append(&share);
    let cancel = gtk::Button::with_label(if req.copy { "Close" } else { "Cancel" });
    footer.append(&cancel);
    let accept = gtk::Button::with_mnemonic(&req.accept);
    accept.set_css_classes(&["suggested-action", "confirm"]);
    footer.append(&accept);

    let home = glib::home_dir();
    let downloads = places::special_dir(&home, Dir::Downloads, Some("Downloads"));
    let pictures = places::special_dir(&home, Dir::Pictures, Some("Pictures"));
    let videos = places::special_dir(&home, Dir::Videos, Some("Videos"));
    let shots = pictures
        .as_ref()
        .map(|p| p.join("Screenshots"))
        .filter(|p| p != &home && p.is_dir());
    let mut sources: Vec<PathBuf> = [downloads.clone(), pictures.clone(), shots, videos]
        .into_iter()
        .flatten()
        .collect();
    sources.sort();
    sources.dedup();
    sources.retain(|p| p != &home && p.is_dir());
    let b = Rc::new(Browser {
        pages,
        pasting: Cell::new(false),
        reading: RefCell::new(None),
        list: list.clone(),
        sorted,
        initial_scroll: Cell::new(false),
        dirs,
        merged,
        selection,
        filter,
        sorter,
        view,
        chips_bar,
        subfolders: search::SubfolderSearch::new(),
        kind: Default::default(),
        sort: Default::default(),
        current: RefCell::new(None),
        sources,
        places: places::Places::new(),
        tray,
        nav: navigation,
        notice: Default::default(),
        detail_path: Default::default(),
        preview_state: Default::default(),
        status,
        search,
        prev,
        next,
        create,
        add_tray,
        accept,
        active,
        filters: req.filters,
        prefs: Cell::new(prefs),
        preview: peek,
        share,
        hidden: Cell::new(prefs.hidden),
        query: Default::default(),
        copy: req.copy,
        finish: RefCell::new(Some(finish)),
    });
    b.view.set_create_popup_func(clone!(
        #[weak]
        b,
        move |button| {
            if button.popover().is_none() {
                button.set_popover(Some(&b.view_menu()));
            }
        }
    ));
    b.bind_navigation(&win);
    b.bind_tray(&footer);
    list.set_factory(Some(&rows(thumbs.clone(), &b)));
    b.context(&list, None);
    b.prev.connect_clicked(clone!(
        #[weak]
        b,
        move |_| b.travel(false)
    ));
    b.next.connect_clicked(clone!(
        #[weak]
        b,
        move |_| b.travel(true)
    ));
    b.create.connect_clicked(clone!(
        #[weak]
        b,
        move |_| b.edit_name(None)
    ));
    b.place(
        &rail_items,
        "Recent",
        "document-open-recent-symbolic",
        "lavender",
        None,
    );
    rail_items.append(&label("PLACES", "group"));
    for entry in places::xdg_places(&home) {
        b.place(
            &rail_items,
            &entry.name,
            entry.icon,
            entry.color,
            Some(entry.path),
        );
    }
    b.places.attach_sections(&rail_items);
    b.bind_places(&win);
    let paste = gtk::Button::new();
    paste.set_css_classes(&["flat", "place"]);
    paste.set_tooltip_text(Some("Paste image (Ctrl+V)"));
    let line = gtk::Box::new(Horizontal, 10);
    let tile = gtk::Image::from_icon_name("edit-paste-symbolic");
    tile.set_css_classes(&["tile", "lavender"]);
    line.append(&tile);
    line.append(&gtk::Label::new(Some("Paste image")));
    paste.set_child(Some(&line));
    paste.set_visible(prefs.paste);
    paste.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_| b.paste(&win)
    ));
    rail.append(&paste);
    let hidden = gtk::CheckButton::with_label("Hidden files");
    hidden.set_tooltip_text(Some("Show hidden files and unfinished downloads (Ctrl+H)"));
    hidden.set_margin_start(8);
    hidden.set_margin_top(4);
    rail.append(&hidden);
    hidden.set_active(prefs.hidden);
    config.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        #[weak]
        hidden,
        #[weak]
        paste,
        move |_| {
            let settings = settings::page(
                b.prefs.get(),
                clone!(
                    #[weak]
                    b,
                    #[weak]
                    win,
                    #[weak]
                    hidden,
                    #[weak]
                    paste,
                    #[strong]
                    thumbs,
                    move |cfg| {
                        let old = b.prefs.replace(cfg);
                        if old.hidden != cfg.hidden {
                            hidden.set_active(cfg.hidden);
                        }
                        paste.set_visible(cfg.paste);
                        cfg.style(&win);
                        thumbs.enable(cfg.thumbnails);
                    }
                ),
            );
            b.detail("Settings", &settings);
        }
    ));
    b.add_tray.connect_clicked(clone!(
        #[weak]
        b,
        move |_| b.tray_add_selected()
    ));
    b.share.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_| b.open_share(&win)
    ));
    b.preview.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_| {
            if let [info] = b.selected().as_slice()
                && info.file_type() == gio::FileType::Regular
            {
                let preview_win = preview::show(&win, info.clone(), b.prefs.get().size());
                if let Some(path) = file(info).path() {
                    b.preview_state
                        .replace(Some((preview_win.downgrade(), path)));
                }
            }
        }
    ));
    hidden.connect_toggled(clone!(
        #[weak]
        b,
        move |button| {
            b.hidden.set(button.is_active());
            if b.subfolders.active.get() {
                b.start_subfolder_search();
            } else {
                b.filter.changed(gtk::FilterChange::Different);
                b.refresh();
            }
        }
    ));
    b.filter.set_filter_func(clone!(
        #[weak]
        b,
        #[upgrade_or]
        false,
        move |obj| b.visible(obj.downcast_ref::<gio::FileInfo>().unwrap())
    ));
    b.sorter.set_sort_func(clone!(
        #[weak]
        b,
        #[upgrade_or]
        gtk::Ordering::Equal,
        move |x, y| {
            let x = x.downcast_ref::<gio::FileInfo>().unwrap();
            let y = y.downcast_ref::<gio::FileInfo>().unwrap();
            let query = b.query.borrow();
            b.sort
                .get()
                .compare(x, y, b.current.borrow().is_none(), &query.text)
                .into()
        }
    ));
    b.sorted.connect_pending_notify(clone!(
        #[weak]
        b,
        move |_| b.scroll_after_load()
    ));
    b.selection.connect_items_changed(clone!(
        #[weak]
        b,
        move |_, _, _, _| b.refresh()
    ));
    b.selection.connect_selection_changed(clone!(
        #[weak]
        b,
        move |_, _, _| b.refresh()
    ));
    b.active.connect_selected_notify(clone!(
        #[weak]
        b,
        move |_| {
            b.filter.changed(gtk::FilterChange::Different);
            b.rebuild_tray();
            b.refresh();
        }
    ));
    b.search.connect_search_changed(clone!(
        #[weak]
        b,
        move |entry| {
            let parsed = search::Query::parse(&entry.text());
            let changed = {
                let prev = b.query.borrow();
                prev.text != parsed.text || prev.chips != parsed.chips
            };
            if changed {
                b.query.replace(parsed);
                if b.subfolders.active.get() {
                    b.start_subfolder_search();
                } else {
                    b.filter.changed(gtk::FilterChange::Different);
                    b.sorter.changed(gtk::SorterChange::Different);
                    b.refresh_highlights();
                    b.refresh_chips();
                    b.refresh();
                }
            }
        }
    ));
    b.search.connect_activate(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |entry| {
            let parsed = search::Query::parse(&entry.text());
            b.query.replace(parsed);
            b.filter.changed(gtk::FilterChange::Different);
            b.sorter.changed(gtk::SorterChange::Different);
            if let Some(first) = b.selection.item(0).and_downcast() {
                b.choose(&win, vec![first]);
            }
        }
    ));
    list.connect_activate(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_, pos| {
            if let Some(item) = b.selection.item(pos).and_downcast::<gio::FileInfo>() {
                if item.file_type() == gio::FileType::Regular && !b.tray.is_empty() {
                    if let Some(path) = file(&item).path() {
                        b.tray_add(vec![path], false);
                    }
                } else {
                    b.choose(&win, vec![item]);
                }
            }
        }
    ));
    b.accept.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_| b.confirm_selection(&win)
    ));
    cancel.connect_clicked(clone!(
        #[weak]
        win,
        move |_| win.close()
    ));
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(clone!(
        #[weak]
        b,
        #[weak]
        win,
        #[weak]
        hidden,
        #[weak]
        config,
        #[weak]
        list,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            let detail = b.pages.visible_child_name().as_deref() == Some("detail");
            let alt = mods.contains(gdk::ModifierType::ALT_MASK);
            if !detail && WidgetExt::is_visible(&b.nav.entry) {
                return b.location_key(key, mods);
            }
            if !detail
                && alt
                && !ctrl
                && let Some(n) = key.to_unicode().and_then(|c| c.to_digit(10))
                && n <= 4
            {
                b.quick_filter(n as usize);
                return glib::Propagation::Stop;
            }
            if gtk::prelude::GtkWindowExt::focus(&win)
                .is_some_and(|widget| widget.ancestor(gtk::Popover::static_type()).is_some())
            {
                return glib::Propagation::Proceed;
            }
            if b.view.is_active() {
                return glib::Propagation::Proceed;
            }
            if ctrl
                && !alt
                && !mods.contains(gdk::ModifierType::SHIFT_MASK)
                && matches!(key, gdk::Key::v | gdk::Key::V)
                && b.prefs.get().paste
                && (!detail || b.pasting.get())
            {
                let editable = gtk::prelude::GtkWindowExt::focus(&win)
                    .is_some_and(|w| w.is::<gtk::Editable>());
                let clipboard = win.clipboard();
                let formats = clipboard.formats();
                if !editable
                    || crate::clipboard::has_direct_image(&clipboard)
                    || crate::clipboard::has_files(&formats)
                {
                    b.paste(&win);
                    return glib::Propagation::Stop;
                }
            }
            if detail {
                if key == gdk::Key::Escape || (ctrl && key == gdk::Key::comma) {
                    b.back();
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::F | gdk::Key::f
                    if ctrl && mods.contains(gdk::ModifierType::SHIFT_MASK) =>
                {
                    b.view.popup()
                }
                gdk::Key::l if ctrl => b.edit_location(),
                gdk::Key::d | gdk::Key::D
                    if ctrl && !alt && !mods.contains(gdk::ModifierType::SHIFT_MASK) =>
                {
                    if let Some(path) = b.current.borrow().clone() {
                        b.toggle_pin(path);
                    }
                }
                gdk::Key::b | gdk::Key::B
                    if ctrl
                        && !alt
                        && !mods.contains(gdk::ModifierType::SHIFT_MASK)
                        && b.tray.is_enabled() =>
                {
                    b.tray_add_selected();
                }
                gdk::Key::Left if alt => b.travel(false),
                gdk::Key::Right if alt => b.travel(true),
                gdk::Key::s | gdk::Key::S if alt && !ctrl => b.toggle_subfolder_search(),
                gdk::Key::N | gdk::Key::n
                    if ctrl && mods.contains(gdk::ModifierType::SHIFT_MASK) =>
                {
                    b.edit_name(None)
                }
                gdk::Key::F2 => {
                    if let [info] = b.selected().as_slice() {
                        b.edit_name(file(info).path());
                    }
                }
                gdk::Key::Escape => win.close(),
                gdk::Key::S | gdk::Key::s
                    if ctrl
                        && mods.contains(gdk::ModifierType::SHIFT_MASK)
                        && b.share.is_sensitive() =>
                {
                    b.share.emit_clicked()
                }
                gdk::Key::comma if ctrl => config.emit_clicked(),
                gdk::Key::space
                    if !ctrl
                        && b.preview.is_sensitive()
                        && gtk::prelude::GtkWindowExt::focus(&win)
                            .is_some_and(|f| f == list || f.is_ancestor(&list)) =>
                {
                    b.preview.emit_clicked()
                }
                gdk::Key::f if ctrl => {
                    b.search.grab_focus();
                }
                gdk::Key::h if ctrl => hidden.set_active(!hidden.is_active()),
                gdk::Key::Up if alt => {
                    let parent = b
                        .current
                        .borrow()
                        .as_ref()
                        .and_then(|p| p.parent().map(PathBuf::from));
                    if parent.is_some() {
                        b.navigate(parent);
                    }
                }
                gdk::Key::Return if ctrl => b.confirm_selection(&win),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    win.add_controller(keys);
    gtk::prelude::GtkWindowExt::set_focus(&win, Some(&list));
    b.load(req.folder.or_else(|| match prefs.start {
        2 => downloads.or(Some(home)),
        1 => Some(home),
        _ => b.sources.is_empty().then_some(home),
    }));
    win.connect_close_request(move |_| {
        b.subfolders.stop_worker();
        b.back();
        b.places.disconnect();
        if let Some(done) = b.finish.take() {
            done(None);
        }
        glib::Propagation::Proceed
    });
    win
}
