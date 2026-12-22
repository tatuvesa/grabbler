use crate::{Finish, Request, Selection, native, picker};
use glib::{Variant, VariantDict};
use gtk::{gio, glib, prelude::*};
use std::{ffi::OsString, os::unix::ffi::OsStringExt, path::PathBuf, rc::Rc};

const NAME: &str = "org.freedesktop.impl.portal.desktop.grabbler";
const PATH: &str = "/org/freedesktop/portal/desktop";

fn interface(name: &str, methods: &[&str], args: &str) -> gio::DBusInterfaceInfo {
    let mut xml = format!("<node><interface name='org.freedesktop.impl.portal.{name}'>");
    for method in methods {
        xml.push_str(&format!("<method name='{method}'>{args}</method>"));
    }
    xml.push_str("</interface></node>");
    gio::DBusNodeInfo::for_xml(&xml).unwrap().interfaces()[0].clone()
}

pub fn run(main_loop: glib::MainLoop) -> glib::ExitCode {
    let quit = main_loop.clone();
    let owner =
        gio::bus_own_name(
            gio::BusType::Session,
            NAME,
            gio::BusNameOwnerFlags::DO_NOT_QUEUE,
            |conn, _| {
                let chooser=interface("FileChooser",&["OpenFile","SaveFile","SaveFiles"],
                "<arg type='o'/><arg type='s'/><arg type='s'/><arg type='s'/><arg type='a{sv}'/>
                 <arg type='u' direction='out'/><arg type='a{sv}' direction='out'/>");
                conn.register_object(PATH, &chooser)
                    .method_call(|conn, sender, _, _, method, args, call| {
                        handle(conn, sender.unwrap_or_default().into(), method, args, call);
                    })
                    .build()
                    .expect("register FileChooser");
            },
            |_, _| {},
            move |_, _| {
                eprintln!("Lost {NAME}");
                quit.quit();
            },
        );
    main_loop.run();
    gio::bus_unown_name(owner);
    glib::ExitCode::FAILURE
}

pub fn path(bytes: Vec<u8>) -> Option<PathBuf> {
    let raw = std::ffi::CStr::from_bytes_with_nul(&bytes).ok()?;
    Some(OsString::from_vec(raw.to_bytes().to_vec()).into())
}

pub fn option<T: glib::variant::FromVariant>(opts: &VariantDict, key: &str) -> Option<T> {
    opts.lookup(key).ok().flatten()
}

fn request(title: &str, opts: &VariantDict, method: &str) -> Request {
    type Filter = (String, Vec<(u32, String)>);
    let mut filters = option::<Vec<Filter>>(opts, "filters").unwrap_or_default();
    let active = if let Some(current) = option::<Filter>(opts, "current_filter") {
        if filters.is_empty() {
            filters.push(current.clone());
        }
        filters
            .iter()
            .position(|f| f == &current)
            .unwrap_or_default() as u32
    } else {
        0
    };
    let save = method != "OpenFile";
    Request {
        title: if title.is_empty() {
            "Grabbler".into()
        } else {
            title.into()
        },
        accept: option(opts, "accept_label")
            .unwrap_or_else(|| if save { "_Save".into() } else { "_Open".into() }),
        folder: option(opts, "current_folder")
            .and_then(path)
            .filter(|p| p.is_absolute() && p.is_dir()),
        copy: false,
        multiple: !save && option(opts, "multiple").unwrap_or(false),
        filters: filters
            .iter()
            .map(|f| gtk::FileFilter::from_gvariant(&f.to_variant()))
            .collect(),
        active,
    }
}

fn reply(call: gio::DBusMethodInvocation, result: Option<Selection>) {
    let out = VariantDict::new(None);
    let mut code = 1u32;
    if let Some(selected) = result {
        let uris: Vec<_> = selected
            .files
            .iter()
            .filter(|f| f.is_native())
            .map(|f| f.uri().to_string())
            .collect();
        if !uris.is_empty() && uris.len() == selected.files.len() {
            out.insert("uris", uris);
            if let Some(filter) = selected.filter {
                out.insert_value("current_filter", &filter.to_gvariant());
            }
            if !selected.choices.is_empty() {
                out.insert("choices", selected.choices);
            }
            code = 0;
        } else {
            code = 2;
        }
    }
    call.return_value(Some(&Variant::tuple_from_iter([
        code.to_variant(),
        out.end(),
    ])));
}

fn handle(
    conn: gio::DBusConnection,
    sender: String,
    method: &str,
    args: Variant,
    call: gio::DBusMethodInvocation,
) {
    // The portal is activated at login on some desktops. Defer the display until first use.
    if !gtk::is_initialized() {
        if gtk::init().is_err() {
            call.return_dbus_error("org.freedesktop.DBus.Error.Failed", "Cannot open display");
            return;
        }
        picker::style();
    }
    let handle = args.child_value(0);
    let opts = VariantDict::new(Some(&args.child_value(4)));
    let req = request(args.child_value(3).str().unwrap_or_default(), &opts, method);
    let window = Rc::new(glib::WeakRef::<gtk::Window>::new());
    let target = window.clone();
    let registration = conn
        .register_object(handle.str().unwrap(), &interface("Request", &["Close"], ""))
        .method_call(move |_, caller, _, _, _, _, close| {
            if caller != Some(&sender) {
                close.return_dbus_error(
                    "org.freedesktop.DBus.Error.AccessDenied",
                    "Wrong request owner",
                );
                return;
            }
            close.return_value(None);
            if let Some(win) = target.upgrade() {
                win.close();
            }
        })
        .build();
    let Ok(id) = registration else {
        call.return_dbus_error(
            "org.freedesktop.DBus.Error.InvalidArgs",
            "Invalid or duplicate request path",
        );
        return;
    };
    let finish: Finish = Box::new(move |result| {
        let _ = conn.unregister_object(id);
        reply(call, result);
    });
    let win = if method == "OpenFile"
        && !option::<bool>(&opts, "directory").unwrap_or(false)
        && opts
            .lookup_value("choices", None)
            .is_none_or(|v| v.n_children() == 0)
    {
        picker::open(req, finish)
    } else {
        native::open(req, method, &opts, finish)
    };
    window.set(Some(&win));
    if let Some(parent) = args
        .child_value(2)
        .str()
        .and_then(|s| s.strip_prefix("wayland:"))
    {
        gtk::prelude::WidgetExt::realize(&win);
        if let Some(surface) = win
            .surface()
            .and_downcast::<gdk4_wayland::WaylandToplevel>()
            && surface.set_transient_for_exported(parent)
        {
            win.set_modal(option(&opts, "modal").unwrap_or(true));
        }
    }
    win.present();
}
