"""Run only via portal.sh in a disposable X session."""
import os
from pathlib import Path
import subprocess

from gi.repository import Gio, GLib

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
    subprocess.run(["xdotool", "sleep", "0.5", *keys.split()], check=True)
    loop.run()
    path, status, result = responses.pop()
    assert path == handle and status == code, (path, status, result)
    assert sorted(result.get("uris", [])) == sorted((home / f).as_uri() for f in expected), result
    print("PASS", method, expected, flush=True)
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
