#!/usr/bin/env bash
# Register this checkout's release build without installing a portal backend.
set -euo pipefail
cd "$(dirname "$0")"
binary="$(pwd -P)/target/release/grabbler"
if [[ ! -x "$binary" ]]; then
    echo 'Build first with cargo build --release --locked' >&2
    exit 1
fi
apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$apps"
entry="$apps/grabbler.desktop"
if [[ -e "$entry" ]] && ! grep -qx 'X-Grabbler-Checkout=true' "$entry"; then
    echo "Existing launcher left untouched: $entry" >&2
    exit 1
fi
# Quote the path for the desktop entry Exec field, including field codes.
binary=${binary//\\/\\\\\\\\}
binary=${binary//\"/\\\\\"}
binary=${binary//\$/\\\\\$}
binary=${binary//\`/\\\\\`}
binary=${binary//%/%%}
tmp=$(mktemp "$apps/.grabbler.XXXXXX")
trap 'rm -f -- "$tmp"' EXIT
{
    while IFS= read -r line; do
        if [[ $line == Exec=* ]]; then
            printf 'Exec="%s" --copy\n' "$binary"
        else
            printf '%s\n' "$line"
        fi
    done < data/grabbler.desktop
    echo 'X-Grabbler-Checkout=true'
} > "$tmp"
chmod 644 "$tmp"
mv -fT "$tmp" "$entry"
echo "Installed $entry"
