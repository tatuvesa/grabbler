use gtk::{
    Orientation::{Horizontal, Vertical},
    glib,
    prelude::*,
};
use std::{cell::Cell, path::PathBuf, rc::Rc};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub compact: bool,
    accent: u32,
    corners: u32,
    pub thumbnails: bool,
    pub hidden: bool,
    pub start: u32,
    pub quality: u32,
    pub gpu: bool,
}

fn path() -> PathBuf {
    glib::user_config_dir().join("grabbler/settings.ini")
}

impl Settings {
    pub fn load() -> Self {
        let file = glib::KeyFile::new();
        let _ = file.load_from_file(path(), glib::KeyFileFlags::NONE);
        Self::read(&file)
    }

    fn read(file: &glib::KeyFile) -> Self {
        let flag = |name, default| file.boolean("Picker", name).unwrap_or(default);
        let index = |name, default| {
            file.integer("Picker", name)
                .ok()
                .filter(|n| (0..=2).contains(n))
                .unwrap_or(default) as u32
        };
        Self {
            accent: index("Accent", 0),
            corners: index("Corners", 1),
            compact: flag("Compact", false),
            thumbnails: flag("Thumbnails", true),
            hidden: flag("Hidden", false),
            gpu: flag("SystemRenderer", false),
            start: index("Start", 0),
            quality: index("PreviewSize", 1),
        }
    }

    fn encode(self) -> glib::KeyFile {
        let file = glib::KeyFile::new();
        for (key, value) in [
            ("Compact", self.compact),
            ("Thumbnails", self.thumbnails),
            ("Hidden", self.hidden),
            ("SystemRenderer", self.gpu),
        ] {
            file.set_boolean("Picker", key, value);
        }
        file.set_integer("Picker", "Accent", self.accent as i32);
        file.set_integer("Picker", "Corners", self.corners as i32);
        file.set_integer("Picker", "Start", self.start as i32);
        file.set_integer("Picker", "PreviewSize", self.quality as i32);
        file
    }

    fn save(self) -> Result<(), Box<dyn std::error::Error>> {
        let path = path();
        std::fs::create_dir_all(path.parent().unwrap())?;
        self.encode().save_to_file(path)?;
        Ok(())
    }

    pub fn style(self, window: &gtk::Window) {
        for (class, active) in [
            ("compact", self.compact),
            ("violet", self.accent == 1),
            ("teal", self.accent == 2),
            ("square", self.corners == 0),
            ("round", self.corners == 2),
        ] {
            if active {
                window.add_css_class(class);
            } else {
                window.remove_css_class(class);
            }
        }
    }

    pub fn size(self) -> u32 {
        [480, 800, 1200][self.quality as usize]
    }
}

// Called before creating any threads. Explicit renderer overrides always win.
pub fn renderer() {
    if Settings::load().gpu || std::env::var_os("GSK_RENDERER").is_some_and(|s| s != "cairo") {
        return;
    }
    // SAFETY: main calls this before GTK, GIO or any worker has started.
    unsafe {
        std::env::set_var("GSK_RENDERER", "cairo");
        if std::env::var_os("GDK_DISABLE").is_none() {
            std::env::set_var("GDK_DISABLE", "gl,vulkan");
        }
    }
}

fn section(body: &gtk::Box, title: &str) -> gtk::Box {
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.)
        .css_classes(["section-title"])
        .build();
    body.append(&label);
    let group = gtk::Box::new(Vertical, 0);
    group.add_css_class("settings-card");
    body.append(&group);
    group
}

fn row(
    group: &gtk::Box,
    icon: &str,
    color: &str,
    title: &str,
    detail: &str,
    control: &impl IsA<gtk::Widget>,
) {
    let line = gtk::Box::new(Horizontal, 12);
    line.add_css_class("setting");
    let tile = gtk::Image::from_icon_name(icon);
    tile.set_css_classes(&["tile", color]);
    tile.set_valign(gtk::Align::Center);
    line.append(&tile);
    let labels = gtk::Box::new(Vertical, 2);
    labels.set_hexpand(true);
    for (text, style) in [(title, "setting-name"), (detail, "secondary")] {
        labels.append(
            &gtk::Label::builder()
                .label(text)
                .xalign(0.)
                .wrap(true)
                .css_classes([style])
                .build(),
        );
    }
    line.append(&labels);
    control.set_valign(gtk::Align::Center);
    control
        .as_ref()
        .update_property(&[gtk::accessible::Property::Label(title)]);
    line.append(control);
    group.append(&line);
}

pub fn show(parent: &gtk::Window, current: Settings, apply: impl Fn(Settings) + 'static) {
    let win = gtk::Window::builder()
        .title("Grabbler Settings")
        .default_width(560)
        .default_height(646)
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .build();
    current.style(&win);
    let body = gtk::Box::new(Vertical, 8);
    body.add_css_class("preferences");
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&body)
        .build();
    win.set_child(Some(&scroll));
    let head = gtk::Box::new(Horizontal, 10);
    head.append(
        &gtk::Label::builder()
            .label("Settings")
            .css_classes(["heading"])
            .hexpand(true)
            .xalign(0.)
            .build(),
    );
    let done = gtk::Button::with_label("Done");
    done.set_css_classes(&["suggested-action", "confirm"]);
    done.connect_clicked(glib::clone!(
        #[weak]
        win,
        move |_| win.close()
    ));
    head.append(&done);
    body.append(&head);
    let error = gtk::Label::builder()
        .wrap(true)
        .visible(false)
        .css_classes(["error"])
        .build();
    body.append(&error);
    let weak = win.downgrade();
    let update = Rc::new(move |s: Settings| {
        if let Some(window) = weak.upgrade() {
            s.style(&window);
        }
        match s.save() {
            Ok(()) => error.set_visible(false),
            Err(e) => {
                error.set_text(&format!("Could not save settings. {e}"));
                error.set_visible(true);
            }
        }
        apply(s);
    });
    let appearance = section(&body, "Appearance");
    let accent = gtk::DropDown::from_strings(&["System", "Violet", "Teal"]);
    accent.set_selected(current.accent);
    let corners = gtk::DropDown::from_strings(&["Square", "Soft", "Round"]);
    corners.set_selected(current.corners);
    let styles = gtk::Box::new(Horizontal, 6);
    accent.set_tooltip_text(Some("Accent colour"));
    corners.set_tooltip_text(Some("Corner style"));
    styles.append(&accent);
    styles.append(&corners);
    row(
        &appearance,
        "applications-graphics-symbolic",
        "lavender",
        "Picker style",
        "Accent colour and corners",
        &styles,
    );
    let group = section(&body, "Browsing");
    let start = gtk::DropDown::from_strings(&["Recent", "Home", "Downloads"]);
    start.set_selected(current.start);
    row(
        &group,
        "user-home-symbolic",
        "mint",
        "Start in",
        "When no folder is requested",
        &start,
    );
    let preview = section(&body, "Previews");
    let quality = gtk::DropDown::from_strings(&["480 px", "800 px", "1200 px"]);
    quality.set_selected(current.quality);
    row(
        &preview,
        "zoom-fit-best-symbolic",
        "blue",
        "Spacebar preview",
        "Longest edge of the preview",
        &quality,
    );
    let perf = section(&body, "Performance");
    let switches = [
        (
            &group,
            "view-list-symbolic",
            "lavender",
            "Compact rows",
            "Show more files at once",
            current.compact,
        ),
        (
            &group,
            "view-reveal-symbolic",
            "orange",
            "Show hidden files",
            "Include dotfiles by default",
            current.hidden,
        ),
        (
            &preview,
            "folder-pictures-symbolic",
            "pink",
            "Image thumbnails",
            "Load visible images as you browse",
            current.thumbnails,
        ),
        (
            &perf,
            "video-display-symbolic",
            "green",
            "System renderer",
            "Allow GPU rendering after restart",
            current.gpu,
        ),
    ];
    let values = Rc::new(Cell::new(current));
    for (i, (group, icon, color, title, detail, active)) in switches.into_iter().enumerate() {
        let switch = gtk::Switch::builder().active(active).build();
        row(group, icon, color, title, detail, &switch);
        let values = values.clone();
        let update = update.clone();
        switch.connect_active_notify(move |s| {
            let mut cfg = values.get();
            let field = match i {
                0 => &mut cfg.compact,
                1 => &mut cfg.hidden,
                2 => &mut cfg.thumbnails,
                _ => &mut cfg.gpu,
            };
            *field = s.is_active();
            values.set(cfg);
            update(cfg);
        });
    }
    for (dropdown, field) in [
        (
            start,
            (|s: &mut Settings| &mut s.start) as fn(&mut Settings) -> &mut u32,
        ),
        (quality, |s| &mut s.quality),
        (corners, |s| &mut s.corners),
        (accent, |s| &mut s.accent),
    ] {
        let update = update.clone();
        let values = values.clone();
        dropdown.connect_selected_notify(move |d| {
            let mut cfg = values.get();
            *field(&mut cfg) = d.selected();
            values.set(cfg);
            update(cfg);
        });
    }
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        win,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, k, _, _| {
            if k == gtk::gdk::Key::Escape {
                win.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    ));
    win.add_controller(keys);
    win.present();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_round_trip_and_reject_invalid_size() {
        let prefs = Settings {
            compact: true,
            accent: 2,
            corners: 0,
            thumbnails: false,
            hidden: true,
            start: 2,
            quality: 2,
            gpu: true,
        };
        let file = prefs.encode();
        assert_eq!(Settings::read(&file), prefs);
        file.set_integer("Picker", "PreviewSize", -1);
        assert_eq!(Settings::read(&file).size(), 800);
    }
}
