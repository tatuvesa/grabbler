# Grabbler

A small Rust and GTK4 file picker for Linux. Use it as a keyboard shortcut, a command-line picker, or an opt-in XDG Desktop Portal backend. Your file manager stays in place.

## Try it

On Arch, install `base-devel`, `gtk4`, `glycin`, `adwaita-icon-theme` and a current stable Rust toolchain with Cargo. GTK 4.12 or newer is required. The portal integration also needs `xdg-desktop-portal`.

```sh
cargo build --release --locked
./target/release/grabbler --copy
```

- **Copy mode** is what the desktop launcher runs. Select files and press Copy or Ctrl+Enter. Keep the window open until you paste if you have no clipboard manager. Drag an individual row to another app to share that file.
- **CLI mode** prints one path per line, then exits. Try `grabbler -m ~/Downloads` for multiple files. Cancel returns status 1. The text format is unsuitable for names containing newlines.
- **Recent** merges regular files directly inside the XDG Downloads, Pictures, Videos and Pictures/Screenshots folders, newest modification first. It skips missing locations and falls back to Home if none exist. There is no recursive index or persistent history in this view.

| Shortcut | Action |
| --- | --- |
| Space | Preview one selected file, or close the preview |
| Ctrl+, | Open Settings in the current window |
| Ctrl+Shift+S | Prepare a share copy of one selected file |
| Ctrl+F | Search names in this view |
| Enter in search | Pick the first match |
| Alt+Up | Parent directory |
| Ctrl+H | Toggle hidden files |
| Ctrl+Enter | Confirm the selection |
| Esc | Close or cancel |

## Share a copy

Select one file and choose **Share copy…**. Grabbler prepares a separate local file for the requesting app, CLI or clipboard. The original stays untouched. Normal Open, Copy and drag actions still use the original.

- **Random filename** generates a new name and keeps the extension. This alone leaves embedded metadata intact.
- **Strip metadata** re-encodes a JPEG or PNG with ImageMagick, applies orientation and removes embedded profiles, tags and comments. Visible details in the pixels remain. Re-encoding can change colours and JPEG quality.
- **Resize** limits the longest edge to 1920, 1280 or 800 pixels without enlarging small images.
- **JPEG compression** offers manual **Quality** (1–100) or **Target size**. Both modes strip metadata and flatten PNG transparency onto white.

To fit an upload limit, choose **Target size** and enter a maximum in kB or MB. For example, 10 MB means 10,000,000 bytes. Grabbler tries up to eight JPEG quality levels, shows the measured size and quality, and returns the same copy on confirmation. If the limit is too small, choose a smaller edge under **Resize** or raise the limit.

On Arch install `imagemagick` for image processing. Press **Use copy** or **Copy file** to confirm. Grabbler never sends files over the network. A copy lives in a private directory under `$XDG_CACHE_HOME/grabbler/shares` (normally `~/.cache/grabbler/shares`). Grabbler clears copies older than 24 hours when a picker opens. Use these for sharing, since edits to a temporary file do not update the original.

## Previews and settings

Select one file and press **Space**, or use the eye button. Press Space or Escape to close the preview. Image thumbnails load for visible rows only. Disabling them leaves manual previews available.

| File | Preview | Arch package |
| --- | --- | --- |
| Image | Scaled image and row thumbnail | glycin |
| Plain text and common source files | First 16 KiB | Built in |
| PDF | First page | poppler (optional) |
| Video | Still frame | ffmpegthumbnailer (optional) |

The gear button opens Settings alongside the sidebar. Use the back arrow or Escape to return to the same selection, or choose another folder directly. Changes are saved to `$XDG_CONFIG_HOME/grabbler/settings.ini` (normally `~/.config/grabbler/settings.ini`). Choose an accent, corner style, row density, initial folder, hidden file behavior, preview size and thumbnail preference. A requested directory takes priority over the initial folder. New picker windows read the saved options.

Grabbler defaults to Cairo to avoid loading graphics drivers for a small dialog. Turn on **System renderer** and restart the process to let GTK choose. For the portal, logging out and back in restarts the backend. An explicit GSK_RENDERER environment setting takes priority.

The portal waits until its first request to initialize GTK. Directory enumeration uses asynchronous DirectoryList, incremental sorting and recycled rows. Metadata still grows with directory size. A single decoder slot per process limits parallel work. Helper processes can use extra memory briefly, especially for large photos and videos. Grabbler keeps no thumbnail cache on disk.

## Install locally on Arch

From the checkout, run `cd arch && makepkg -si`. The package installs the binary, desktop entry, D-Bus service, portal descriptor and MIT license. It leaves portal preferences untouched. For a Hyprland shortcut, bind a free key to `exec, grabbler --copy`.

## Opt into portal dialogs

Only applications using the XDG FileChooser portal are affected. Install the package first. Keep your existing desktop backend for other interfaces.

1. Find the active [portals.conf](https://flatpak.github.io/xdg-desktop-portal/docs/portals.conf.html). On Hyprland the user file is usually `~/.config/xdg-desktop-portal/hyprland-portals.conf`. GNOME and KDE normally use `gnome-portals.conf` and `kde-portals.conf`. Respect a custom XDG_CONFIG_HOME.
2. Back up any existing user file. If creating one, copy the active configuration, including other overrides, from the generic user file or the desktop defaults in `/usr/share/xdg-desktop-portal/`. The first matching file wins.
3. In its existing `[preferred]` section, add or replace this single entry.

```ini
org.freedesktop.impl.portal.FileChooser=grabbler
```

4. Log out and back in. Try an attachment in an app configured to use portals. To undo, restore the previous file or remove the override file you created and log in again. Do this before uninstalling.

Grabbler handles ordinary OpenFile requests with its own UI, including filters and multi-select. Folder requests, SaveFile, SaveFiles and nonempty application choices use GTK's in-process chooser. Results are local file URIs. The backend stays running after activation. Wayland parent handles are supported where the compositor allows it. X11 parent positioning, remote locations, inline media conversion and image clipboard imports are outside this first version.

## Checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
tests/portal.sh
```

The smoke test needs a standard Arch install of xdg-desktop-portal, python-gobject, xorg-server-xvfb, xorg-xauth, xdotool and dbus. It runs the public portal on a private session bus and X display with temporary files. Pass a binary path to test a release build. It doesn't test Flatpak document grants, real compositor parenting or browser settings.

## License

MIT. Keep the copyright and permission notice with copies or substantial portions of the software.
