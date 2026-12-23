use super::*;
use std::{
    collections::{HashSet, VecDeque},
    path::Path,
};

const HISTORY_LIMIT: usize = 48;

struct Visit {
    path: Option<PathBuf>,
    query: String,
    selection: HashSet<PathBuf>,
    focused: Option<PathBuf>,
    search_focus: bool,
    offset: f64,
}

pub(super) struct Navigation {
    pub crumbs: gtk::Box,
    pub tools: gtk::Box,
    pub entry: gtk::Entry,
    past: RefCell<VecDeque<Visit>>,
    future: RefCell<VecDeque<Visit>>,
    pending: RefCell<Option<Visit>>,
    rows: RefCell<Vec<glib::WeakRef<gtk::ListItem>>>,
    scroll: RefCell<Option<gtk::TickCallbackId>>,
    from_search: Cell<bool>,
    generation: Cell<u64>,
    matches: RefCell<VecDeque<PathBuf>>,
}

impl Navigation {
    pub fn new() -> Self {
        let crumbs = gtk::Box::new(Horizontal, 0);
        crumbs.set_hexpand(true);
        crumbs.add_css_class("crumbs");
        let entry = gtk::Entry::builder()
            .visible(false)
            .hexpand(true)
            .width_chars(8)
            .placeholder_text("Folder path or file URI")
            .primary_icon_name("folder-symbolic")
            .secondary_icon_name("window-close-symbolic")
            .secondary_icon_tooltip_text("Cancel (Escape)")
            .build();
        entry.update_property(&[gtk::accessible::Property::Label("Location")]);
        Self {
            crumbs,
            tools: gtk::Box::new(Horizontal, 5),
            entry,
            past: Default::default(),
            future: Default::default(),
            pending: Default::default(),
            rows: Default::default(),
            scroll: Default::default(),
            from_search: Cell::new(false),
            generation: Cell::new(0),
            matches: Default::default(),
        }
    }
}

impl Browser {
    // Only keep weak references to GTK's recycled rows, never a directory model.
    pub(super) fn track_rows(self: &Rc<Self>, factory: &gtk::SignalListItemFactory) {
        factory.connect_setup(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, item| {
                let item = item.downcast_ref::<gtk::ListItem>().unwrap();
                b.nav.rows.borrow_mut().push(item.downgrade());
            }
        ));
        factory.connect_teardown(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, item| {
                b.nav
                    .rows
                    .borrow_mut()
                    .retain(|r| r.upgrade().is_some_and(|i| i != *item));
            }
        ));
    }

    fn search_focused(&self) -> bool {
        self.search.focus_child().is_some() || self.search.has_focus()
    }

    fn snapshot(&self) -> Visit {
        if let Some(visit) = self.nav.pending.take() {
            return visit;
        }
        let focused = self.list.focus_child().and_then(|row| {
            self.nav
                .rows
                .borrow()
                .iter()
                .filter_map(|r| r.upgrade())
                .find(|i| i.child().is_some_and(|child| child.is_ancestor(&row)))?
                .item()
                .and_downcast::<gio::FileInfo>()
                .and_then(|i| file(&i).path())
        });
        Visit {
            path: self.current.borrow().clone(),
            query: self.search.text().to_string(),
            selection: self
                .selected()
                .iter()
                .filter_map(|i| file(i).path())
                .collect(),
            focused,
            search_focus: self.search_focused(),
            offset: self.list.vadjustment().map_or(0., |adj| adj.value()),
        }
    }

    pub(super) fn navigate(self: &Rc<Self>, path: Option<PathBuf>) {
        self.cancel_location();
        self.notice.take();
        let same = *self.current.borrow() == path;
        self.back();
        if same {
            self.list.grab_focus();
            return;
        }
        let visit = self.snapshot();
        let mut past = self.nav.past.borrow_mut();
        if past.len() == HISTORY_LIMIT {
            past.pop_front();
        }
        past.push_back(visit);
        drop(past);
        self.nav.future.borrow_mut().clear();
        self.load(path);
        self.list.grab_focus();
    }

    pub(super) fn travel(self: &Rc<Self>, forward: bool) {
        self.cancel_location();
        self.notice.take();
        let (from, to) = if forward {
            (&self.nav.future, &self.nav.past)
        } else {
            (&self.nav.past, &self.nav.future)
        };
        let mut skipped = false;
        let visit = loop {
            let Some(candidate) = from.borrow_mut().pop_back() else {
                if skipped {
                    self.status
                        .set_text("Previous folder is no longer available");
                    self.prev.set_sensitive(!self.nav.past.borrow().is_empty());
                    self.next
                        .set_sensitive(!self.nav.future.borrow().is_empty());
                }
                return;
            };
            if candidate.path.as_ref().is_none_or(|p| p.is_dir()) {
                break candidate;
            }
            skipped = true;
        };
        to.borrow_mut().push_back(self.snapshot());
        let path = visit.path.clone();
        self.nav.pending.replace(Some(visit));
        self.load(path);
    }

    pub(super) fn visible_rows(&self) -> Vec<gtk::ListItem> {
        self.nav
            .rows
            .borrow()
            .iter()
            .filter_map(|r| r.upgrade())
            .collect()
    }

    pub(super) fn restore_query(self: &Rc<Self>) {
        let pending = self.nav.pending.borrow();
        let query = pending.as_ref().map_or("", |v| v.query.as_str());
        self.query.replace(search::Query::parse(query));
        self.search.set_text(query);
        self.refresh_chips();
    }

    pub(super) fn restore_view(&self) {
        if WidgetExt::is_visible(&self.nav.entry)
            || self.pages.visible_child_name().as_deref() != Some("files")
        {
            self.nav.pending.take();
            return;
        }
        let Some(visit) = self.nav.pending.take() else {
            if self.selection.n_items() > 0
                && self.selection.selection().is_empty()
                && self.search.text().is_empty()
            {
                self.list.scroll_to(0, gtk::ListScrollFlags::FOCUS, None);
            }
            return;
        };
        if !self.selection.selection().is_empty() || self.search.text() != visit.query {
            return;
        }
        let selected = gtk::Bitset::new_empty();
        let mut focus = None;
        for pos in 0..self.selection.n_items() {
            if selected.size() == visit.selection.len() as u64
                && (visit.focused.is_none() || focus.is_some())
            {
                break;
            }
            let Some(info) = self.selection.item(pos).and_downcast::<gio::FileInfo>() else {
                continue;
            };
            let Some(path) = file(&info).path() else {
                continue;
            };
            if visit.selection.contains(&path) {
                selected.add(pos);
            }
            if Some(&path) == visit.focused.as_ref() {
                focus = Some(pos);
            }
        }
        if !selected.is_empty() {
            self.selection.set_selection(&selected, &selected);
            focus.get_or_insert(selected.minimum());
        }
        if visit.search_focus {
            self.search.grab_focus();
            self.search.set_position(-1);
        } else if let Some(pos) = focus {
            self.list.scroll_to(pos, gtk::ListScrollFlags::FOCUS, None);
        } else {
            self.list.grab_focus();
        }
        // Wait for the list to lay out the newly sorted rows before setting the offset.
        let laid_out = Cell::new(false);
        let id = self.list.add_tick_callback(move |list, _| {
            if !laid_out.replace(true) {
                return glib::ControlFlow::Continue;
            }
            if let Some(adj) = list.vadjustment() {
                adj.set_value(visit.offset);
            }
            glib::ControlFlow::Break
        });
        self.nav.scroll.replace(Some(id));
    }

    pub(super) fn bind_navigation(self: &Rc<Self>, win: &gtk::Window) {
        for (button, forward) in [(8, false), (9, true)] {
            let click = gtk::GestureClick::new();
            click.set_button(button);
            click.set_propagation_phase(gtk::PropagationPhase::Capture);
            click.connect_pressed(clone!(
                #[weak(rename_to=b)]
                self,
                move |gesture, _, _, _| {
                    if b.pages.visible_child_name().as_deref() == Some("files") {
                        gesture.set_state(gtk::EventSequenceState::Claimed);
                        b.travel(forward);
                    }
                }
            ));
            win.add_controller(click);
        }
        let entry = &self.nav.entry;
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| {
                if WidgetExt::is_visible(&b.nav.entry) {
                    b.hide_location();
                }
            }
        ));
        entry.add_controller(focus);
        entry.connect_icon_release(clone!(
            #[weak(rename_to=b)]
            self,
            move |_, pos| {
                if pos == gtk::EntryIconPosition::Secondary {
                    b.cancel_location();
                }
            }
        ));
        entry.connect_changed(clone!(
            #[weak(rename_to=b)]
            self,
            move |entry| {
                b.nav.generation.set(b.nav.generation.get() + 1);
                b.nav.matches.borrow_mut().clear();
                entry.remove_css_class("error");
                b.status.set_text("Tab to complete · Enter to open");
            }
        ));
        entry.connect_activate(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.resolve(false)
        ));
    }

    pub(super) fn update_path(self: &Rc<Self>, path: Option<&Path>) {
        if let Some(id) = self.nav.scroll.take() {
            id.remove();
        }
        self.prev.set_sensitive(!self.nav.past.borrow().is_empty());
        self.next
            .set_sensitive(!self.nav.future.borrow().is_empty());
        self.create.set_visible(path.is_some());
        self.search
            .set_max_width_chars(if path.is_some() { 10 } else { 15 });
        let bar = &self.nav.crumbs;
        while let Some(child) = bar.first_child() {
            bar.remove(&child);
        }
        if let Some(parent) = path.and_then(Path::parent) {
            if let Some(ancestor) = parent.parent() {
                let more = gtk::MenuButton::builder()
                    .icon_name("view-more-symbolic")
                    .css_classes(["flat"])
                    .tooltip_text("Parent folders")
                    .build();
                let ancestor = ancestor.to_owned();
                more.set_create_popup_func(clone!(
                    #[weak(rename_to=b)]
                    self,
                    move |button| {
                        if button.popover().is_some() {
                            return;
                        }
                        let items = gtk::Box::new(Vertical, 2);
                        for path in ancestor.ancestors() {
                            items.append(&b.crumb(Some(path), false));
                        }
                        let scroller = gtk::ScrolledWindow::builder()
                            .child(&items)
                            .hscrollbar_policy(gtk::PolicyType::Never)
                            .max_content_height(320)
                            .propagate_natural_height(true)
                            .width_request(220)
                            .build();
                        button.set_popover(Some(&gtk::Popover::builder().child(&scroller).build()));
                    }
                ));
                bar.append(&more);
            }
            let parent_button = self.crumb(Some(parent), false);
            if parent == glib::home_dir() {
                parent_button.set_icon_name("user-home-symbolic");
            }
            parent_button.set_tooltip_text(Some(&format!("{} (Alt+Up)", parent.display())));
            bar.append(&parent_button);
            let separator = gtk::Image::from_icon_name("go-next-symbolic");
            separator.add_css_class("separator");
            bar.append(&separator);
        }
        bar.append(&self.crumb(path, true));
    }

    fn crumb(self: &Rc<Self>, path: Option<&Path>, current: bool) -> gtk::Button {
        let title = path
            .map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy())
            .unwrap_or_else(|| "Recent".into());
        let text = label(&title, if current { "current" } else { "" });
        text.set_max_width_chars(24);
        let button = gtk::Button::builder()
            .child(&text)
            .css_classes(["flat"])
            .focus_on_click(false)
            .build();
        let full = path.map(|p| p.display().to_string()).unwrap_or_default();
        if current {
            button.set_tooltip_text(Some(format!("{full}\nEdit location (Ctrl+L)").trim()));
            button.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| b.edit_location()
            ));
        } else {
            button.set_tooltip_text(Some(&full));
            let dest = path.map(Path::to_owned);
            button.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| b.navigate(dest.clone())
            ));
        }
        button
    }

    pub(super) fn edit_location(&self) {
        self.nav.from_search.set(self.search_focused());
        self.nav.crumbs.set_visible(false);
        self.nav.tools.set_visible(false);
        let entry = &self.nav.entry;
        let path = self.current.borrow();
        let text = path.as_deref().map_or_else(|| "~/".into(), display_path);
        entry.set_text(&text);
        entry.set_visible(true);
        entry.grab_focus();
        entry.select_region(0, -1);
        self.status.set_text("Tab to complete · Enter to open");
    }

    fn hide_location(&self) {
        self.nav.generation.set(self.nav.generation.get() + 1);
        self.nav.matches.borrow_mut().clear();
        self.nav.entry.set_visible(false);
        self.nav.entry.remove_css_class("error");
        self.nav.crumbs.set_visible(true);
        self.nav.tools.set_visible(true);
        self.refresh();
    }

    pub(super) fn cancel_location(&self) {
        if !WidgetExt::is_visible(&self.nav.entry) {
            return;
        }
        self.hide_location();
        if self.nav.from_search.get() {
            self.search.grab_focus();
        } else {
            self.list.grab_focus();
        }
    }

    pub(super) fn location_key(
        self: &Rc<Self>,
        key: gdk::Key,
        mods: gdk::ModifierType,
    ) -> glib::Propagation {
        match key {
            gdk::Key::Escape => self.cancel_location(),
            gdk::Key::l if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                self.nav.entry.select_region(0, -1)
            }
            gdk::Key::Tab => self.resolve(true),
            gdk::Key::Return | gdk::Key::KP_Enter => self.resolve(false),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn complete(&self, mut matches: VecDeque<PathBuf>) {
        let Some(path) = matches.pop_front() else {
            self.status.set_text("No matching folders");
            return;
        };
        let entry = &self.nav.entry;
        entry.set_text(&display_path(&path));
        entry.set_position(-1);
        if !matches.is_empty() {
            matches.push_back(path);
            self.status
                .set_text(&format!("{} folders · Tab for next", matches.len()));
            self.nav.matches.replace(matches);
        }
    }

    fn resolve(self: &Rc<Self>, completing: bool) {
        let entry = &self.nav.entry;
        if completing && !self.nav.matches.borrow().is_empty() {
            self.complete(self.nav.matches.take());
            return;
        }
        let text = entry.text().to_string();
        if completing && !text.starts_with(['/', '~']) && !text.starts_with("file:") {
            let prefix = text.to_lowercase();
            let mounts = gio::VolumeMonitor::get()
                .mounts()
                .into_iter()
                .filter(|m| !m.is_shadowed() && m.name().to_lowercase().starts_with(&prefix))
                .filter_map(|m| m.root().path())
                .take(64)
                .collect();
            self.complete(mounts);
            return;
        }
        let Some(path) = parse(&text) else {
            entry.add_css_class("error");
            self.status.set_text("Use /, ~/ or a local file URI");
            return;
        };
        let generation = self.nav.generation.get() + 1;
        self.nav.generation.set(generation);
        let weak = Rc::downgrade(self);
        let hidden = self.hidden.get();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                if completing {
                    return completions(&path, text.ends_with('/') || text == "~", hidden);
                }
                let folder = path.canonicalize().map_err(|_| "Folder unavailable")?;
                std::fs::read_dir(&folder).map_err(|_| "Cannot open this folder")?;
                Ok(VecDeque::from([folder]))
            })
            .await;
            let Some(b) = weak.upgrade() else { return };
            if b.nav.generation.get() != generation {
                return;
            }
            match result.unwrap_or(Err("Location unavailable")) {
                Ok(paths) if completing => b.complete(paths),
                Ok(mut paths) => b.navigate(paths.pop_front()),
                Err(msg) => {
                    b.nav.entry.add_css_class("error");
                    b.status.set_text(msg);
                }
            }
        });
    }
}

fn display_path(path: &Path) -> String {
    let mut name = path
        .to_str()
        .map(str::to_owned)
        .unwrap_or_else(|| gio::File::for_path(path).uri().to_string());
    if !name.ends_with('/') {
        name.push('/');
    }
    name
}

fn parse(text: &str) -> Option<PathBuf> {
    if text == "~" {
        return Some(glib::home_dir());
    }
    if let Some(relative) = text.strip_prefix("~/") {
        return Some(glib::home_dir().join(relative.trim_start_matches('/')));
    }
    if text.starts_with("file:") {
        let (path, host) = glib::filename_from_uri(text).ok()?;
        return host
            .is_none_or(|h| h.eq_ignore_ascii_case("localhost"))
            .then_some(path);
    }
    let path = PathBuf::from(text);
    path.is_absolute().then_some(path)
}

fn completions(
    path: &Path,
    children: bool,
    hidden: bool,
) -> Result<VecDeque<PathBuf>, &'static str> {
    let (parent, prefix) = if children {
        (path, "")
    } else {
        (
            path.parent().ok_or("Missing parent folder")?,
            path.file_name().and_then(|s| s.to_str()).unwrap_or(""),
        )
    };
    let entries = std::fs::read_dir(parent).map_err(|_| "Cannot read this folder")?;
    let mut matches = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with(prefix)
            || (!hidden && !prefix.starts_with('.') && name.starts_with('.'))
        {
            continue;
        }
        if entry
            .file_type()
            .is_ok_and(|t| t.is_dir() || (t.is_symlink() && entry.path().is_dir()))
        {
            matches.push(entry.path());
            if matches.len() > 64 {
                return Err("Too many matches · Type more");
            }
        }
    }
    matches.sort();
    Ok(matches.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_local_locations_are_accepted() {
        assert_eq!(
            parse("~/Work files"),
            Some(glib::home_dir().join("Work files"))
        );
        assert_eq!(parse("/"), Some(PathBuf::from("/")));
        assert_eq!(
            parse("file:///tmp/Work%20files"),
            Some(PathBuf::from("/tmp/Work files"))
        );
        assert_eq!(parse("file://localhost/tmp"), Some(PathBuf::from("/tmp")));
        for bad in [
            "",
            "relative",
            "~someone",
            "file://elsewhere/tmp",
            "https://example.org",
        ] {
            assert!(parse(bad).is_none());
        }
    }

    #[test]
    fn completion_only_lists_matching_directories() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        for name in ["Alpha", "Alpine", ".private", "Space here"] {
            fs::create_dir(base.join(name)).unwrap();
        }
        fs::write(base.join("Album"), b"").unwrap();
        assert_eq!(
            completions(&base.join("Al"), false, false).unwrap(),
            [base.join("Alpha"), base.join("Alpine")]
        );
        assert_eq!(completions(base, true, false).unwrap().len(), 3);
        assert_eq!(completions(base, true, true).unwrap().len(), 4);
        assert_eq!(
            completions(&base.join(".p"), false, false).unwrap().len(),
            1
        );
        assert!(completions(&base.join("Album"), true, true).is_err());
    }
}
