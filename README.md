# Grabbler

A small Rust and GTK4 file picker for Linux. Launch it as a standalone app to paste screenshots, compress images and remove metadata from copies. It also works as a command-line picker or an opt-in XDG Desktop Portal backend. Your file manager stays in place.

## Screenshots

![Grabbler 0.4.3 browsing its source folder with clickable breadcrumbs and sidebar bookmarks](docs/screenshots/picker.png)

| Share a copy | Settings |
| --- | --- |
| [![JPEG compression with a target file size and measured output size](docs/screenshots/share.png)](docs/screenshots/share.png) | [![Appearance, browsing, preview and performance settings inside the picker](docs/screenshots/settings.png)](docs/screenshots/settings.png) |

*The main picker shows 0.4.3 at 150% scaling with the Colloid icon theme. The Share and Settings screenshots show 0.3.1.*

## Try it

On Arch, install `base-devel`, `gtk4`, `glycin`, `adwaita-icon-theme` and a current stable Rust toolchain with Cargo. GTK 4.12 or newer is required. The portal integration also needs `xdg-desktop-portal`.

```sh
cargo build --release --locked
./target/release/grabbler --copy
```

To add **Grabbler** to your app menu without changing your default picker, run `./install-user.sh` after building. The launcher opens this checkout’s release binary in Copy mode. Rebuild and reopen the app to test changes. If you move the checkout, rerun the script. To remove the launcher, delete `grabbler.desktop` in `$XDG_DATA_HOME/applications` (normally `~/.local/share/applications`). Remove this local entry before switching to the Arch package.

- **Copy mode** is what the desktop launcher runs. Select files and press Copy or Ctrl+Enter. Keep the window open until you paste if you have no clipboard manager. Drag an individual row to another app to share that file.
- **CLI mode** prints one path per line, then exits. Try `grabbler -m ~/Downloads` for multiple files. Cancel returns status 1. The text format is unsuitable for names containing newlines.
- **Recent** merges regular files directly inside the XDG Downloads, Pictures, Videos and Pictures/Screenshots folders, newest modification first. It skips missing locations and falls back to Home if none exist. There is no recursive index or persistent history in this view.

| Shortcut | Action |
| --- | --- |
| Ctrl+V | Paste a clipboard image or copied image file (plain text still pastes into text fields) |
| Ctrl+L | Edit the folder location |
| Ctrl+D | Pin or unpin the current folder in the sidebar |
| Tab in the location field | Complete a folder name or cycle through matches |
| Alt+Left / Alt+Right | Back / forward, also available on mouse buttons 8 and 9 |
| F2 | Rename the selected item without overwriting an existing file |
| Ctrl+Shift+N | Create a folder in the current directory |
| Space | Preview one selected file, or close the preview |
| Ctrl+, | Open Settings in the current window |
| Ctrl+Shift+S | Prepare a share copy of one selected file |
| Ctrl+F | Search names in this view |
| Ctrl+Shift+F | Open Sort and filter |
| Alt+1 / Alt+2 / Alt+3 / Alt+4 | Images / Recordings / Documents / Archives |
| Alt+0 | Clear the quick filter |
| Enter in search | Pick the first match |
| Alt+Up | Parent directory |
| Ctrl+H | Toggle hidden files and unfinished downloads |
| Ctrl+Enter | Confirm the selection |
| Esc | Close or cancel |

Right-click a row to pin a folder, copy the file or path, open it with its default app, reveal it in the file manager, rename it or view properties.

## Navigate folders

Click the parent folder in the toolbar to go up one level, or use the three-dot menu to jump to an earlier part of the path. Click the current folder name or press **Ctrl+L** to edit the location. The sidebar starts with Recent, followed by localized XDG folders, pinned bookmarks and mounted drives. In a narrow window the path gets its own row.

Pin the current folder with **Ctrl+D** or the right-click menu, or right-click any folder row to pin it. Bookmarks use the standard `$XDG_CONFIG_HOME/gtk-3.0/bookmarks` file while preserving non-local entries. Right-click a bookmark to rename, move or unpin it, or drag bookmarks in the sidebar to reorder them.

Mounted volumes and removable drives appear under **Drives** through GIO. Click an unmounted volume to mount it, or use the eject button to safely unmount a drive. If a drive or open folder disappears while browsing or previewing, Grabbler recovers to an available folder without crashing.

Enter an absolute path, a path starting with `~/`, or a local URI such as `file:///tmp/Work%20files`. **Tab** completes folders on demand. For an already mounted drive, type the beginning of its display name and press **Tab**. Only mounts with a local path are available. If more than 64 folders match, type a longer prefix. **Enter** opens the folder and **Escape** cancels the edit.

Back and Forward restore your search, keyboard focus, scroll position and selected files that still exist and match the current filters. Each window remembers up to 48 previous locations in memory. Closing it clears that history.

## Sort and filter

![Grabbler 0.4.1 showing quick filters and sorting on Wayland](docs/screenshots/filters.png)

Open the menu next to Search with **Ctrl+Shift+F**. A quick filter narrows the current folder or Recent list. Choose **Recordings** for audio and video. You can still navigate folders and search by name. When an app requests specific file types, both filters apply. **Alt+0** clears only the quick filter.

**Automatic** lists the newest files first in Recent and sorts items in folders by name, with `clip2` before `clip10`. Choose **Name**, **Modified**, **Size** or **Type** to set a specific order. The arrow switches direction. Uncheck **Folders first** to mix files and folders. These choices last for the current picker window.

Grabbler hides files ending in `.part` or `.crdownload` by default. Press **Ctrl+H** to show them. When a download finishes and its name changes, the list updates without selecting the new file.

## Paste a screenshot

![Grabbler 0.4.0 reviewing a pasted screenshot in standalone Copy mode](docs/screenshots/clipboard.png)

Copy a screenshot, then choose **Paste image** or press **Ctrl+V** in Grabbler. The in-window preview shows the dimensions and file size. Edit the name without its extension and press **Enter** to confirm. **Paste again** replaces the draft. **Discard** or **Escape** returns to the previous view.

- **Copy file** puts a file selection on the clipboard. Until you confirm, the original clipboard stays available. In a portal upload dialog, **Use image** returns a local file URI. In CLI mode it prints the path.
- Grabbler reads the clipboard only when asked. It accepts PNG, JPEG, WebP and BMP clipboard images, in-process GTK textures, and single copied image files (`GdkFileList` / `text/uri-list`). Pressing **Ctrl+V** imports an image even while Search or the filename field has focus, while plain text still pastes normally into text fields. Limits are 48 MiB, 32 megapixels and 16,384 pixels per side. The preview uses glycin.
- An unchanged image keeps its original bytes, including any metadata. For PNG and JPEG you can randomize the name, strip metadata, resize it or use JPEG compression. If a filter requires JPEG, choose **Quality** or **Target size** explicitly. Transparency becomes white.
- Drafts use the same private cache as share copies. Discarding removes the draft. Confirmed files remain available after the picker closes. Grabbler keeps no clipboard history. Disable **Paste image** in Settings to hide the action and disable its shortcut.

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

Grabbler handles ordinary OpenFile requests with its own UI, including filters and multi-select. Folder requests, SaveFile, SaveFiles and nonempty application choices use GTK's in-process chooser. Results are local file URIs. The backend stays running after activation. Wayland parent handles are supported where the compositor allows it. X11 parent positioning and remote locations are still pending.

## Checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
tests/portal.sh target/release/grabbler
```

The smoke test needs a standard Arch install of xdg-desktop-portal, python-gobject, xorg-server-xvfb, xorg-xauth, xdotool and dbus. It runs the public portal on a private session bus and X display with temporary files. With no argument it uses the debug build. Install ImageMagick to exercise JPEG conversion and metadata stripping in the tests. It doesn't test Flatpak document grants, real compositor parenting or browser settings.

## Roadmap

### 0.4.0 · Attach a screenshot from the clipboard

- [x] Read PNG on demand, validate size and dimensions, and show a scaled preview with an editable name.
- [x] Reuse private drafts, sharing controls, active file filters and the existing CLI, Copy and portal delivery paths.
- [x] Add a setting for clipboard import and test cancellation, repeated paste, transparent 4K PNG, malformed data, text input and JPEG conversion on a private session bus.
- [x] Verify a Firefox attachment on Wayland.
- [ ] Verify that a sandboxed client can read the confirmed file through a Flatpak document grant.

Later sections are proposals, grouped by the problems they solve. Keep the common path fast, keep expensive tools optional, and always make it clear which file the receiving app will get.

### High priority · Make Grabbler a dependable default picker

#### Portal setup and recovery

- [ ] Add an embedded **Desktop integration** page with the current desktop, active file chooser, effective configuration path and a Test dialog button. Show when the backend or activation service is missing.
- [ ] Offer **Set as default** with a preview of the exact change. Preserve unrelated portal choices, comments and desktop-specific overrides. Never change portal preferences merely by installing or launching Grabbler.
- [ ] Add **Restore previous picker**. Record what Grabbler changed and preserve subsequent user edits. Handle an existing user file, inherited defaults, a read-only config and a missing previous backend.
- [ ] Explain which applications use portals and which use private dialogs. Include a short troubleshooting guide for Firefox, Chromium, Electron and Flatpak.
- [ ] Add a read-only `grabbler --doctor` report for portal registration, preferred backend, GTK version, renderer and optional helpers. Exclude filenames, clipboard contents and personal paths by default.

#### Open, save and folder dialogs

- [ ] Bring folder selection into the Grabbler interface. Support choosing the current directory, creating a folder, selecting multiple folders where requested and navigating without accidentally confirming.
- [ ] Implement a matching Save As view with suggested folder and filename, extension handling, overwrite confirmation, writable-directory errors and a visible destination.
- [ ] Handle SaveFiles with a preview of the proposed names and an explicit collision policy. Test repeated names, existing files, symlinks and invalid path components.
- [ ] Render application-supplied checkboxes and dropdowns inside Grabbler and return their IDs and values unchanged. Keep [the GTK fallback](src/native.rs) for requests the custom views cannot handle yet.
- [ ] Verify parent positioning, focus return and modal behavior on Wayland and X11. Check two simultaneous requests, a caller closing its window and a portal Request.Close during conversion.
- [ ] Test Flatpak document grants with a real sandbox. Confirm that selected files and prepared copies remain readable after closing the picker and that Save As grants the intended access.

### High priority · Find the right file faster

#### Navigation and search

- [x] Extend Back and Forward history with mouse side buttons. Restore the query, focus, selection and scroll offset for each location.
- [x] Make the path heading clickable breadcrumbs. Ctrl+L should open a location field with completion for absolute paths, `~/`, pasted file URIs and mounted drives.
- [x] Add pinning, reordering and renaming of sidebar bookmarks. Pick up standard GTK bookmarks and XDG folders, including localized names.
- [x] Add mounted volumes, removable drives and an eject action through GIO. Recover gracefully if a drive disappears during browsing or preview.
- [x] Add sorting by name, modified time, size and type, with ascending/descending order, natural numeric sorting and an optional folders-first rule.
- [ ] Add fuzzy matching with exact and prefix matches ranked first. Highlight matched characters and keep the selected result stable as more results arrive.
- [x] Add quick filters for images, recordings, documents and archives. Intersect them with the requesting app’s file filters.
- [ ] Support queries such as `ext:png`, `size:<10MB` and `today`. Show active filters as removable chips and explain why a result is excluded.
- [ ] Offer an explicit **Search subfolders** action. Stream results, cancel stale searches, skip symlink loops and avoid traversing network mounts without an explicit request.

#### Recent and downloads

- [ ] Let users choose which folders feed Recent, including custom screenshot paths, OBS recordings, game clips and browser download folders. Offer a configurable item limit.
- [ ] Distinguish files added recently from files modified recently. A download with an old embedded timestamp should still be easy to find.
- [x] Hide partial downloads such as `.part` and `.crdownload` by default. Update the list when a download finishes without moving the user’s selection.
- [ ] Group by Just now, Today, Yesterday and Earlier. Show the source folder and enough of the full path to distinguish identical filenames.
- [ ] Add **Use newest compatible file** with a preview and explicit confirmation. Never attach a newly arrived file automatically.
- [ ] Allow per-folder exclusions and a private mode that starts in a chosen folder with Recent and thumbnail generation disabled.

### High priority · Share several files in one go

- [ ] Build a selection tray for multi-select requests and Copy mode. Collect files across folders and searches, reorder them, remove individual items and show total size.
- [ ] Support dragging the whole selection out of Grabbler and dropping files into the tray. Highlight missing, duplicate and incompatible files before confirmation.
- [ ] Extend the context menu with Copy URI and an Open with application chooser alongside the existing default-app action.
- [ ] Extend Share a copy to batches. Show per-file progress, errors and cancellation, and let users review the final list before returning it.
- [ ] Give each prepared file a unique random name or use a pattern such as `holiday-001.jpg`. Preview names and resolve collisions without modifying originals.
- [ ] Offer a ZIP copy of a selection when the destination accepts archives. Avoid leaking absolute paths and handle duplicate basenames.
- [ ] Add reusable sharing presets for a size limit, output format, maximum edge, metadata policy and naming. Make presets editable and show every transformation before applying it.

### Media tools · More control without opening an editor

#### Images and privacy

- [ ] Compare original and prepared images side by side, with dimensions, byte counts, zoom and a transparency checkerboard. Warn when the new file is larger.
- [ ] Extend target-size mode with optional downscaling when quality alone cannot meet the limit. Let users set a minimum quality and approve the proposed dimensions.
- [ ] Add lossless PNG optimization, WebP to PNG, HEIC/AVIF to JPEG and optional WebP/AVIF output. Preserve transparency where supported and warn before flattening or dropping animation.
- [ ] Offer crop, rotate, flip and a solid redaction tool for screenshots. Export a flattened copy and verify that redacted pixels cannot be recovered from layers or embedded thumbnails.
- [ ] Add a metadata inspector with before/after checks for GPS, camera identity, EXIF, XMP, IPTC, comments and embedded thumbnails. Explain what remains and when stripping a colour profile changes appearance.
- [ ] Investigate lossless JPEG metadata removal with orientation correction. Keep full re-encoding available when a clean pixel-only export is wanted.
- [ ] Add a cache page with disk usage, retention options and Clear expired copies. Warn before deleting a recent copy another application may still be reading.

#### Video, audio and documents

- [ ] Add optional FFmpeg support for trimming a clip, removing audio, extracting a frame, converting a short clip to GIF and creating a compatible MP4.
- [ ] Fit video to a target size using duration and audio bitrate, then verify the finished file. Show progress, allow cancellation and explain when a shorter clip or lower resolution is needed.
- [ ] Offer audio extraction, format conversion and a short waveform preview. Keep playback manual and stop it immediately when the preview closes.
- [ ] Add PDF page selection, splitting, merging and image-to-PDF export. Show page order, final size and a warning before a transformation invalidates a signature.
- [ ] Investigate format-specific metadata cleanup for audio, video and PDFs. Test chapter names, attachments, cover art, annotations and document properties before claiming a format is supported.
- [ ] Add optional local OCR for copying text from screenshots and scanned PDFs. Keep recognition off until requested.

### Preview, appearance and accessibility

- [ ] Add a grid view and a resizable preview pane alongside the current list. Keep selection stable when changing layout and make thumbnail size configurable.
- [ ] Let Space open a preview that follows Left/Right navigation. Add zoom, pan, fit-to-window, actual pixels and an option to keep previews inside the picker.
- [ ] Extend PDF previews beyond page one, add video scrubbing and show audio duration. Load only the requested page or frame.
- [ ] Improve text previews with line numbers, optional syntax highlighting, encoding hints and an explicit Load more action. Show archive contents without extracting them.
- [ ] Add independent light, dark and system theme choices, custom accent colours, adjustable corner radius, row spacing, font scale and reduced motion.
- [ ] Make sidebar sections collapsible and reorderable. Add a narrow-window layout that keeps Confirm, Cancel and the active file filter reachable.
- [ ] Add a searchable shortcut reference, configurable bindings and conflict detection. Keep standard editing shortcuts available in every text field.
- [ ] Check keyboard-only navigation, screen-reader labels, visible focus, contrast and long translated strings. Prepare UI strings for localization and right-to-left layouts.
- [ ] Compare Adwaita, Colloid and other icon themes at 100%, 125%, 150% and 200% scaling. Include 3840×2160 at 150%, mixed-DPI displays and moving the picker between monitors.

### Performance and reliability · Check every release

- [ ] Record cold start, time to first usable row, time to finish loading, idle CPU, RSS, PSS and private dirty memory. Measure helper processes separately. Compare the same files, display scale, theme and renderer.
- [ ] Benchmark empty folders, normal Recent, 10,000 files, 100,000 files and a folder of high-resolution photos. Track memory after leaving each folder and after repeated open/close cycles.
- [ ] Profile the remaining Cairo memory cost on a real 4K Wayland desktop. Explore a 40–50 MiB small-folder RSS goal while tracking shared libraries, display buffers and private allocations separately.
- [ ] Compare Cairo and the system renderer for scrolling, startup time, CPU, RAM and dedicated GPU memory. Keep the lightweight default unless measurements justify changing it.
- [ ] Cancel obsolete thumbnail, search and compression work when the user changes selection, moves the slider or closes the page. Terminate stalled helpers and remove partial outputs.
- [ ] Evaluate a small, bounded thumbnail cache keyed by file identity, modification time and requested size. Reuse valid desktop thumbnails where possible. Keep disk caching opt-in.
- [ ] Test malformed images, extremely large dimensions, empty files, unreadable directories, disappearing files, missing helpers, disk-full errors and filenames containing newlines or non-UTF-8 bytes.
- [ ] Keep the portal idle path cheap. Check whether memory returns after the last dialog closes and test safe idle shutdown with D-Bus reactivation.
- [ ] Add regression tests for stale preview results, changing target size during encoding, settings persistence, cancelled share copies and cleanup after interrupted operations.
- [ ] Automate build, formatting, Clippy, unit tests and private portal smoke tests. Run a small visual regression suite for the picker, embedded settings and Share a copy.
- [ ] Maintain a desktop test matrix for Hyprland, GNOME, Plasma, Sway and niri across Arch-based systems. Cover Firefox, Chromium, Electron, GTK, Qt and Flatpak clients and record which actually use the portal.

### Optional integrations and experiments

- [ ] Add a NUL-delimited CLI output mode for scripts, plus title, filter, starting directory, folder and save options. Document exit codes and provide Fish examples.
- [ ] Support remote GIO locations with explicit local staging, transfer progress, cancellation and clear write-back behavior. Test offline mounts before enabling them by default.
- [ ] Offer a standalone drop shelf that can collect files from multiple apps and reopen with a shortcut. Keep it independent of the portal process.
- [ ] Add an optional CLS launcher or shortcut integration that opens Recent, the clipboard or a named preset. Keep Grabbler fully usable without CLS.
- [ ] Explore a local send-to-phone action through an installed sharing tool. Show the recipient and require confirmation before any external transfer.
- [ ] Prototype a command palette for actions on the current selection. Rank compatible actions first and explain when an optional helper is missing.

## License

MIT. Keep the copyright and permission notice with copies or substantial portions of the software.
