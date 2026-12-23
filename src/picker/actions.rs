use super::*;
use rustix::fs::{CWD, RenameFlags, renameat_with};
use std::path::Path;

fn change_name(folder: &Path, original: Option<&Path>, name: &str) -> std::io::Result<()> {
    if Path::new(name).file_name() != Some(name.as_ref()) || name.trim().is_empty() {
        return Err(std::io::Error::other("Enter a single file or folder name."));
    }
    let dest = folder.join(name);
    if let Some(source) = original {
        // Never replace a file, even if it appeared after opening the editor.
        if source != dest {
            renameat_with(CWD, source, CWD, &dest, RenameFlags::NOREPLACE)?;
        }
        Ok(())
    } else {
        std::fs::create_dir(dest)
    }
}

impl Browser {
    pub(super) fn edit_name(self: &Rc<Self>, original: Option<PathBuf>) {
        let parent = match &original {
            Some(path) => path.parent().map(PathBuf::from),
            None => self.current.borrow().clone(),
        };
        let Some(folder) = parent else { return };
        let title = if original.is_some() {
            "Rename"
        } else {
            "New folder"
        };
        let body = gtk::Box::new(Vertical, 12);
        body.add_css_class("panel");
        let location = label(&folder.to_string_lossy(), "secondary");
        body.append(&location);
        let entry = gtk::Entry::builder().placeholder_text("Name").build();
        let name = original
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("");
        entry.set_text(name);
        body.append(&entry);
        let error = label("", "error");
        body.append(&error);
        let ok = gtk::Button::with_label(if original.is_some() {
            "Rename"
        } else {
            "Create"
        });
        ok.set_halign(gtk::Align::End);
        ok.add_css_class("suggested-action");
        body.append(&ok);
        self.detail(title, &body);
        self.detail_path
            .replace(Some(original.clone().unwrap_or_else(|| folder.clone())));
        entry.grab_focus();
        entry.select_region(0, -1);
        entry.connect_activate(clone!(
            #[weak]
            ok,
            move |_| {
                if ok.is_sensitive() {
                    ok.emit_clicked();
                }
            }
        ));
        ok.connect_clicked(clone!(
            #[weak(rename_to=b)]
            self,
            #[weak]
            entry,
            move |ok| {
                ok.set_sensitive(false);
                let name = entry.text().to_string();
                let folder = folder.clone();
                let original = original.clone();
                glib::spawn_future_local(clone!(
                    #[weak]
                    b,
                    #[weak]
                    ok,
                    #[weak]
                    error,
                    async move {
                        let result = gio::spawn_blocking(move || {
                            change_name(&folder, original.as_deref(), &name)
                        })
                        .await;
                        ok.set_sensitive(true);
                        match result {
                            Ok(Ok(())) => b.back(),
                            Ok(Err(e)) => error.set_text(&e.to_string()),
                            Err(_) => error.set_text("Operation failed"),
                        }
                    }
                ));
            }
        ));
    }

    fn properties(self: &Rc<Self>, info: &gio::FileInfo) {
        let body = gtk::Box::new(Vertical, 10);
        body.add_css_class("preferences");
        let path = file(info).path().unwrap();
        let modified = info
            .modification_date_time()
            .and_then(|d| d.to_local().ok())
            .and_then(|d| d.format("%c").ok())
            .unwrap_or_default();
        let size = if info.file_type() == gio::FileType::Directory {
            "Folder".into()
        } else {
            format!(
                "{} ({} bytes)",
                glib::format_size(info.size() as u64),
                info.size()
            )
        };
        for (key, value) in [
            ("Name", info.display_name().to_string()),
            ("Path", path.display().to_string()),
            ("Type", info.content_type().unwrap_or_default().to_string()),
            ("Size", size),
            ("Modified", modified.to_string()),
        ] {
            body.append(&label(key, "secondary"));
            body.append(
                &gtk::Label::builder()
                    .label(value)
                    .selectable(true)
                    .wrap(true)
                    .wrap_mode(gtk::pango::WrapMode::WordChar)
                    .xalign(0.)
                    .build(),
            );
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&body)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        self.detail("Properties", &scroll);
        self.detail_path.replace(Some(path));
    }

    fn open_with(self: &Rc<Self>, info: &gio::FileInfo) {
        let target = file(info);
        let Some(path) = target.path() else { return };
        let mime = info.content_type().unwrap_or_default().to_string();
        let default_app = gio::AppInfo::default_for_type(&mime, false);
        let mut apps = if mime.is_empty() {
            Vec::new()
        } else {
            gio::AppInfo::all_for_type(&mime)
        };
        if apps.is_empty() {
            apps = gio::AppInfo::all()
                .into_iter()
                .filter(|app| app.should_show())
                .collect();
        }
        let body = gtk::Box::new(Vertical, 8);
        body.add_css_class("preferences");
        let summary = if mime.is_empty() {
            info.display_name().to_string()
        } else {
            format!("{}   ·   {mime}", info.display_name())
        };
        let group = crate::settings::section(&body, &summary);
        if apps.is_empty() {
            let empty = label(
                "No installed applications found for this file.",
                "secondary",
            );
            empty.set_margin_top(10);
            empty.set_margin_bottom(10);
            empty.set_margin_start(14);
            group.append(&empty);
        } else {
            for app in apps {
                let row = gtk::Box::new(Horizontal, 12);
                row.add_css_class("setting");
                let icon = app
                    .icon()
                    .map(|g| gtk::Image::from_gicon(&g))
                    .unwrap_or_else(|| {
                        gtk::Image::from_icon_name("application-x-executable-symbolic")
                    });
                icon.set_pixel_size(24);
                row.append(&icon);
                let labels = gtk::Box::new(Vertical, 2);
                labels.set_hexpand(true);
                let is_default = default_app.as_ref().is_some_and(|d| d.equal(&app));
                let title = if is_default {
                    format!("{}  (Default)", app.display_name())
                } else {
                    app.display_name().to_string()
                };
                labels.append(&label(&title, "setting-name"));
                if let Some(desc) = app.description().filter(|d| !d.is_empty()) {
                    labels.append(&label(&desc, "secondary"));
                }
                row.append(&labels);
                let button = gtk::Button::builder()
                    .child(&row)
                    .css_classes(["flat"])
                    .build();
                let target = target.clone();
                button.connect_clicked(clone!(
                    #[weak(rename_to=b)]
                    self,
                    move |_| {
                        match app.launch(
                            std::slice::from_ref(&target),
                            None::<&gio::AppLaunchContext>,
                        ) {
                            Ok(()) => b.back(),
                            Err(e) => {
                                b.back();
                                b.status.set_text(e.message());
                            }
                        }
                    }
                ));
                group.append(&button);
            }
        }
        let scroll = gtk::ScrolledWindow::builder()
            .child(&body)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        self.detail("Open with", &scroll);
        self.detail_path.replace(Some(path));
    }

    fn launch(&self, target: gio::File, reveal: bool) {
        let parent = self.list.root().and_downcast::<gtk::Window>();
        let status = self.status.clone();
        glib::spawn_future_local(async move {
            let launcher = gtk::FileLauncher::new(Some(&target));
            let result = if reveal {
                launcher
                    .open_containing_folder_future(parent.as_ref())
                    .await
            } else {
                launcher.launch_future(parent.as_ref()).await
            };
            if let Err(e) = result {
                status.set_text(e.message());
            }
        });
    }

    pub(super) fn context(
        self: &Rc<Self>,
        widget: &impl IsA<gtk::Widget>,
        item: Option<&gtk::ListItem>,
    ) {
        let gesture = gtk::GestureClick::new();
        gesture.set_button(3);
        let item = item.map(|i| i.downgrade());
        gesture.connect_pressed(clone!(
            #[weak(rename_to=b)]
            self,
            move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                let info = item.as_ref().and_then(|i| i.upgrade()).and_then(|i| {
                    b.selection.select_item(i.position(), true);
                    i.item().and_downcast::<gio::FileInfo>()
                });
                if info.is_none() && b.current.borrow().is_none() {
                    return;
                }
                let Some(point) = g.widget().and_then(|w| {
                    w.compute_point(&b.list, &gtk::graphene::Point::new(x as f32, y as f32))
                }) else {
                    return;
                };
                let menu = gtk::Popover::new();
                menu.set_parent(&b.list);
                menu.set_has_arrow(false);
                menu.set_pointing_to(Some(&gdk::Rectangle::new(
                    point.x() as i32,
                    point.y() as i32,
                    1,
                    1,
                )));
                let actions = gtk::Box::new(Vertical, 1);
                menu.set_child(Some(&actions));
                type Action = Box<dyn Fn(&Rc<Browser>)>;
                let add = |title: &str, action: Action| {
                    let button = gtk::Button::with_label(title);
                    button.add_css_class("flat");
                    button
                        .child()
                        .and_downcast::<gtk::Label>()
                        .unwrap()
                        .set_xalign(0.);
                    button.connect_clicked(clone!(
                        #[weak]
                        menu,
                        #[weak]
                        b,
                        move |_| {
                            menu.popdown();
                            action(&b);
                        }
                    ));
                    actions.append(&button);
                };
                if let Some(info) = info {
                    let target = file(&info);
                    let path = target.path().unwrap();
                    if info.file_type() == gio::FileType::Directory {
                        let title = if b.is_pinned(&path) {
                            "Unpin from sidebar"
                        } else {
                            "Pin to sidebar"
                        };
                        add(
                            title,
                            Box::new(clone!(
                                #[strong]
                                path,
                                move |b| b.toggle_pin(path.clone())
                            )),
                        );
                    } else if b.tray.is_enabled() && info.file_type() == gio::FileType::Regular {
                        let in_tray = b.tray.contains(&path);
                        let title = if in_tray {
                            "Remove from tray"
                        } else {
                            "Add to tray    Ctrl+B"
                        };
                        add(
                            title,
                            Box::new(clone!(
                                #[strong]
                                path,
                                move |b| {
                                    if in_tray {
                                        b.tray_remove_path(&path);
                                    } else {
                                        b.tray_add(vec![path.clone()], false);
                                    }
                                }
                            )),
                        );
                    }
                    add(
                        "Open with default app",
                        Box::new(clone!(
                            #[strong]
                            target,
                            move |b| b.launch(target.clone(), false)
                        )),
                    );
                    add(
                        "Open with…",
                        Box::new(clone!(
                            #[strong]
                            info,
                            move |b| b.open_with(&info)
                        )),
                    );
                    add(
                        "Reveal in file manager",
                        Box::new(clone!(
                            #[strong]
                            target,
                            move |b| b.launch(target.clone(), true)
                        )),
                    );
                    add(
                        "Copy file",
                        Box::new(clone!(
                            #[strong]
                            target,
                            move |b| {
                                b.list
                                    .clipboard()
                                    .set(&gdk::FileList::from_array(std::slice::from_ref(&target)))
                            }
                        )),
                    );
                    add(
                        "Copy URI",
                        Box::new(clone!(
                            #[strong]
                            target,
                            move |b| {
                                b.list.clipboard().set_text(&target.uri());
                                b.status.set_text("Copied URI");
                            }
                        )),
                    );
                    add(
                        "Copy absolute path",
                        Box::new(clone!(
                            #[strong]
                            path,
                            move |b| {
                                b.list.clipboard().set_text(&path.to_string_lossy());
                                b.status.set_text("Copied path");
                            }
                        )),
                    );
                    add(
                        "Rename    F2",
                        Box::new(move |b| b.edit_name(Some(path.clone()))),
                    );
                    add("Properties", Box::new(move |b| b.properties(&info)));
                } else if let Some(current) = b.current.borrow().clone() {
                    let title = if b.is_pinned(&current) {
                        "Unpin current folder"
                    } else {
                        "Pin current folder"
                    };
                    add(title, Box::new(move |b| b.toggle_pin(current.clone())));
                }
                if b.current.borrow().is_some() {
                    add("New folder", Box::new(|b| b.edit_name(None)));
                }
                menu.connect_closed(|menu| menu.unparent());
                menu.popup();
            }
        ));
        widget.add_controller(gesture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rename_cannot_escape_or_replace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        change_name(root, None, "new").unwrap();
        let file = root.join("first");
        std::fs::write(&file, b"original").unwrap();
        std::fs::write(root.join("existing"), b"untouched").unwrap();
        for bad in ["", "..", ".", "../other", "a/b", "/tmp/other", "existing"] {
            assert!(change_name(root, Some(&file), bad).is_err());
        }
        change_name(root, Some(&file), "second").unwrap();
        assert_eq!(std::fs::read(root.join("second")).unwrap(), b"original");
        assert_eq!(std::fs::read(root.join("existing")).unwrap(), b"untouched");
    }
}
