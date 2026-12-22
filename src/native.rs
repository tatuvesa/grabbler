// Use GTK's in-process dialog for overwrite confirmation and extra application
// controls. Calling a native portal dialog here would recurse into Grabbler.
#![allow(deprecated)]
use crate::{
    Finish, Request, Selection,
    portal::{option, path},
};
use gtk::{FileChooserAction as Action, ResponseType, gio, glib, prelude::*};
use std::{
    cell::RefCell,
    collections::HashSet,
    path::{Path, PathBuf},
};

type Choice = (String, String, Vec<(String, String)>, String);

fn destinations(folder: &Path, names: Vec<Vec<u8>>) -> Option<Vec<PathBuf>> {
    let mut used = HashSet::new();
    let mut paths = Vec::new();
    for bytes in names {
        let name = path(bytes)?;
        if name.file_name()? != name.as_os_str() {
            return None;
        }
        let mut dest = folder.join(&name);
        let mut n = 1;
        while used.contains(&dest) || dest.symlink_metadata().is_ok() {
            let mut next = name.file_stem()?.to_owned();
            next.push(format!(" ({n})"));
            if let Some(ext) = name.extension() {
                next.push(".");
                next.push(ext);
            }
            dest = folder.join(next);
            n += 1;
        }
        used.insert(dest.clone());
        paths.push(dest);
    }
    Some(paths)
}

pub fn open(req: Request, method: &str, opts: &glib::VariantDict, finish: Finish) -> gtk::Window {
    let action = match method {
        "SaveFile" => Action::Save,
        "SaveFiles" => Action::SelectFolder,
        _ if option(opts, "directory").unwrap_or(false) => Action::SelectFolder,
        _ => Action::Open,
    };
    let dialog = gtk::FileChooserDialog::new(
        Some(&req.title),
        None::<&gtk::Window>,
        action,
        &[
            ("_Cancel", ResponseType::Cancel),
            (&req.accept, ResponseType::Accept),
        ],
    );
    dialog.set_default_response(ResponseType::Accept);
    dialog.set_select_multiple(req.multiple);
    {
        let folder = req.folder.unwrap_or_else(glib::home_dir);
        let _ = dialog.set_current_folder(Some(&gio::File::for_path(folder)));
    }
    if action == Action::Save {
        if let Some(file) = option(opts, "current_file")
            .and_then(path)
            .filter(|p| p.is_absolute())
        {
            let _ = dialog.set_file(&gio::File::for_path(file));
        }
        if let Some(name) = option::<String>(opts, "current_name") {
            dialog.set_current_name(&name);
        }
    }
    for f in &req.filters {
        dialog.add_filter(f);
    }
    if let Some(f) = req.filters.get(req.active as usize) {
        dialog.set_filter(f);
    }
    let choices = option::<Vec<Choice>>(opts, "choices").unwrap_or_default();
    for (id, label, items, initial) in &choices {
        let items: Vec<_> = items
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        dialog.add_choice(id, label, &items);
        if !initial.is_empty() {
            dialog.set_choice(id, initial);
        }
    }
    let names =
        (method == "SaveFiles").then(|| option::<Vec<Vec<u8>>>(opts, "files").unwrap_or_default());
    let finish = RefCell::new(Some(finish));
    dialog.connect_response(move |d, response| {
        let Some(done) = finish.take() else { return };
        let result = (response == ResponseType::Accept).then(|| {
            let files = if let Some(names) = &names {
                d.file()
                    .and_then(|f| f.path())
                    .and_then(|folder| destinations(&folder, names.clone()))
                    .unwrap_or_default()
                    .iter()
                    .map(gio::File::for_path)
                    .collect()
            } else {
                d.files().iter::<gio::File>().flatten().collect()
            };
            Selection {
                files,
                filter: d.filter(),
                choices: choices
                    .iter()
                    .filter_map(|(id, ..)| Some((id.clone(), d.choice(id)?.to_string())))
                    .collect(),
            }
        });
        done(result);
        d.destroy();
    });
    dialog.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_non_basenames() {
        for name in ["../bad\0", "/tmp/bad\0", "a/b\0", "..\0", "a\0b\0", "bad"] {
            assert!(destinations(Path::new("."), vec![name.as_bytes().to_vec()]).is_none());
        }
    }
    #[test]
    fn avoids_existing_and_duplicate_names() {
        let files = destinations(Path::new("."), vec![b"Cargo.toml\0".to_vec(); 2]).unwrap();
        assert_eq!(
            files,
            vec![
                PathBuf::from("./Cargo (1).toml"),
                PathBuf::from("./Cargo (2).toml")
            ]
        );
    }
}
