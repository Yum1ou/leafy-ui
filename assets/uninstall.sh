#!/bin/sh
# Takes LeafyUI away, as the installer put it there:
#
#   sh /usr/local/share/leafyui/uninstall.sh
#
#   --keep-settings   leave your settings, wallpapers and web apps
#   --yes             ask nothing (settings go too, unless kept)
#
# The login screen that was there before Leafy Login comes back first. Your
# browser and shell get their own look and files back. Notes, music, pictures
# and programs installed along with LeafyUI (a browser, libraries) stay.
set -eu

say() { printf '%s\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }
need_cmd() { command -v "$1" >/dev/null 2>&1; }

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PREFIX=$(CDPATH= cd -- "$HERE/../.." && pwd)
YES=0
KEEP=0

root() {
    if [ "$(id -u)" -eq 0 ]; then "$@"
    elif need_cmd sudo; then sudo "$@"
    elif need_cmd doas; then doas "$@"
    else die "need root (sudo or doas) for: $*"; fi
}
# What belongs to the prefix: root only where it is not the user's own.
own() { if [ -w "$PREFIX/bin" ]; then "$@"; else root "$@"; fi; }

ask() { # question, answer without typing anything
    [ "$YES" -eq 0 ] || return 0
    printf '%s ' "$1"
    read -r reply </dev/tty || reply=n
    case "${reply:-$2}" in y*|Y*|t*|T*) return 0 ;; *) return 1 ;; esac
}

main() {
    while [ $# -gt 0 ]; do
        case "$1" in
            --keep-settings) KEEP=1 ;;
            --yes|-y) YES=1 ;;
            --help|-h) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
            *) die "unknown option: $1 (try --help)" ;;
        esac
        shift
    done
    [ -x "$PREFIX/bin/leafyui" ] && [ -f "$PREFIX/share/leafyui/commit" ] || die "no LeafyUI in $PREFIX"
    [ -z "${SUDO_USER:-}" ] || die "run it as yourself, without sudo: it asks when it needs it"

    say "This removes LeafyUI from $PREFIX."
    others=$(ls /usr/share/wayland-sessions /usr/share/xsessions /usr/local/share/wayland-sessions 2>/dev/null | grep '\.desktop$' | grep -v '^leafyui\.desktop$' || true)
    if [ -z "$others" ]; then
        say "No other desktop is installed here: after a restart there will be only a text console."
    fi
    ask "Go on? [y/N]" n || { say "Nothing was changed."; exit 0; }
    if [ "$KEEP" -eq 0 ] && ! ask "Delete your LeafyUI settings, downloaded wallpapers and web apps (with their logins) too? [Y/n]" y; then
        KEEP=1
    fi

    # The user's own files first: LeafyUI itself knows what it wrote there.
    if [ -x "$PREFIX/bin/leafy-app" ]; then
        "$PREFIX/bin/leafy-app" leave || die "nothing was removed"
    fi

    # The login screen: only once the one before is back does the rest go.
    if [ "$PREFIX" = /usr/local ] && [ -d /usr/local/lib/leafy-login ]; then
        say "==> bringing the previous login screen back"
        root sh "$HERE/login.sh" remove || die "the login screen could not be changed back; LeafyUI was left in place"
    fi

    say "==> removing LeafyUI"
    for b in leafyui leafyctl leafy-settings leafy-app leafy-files leafy-notes leafy-calc leafy-tasks leafy-gallery leafy-game; do
        own rm -f "$PREFIX/bin/$b"
    done
    data="${XDG_DATA_HOME:-$HOME/.local/share}"
    for a in settings calc tasks auto keys clock gallery files notes music store monitor walls game \
        ai draw edit video cut record studio picker clicker cookie aim chess dino sandbox write sheet show vector pdf fx; do
        own rm -f "$PREFIX/share/applications/leafy-$a.desktop"
        rm -f "$data/applications/leafy-$a.desktop"
    done
    own rm -f "$PREFIX/share/applications/leafyui.desktop" "$PREFIX/share/applications/leafyui-mimeapps.list" \
        "$PREFIX/share/xdg-desktop-portal/leafyui-portals.conf" "$PREFIX/share/wayland-sessions/leafyui.desktop" \
        "$PREFIX/share/icons/hicolor/scalable/apps/leafyui.svg"
    for size in 64 128 256 512; do
        own rm -f "$PREFIX/share/icons/hicolor/${size}x${size}/apps/leafyui.png"
    done
    if [ "$PREFIX" = /usr/local ] && [ -f /etc/ananicy.d/leafyui.rules ]; then
        root rm -f /etc/ananicy.d/leafyui.rules
    fi
    if [ "$PREFIX" = /usr/local ] && [ -f /etc/udev/rules.d/70-leafyui-dac.rules ]; then
        root rm -f /etc/udev/rules.d/70-leafyui-dac.rules
    fi
    if need_cmd gtk-update-icon-cache; then own gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" 2>/dev/null || true; fi
    if need_cmd update-desktop-database; then own update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true; fi

    # Folders with nothing left in them.
    for d in "$PREFIX/share/wayland-sessions" "$PREFIX/share/xdg-desktop-portal"; do
        own rmdir "$d" 2>/dev/null || true
    done

    rm -rf -- "${XDG_CACHE_HOME:-$HOME/.cache}/leafyui"
    # (With --user the program's folder is the user's data folder.)
    if [ "$PREFIX/share/leafyui" = "$data/leafyui" ]; then
        rm -rf -- "$data/leafyui/wallpapers" "$data/leafyui/apps"
        rm -f -- "$data/leafyui/commit" "$data/leafyui/login.sh" "$data/leafyui/uninstall.sh"
    else
        own rm -rf -- "$PREFIX/share/leafyui"
        rm -rf -- "$data/leafyui/apps"
    fi
    if [ "$KEEP" -eq 0 ]; then
        rm -rf -- "${XDG_CONFIG_HOME:-$HOME/.config}/leafyui" "$data/leafyui"
        rm -f -- "$data/leafyui-music-favs"
    else
        say "Your settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/leafyui"
    fi
    [ ! -d "$data/leafy-craft/setups" ] || say "Your Minecraft worlds are still in $data/leafy-craft"
    [ ! -d "$data/leafy-notes" ] || say "Your notes are still in $data/leafy-notes"

    say ""
    say "LeafyUI is gone. What is running now stays until you log out."
    say "Packages it was built with or uses were left alone, as other programs may need them:"
    say "  rust, seatd, greetd, LibreWolf... remove them with your package manager if you like."
}

# (All of it is read before the file is gone.)
main "$@"; exit 0
