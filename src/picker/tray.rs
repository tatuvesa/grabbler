use super::*;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

const TRAY_DRAG_PREFIX: &str = "grabbler-tray:";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Issue {
    Missing,
    Duplicate,
    Incompatible,
}

impl Issue {
    fn label(self) -> &'static str {
        match self {
            Self::Missing => "Missing",
            Self::Duplicate => "Duplicate",
            Self::Incompatible => "Incompatible",
        }
    }

    fn css(self) -> &'static str {
        match self {
            Self::Missing => "tray-error",
            Self::Duplicate | Self::Incompatible => "tray-warn",
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub mime: String,
    pub issue: Option<Issue>,
}

fn inspect_file(path: &Path) -> Option<(u64, String)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let (guess, _) = gio::content_type_guess(Some(name), None);
    Some((meta.len(), guess.to_string()))
}

fn matches_filter(filter: Option<&gtk::FileFilter>, path: &Path, mime: &str) -> bool {
    filter.is_none_or(|f| {
        let info = gio::FileInfo::new();
        info.set_file_type(gio::FileType::Regular);
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy();
        info.set_display_name(&name);
        info.set_content_type(mime);
        f.match_(&info)
    })
}

fn validate_entries(entries: &mut [Entry], accepts: impl Fn(&Path, &str) -> bool) {
    let mut seen = HashSet::new();
    for entry in entries.iter_mut() {
        let key = std::fs::canonicalize(&entry.path).unwrap_or_else(|_| entry.path.clone());
        let duplicate = !seen.insert(key);
        if let Some((size, mime)) = inspect_file(&entry.path) {
            entry.size = size;
            entry.mime = mime;
            entry.issue = if duplicate {
                Some(Issue::Duplicate)
            } else if !accepts(&entry.path, &entry.mime) {
                Some(Issue::Incompatible)
            } else {
                None
            };
        } else {
            entry.size = 0;
            entry.issue = Some(Issue::Missing);
        }
    }
}

pub(super) struct Tray {
    pub root: gtk::Box,
    header_label: gtk::Label,
    issue_button: gtk::Button,
    rows: gtk::Box,
    entries: RefCell<Vec<Entry>>,
    enabled: bool,
}

impl Tray {
    pub fn new(enabled: bool) -> Self {
        let root = gtk::Box::new(Vertical, 6);
        root.add_css_class("tray");
        root.set_visible(false);

        let head = gtk::Box::new(Horizontal, 8);
        head.add_css_class("tray-head");

        let drag_handle = gtk::Box::new(Horizontal, 6);
        drag_handle.set_hexpand(true);
        drag_handle.set_tooltip_text(Some("Drag to share all files in the tray"));
        let icon = gtk::Image::from_icon_name("view-list-symbolic");
        icon.add_css_class("secondary");
        let header_label = label("", "setting-name");
        header_label.set_hexpand(true);
        drag_handle.append(&icon);
        drag_handle.append(&header_label);
        head.append(&drag_handle);

        let issue_button = gtk::Button::with_label("Remove issues");
        issue_button.set_css_classes(&["flat", "tray-fix"]);
        issue_button.set_focus_on_click(false);
        issue_button.set_visible(false);
        head.append(&issue_button);

        let clear = gtk::Button::from_icon_name("edit-clear-all-symbolic");
        clear.set_css_classes(&["flat"]);
        clear.set_focus_on_click(false);
        clear.set_tooltip_text(Some("Clear tray"));
        head.append(&clear);

        root.append(&head);

        let rows = gtk::Box::new(Vertical, 2);
        let scroller = gtk::ScrolledWindow::builder()
            .child(&rows)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .max_content_height(118)
            .propagate_natural_height(true)
            .build();
        root.append(&scroller);

        Self {
            root,
            header_label,
            issue_button,
            rows,
            entries: Default::default(),
            enabled,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty()
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.entries.borrow().iter().any(|e| e.path == path)
    }

    pub fn valid_files(&self) -> Vec<gio::File> {
        self.entries
            .borrow()
            .iter()
            .filter(|e| e.issue.is_none())
            .map(|e| gio::File::for_path(&e.path))
            .collect()
    }

    pub fn issue_count(&self) -> usize {
        self.entries
            .borrow()
            .iter()
            .filter(|e| e.issue.is_some())
            .count()
    }

    pub fn entries_snapshot(&self) -> Vec<Entry> {
        self.entries.borrow().clone()
    }
}

impl Browser {
    pub(super) fn bind_tray(self: &Rc<Self>, drop_surface: &impl IsA<gtk::Widget>) {
        if !self.tray.enabled {
            return;
        }
        let head = self
            .tray
            .root
            .first_child()
            .and_downcast::<gtk::Box>()
            .unwrap();
        let drag_handle = head.first_child().unwrap();
        let drag = gtk::DragSource::new();
        drag.set_actions(gdk::DragAction::COPY);
        drag.connect_prepare(clone!(
            #[weak(rename_to=b)]
            self,
            #[upgrade_or]
            None,
            move |_, _, _| {
                let files = b.tray.valid_files();
                (!files.is_empty()).then(|| {
                    let list = gdk::FileList::from_array(&files);
                    gdk::ContentProvider::for_value(&list.to_value())
                })
            }
        ));
        drag_handle.add_controller(drag);

        self.tray.issue_button.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.tray_remove_issues()
        ));

        let clear = head.last_child().and_downcast::<gtk::Button>().unwrap();
        clear.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            move |_| b.tray_clear()
        ));

        // Accept files dropped from other applications or from the file list into the tray.
        for surface in [
            self.tray.root.upcast_ref::<gtk::Widget>(),
            drop_surface.as_ref(),
        ] {
            let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
            let is_tray = surface == self.tray.root.upcast_ref::<gtk::Widget>();
            drop.connect_enter(clone!(
                #[weak(rename_to=b)]
                self,
                #[upgrade_or]
                gdk::DragAction::empty(),
                move |_, _, _| {
                    if is_tray {
                        b.tray.root.add_css_class("drop-target");
                    }
                    gdk::DragAction::COPY
                }
            ));
            drop.connect_leave(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| b.tray.root.remove_css_class("drop-target")
            ));
            drop.connect_drop(clone!(
                #[weak(rename_to=b)]
                self,
                #[upgrade_or]
                false,
                move |_, value, _, _| {
                    b.tray.root.remove_css_class("drop-target");
                    let Ok(list) = value.get::<gdk::FileList>() else {
                        return false;
                    };
                    let paths: Vec<PathBuf> =
                        list.files().into_iter().filter_map(|f| f.path()).collect();
                    if paths.is_empty() {
                        return false;
                    }
                    b.tray_add(paths, true);
                    true
                }
            ));
            surface.add_controller(drop);
        }
    }

    pub(super) fn tray_add(self: &Rc<Self>, paths: Vec<PathBuf>, allow_duplicates: bool) {
        if !self.tray.enabled {
            return;
        }
        let mut added = 0usize;
        let mut skipped = 0usize;
        {
            let mut entries = self.tray.entries.borrow_mut();
            for path in paths {
                if !allow_duplicates && entries.iter().any(|e| e.path == path) {
                    skipped += 1;
                    continue;
                }
                entries.push(Entry {
                    path,
                    size: 0,
                    mime: String::new(),
                    issue: None,
                });
                added += 1;
            }
        }
        self.rebuild_tray();
        if added > 0 {
            let note = if added == 1 {
                "Added 1 file to tray".to_owned()
            } else {
                format!("Added {added} files to tray")
            };
            self.notice.replace(Some(note));
            self.refresh();
        } else if skipped > 0 {
            self.status.set_text("Already in tray");
        }
    }

    pub(super) fn tray_add_selected(self: &Rc<Self>) {
        let paths: Vec<PathBuf> = self
            .selected()
            .into_iter()
            .filter(|i| i.file_type() == gio::FileType::Regular)
            .filter_map(|i| file(&i).path())
            .collect();
        if !paths.is_empty() {
            self.tray_add(paths, false);
        }
    }

    pub(super) fn tray_remove_path(self: &Rc<Self>, path: &Path) {
        self.tray.entries.borrow_mut().retain(|e| e.path != path);
        self.rebuild_tray();
        self.refresh();
    }

    fn tray_remove_at(self: &Rc<Self>, index: usize) {
        let mut entries = self.tray.entries.borrow_mut();
        if index < entries.len() {
            entries.remove(index);
        }
        drop(entries);
        self.rebuild_tray();
        self.refresh();
    }

    fn tray_move(self: &Rc<Self>, from: usize, to: usize) {
        let mut entries = self.tray.entries.borrow_mut();
        if from >= entries.len() || to >= entries.len() || from == to {
            return;
        }
        let item = entries.remove(from);
        entries.insert(to, item);
        drop(entries);
        self.rebuild_tray();
    }

    fn tray_remove_issues(self: &Rc<Self>) {
        self.tray.entries.borrow_mut().retain(|e| e.issue.is_none());
        self.rebuild_tray();
        self.refresh();
    }

    pub(super) fn tray_clear(self: &Rc<Self>) {
        self.tray.entries.borrow_mut().clear();
        self.rebuild_tray();
        self.refresh();
    }

    pub(super) fn rebuild_tray(self: &Rc<Self>) {
        if !self.tray.enabled {
            return;
        }
        let filter = self.filters.get(self.active.selected() as usize);
        {
            let mut entries = self.tray.entries.borrow_mut();
            validate_entries(&mut entries, |path, mime| {
                matches_filter(filter, path, mime)
            });
        }
        let rows = &self.tray.rows;
        while let Some(child) = rows.first_child() {
            rows.remove(&child);
        }
        let entries = self.tray.entries.borrow().clone();
        let empty = entries.is_empty();
        self.tray.root.set_visible(!empty);
        if empty {
            return;
        }
        let total = entries.len();
        let total_size: u64 = entries
            .iter()
            .filter(|e| e.issue.is_none())
            .map(|e| e.size)
            .sum();
        let issues = entries.iter().filter(|e| e.issue.is_some()).count();
        self.tray.header_label.set_text(&format!(
            "Selection tray  ·  {total} {}  ·  {}",
            if total == 1 { "file" } else { "files" },
            glib::format_size(total_size)
        ));
        self.tray.issue_button.set_visible(issues > 0);
        if issues > 0 {
            self.tray.issue_button.set_label(&format!(
                "Remove {issues} {}",
                if issues == 1 { "issue" } else { "issues" }
            ));
        }

        for (index, entry) in entries.into_iter().enumerate() {
            let line = gtk::Box::new(Horizontal, 8);
            line.add_css_class("tray-row");
            if let Some(issue) = entry.issue {
                line.add_css_class(issue.css());
            }
            let name = entry
                .path
                .file_name()
                .unwrap_or(entry.path.as_os_str())
                .to_string_lossy();
            let title = label(&name, "");
            title.set_hexpand(true);
            title.set_tooltip_text(Some(&entry.path.display().to_string()));
            line.append(&title);

            if let Some(issue) = entry.issue {
                let badge = gtk::Label::builder()
                    .label(issue.label())
                    .css_classes(["tray-badge", issue.css()])
                    .build();
                line.append(&badge);
            } else {
                let parent = entry
                    .path
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let meta = if parent.is_empty() {
                    glib::format_size(entry.size).to_string()
                } else {
                    format!("{parent}  ·  {}", glib::format_size(entry.size))
                };
                line.append(&label(&meta, "secondary"));
            }

            if index > 0 {
                let up = gtk::Button::from_icon_name("go-up-symbolic");
                up.set_css_classes(&["flat", "tray-btn"]);
                up.set_focus_on_click(false);
                up.set_tooltip_text(Some("Move up"));
                up.connect_clicked(clone!(
                    #[weak(rename_to=b)]
                    self,
                    move |_| b.tray_move(index, index - 1)
                ));
                line.append(&up);
            }
            if index + 1 < total {
                let down = gtk::Button::from_icon_name("go-down-symbolic");
                down.set_css_classes(&["flat", "tray-btn"]);
                down.set_focus_on_click(false);
                down.set_tooltip_text(Some("Move down"));
                down.connect_clicked(clone!(
                    #[weak(rename_to=b)]
                    self,
                    move |_| b.tray_move(index, index + 1)
                ));
                line.append(&down);
            }

            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.set_css_classes(&["flat", "tray-btn"]);
            remove.set_focus_on_click(false);
            remove.set_tooltip_text(Some("Remove from tray"));
            remove.connect_clicked(clone!(
                #[weak(rename_to=b)]
                self,
                move |_| b.tray_remove_at(index)
            ));
            line.append(&remove);

            // Drag-and-drop reorder within the tray.
            let drag = gtk::DragSource::new();
            drag.set_actions(gdk::DragAction::MOVE);
            drag.connect_prepare(move |_, _, _| {
                let payload = format!("{TRAY_DRAG_PREFIX}{index}");
                Some(gdk::ContentProvider::for_value(&payload.to_value()))
            });
            line.add_controller(drag);

            let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::MOVE);
            drop.connect_enter(clone!(
                #[weak]
                line,
                #[upgrade_or]
                gdk::DragAction::empty(),
                move |_, _, _| {
                    line.add_css_class("drop-target");
                    gdk::DragAction::MOVE
                }
            ));
            drop.connect_leave(clone!(
                #[weak]
                line,
                move |_| line.remove_css_class("drop-target")
            ));
            drop.connect_drop(clone!(
                #[weak(rename_to=b)]
                self,
                #[weak]
                line,
                #[upgrade_or]
                false,
                move |_, value, _, _| {
                    line.remove_css_class("drop-target");
                    let Ok(payload) = value.get::<String>() else {
                        return false;
                    };
                    let Some(from) = payload
                        .strip_prefix(TRAY_DRAG_PREFIX)
                        .and_then(|s| s.parse::<usize>().ok())
                    else {
                        return false;
                    };
                    if from != index {
                        b.tray_move(from, index);
                    }
                    true
                }
            ));
            line.add_controller(drop);

            rows.append(&line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_validation_flags_missing_duplicate_and_incompatible_files() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("alpha.txt");
        let b = dir.path().join("photo.png");
        let missing = dir.path().join("gone.txt");
        std::fs::write(&a, b"hello").unwrap();
        std::fs::write(&b, b"png").unwrap();

        let mut entries = vec![
            Entry {
                path: a.clone(),
                size: 0,
                mime: String::new(),
                issue: None,
            },
            Entry {
                path: a.clone(),
                size: 0,
                mime: String::new(),
                issue: None,
            },
            Entry {
                path: b,
                size: 0,
                mime: String::new(),
                issue: None,
            },
            Entry {
                path: missing,
                size: 0,
                mime: String::new(),
                issue: None,
            },
        ];
        validate_entries(&mut entries, |path, _| {
            path.extension().and_then(|e| e.to_str()) == Some("txt")
        });
        assert_eq!(entries[0].issue, None);
        assert_eq!(entries[0].size, 5);
        assert_eq!(entries[1].issue, Some(Issue::Duplicate));
        assert_eq!(entries[2].issue, Some(Issue::Incompatible));
        assert_eq!(entries[3].issue, Some(Issue::Missing));
    }
}
