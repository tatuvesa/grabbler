#!/usr/bin/env bash
# Keep the user's display, bus, portal selection and recent-file list untouched.
set -euo pipefail
cd "$(dirname "$0")/.."
binary=$(realpath "${1:-target/debug/grabbler}")
test -x "$binary"
lab=$(mktemp -d)
trap 'rm -rf -- "$lab"' EXIT
export HOME="$lab" XDG_RUNTIME_DIR="$lab/run" XDG_CONFIG_HOME="$lab/config"
export XDG_DATA_HOME="$lab/data" XDG_CACHE_HOME="$lab/cache"
export XDG_DESKTOP_PORTAL_DIR="$lab/portals" XDG_CURRENT_DESKTOP=Test
export GDK_BACKEND=x11 GIO_USE_VFS=local GTK_A11Y=none GSK_RENDERER=cairo
unset WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS
mkdir -p "$lab"/{Downloads,Videos,Pictures/Screenshots,run,config,data/dbus-1/services,portals}
touch "$lab/Downloads/one file.txt" "$lab/Downloads/other.txt" "$lab/Pictures/photo.jpg"
cp data/grabbler.portal "$lab/portals/"
printf '[preferred]\ndefault=grabbler\n' > "$lab/portals/portals.conf"
service=org.freedesktop.impl.portal.desktop.grabbler.service
sed "s|/usr/bin/grabbler|\"$binary\"|" "data/$service" > "$lab/data/dbus-1/services/$service"
timeout 140 xvfb-run -a -s "-screen 0 1280x900x24" dbus-run-session -- python tests/portal.py
