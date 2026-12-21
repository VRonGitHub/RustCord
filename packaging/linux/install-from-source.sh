#!/bin/sh
# Builds this checkout and installs it for you only, in place of a RustCord that
# install.sh put in ~/.local/bin. Unlike install.sh it doesn't record the
# program for RustCord's updater, and removes the record if there is one: an
# update from the official releases would replace this build and drop whatever
# this fork adds (Rencord's ChatExporter and GifCache). Run it again to update.
# Settings, login and cache stay where they are.
set -eu

here=$(cd "$(dirname "$0")/../.." && pwd)
bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
data="${XDG_DATA_HOME:-$HOME/.local/share}"
record="$data/rustcord/install-path"

cd "$here"
cargo build --release --locked -p rustcord

mkdir -p "$bin"
# Copied beside the old program and renamed over it, which works while
# RustCord is running (it carries on with the old one until it restarts).
install -m 755 target/release/rustcord "$bin/.rustcord.new"
mv -f "$bin/.rustcord.new" "$bin/rustcord"
if [ -f "$record" ]; then
    rm -f "$record"
    echo "Self-updates are off for this build (removed $record)."
fi

entry="$data/applications/rustcord.desktop"
if [ ! -f "$entry" ]; then
    mkdir -p "$(dirname "$entry")" "$data/icons/hicolor/256x256/apps"
    install -m 644 apps/rustcord/assets/icon-256.png "$data/icons/hicolor/256x256/apps/rustcord.png"
    sed "s|^Exec=.*|Exec=\"$bin/rustcord\"|" packaging/linux/rustcord.desktop > "$entry"
    chmod 644 "$entry"
fi

echo "Installed $(git describe --tags --always --dirty 2>/dev/null || echo this build) as $bin/rustcord."
echo "Restart RustCord to use it (quit it from the tray first)."
