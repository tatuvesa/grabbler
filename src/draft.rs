// Grabbler cannot know when the receiving application finishes reading a file.
// Keep confirmed copies for a day. Unconfirmed previews own their temporary directory.
use gtk::{gio, glib};
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::TempDir;

pub struct Draft {
    dir: TempDir,
    pub path: PathBuf,
}

fn validate(name: &Path) -> io::Result<()> {
    if name.file_name() != Some(name.as_os_str()) {
        return Err(io::Error::other("Enter a single file name."));
    }
    Ok(())
}

impl Draft {
    pub fn new(root: &Path, name: &Path) -> io::Result<Self> {
        validate(name)?;
        fs::create_dir_all(root)?;
        let dir = tempfile::Builder::new()
            .prefix("copy-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        let path = dir.path().join(name);
        Ok(Self { dir, path })
    }

    pub fn rename(&mut self, name: &Path) -> io::Result<()> {
        validate(name)?;
        let dest = self.dir.path().join(name);
        if dest != self.path {
            fs::rename(&self.path, &dest)?;
            self.path = dest;
        }
        Ok(())
    }

    pub fn deliver(self) -> gio::File {
        let _ = self.dir.keep();
        gio::File::for_path(self.path)
    }
}

pub struct BatchDraft {
    dir: TempDir,
    files: Vec<PathBuf>,
}

impl BatchDraft {
    pub fn new(root: &Path) -> io::Result<Self> {
        fs::create_dir_all(root)?;
        let dir = tempfile::Builder::new()
            .prefix("copy-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(root)?;
        Ok(Self {
            dir,
            files: Vec::new(),
        })
    }

    pub fn reserve(&self, name: &Path) -> io::Result<PathBuf> {
        validate(name)?;
        Ok(self.dir.path().join(name))
    }

    pub fn push(&mut self, path: PathBuf) {
        self.files.push(path);
    }

    pub fn deliver(self) -> Vec<gio::File> {
        let _ = self.dir.keep();
        self.files.into_iter().map(gio::File::for_path).collect()
    }
}

pub fn cache() -> PathBuf {
    glib::user_cache_dir().join("grabbler/shares")
}

pub fn expire() {
    let root = cache();
    gio::spawn_blocking(move || {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with("copy-")
                && entry.file_type().is_ok_and(|t| t.is_dir())
                && let Ok(time) = entry.metadata().and_then(|m| m.modified())
                && time
                    .elapsed()
                    .is_ok_and(|age| age > Duration::from_secs(86400))
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gio::prelude::FileExt;

    #[test]
    fn rename_stays_private_and_only_confirmed_files_survive() {
        let root = tempfile::tempdir().unwrap();
        let mut draft = Draft::new(root.path(), Path::new("Screenshot.png")).unwrap();
        fs::write(&draft.path, b"test").unwrap();
        for bad in ["", "..", "/absolute", "folder/file", "../outside"] {
            assert!(draft.rename(Path::new(bad)).is_err());
        }
        draft.rename(Path::new("My picture.png")).unwrap();
        let file = draft.deliver().path().unwrap();
        assert_eq!(fs::read(file).unwrap(), b"test");
        let other = Draft::new(root.path(), Path::new("discard.png")).unwrap();
        let path = other.path.clone();
        fs::write(&path, b"test").unwrap();
        drop(other);
        assert!(!path.exists());
    }
}
