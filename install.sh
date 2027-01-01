#!/bin/sh
# Installs or removes runome-settings-daemon after it was built with "cargo build --release".
set -eu
cd "$(dirname "$0")"
built=${CARGO_TARGET_DIR:-target}/release
# Packages set DESTDIR to collect the files in a folder.
root=${DESTDIR:-}
files="\
755 $built/runome-settings-daemon /usr/bin/runome-settings-daemon
644 data/runome-settings-daemon.service /usr/lib/systemd/user/runome-settings-daemon.service
644 data/org.runome.Settings.service /usr/share/dbus-1/services/org.runome.Settings.service
644 data/org.freedesktop.impl.portal.desktop.runome.service /usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.runome.service
644 data/places.tsv /usr/share/runome/places.tsv
644 data/runome.portal /usr/share/xdg-desktop-portal/portals/runome.portal"

case ${1:-install} in
install)
    echo "$files" | while read -r _ source _; do
        [ -f "$source" ] || { echo "$source is missing, run 'cargo build --release' first" >&2; exit 1; }
    done
    echo "$files" | while read -r mode source place; do
        install -Dm"$mode" "$source" "$root$place"
    done
    ;;
remove)
    echo "$files" | while read -r _ _ place; do
        rm -f "$root$place"
    done
    ;;
*)
    echo "usage: ./install.sh [install|remove]" >&2
    exit 2
    ;;
esac
