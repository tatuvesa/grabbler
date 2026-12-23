mod clipboard;
mod draft;
mod native;
mod picker;
mod portal;
mod preview;
mod settings;
mod share;

use gtk::{gio, glib, prelude::*};
use std::path::PathBuf;

#[derive(Default)]
struct Request {
    title: String,
    folder: Option<PathBuf>,
    multiple: bool,
    copy: bool,
    accept: String,
    filters: Vec<gtk::FileFilter>,
    active: u32,
}

#[derive(Default)]
struct Selection {
    files: Vec<gio::File>,
    filter: Option<gtk::FileFilter>,
    choices: Vec<(String, String)>,
}

type Finish = Box<dyn FnOnce(Option<Selection>)>;

fn main() -> glib::ExitCode {
    let mut serve = false;
    let mut request = Request {
        title: "Choose a file".into(),
        accept: "Select".into(),
        ..Default::default()
    };
    for arg in std::env::args_os().skip(1) {
        match arg.to_str() {
            Some("--copy") => {
                request.copy = true;
                request.multiple = true;
                request.accept = "Copy".into();
                request.title = "Grabbler".into();
            }
            Some("--portal") => serve = true,
            Some("--multiple" | "-m") => request.multiple = true,
            Some("--help" | "-h") => {
                println!(
                    "Usage: grabbler [-m|--multiple] [--copy] [DIRECTORY]\n       grabbler --portal\nUse --copy to copy files and keep the window open. Otherwise print selected paths, one per line. Cancel exits with status 1."
                );
                return glib::ExitCode::SUCCESS;
            }
            Some("--version") => {
                println!("grabbler {}", env!("CARGO_PKG_VERSION"));
                return glib::ExitCode::SUCCESS;
            }
            _ if request.folder.is_none() && PathBuf::from(&arg).is_dir() => {
                request.folder = std::fs::canonicalize(arg).ok()
            }
            _ => {
                eprintln!("Expected a directory or option. See grabbler --help.");
                return 2.into();
            }
        }
    }
    settings::renderer();
    glib::set_prgname(Some("grabbler"));
    glib::set_application_name("Grabbler");
    let main_loop = glib::MainLoop::new(None, false);
    if serve {
        return portal::run(main_loop);
    }
    if let Err(e) = gtk::init() {
        eprintln!("{e}");
        return glib::ExitCode::FAILURE;
    }
    picker::style();
    let quit = main_loop.clone();
    let success = std::rc::Rc::new(std::cell::Cell::new(false));
    let selected = success.clone();
    let copy_mode = request.copy;
    let window = picker::open(
        request,
        Box::new(move |result| {
            if let Some(selection) = result {
                use std::{io::Write, os::unix::ffi::OsStrExt};
                let mut out = std::io::stdout().lock();
                for path in selection.files.iter().filter_map(|f| f.path()) {
                    if out
                        .write_all(path.as_os_str().as_bytes())
                        .and_then(|_| out.write_all(b"\n"))
                        .is_err()
                    {
                        break;
                    }
                    selected.set(true);
                }
            }
            quit.quit();
        }),
    );
    window.present();
    main_loop.run();
    if copy_mode || success.get() {
        glib::ExitCode::SUCCESS
    } else {
        glib::ExitCode::FAILURE
    }
}
