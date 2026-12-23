mod actions;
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
            #[upgrade_or]
            None,
            move |_, _, _| {
                let info = item.item().and_downcast::<gio::FileInfo>()?;
                let files = gdk::FileList::from_array(&[file(&info)]);
                Some(gdk::ContentProvider::for_value(&files.to_value()))
            }
        ));
        row.add_controller(drag);
        if let Some(b) = weak.upgrade() {
            b.context(&row, Some(item));
        }
        item.set_child(Some(&row));
    });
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
    factory.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let info = item.item().and_downcast::<gio::FileInfo>().unwrap();
        let row = item.child().unwrap();
        let icon = row.first_child().and_downcast::<gtk::Image>().unwrap();
        set_file_icon(&icon, &info);
        thumbs.bind(&icon, &info);
        let names = icon.next_sibling().unwrap();
        names
            .first_child()
            .and_downcast::<gtk::Label>()
            .unwrap()
            .set_text(&info.display_name());
        let parent = file(&info)
            .parent()
            .and_then(|p| p.basename())
            .unwrap_or_default();
        let date = info
            .modification_date_time()
            .and_then(|d| d.to_local().ok())
            .and_then(|d| d.format("%d %b %Y  %H:%M").ok())
            .unwrap_or_default();
        names
            .last_child()
            .and_downcast::<gtk::Label>()
            .unwrap()
            .set_text(&format!("{}  ·  {}", parent.display(), date));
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
    selection: gtk::SelectionModel,
    filter: gtk::CustomFilter,
    sorter: gtk::CustomSorter,
    view: gtk::MenuButton,
    kind: Cell<view::Kind>,
    sort: Cell<view::Sort>,
    current: RefCell<Option<PathBuf>>,
    sources: Vec<PathBuf>,
    places: RefCell<Vec<(gtk::Button, Option<PathBuf>)>>,
    heading: gtk::Label,
    status: gtk::Label,
    search: gtk::SearchEntry,
    up: gtk::Button,
    prev: gtk::Button,
    next: gtk::Button,
    create: gtk::Button,
    past: RefCell<Vec<Option<PathBuf>>>,
    future: RefCell<Vec<Option<PathBuf>>>,
    accept: gtk::Button,
    active: gtk::DropDown,
    filters: Vec<gtk::FileFilter>,
    hidden: Cell<bool>,
    prefs: Cell<Settings>,
    preview: gtk::Button,
    share: gtk::Button,
    query: RefCell<String>,
    copy: bool,
    finish: RefCell<Option<Finish>>,
}

impl Browser {
    fn back(&self) {
        self.pasting.set(false);
        if let Some(task) = self.reading.take() {
            task.abort();
        }
        if let Some(page) = self.pages.child_by_name("detail") {
            self.pages.set_visible_child_name("files");
            self.pages.remove(&page);
            self.list.grab_focus();
            for (button, target) in self.places.borrow().iter() {
                if *target == *self.current.borrow() {
                    button.add_css_class("active");
                }
            }
        }
    }

    fn detail(self: &Rc<Self>, title: &str, content: &impl IsA<gtk::Widget>) -> gtk::Box {
        self.back();
        for (button, _) in self.places.borrow().iter() {
            button.remove_css_class("active");
        }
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
            && self
                .dirs
                .iter::<gtk::DirectoryList>()
                .flatten()
                .all(|d| !d.is_loading())
        {
            self.initial_scroll.set(false);
            if self.selection.n_items() > 0
                && self.selection.selection().is_empty()
                && self.search.text().is_empty()
            {
                self.list.scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
            }
        }
    }

    fn navigate(self: &Rc<Self>, path: Option<PathBuf>) {
        let same = self.pages.child_by_name("detail").is_some() && *self.current.borrow() == path;
        self.back();
        if same {
            return;
        }
        if *self.current.borrow() != path {
            self.past.borrow_mut().push(self.current.borrow().clone());
            self.future.borrow_mut().clear();
        }
        self.load(path);
    }

    fn load(self: &Rc<Self>, path: Option<PathBuf>) {
        self.prev.set_sensitive(!self.past.borrow().is_empty());
        self.next.set_sensitive(!self.future.borrow().is_empty());
        self.create.set_visible(path.is_some());
        self.up.set_visible(path.is_some());
        self.up
            .set_sensitive(path.as_ref().and_then(|p| p.parent()).is_some());
        self.heading.set_text(
            &path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or("Recent".into()),
        );
        for (button, target) in self.places.borrow().iter() {
            if *target == path {
                button.add_css_class("active")
            } else {
                button.remove_css_class("active")
            }
        }
        self.initial_scroll.set(false);
        self.dirs.remove_all();
        self.current.replace(path.clone());
        self.query.borrow_mut().clear();
        self.search.set_text("");
        self.filter.changed(gtk::FilterChange::Different);
        self.sorter.changed(gtk::SorterChange::Different);
        let paths = path
            .map(|p| vec![p])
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
        self.initial_scroll.set(true);
        self.refresh();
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
        self.share
            .set_sensitive(selected.len() == 1 && folders == 0);
        self.preview
            .set_sensitive(selected.len() == 1 && folders == 0);
        self.accept
            .set_sensitive(!selected.is_empty() && (folders == 0 || selected.len() == 1));
        let text = match selected.len() {
            0 if count == 0 => {
                let dirs = self
                    .dirs
                    .iter::<gtk::DirectoryList>()
                    .flatten()
                    .collect::<Vec<_>>();
                if dirs.iter().any(|d| d.is_loading()) {
                    "Loading…".into()
                } else if let Some(e) = dirs.iter().find_map(|d| d.error()) {
                    e.message().to_string()
                } else {
                    "No matching files".into()
                }
            }
            0 => format!("{count} items"),
            1 => selected[0].display_name().to_string(),
            _ if folders > 0 => "Choose files or open one folder".into(),
            n => format!("{n} selected"),
        };
        self.status.set_text(&text);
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
        row.append(&gtk::Label::new(Some(name)));
        button.set_child(Some(&row));
        self.places
            .borrow_mut()
            .push((button.clone(), path.clone()));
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
    let rail = gtk::Box::new(Vertical, 3);
    rail.add_css_class("rail");
    rail.set_width_request(176);
    root.append(&rail);
    rail.append(&label("Grabbler", "brand"));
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
    let prev = gtk::Button::from_icon_name("go-previous-symbolic");
    let next = gtk::Button::from_icon_name("go-next-symbolic");
    prev.set_tooltip_text(Some("Back (Alt+Left)"));
    next.set_tooltip_text(Some("Forward (Alt+Right)"));
    let history = gtk::Box::new(Horizontal, 0);
    history.add_css_class("linked");
    history.append(&prev);
    history.append(&next);
    nav.append(&history);
    let up = gtk::Button::from_icon_name("go-up-symbolic");
    up.set_tooltip_text(Some("Parent folder (Alt+Up)"));
    nav.append(&up);
    let heading = label("", "heading");
    heading.set_ellipsize(gtk::pango::EllipsizeMode::Start);
    heading.set_hexpand(true);
    nav.append(&heading);
    let search = gtk::SearchEntry::new();
    search.set_placeholder_text(Some("Search"));
    search.set_tooltip_text(Some("Search within this view (Ctrl+F)"));
    search.set_width_chars(6);
    search.set_max_width_chars(15);
    nav.append(&search);
    let view = gtk::MenuButton::builder()
        .icon_name("view-sort-ascending-symbolic")
        .tooltip_text("Sort and filter (Ctrl+Shift+F)")
        .build();
    nav.append(&view);
    let create = gtk::Button::from_icon_name("folder-new-symbolic");
    create.set_tooltip_text(Some("New folder (Ctrl+Shift+N)"));
    nav.append(&create);
    let peek = gtk::Button::from_icon_name("view-reveal-symbolic");
    peek.set_tooltip_text(Some("Preview selection (Space)"));
    nav.append(&peek);
    let config = gtk::Button::from_icon_name("emblem-system-symbolic");
    config.set_tooltip_text(Some("Settings (Ctrl+,)"));
    nav.append(&config);

    // GIO enumerates each location asynchronously. ListView recycles visible rows.
    let dirs = gio::ListStore::new::<gtk::DirectoryList>();
    let merged = gtk::FlattenListModel::new(Some(dirs.clone()));
    let filter = gtk::CustomFilter::new(|_| true);
    let filtered = gtk::FilterListModel::new(Some(merged), Some(filter.clone()));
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
    thumbs.attach(&scroll, prefs.thumbnails);
    panel.append(&scroll);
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
    let share = gtk::Button::with_label("Share copy…");
    share.set_tooltip_text(Some("Prepare a temporary copy (Ctrl+Shift+S)"));
    footer.append(&share);
    let cancel = gtk::Button::with_label(if req.copy { "Close" } else { "Cancel" });
    footer.append(&cancel);
    let accept = gtk::Button::with_mnemonic(&req.accept);
    accept.set_css_classes(&["suggested-action", "confirm"]);
    footer.append(&accept);

    let home = glib::home_dir();
    let special =
        |d: Dir, fallback: &str| glib::user_special_dir(d).unwrap_or_else(|| home.join(fallback));
    let downloads = special(Dir::Downloads, "Downloads");
    let pictures = special(Dir::Pictures, "Pictures");
    let videos = special(Dir::Videos, "Videos");
    let shots = pictures.join("Screenshots");
    let mut sources = vec![
        downloads.clone(),
        pictures.clone(),
        shots.clone(),
        videos.clone(),
    ];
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
        selection,
        filter,
        sorter,
        view,
        kind: Default::default(),
        sort: Default::default(),
        current: RefCell::new(None),
        sources,
        places: Default::default(),
        heading,
        status,
        search,
        up,
        prev,
        next,
        create,
        past: Default::default(),
        future: Default::default(),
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
        &rail,
        "Recent",
        "document-open-recent-symbolic",
        "lavender",
        None,
    );
    rail.append(&label("PLACES", "group"));
    for (name, icon, color, path) in [
        ("Home", "user-home-symbolic", "mint", home.clone()),
        (
            "Downloads",
            "folder-download-symbolic",
            "blue",
            downloads.clone(),
        ),
        (
            "Documents",
            "folder-documents-symbolic",
            "orange",
            special(Dir::Documents, "Documents"),
        ),
        ("Pictures", "folder-pictures-symbolic", "pink", pictures),
        ("Screenshots", "camera-photo-symbolic", "lavender", shots),
        ("Videos", "folder-videos-symbolic", "green", videos),
    ] {
        if path.is_dir() {
            b.place(&rail, name, icon, color, Some(path));
        }
    }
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
    hidden.set_valign(gtk::Align::End);
    hidden.set_vexpand(true);
    hidden.set_margin_start(8);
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
    b.share.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_| {
            if let [info] = b.selected().as_slice()
                && info.file_type() == gio::FileType::Regular
            {
                let page = b.share_page(&win, crate::share::Source::File(info));
                b.detail("Share a copy", &page);
            }
        }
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
                preview::show(&win, info.clone(), b.prefs.get().size());
            }
        }
    ));
    hidden.connect_toggled(clone!(
        #[weak]
        b,
        move |button| {
            b.hidden.set(button.is_active());
            b.filter.changed(gtk::FilterChange::Different);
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
            b.sort
                .get()
                .compare(x, y, b.current.borrow().is_none())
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
        move |_| b.filter.changed(gtk::FilterChange::Different)
    ));
    b.search.connect_search_changed(clone!(
        #[weak]
        b,
        move |entry| {
            b.query.replace(entry.text().to_lowercase());
            b.filter.changed(gtk::FilterChange::Different);
        }
    ));
    b.search.connect_activate(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |entry| {
            b.query.replace(entry.text().to_lowercase());
            b.filter.changed(gtk::FilterChange::Different);
            if let Some(first) = b.selection.item(0).and_downcast() {
                b.choose(&win, vec![first]);
            }
        }
    ));
    b.up.connect_clicked(clone!(
        #[weak]
        b,
        move |_| {
            let parent = b
                .current
                .borrow()
                .as_ref()
                .and_then(|p| p.parent().map(PathBuf::from));
            if parent.is_some() {
                b.navigate(parent);
            }
        }
    ));
    list.connect_activate(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_, pos| {
            if let Some(item) = b.selection.item(pos).and_downcast() {
                b.choose(&win, vec![item]);
            }
        }
    ));
    b.accept.connect_clicked(clone!(
        #[weak]
        b,
        #[weak]
        win,
        move |_| b.choose(&win, b.selected())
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
            if !detail
                && alt
                && !ctrl
                && let Some(n) = key.to_unicode().and_then(|c| c.to_digit(10))
                && n <= 4
            {
                b.quick_filter(n as usize);
                return glib::Propagation::Stop;
            }
            if b.view.is_active() {
                return glib::Propagation::Proceed;
            }
            if ctrl
                && key == gdk::Key::v
                && b.prefs.get().paste
                && (!detail || b.pasting.get())
                && !gtk::prelude::GtkWindowExt::focus(&win).is_some_and(|w| w.is::<gtk::Editable>())
            {
                b.paste(&win);
                return glib::Propagation::Stop;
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
                gdk::Key::Left if alt => b.travel(false),
                gdk::Key::Right if alt => b.travel(true),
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
                gdk::Key::Up if mods.contains(gdk::ModifierType::ALT_MASK) => b.up.emit_clicked(),
                gdk::Key::Return if ctrl => b.choose(&win, b.selected()),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        }
    ));
    win.add_controller(keys);
    gtk::prelude::GtkWindowExt::set_focus(&win, Some(&list));
    b.load(req.folder.or_else(|| match prefs.start {
        2 if downloads.is_dir() => Some(downloads),
        1 | 2 => Some(home),
        _ => b.sources.is_empty().then_some(home),
    }));
    win.connect_close_request(move |_| {
        b.back();
        if let Some(done) = b.finish.take() {
            done(None);
        }
        glib::Propagation::Proceed
    });
    win
}
