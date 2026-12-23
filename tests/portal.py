"""Run only via portal.sh in a disposable X session."""
import os
from pathlib import Path
import shutil
import subprocess

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("GdkPixbuf", "2.0")
from gi.repository import Gdk, GdkPixbuf, Gio, GLib, Gtk

assert os.environ["XDG_CURRENT_DESKTOP"] == "Test"
home = Path.home()
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
loop = GLib.MainLoop()
responses = []
variant = GLib.Variant


def response(_bus, _sender, path, _interface, _member, args):
    responses.append((path, *args.unpack()))
    loop.quit()


bus.signal_subscribe("org.freedesktop.portal.Desktop", "org.freedesktop.portal.Request",
                     "Response", None, None, 0, response)


def choose(method, options, keys, expected, code=0, on_open=None):
    handle, = bus.call_sync(
        "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser", method,
        variant("(ssa{sv})", ("", "GrabblerTest", options)), None, 0, 10000
    ).unpack()
    subprocess.run(["xdotool", "search", "--sync", "--onlyvisible", "--name",
                    "^GrabblerTest$", "windowfocus"], check=True)
    if on_open:
        on_open()
    # Keep dispatching GDK clipboard requests while sending keys.
    with subprocess.Popen(["xdotool", "sleep", "0.5", *keys.split()]) as driver:
        loop.run()
        assert driver.wait() == 0
    path, status, result = responses.pop()
    assert path == handle and status == code, (path, status, result)
    if expected is not None:
        assert sorted(result.get("uris", [])) == sorted((home / f).as_uri() for f in expected), result
    print("PASS", method, expected if expected is not None else "temporary file", flush=True)
    return result


choose("OpenFile", {}, "key Escape", [], 1)
choose("OpenFile", {}, "key ctrl+f o t h e r Return",
       ["Downloads/other.txt"])
files = ["Downloads/one file.txt", "Downloads/other.txt"]
result = choose("OpenFile", {"multiple": variant("b", True),
                "filters": variant("a(sa(us))", [("Text", [(0, "*.txt")])])},
                "key ctrl+a ctrl+Return", files)
assert result["current_filter"][0] == "Text"
choose("SaveFile", {"current_name": variant("s", "new.txt")}, "key Return", ["new.txt"])
choose("OpenFile", {"directory": variant("b", True)}, "key Return", ["."])
choose("SaveFiles", {"files": variant("aay", [b"a.png\0", b"b.png\0"])},
       "key Return", ["a.png", "b.png"])
assert not (home / "new.txt").exists()
options = {"choices": variant("a(ssa(ss)s)", [
    ("meta", "Include metadata", [], "true"),
    ("format", "Format", [("txt", "Text"), ("md", "Markdown")], "md")
]), "current_name": variant("s", "note.md")}
result = choose("SaveFile", options, "key Return", ["note.md"])
assert dict(result["choices"]) == {"meta": "true", "format": "md"}, result


# Opening Settings and returning must preserve the current selection.
text_only = {"filters": variant("a(sa(us))", [("Text", [(0, "other.txt")])])}
choose("OpenFile", text_only,
       "key Home ctrl+comma sleep 0.2 key Escape ctrl+Return", ["Downloads/other.txt"])

original = home / "Downloads/private.csv"
original.write_text("unchanged")
result = choose("OpenFile", {"filters": variant("a(sa(us))", [("Text", [(0, "*.csv")])])},
                "key Home ctrl+shift+s sleep 0.2 key Tab Tab Return", None)
uri, = result["uris"]
copy = Path.from_uri(uri)
assert copy.is_relative_to(Path(os.environ["XDG_CACHE_HOME"]) / "grabbler/shares")
assert copy.name != original.name and copy.suffix == ".csv"
assert copy.read_text() == original.read_text() == "unchanged"

# Own the clipboard on the private X server. No clipboard manager is needed.
Gtk.init()
clipboard = Gdk.Display.get_default().get_clipboard()
shares = Path(os.environ["XDG_CACHE_HOME"]) / "grabbler/shares"
before = set(shares.iterdir())
pixels = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, True, 8, 3840, 2160)
pixels.fill(0x9955BB80)
ok, png = pixels.save_to_bufferv("png", [], [])
assert ok
clipboard.set_content(Gdk.ContentProvider.new_for_bytes("image/png", GLib.Bytes.new(png)))
paste = "key ctrl+v sleep 1 "
choose("OpenFile", {}, paste + "key Escape Escape", [], 1)
choose("OpenFile", text_only, "key Home " + paste + "key Escape ctrl+Return",
       ["Downloads/other.txt"])
assert set(shares.iterdir()) == before, "Cancelled clipboard image was retained"

result = choose("OpenFile", {}, paste + paste + "key Return", None)
image = Path.from_uri(result["uris"][0])
assert image.parent.parent == shares and image.name == "Screenshot.png"
assert image.read_bytes() == png and clipboard.is_local()
assert set(shares.iterdir()) == before | {image.parent}, "Repeated paste leaked a draft"

if shutil.which("magick"):
    jpeg = {"filters": variant("a(sa(us))", [("JPEG", [(0, "*.jpeg")])])}
    result = choose("OpenFile", jpeg, paste +
                    "key space sleep 0.2 key Down Return sleep 2.5 key Tab Tab Return", None)
    converted = Path.from_uri(result["uris"][0])
    assert converted.suffix == ".jpeg" and converted.read_bytes().startswith(b"\xff\xd8")
    assert set(shares.iterdir()) == before | {image.parent, converted.parent}
    assert clipboard.is_local()

before = set(shares.iterdir())
clipboard.set_content(Gdk.ContentProvider.new_for_bytes("image/png", GLib.Bytes.new(png[:32])))
choose("OpenFile", {}, paste + "key Escape Escape", [], 1)
assert set(shares.iterdir()) == before, "Truncated PNG left a draft"

clipboard.set_content(Gdk.ContentProvider.new_for_value("other"))
choose("OpenFile", {}, paste + "key Escape ctrl+f ctrl+v sleep 0.3 key Return",
       ["Downloads/other.txt"])

# Quick filters must only narrow the requesting app's filter.
downloads = home / "Downloads"
(downloads / "report.pdf").write_bytes(b"%PDF-1.7")
(downloads / "report.txt").write_text("notes")
(downloads / "report.zip").write_bytes(b"PK\x03\x04")
reports = {"multiple": variant("b", True),
           "filters": variant("a(sa(us))", [("Reports", [(0, "report*.txt"), (0, "*.zip")])])}
result = choose("OpenFile", reports, "key alt+3 ctrl+a ctrl+Return", ["Downloads/report.txt"])
assert result["current_filter"][0] == "Reports"
choose("OpenFile", reports, "key alt+4 ctrl+a ctrl+Return", ["Downloads/report.zip"])
choose("OpenFile", reports, "key alt+1 alt+0 ctrl+a ctrl+Return",
       ["Downloads/report.zip", "Downloads/report.txt"])

# Partial downloads are hidden by default. A completed download should appear
# without changing which file Ctrl+Enter returns.
for name in ["transfer.txt", "transfer.txt.part", "transfer.txt.crdownload"]:
    (downloads / name).write_text("sample")
transfers = {"filters": variant("a(sa(us))", [("Transfers", [(0, "transfer*")])]),
             "multiple": variant("b", True)}
choose("OpenFile", transfers, "key ctrl+a ctrl+Return", ["Downloads/transfer.txt"])
choose("OpenFile", transfers, "key ctrl+h ctrl+a ctrl+Return",
       ["Downloads/transfer.txt", "Downloads/transfer.txt.part", "Downloads/transfer.txt.crdownload"])


def finish_download():
    subprocess.run(["xdotool", "sleep", "0.5", "key", "Home", "sleep", "0.2"], check=True)
    (downloads / "transfer.txt.part").rename(downloads / "transfer-new.txt")


choose("OpenFile", transfers, "sleep 0.5 key ctrl+Return", ["Downloads/transfer.txt"],
       on_open=finish_download)

# Sort by name descending using only the keyboard. Search must take the
# first visible result in this order, even after reopening the menu.
for number in [10, 2]:
    (downloads / f"clip{number}.txt").write_text("clip")
choose("OpenFile", {},
       "key ctrl+shift+f sleep 0.3 key Tab Tab Tab Tab Tab space sleep 0.3 "
       "key Down Return sleep 0.3 key Tab space Escape sleep 0.3 "
       "key ctrl+shift+f sleep 0.3 key Escape ctrl+f c l i p Return",
       ["Downloads/clip10.txt"])

# A local URI with an escaped space must go to the location field, even when
# image import is enabled. The caller's filter still applies in that folder.
work = home / "Documents/Work files"
work.mkdir(parents=True)
(work / "sample.txt").write_text("ok")
(work / "excluded.csv").write_text("no")
clipboard.set_content(Gdk.ContentProvider.new_for_value(work.as_uri()))
texts = {"multiple": variant("b", True),
         "filters": variant("a(sa(us))", [("Text", [(0, "*.txt")])])}
go = "key ctrl+l ctrl+v sleep 0.3 key Return sleep 0.6 "
choose("OpenFile", texts, go + "key ctrl+a ctrl+Return", ["Documents/Work files/sample.txt"])

# Enter opens a directory, and Escape from a bad location keeps the selection.
clipboard.set_content(Gdk.ContentProvider.new_for_value("~/Documents/Wo"))
choose("OpenFile", texts,
       "key ctrl+l ctrl+v sleep 0.3 key Tab sleep 0.4 key Return sleep 0.6 "
       "key Home ctrl+l slash b a d slash p a t h Return sleep 0.3 key Escape ctrl+Return",
       ["Documents/Work files/sample.txt"])

# Navigate away from a filtered multiselection and restore it by path.
clipboard.set_content(Gdk.ContentProvider.new_for_value(str(work)))
choose("OpenFile", texts, "key ctrl+f c l i p sleep 0.3 key alt+0 ctrl+a " + go +
       "key alt+Left sleep 0.5 key ctrl+Return",
       ["Downloads/clip2.txt", "Downloads/clip10.txt"])
choose("OpenFile", texts, go + "key Home mousemove 400 250 click 8 sleep 0.5 "
       "click 9 sleep 0.5 key ctrl+Return", ["Documents/Work files/sample.txt"])
# The search entry regains focus and the previous query after going back.
choose("OpenFile", texts, "key ctrl+f c l i p 2 sleep 0.3 " + go +
       "key alt+Left sleep 0.6 key Return", ["Downloads/clip2.txt"])

# Clipboard JPEG image paste, focused-search paste, and copied image file paste.
small = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, 320, 200)
small.fill(0x3377AAFF)
ok, jpg = small.save_to_bufferv("jpeg", ["quality"], ["85"])
assert ok
clipboard.set_content(Gdk.ContentProvider.new_for_bytes("image/jpeg", GLib.Bytes.new(jpg)))
result = choose("OpenFile", {}, "key ctrl+f sleep 0.2 " + paste + "key Return", None)
pasted_jpg = Path.from_uri(result["uris"][0])
assert pasted_jpg.parent.parent == shares and pasted_jpg.name == "Screenshot.jpg"
assert pasted_jpg.read_bytes() == jpg

copied_img = downloads / "Holiday Shot.png"
ok, small_png = small.save_to_bufferv("png", [], [])
assert ok
copied_img.write_bytes(small_png)
file_list = Gdk.FileList.new_from_array([Gio.File.new_for_path(str(copied_img))])
clipboard.set_content(Gdk.ContentProvider.new_for_value(file_list))
result = choose("OpenFile", {}, "key ctrl+f sleep 0.2 " + paste + "key Return", None)
pasted_file = Path.from_uri(result["uris"][0])
assert pasted_file.parent.parent == shares and pasted_file.name == "Holiday Shot.png"
assert pasted_file.read_bytes() == small_png and copied_img.read_bytes() == small_png

# Pin and unpin bookmarks via Ctrl+D while preserving non-local GTK bookmarks.
bookmarks_file = Path(os.environ["XDG_CONFIG_HOME"]) / "gtk-3.0/bookmarks"
bookmarks_file.parent.mkdir(parents=True, exist_ok=True)
bookmarks_file.write_text("sftp://example.org/share Remote\n")
choose("OpenFile", {"current_folder": variant("ay", bytes(work) + b"\0")},
       "key ctrl+d sleep 0.3 key Escape", [], 1)
saved = bookmarks_file.read_text().splitlines()
assert "sftp://example.org/share Remote" in saved
assert work.as_uri() in saved
choose("OpenFile", {"current_folder": variant("ay", bytes(work) + b"\0")},
       "key ctrl+d sleep 0.3 key Escape", [], 1)
saved = bookmarks_file.read_text().splitlines()
assert saved == ["sftp://example.org/share Remote"], saved

# Recover gracefully when the currently open folder disappears during browsing.
ephemeral_parent = home / "Documents/TempMount"
ephemeral = ephemeral_parent / "Disappearing"
ephemeral.mkdir(parents=True)
(ephemeral_parent / "survivor.txt").write_text("ok")
(ephemeral / "gone.txt").write_text("bye")


def remove_open_folder():
    subprocess.run(["xdotool", "sleep", "0.5"], check=True)
    shutil.rmtree(ephemeral)


choose("OpenFile", {"current_folder": variant("ay", bytes(ephemeral) + b"\0")},
       "sleep 0.6 key Home ctrl+Return", ["Documents/TempMount/survivor.txt"],
       on_open=remove_open_folder)

# Cross-folder selection tray: collect files from two folders with Ctrl+B and confirm.
clipboard.set_content(Gdk.ContentProvider.new_for_value(str(work)))
choose("OpenFile", {"multiple": variant("b", True),
                    "filters": variant("a(sa(us))", [("Text", [(0, "*.txt")])])},
       "key ctrl+f o t h e r sleep 0.3 key alt+0 ctrl+a ctrl+b sleep 0.3 "
       + go + "key Home ctrl+b sleep 0.3 key ctrl+Return",
       ["Downloads/other.txt", "Documents/Work files/sample.txt"])

# Batch Share copies from a multi-selection creates private random copies without touching originals.
before = set(shares.iterdir())
result = choose("OpenFile", texts,
                "key ctrl+f c l i p sleep 0.3 key alt+0 ctrl+a ctrl+shift+s sleep 0.4 key Return",
                None)
batch_paths = [Path.from_uri(u) for u in result["uris"]]
assert len(batch_paths) == 2
assert len({p.name for p in batch_paths}) == 2
for p in batch_paths:
    assert p.is_relative_to(shares) and p.suffix == ".txt"
    assert p.read_text() == "clip"
assert set(shares.iterdir()) == before | {batch_paths[0].parent}

# Batch Share copies from a cross-folder tray with a sequential naming pattern.
clipboard.set_content(Gdk.ContentProvider.new_for_value(str(work)))
result = choose("OpenFile", {"multiple": variant("b", True),
                             "filters": variant("a(sa(us))", [("Text", [(0, "*.txt")])])},
                "key ctrl+f o t h e r sleep 0.3 key alt+0 ctrl+a ctrl+b sleep 0.3 "
                + go + "key Home ctrl+b sleep 0.3 key ctrl+shift+s sleep 0.4 "
                "key shift+Tab space sleep 0.2 key Down Return sleep 0.3 "
                "key Tab ctrl+a h o l i d a y minus 0 0 1 sleep 0.3 key Return",
                None)
seq_paths = [Path.from_uri(u) for u in result["uris"]]
assert [p.name for p in seq_paths] == ["holiday-001.txt", "holiday-002.txt"], seq_paths
assert seq_paths[0].read_text() == (downloads / "other.txt").read_text()
assert seq_paths[1].read_text() == "ok"

# Fuzzy search ranks exact and prefix matches before subsequence matches.
search_dir = home / "Documents/SearchLab"
nested = search_dir / "deep/nested"
nested.mkdir(parents=True)
(search_dir / "r_e_p_o_r_t.txt").write_text("fuzzy")
(search_dir / "report-draft.txt").write_text("prefix")
(search_dir / "report.txt").write_text("exact")
(search_dir / "big.png").write_bytes(b"\x89PNG" + b"0" * 5000)
(search_dir / "tiny.png").write_bytes(b"\x89PNG" + b"0" * 40)
(nested / "hidden-treasure.png").write_bytes(b"\x89PNG" + b"0" * 80)
# Circular symlink must never hang subfolder search.
(nested / "loop").symlink_to(search_dir)

choose("OpenFile", {"current_folder": variant("ay", bytes(search_dir) + b"\0")},
       "key ctrl+f r e p o r t sleep 0.3 key Return",
       ["Documents/SearchLab/report.txt"])

# Fuzzy subsequence match finds non-contiguous characters.
choose("OpenFile", {"current_folder": variant("ay", bytes(search_dir) + b"\0")},
       "key ctrl+f r p d f t sleep 0.3 key Return",
       ["Documents/SearchLab/report-draft.txt"])

# Structured queries filter by extension, size, and date.
choose("OpenFile", {"current_folder": variant("ay", bytes(search_dir) + b"\0")},
       "key ctrl+f e x t colon p n g space s i z e colon less 1 k b space t o d a y sleep 0.4 key Return",
       ["Documents/SearchLab/tiny.png"])

# Explicit Search subfolders (Alt+S) streams nested matches and skips symlink loops.
choose("OpenFile", {"current_folder": variant("ay", bytes(search_dir) + b"\0")},
       "key ctrl+f t r e a s u r e space e x t colon p n g sleep 0.2 key alt+s sleep 0.8 key Return",
       ["Documents/SearchLab/deep/nested/hidden-treasure.png"])
