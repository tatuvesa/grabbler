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


def choose(method, options, keys, expected, code=0):
    handle, = bus.call_sync(
        "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.FileChooser", method,
        variant("(ssa{sv})", ("", "GrabblerTest", options)), None, 0, 10000
    ).unpack()
    subprocess.run(["xdotool", "search", "--sync", "--onlyvisible", "--name",
                    "^GrabblerTest$", "windowfocus"], check=True)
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
                    "key space Down Return sleep 2 key Tab Tab Return", None)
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
