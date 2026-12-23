use crate::picker::file;
use gtk::{gdk, gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    io::Read,
    path::Path,
    rc::Rc,
    time::Duration,
};

#[derive(PartialEq, Eq, Debug)]
enum Kind {
    Image,
    Pdf,
    Video,
    Text,
    Other,
}

fn kind(mime: &str) -> Kind {
    match mime {
        "application/pdf" => Kind::Pdf,
        "application/json" | "application/xml" | "application/javascript" | "application/toml" => {
            Kind::Text
        }
        m if m.starts_with("text/") => Kind::Text,
        m if m.starts_with("image/") => Kind::Image,
        m if m.starts_with("video/") => Kind::Video,
        _ => Kind::Other,
    }
}

// All dialogs share one decoder slot. A large video and a thumbnail should
// never need their full working memory at the same time.
thread_local! {
    static DECODER: Rc<futures_util::lock::Mutex<()>> = Rc::default();
}

pub(super) fn decoder() -> Rc<futures_util::lock::Mutex<()>> {
    DECODER.with(Rc::clone)
}

// Decode outside GTK and keep only a scaled PNG. No shell, original-size textures or disk cache.
pub async fn clipboard_thumbnail(path: &Path) -> Result<gdk::Texture, String> {
    render(gio::File::for_path(path), Kind::Image, 320, None).await
}

async fn render(
    file: gio::File,
    kind: Kind,
    size: u32,
    owner: Option<glib::WeakRef<gtk::Window>>,
) -> Result<gdk::Texture, String> {
    let decoder = decoder();
    let _slot = decoder.lock().await;
    if owner.as_ref().is_some_and(|win| win.upgrade().is_none()) {
        return Err("Preview closed".into());
    }
    let path = file.path().ok_or("Only local files can be previewed")?;
    if !path.exists() {
        return Err("File is no longer available".into());
    }
    let uri = file.uri();
    let size = size.to_string();
    let args: Vec<&OsStr> = match kind {
        Kind::Image => vec![
            "glycin-thumbnailer".as_ref(),
            "--input".as_ref(),
            OsStr::new(uri.as_str()),
            "--output".as_ref(),
            "/dev/stdout".as_ref(),
            "--size".as_ref(),
            size.as_ref(),
        ],
        Kind::Pdf => vec![
            "pdftoppm".as_ref(),
            "-png".as_ref(),
            "-singlefile".as_ref(),
            "-scale-to".as_ref(),
            size.as_ref(),
            path.as_os_str(),
        ],
        Kind::Video => vec![
            "ffmpegthumbnailer".as_ref(),
            "-P".as_ref(),
            "file".as_ref(),
            "-i".as_ref(),
            path.as_os_str(),
            "-s".as_ref(),
            size.as_ref(),
            "-c".as_ref(),
            "png".as_ref(),
            "-o".as_ref(),
            "-".as_ref(),
        ],
        _ => return Err("No visual preview".into()),
    };
    let process = gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .map_err(|_| format!("Could not start {}", args[0].to_string_lossy()))?;
    if let Some(owner) = owner {
        let Some(win) = owner.upgrade() else {
            process.force_exit();
            return Err("Preview closed".into());
        };
        win.connect_unmap(glib::clone!(
            #[weak]
            process,
            move |_| process.force_exit()
        ));
    }
    let child = process.clone();
    let timer = glib::timeout_add_local_once(Duration::from_secs(8), move || child.force_exit());
    let result = process.communicate_future(None).await;
    if glib::MainContext::default()
        .find_source_by_id(&timer)
        .is_some()
    {
        timer.remove();
    }
    let bytes = result
        .ok()
        .and_then(|(out, _)| out)
        .filter(|_| process.is_successful())
        .ok_or_else(|| {
            if !path.exists() {
                "File is no longer available".into()
            } else {
                "Preview unavailable".to_string()
            }
        })?;
    gdk::Texture::from_bytes(&bytes).map_err(|_| "Preview unavailable".into())
}

struct Thumb {
    icon: gtk::Image,
    info: gio::FileInfo,
    attempted: bool,
}

#[derive(Default)]
pub struct Thumbnails {
    enabled: Cell<bool>,
    rows: RefCell<Vec<Thumb>>,
    viewport: glib::WeakRef<gtk::ScrolledWindow>,
    pending: Cell<bool>,
}

impl Thumbnails {
    pub fn attach(self: &Rc<Self>, scroll: &gtk::ScrolledWindow, enabled: bool) {
        self.viewport.set(Some(scroll));
        self.enabled.set(enabled);
        scroll.connect_map(glib::clone!(
            #[weak(rename_to=t)]
            self,
            move |_| t.schedule()
        ));
        let adjustment = scroll.vadjustment();
        adjustment.connect_value_changed(glib::clone!(
            #[weak(rename_to=t)]
            self,
            move |_| t.schedule()
        ));
        adjustment.connect_changed(glib::clone!(
            #[weak(rename_to=t)]
            self,
            move |_| t.schedule()
        ));
    }

    pub fn bind(self: &Rc<Self>, icon: &gtk::Image, info: &gio::FileInfo) {
        if info.file_type() == gio::FileType::Regular
            && kind(&info.content_type().unwrap_or_default()) == Kind::Image
        {
            self.rows.borrow_mut().push(Thumb {
                icon: icon.clone(),
                info: info.clone(),
                attempted: false,
            });
            self.schedule();
        }
    }

    pub fn unbind(&self, icon: &gtk::Image) {
        self.rows.borrow_mut().retain(|r| r.icon != *icon);
        icon.clear();
    }

    pub fn enable(self: &Rc<Self>, enabled: bool) {
        if self.enabled.replace(enabled) == enabled {
            return;
        }
        if !enabled {
            for row in self.rows.borrow_mut().iter_mut() {
                crate::picker::set_file_icon(&row.icon, &row.info);
                row.attempted = false;
            }
        }
        self.schedule();
    }

    // GTK binds extra rows outside the viewport. Only decode visible rows, one at a time.
    fn next(&self) -> Option<(gtk::Image, gio::FileInfo)> {
        let scroll = self.viewport.upgrade()?;
        if !scroll.is_mapped() || !self.enabled.get() {
            return None;
        }
        let mut rows = self.rows.borrow_mut();
        let row = rows.iter_mut().find(|r| {
            !r.attempted
                && r.icon.is_mapped()
                && r.icon.compute_bounds(&scroll).is_some_and(|rect| {
                    rect.y() + rect.height() > 0. && rect.y() < scroll.height() as f32
                })
        })?;
        row.attempted = true;
        Some((row.icon.clone(), row.info.clone()))
    }

    fn schedule(self: &Rc<Self>) {
        if !self.enabled.get() || self.pending.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(120)).await;
            while let Some(t) = weak.upgrade() {
                let Some((icon, info)) = t.next() else {
                    t.pending.set(false);
                    break;
                };
                drop(t);
                if let Ok(texture) = render(file(&info), Kind::Image, 80, None).await
                    && let Some(t) = weak.upgrade()
                    && t.enabled.get()
                    && t.rows
                        .borrow()
                        .iter()
                        .any(|r| r.icon == icon && r.info == info)
                {
                    icon.set_paintable(Some(&texture));
                }
            }
        });
    }
}

fn excerpt(path: &Path) -> Option<String> {
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    read_excerpt(file)
}

fn read_excerpt(file: impl Read) -> Option<String> {
    const LIMIT: usize = 16 * 1024;
    let mut bytes = Vec::new();
    file.take((LIMIT + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) {
        return None;
    }
    let mut text = String::from_utf8_lossy(&bytes[..bytes.len().min(LIMIT)]).into_owned();
    if bytes.len() > LIMIT {
        text.push_str("\n…");
    }
    Some(text)
}

pub fn show(parent: &gtk::Window, info: gio::FileInfo, size: u32) -> gtk::Window {
    let win = gtk::Window::builder()
        .title("Preview")
        .default_width(700)
        .default_height(500)
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.add_css_class("panel");
    win.set_child(Some(&body));
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    head.append(
        &gtk::Label::builder()
            .label(info.display_name())
            .css_classes(["heading"])
            .hexpand(true)
            .xalign(0.)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build(),
    );
    let close = gtk::Button::from_icon_name("window-close-symbolic");
    close.connect_clicked(glib::clone!(
        #[weak]
        win,
        move |_| win.close()
    ));
    head.append(&close);
    body.append(&head);
    let status = gtk::Label::builder()
        .label("Loading…")
        .vexpand(true)
        .build();
    body.append(&status);
    let mime = info.content_type().unwrap_or_default();
    let what = kind(&mime);
    let note = match what {
        Kind::Pdf => "  ·  Page 1",
        Kind::Video => "  ·  Video still",
        _ => "",
    };
    let footer = gtk::Label::builder()
        .label(format!(
            "{}  ·  {}{}",
            mime,
            glib::format_size(info.size() as u64),
            note
        ))
        .css_classes(["secondary"])
        .build();
    body.append(&footer);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        win,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, k, _, _| {
            if matches!(k, gdk::Key::Escape | gdk::Key::space) {
                win.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        }
    ));
    win.add_controller(keys);
    win.present();
    let target = file(&info);
    let gone = Rc::new(Cell::new(false));
    let content_slot: Rc<RefCell<Option<gtk::Widget>>> = Rc::default();
    let mark_gone = {
        let gone = gone.clone();
        let body = body.downgrade();
        let status = status.downgrade();
        let footer = footer.downgrade();
        let content_slot = content_slot.clone();
        move |msg: &str| {
            if gone.replace(true) {
                return;
            }
            let (Some(body), Some(footer)) = (body.upgrade(), footer.upgrade()) else {
                return;
            };
            if let Some(widget) = content_slot.take() {
                body.remove(&widget);
            }
            if let Some(status) = status.upgrade() {
                if status.parent().is_none() {
                    body.insert_child_after(&status, footer.prev_sibling().as_ref());
                }
                status.set_text(msg);
            } else {
                let notice = gtk::Label::builder().label(msg).vexpand(true).build();
                body.insert_child_after(&notice, footer.prev_sibling().as_ref());
            }
        }
    };
    let file_monitor = target
        .monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE)
        .ok();
    if let Some(mon) = &file_monitor {
        let on_gone = mark_gone.clone();
        mon.connect_changed(move |_, _, _, event| {
            if matches!(
                event,
                gio::FileMonitorEvent::Deleted
                    | gio::FileMonitorEvent::Unmounted
                    | gio::FileMonitorEvent::MovedOut
            ) {
                let msg = if event == gio::FileMonitorEvent::Unmounted {
                    "Drive was disconnected"
                } else {
                    "File is no longer available"
                };
                on_gone(msg);
            }
        });
    }
    let vol_monitor = gio::VolumeMonitor::get();
    let target_path = target.path();
    let mut vol_ids = Vec::new();
    if let Some(path) = target_path {
        let p = path.clone();
        let on_gone = mark_gone.clone();
        vol_ids.push(vol_monitor.connect_mount_pre_unmount(move |_, mount| {
            if mount.root().path().is_some_and(|root| p.starts_with(root)) {
                on_gone("Drive was disconnected");
            }
        }));
        let p = path;
        let on_gone = mark_gone;
        vol_ids.push(vol_monitor.connect_mount_removed(move |_, mount| {
            if mount.root().path().is_some_and(|root| p.starts_with(root)) {
                on_gone("Drive was disconnected");
            }
        }));
    }
    let vol_ids = RefCell::new(vol_ids);
    win.connect_destroy(move |_| {
        if let Some(mon) = &file_monitor {
            mon.cancel();
        }
        for id in vol_ids.borrow_mut().drain(..) {
            vol_monitor.disconnect(id);
        }
    });

    let weak = body.downgrade();
    let message = status.downgrade();
    let owner = win.downgrade();
    glib::spawn_future_local(async move {
        let result = match what {
            Kind::Text => {
                let path = target.path().unwrap_or_default();
                gio::spawn_blocking(move || {
                    if !path.exists() {
                        Err("File is no longer available".to_owned())
                    } else {
                        excerpt(&path).ok_or_else(|| "Cannot preview this text".to_owned())
                    }
                })
                .await
                .unwrap_or_else(|_| Err("Cannot preview this text".to_owned()))
                .map(|text| {
                    let view = gtk::TextView::builder()
                        .editable(false)
                        .monospace(true)
                        .wrap_mode(gtk::WrapMode::WordChar)
                        .left_margin(12)
                        .right_margin(12)
                        .top_margin(12)
                        .bottom_margin(12)
                        .build();
                    view.buffer().set_text(&text);
                    gtk::ScrolledWindow::builder()
                        .child(&view)
                        .build()
                        .upcast::<gtk::Widget>()
                })
            }
            Kind::Other => Err("No preview for this file type".to_owned()),
            _ => render(target, what, size, Some(owner))
                .await
                .map(|tex| gtk::Picture::for_paintable(&tex).upcast()),
        };
        if gone.get() {
            return;
        }
        if let (Some(body), Some(status)) = (weak.upgrade(), message.upgrade()) {
            match result {
                Ok(widget) => {
                    widget.set_vexpand(true);
                    body.insert_child_after(&widget, Some(&status));
                    body.remove(&status);
                    content_slot.replace(Some(widget));
                }
                Err(e) => status.set_text(&e),
            }
        }
    });
    win
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_is_bounded_and_binary_is_rejected() {
        let sample = read_excerpt(std::io::repeat(b'a')).unwrap();
        assert_eq!(sample.trim_end_matches("\n…").len(), 16384);
        assert!(sample.ends_with('…'));
        assert!(read_excerpt(&b"data\0data"[..]).is_none());
    }
    #[test]
    fn preview_types() {
        assert_eq!(kind("image/jpeg"), Kind::Image);
        assert_eq!(kind("video/mp4"), Kind::Video);
        assert_eq!(kind("application/pdf"), Kind::Pdf);
        assert_eq!(kind("text/plain"), Kind::Text);
        assert_eq!(kind("application/zip"), Kind::Other);
    }
}
