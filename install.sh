#!/bin/sh
# LeafyUI universal installer.
#
#   sh install.sh                 # system install to /usr/local (asks for sudo)
#   sh install.sh --user          # install into ~/.local, no root
#   sh install.sh --prefix /usr   # custom prefix
#   sh install.sh --no-deps       # skip package installation
#   sh install.sh --no-browser    # without LibreWolf
#   sh install.sh --yes           # never prompt
#   sh install.sh --all-apps      # also the apps the Store otherwise builds
#   sh install.sh --as-is         # these sources, without looking for newer ones
#   sh install.sh --keep          # leave the cloned folder where it is
#   sh install.sh --build-only    # compile, put nothing in place
#   sh install.sh --install-only  # put in place what was compiled
#
# Works on any Linux with sh + a C toolchain: Arch/Artix/CachyOS, Debian/Ubuntu,
# Fedora, openSUSE, Void, Alpine, Gentoo, NixOS-is-not-supported-here.
# glibc and musl are both fine because the binaries are built locally.
# systemd, openrc, runit, s6 and dinit need no special handling: LeafyUI has no
# system service at all yet (the nested backend runs inside your session).

set -eu

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PREFIX=/usr/local
USER_INSTALL=0
INSTALL_DEPS=1
ASSUME_YES=0
ALL_APPS=0
BROWSER=1
# Apps nobody should have to look for in the Store.
MUST="edit record sandbox write sheet show vector pdf"
BUILD=1
INSTALL=1
VERSION=""
# The clone is taken away once everything is in place (see the end).
KEEP=0
# Build exactly what is here (set when this script has updated itself).
AS_IS=${LEAFY_AS_IS:-0}

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

need_cmd() { command -v "$1" >/dev/null 2>&1; }

run() {
    if [ "$(id -u)" -eq 0 ] || [ "$USER_INSTALL" -eq 1 ]; then
        "$@"
    elif need_cmd sudo; then
        sudo "$@"
    else
        die "need root (or sudo) for: $*"
    fi
}

# The newest sources first: a folder cloned long ago would put an old LeafyUI
# over a newer one.
for arg in "$@"; do
    case "$arg" in --as-is|--keep) KEEP=1 ;; esac
    case "$arg" in --as-is|--install-only|--version|--help|-h) AS_IS=1 ;; esac
done
if [ "$AS_IS" -eq 0 ] && [ -d "$HERE/.git" ] && need_cmd git &&
    [ "$(git -C "$HERE" rev-parse --abbrev-ref '@{u}' 2>/dev/null)" = origin/main ]; then
    if ! git -C "$HERE" fetch -q origin; then
        warn "GitHub does not answer; building the sources that are here"
    elif [ "$(git -C "$HERE" rev-list --count 'HEAD..@{u}')" -gt 0 ]; then
        say "==> there is a newer LeafyUI: updating this folder"
        # (cargo changes the lock file by itself.)
        git -C "$HERE" checkout -q -- Cargo.lock 2>/dev/null || true
        git -C "$HERE" merge -q --ff-only '@{u}' ||
            die "this folder has changes of its own; clone LeafyUI to a new one, or add --as-is"
        LEAFY_AS_IS=1 exec sh "$HERE/install.sh" "$@"
    fi
fi

while [ $# -gt 0 ]; do
    case "$1" in
        --user) USER_INSTALL=1; PREFIX="$HOME/.local"; shift ;;
        --prefix) [ $# -ge 2 ] || die "--prefix needs a path"; PREFIX=$2; shift 2 ;;
        --no-deps) INSTALL_DEPS=0; shift ;;
        --yes|-y) ASSUME_YES=1; shift ;;
        --all-apps) ALL_APPS=1; shift ;;
        --no-browser) BROWSER=0; shift ;;
        --as-is) AS_IS=1; shift ;;
        --keep) shift ;;
        --build-only) INSTALL=0; shift ;;
        --install-only) BUILD=0; INSTALL_DEPS=0; shift ;;
        # "COMMIT DATE" of these sources, given by `leafy-app update`.
        --version) [ $# -ge 2 ] || die "--version needs a commit and a date"; VERSION=$2; shift 2 ;;
        --help|-h)
            sed -n '2,26p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) die "unknown option: $1 (try --help)" ;;
    esac
done

if [ "$USER_INSTALL" -eq 1 ] && [ "$PREFIX" = /usr/local ]; then
    PREFIX="$HOME/.local"
fi

# ---------------------------------------------------------------------------
# 1. Identify the system
# ---------------------------------------------------------------------------
OS_ID=""
OS_LIKE=""
OS_MUSL=0
if [ -r /etc/os-release ]; then
    OS_ID=$(sed -n 's/^ID=//p' /etc/os-release | tr -d '"' | head -n1)
    OS_LIKE=$(sed -n 's/^ID_LIKE=//p' /etc/os-release | tr -d '"' | head -n1)
fi
if need_cmd ldd && ldd --version 2>&1 | grep -qi musl; then
    OS_MUSL=1
elif [ -e /lib/ld-musl-x86_64.so.1 ] || [ -e /lib/ld-musl-aarch64.so.1 ]; then
    OS_MUSL=1
fi
say "LeafyUI installer"
say "  system : ${OS_ID:-unknown} ${OS_LIKE:+(like $OS_LIKE)} $( [ "$OS_MUSL" -eq 1 ] && echo '(musl)' || echo '(glibc)' )"
say "  prefix : $PREFIX"

# ---------------------------------------------------------------------------
# 2. Build dependencies (only what this build actually needs)
# ---------------------------------------------------------------------------
pkg_install() {
    [ "$INSTALL_DEPS" -eq 1 ] || return 0
    if [ "$ASSUME_YES" -eq 1 ]; then
        YESFLAG=1
    else
        YESFLAG=0
    fi
    family=$1
    shift
    case "$family" in
        arch)
            # Only what is missing, and never `pacman -Sy` with single
            # packages: that upgrades a few of them past the rest of the
            # system, which Arch does not support.
            missing=$(pacman -T "$@") || true
            [ -n "$missing" ] || { say "  everything needed is already here"; return 0; }
            say "  missing: $(echo $missing)"
            if [ "$YESFLAG" -eq 1 ]; then
                # shellcheck disable=SC2086
                run pacman -S --needed --noconfirm $missing || warn "could not install: $(echo $missing). Update the system (pacman -Syu) and run this again"
            else
                # shellcheck disable=SC2086
                run pacman -S --needed $missing || {
                    say "  The package list is probably old; this needs a full system update."
                    # shellcheck disable=SC2086
                    run pacman -Syu --needed $missing || warn "could not install: $(echo $missing)"
                }
            fi
            ;;
        debian)
            run apt-get update -qq
            if [ "$YESFLAG" -eq 1 ]; then
                run apt-get install -y --no-install-recommends "$@"
            else
                run apt-get install --no-install-recommends "$@"
            fi
            ;;
        fedora) run dnf install -y "$@" ;;
        suse) run zypper --non-interactive install "$@" ;;
        void) run xbps-install -Sy "$@" ;;
        alpine) run apk add --no-cache "$@" ;;
        gentoo) run emerge --noreplace "$@" ;;
        *) warn "no package manager mapping for '$family'; install manually: $*" ;;
    esac
}

if need_cmd pacman; then FAMILY=arch
elif need_cmd apt-get; then FAMILY=debian
elif need_cmd dnf; then FAMILY=fedora
elif need_cmd zypper; then FAMILY=suse
elif need_cmd xbps-install; then FAMILY=void
elif need_cmd apk; then FAMILY=alpine
elif need_cmd emerge; then FAMILY=gentoo
else FAMILY=unknown; fi

if [ "$INSTALL_DEPS" -eq 1 ]; then
    case "$FAMILY" in
        arch) pkg_install arch rust pkgconf libxkbcommon mesa libglvnd libx11 wayland seatd libinput systemd-libs pam poppler ;;
        debian) pkg_install debian build-essential pkg-config rustc cargo libxkbcommon-dev libegl1-mesa-dev libgles2-mesa-dev libx11-dev libwayland-dev libseat-dev libinput-dev libudev-dev libgbm-dev libpam0g-dev poppler-utils ;;
        fedora) pkg_install fedora rust cargo gcc pkgconf-pkg-config libxkbcommon-devel mesa-libEGL-devel mesa-libGLES-devel libX11-devel wayland-devel libseat-devel libinput-devel systemd-devel mesa-libgbm-devel pam-devel poppler-utils ;;
        suse) pkg_install suse rust cargo gcc pkg-config libxkbcommon-devel Mesa-libEGL-devel Mesa-libGLESv2-devel libX11-devel wayland-devel libseat-devel libinput-devel libudev-devel libgbm-devel pam-devel poppler-tools ;;
        void) pkg_install void rust cargo pkgconf libxkbcommon-devel MesaLib-devel libX11-devel wayland-devel libseat-devel libinput-devel eudev-libudev-devel pam-devel poppler-utils ;;
        alpine) pkg_install alpine rust cargo build-base pkgconf libxkbcommon-dev mesa-dev libx11-dev wayland-dev libseat-dev libinput-dev eudev-dev mesa-gbm linux-pam-dev poppler-utils ;;
        gentoo) pkg_install gentoo dev-lang/rust virtual/pkgconf x11-libs/libxkbcommon media-libs/mesa x11-libs/libX11 dev-libs/wayland sys-libs/libseat virtual/libinput virtual/libudev media-libs/mesa sys-libs/pam app-text/poppler ;;
        *) warn "unknown distribution; ensure rust, gcc, pkg-config, libxkbcommon and mesa EGL/GLES are installed" ;;
    esac
fi

# ---------------------------------------------------------------------------
# 3. Build
# ---------------------------------------------------------------------------
if [ "$BUILD" -eq 1 ]; then
need_cmd cargo || die "cargo not found. Install Rust (https://rustup.rs) and re-run."

say "==> building (release, LTO, stripped)"
(
    cd "$HERE"
    # Never pass --locked blindly: an older shipped lockfile (or one generated
    # for a slightly different tree) makes cargo refuse with "cannot update
    # the lock file because --locked was passed". Try the fast offline path,
    # then fall back to regenerating the lock — compilation must succeed
    # either way.
    # Order: offline (everything cached) → online with the shipped lockfile
    # (the versions LeafyUI was tested with) → only as a last resort a fresh
    # lockfile. Regenerating first, as before, silently pulled in newer
    # dependency versions on every machine without a warm cache.
    build() {
        if [ "$ALL_APPS" -eq 1 ]; then
            cargo build --release "$@"
        else
            # leafy-app with what a desktop needs; the rest of our apps are
            # compiled one by one when the Store is asked for them.
            cargo build --release --workspace --exclude leafy-appwin "$@" &&
                cargo build --release -p leafy-appwin --no-default-features --features "base $MUST" "$@"
        fi
    }
    if build --offline 2>/dev/null; then
        :
    elif build; then
        :
    else
        warn "build with the shipped Cargo.lock failed; retrying with a fresh lockfile"
        cargo generate-lockfile && build
    fi
)
fi
[ "$INSTALL" -eq 1 ] || exit 0

BIN_UI="$HERE/target/release/leafyui"
BIN_CTL="$HERE/target/release/leafyctl"
[ -x "$BIN_UI" ] || die "build did not produce $BIN_UI"
[ -x "$BIN_CTL" ] || die "build did not produce $BIN_CTL"

# ---------------------------------------------------------------------------
# 4. Install
# ---------------------------------------------------------------------------
BIN_SETTINGS="$HERE/target/release/leafy-settings"
[ -x "$BIN_SETTINGS" ] || die "build did not produce $BIN_SETTINGS"

say "==> installing into $PREFIX"
run install -d "$PREFIX/bin" "$PREFIX/share/applications" "$PREFIX/share/leafyui"

run install -m 0755 "$BIN_UI" "$PREFIX/bin/leafyui"
run install -m 0755 "$BIN_CTL" "$PREFIX/bin/leafyctl"
run install -m 0755 "$BIN_SETTINGS" "$PREFIX/bin/leafy-settings"
# Files, Notes, Music, Gallery, Settings and Calculator are this one binary.
BIN_APP="$HERE/target/release/leafy-app"
[ -x "$BIN_APP" ] || die "build did not produce $BIN_APP"
run install -m 0755 "$BIN_APP" "$PREFIX/bin/leafy-app"
for bin in leafy-files leafy-notes leafy-calc leafy-tasks leafy-gallery leafy-game; do
    [ -x "$HERE/target/release/$bin" ] && run install -m 0755 "$HERE/target/release/$bin" "$PREFIX/bin/$bin"
done
run install -m 0644 "$HERE/assets/leafyui.desktop" "$PREFIX/share/applications/leafyui.desktop"
run install -m 0644 "$HERE/assets/leafy-settings.desktop" "$PREFIX/share/applications/leafy-settings.desktop"
run install -m 0644 "$HERE/assets/leafy-calc.desktop" "$PREFIX/share/applications/leafy-calc.desktop"
# Tasks (`leafyctl tasks`), automations and shortcuts (pages of Settings) have
# no Start menu entry; an older install's go away.
for app in tasks auto keys; do
    run rm -f "$PREFIX/share/applications/leafy-$app.desktop"
done
for app in clock fx gallery files notes music store monitor walls; do
    run install -m 0644 "$HERE/assets/leafy-$app.desktop" "$PREFIX/share/applications/leafy-$app.desktop"
done
for app in ai draw animate edit video cut record studio picker clicker cookie aim craft chess dino sandbox write sheet show vector pdf; do
    case " $MUST " in *" $app "*) have=1 ;; *) have=$ALL_APPS ;; esac
    if [ "$have" -eq 1 ]; then
        run install -m 0644 "$HERE/assets/leafy-$app.desktop" "$PREFIX/share/applications/leafy-$app.desktop"
    elif [ "$PREFIX" != "$HOME/.local" ] || [ ! -e "${XDG_DATA_HOME:-$HOME/.local/share}/leafyui/apps/leafy-$app" ]; then
        # From an older install, which had them all.
        run rm -f "$PREFIX/share/applications/leafy-$app.desktop"
    fi
done
# Defaults in a LeafyUI session only, under the user's own choices.
run install -m 0644 "$HERE/assets/leafyui-mimeapps.list" "$PREFIX/share/applications/leafyui-mimeapps.list"
# Which portal shows the file windows (the others need their own desktop).
run install -d "$PREFIX/share/xdg-desktop-portal"
run install -m 0644 "$HERE/assets/leafyui-portals.conf" "$PREFIX/share/xdg-desktop-portal/leafyui-portals.conf"

# What this is, for the question whether GitHub has something newer: the
# commit when the sources are exactly one, else the date of the newest file
# (an unpacked archive from GitHub has the date of its commit).
if [ -z "$VERSION" ]; then
    if [ -d "$HERE/.git" ] && need_cmd git && [ -z "$(git -C "$HERE" status --porcelain 2>/dev/null)" ]; then
        VERSION=$(TZ=UTC0 git -C "$HERE" log -1 --date=format-local:%Y-%m-%dT%H:%M:%SZ --format='%H %cd' 2>/dev/null || true)
    fi
    if [ -z "$VERSION" ]; then
        newest=$(find "$HERE/crates" -type f -exec ls -t {} + 2>/dev/null | head -n1)
        VERSION="unknown $(date -u -r "${newest:-$HERE/install.sh}" +%Y-%m-%dT%H:%M:%SZ)"
    fi
fi
# How to take it all away again: sh $PREFIX/share/leafyui/uninstall.sh
run install -m 0755 "$HERE/assets/uninstall.sh" "$PREFIX/share/leafyui/uninstall.sh"
run install -m 0644 "$HERE/assets/login/login.sh" "$PREFIX/share/leafyui/login.sh"
MARK=$(mktemp)
printf '%s\n' "$VERSION" > "$MARK"
run install -m 0644 "$MARK" "$PREFIX/share/leafyui/commit"
rm -f "$MARK"

# The equalizer in a FiiO SNOWSKY TINY A: who sits here may set it.
if [ -d /etc/udev/rules.d ] && [ "$PREFIX" = /usr/local ] && ! cmp -s assets/70-leafyui-dac.rules /etc/udev/rules.d/70-leafyui-dac.rules; then
    run install -m 0644 assets/70-leafyui-dac.rules /etc/udev/rules.d/70-leafyui-dac.rules
    need_cmd udevadm && { run udevadm control --reload 2>/dev/null || true; }
fi

# ananicy (CachyOS) takes what greetd starts for a launcher: lowest priority,
# disk last. It has a rule for every other compositor; this is ours.
if [ -d /etc/ananicy.d ] && [ "$PREFIX" = /usr/local ]; then
    RULE=$(mktemp)
    printf '%s\n' '{ "name": "leafyui", "type": "LowLatency_RT" }' > "$RULE"
    if ! cmp -s "$RULE" /etc/ananicy.d/leafyui.rules; then
        run install -m 0644 "$RULE" /etc/ananicy.d/leafyui.rules
        need_cmd systemctl && { run systemctl try-restart ananicy-cpp 2>/dev/null || true; }
    fi
    rm -f "$RULE"
fi

# The login screen (GDM, SDDM, greetd, ly, LightDM) lists Wayland sessions from
# wayland-sessions/<name>.desktop. Without this file LeafyUI is simply not on
# the list, even though `leafyui` works from a TTY.
run install -d "$PREFIX/share/wayland-sessions"
run install -m 0644 "$HERE/assets/leafyui-session.desktop" "$PREFIX/share/wayland-sessions/leafyui.desktop"

run install -d "$PREFIX/share/icons/hicolor/scalable/apps"
run install -m 0644 "$HERE/assets/leafyui.svg" "$PREFIX/share/icons/hicolor/scalable/apps/leafyui.svg"
# Wallpapers; default.png is used when [wallpaper] image is empty.
run install -d "$PREFIX/share/leafyui/wallpapers"
run install -m 0644 "$HERE"/assets/wallpapers/* "$PREFIX/share/leafyui/wallpapers/"
if [ -f "$HERE/assets/leafyui-64.png" ]; then
    for size in 64 128 256 512; do
        run install -d "$PREFIX/share/icons/hicolor/${size}x${size}/apps"
        run install -m 0644 "$HERE/assets/leafyui-${size}.png" "$PREFIX/share/icons/hicolor/${size}x${size}/apps/leafyui.png"
    done
fi
# A session that is not registered as a known desktop still gets its menus
# and icons found if the icon theme cache is refreshed where possible.
if need_cmd gtk-update-icon-cache; then
    run gtk-update-icon-cache -q -t -f "$PREFIX/share/icons/hicolor" 2>/dev/null || true
fi
if need_cmd update-desktop-database; then
    run update-desktop-database -q "$PREFIX/share/applications" 2>/dev/null || true
fi

# Default config: only written when the user has none, so reinstalling never
# clobbers edits.
CFG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/leafyui"
# The binary writes its own defaults, so the first config always matches the
# code (the copied assets/leafy.conf had drifted: other font, no dock pins).
# Written as the invoking user, never through sudo: a root-owned config dir
# made every later settings change fail to save.
if [ "$BUILD" -eq 1 ] && [ ! -f "$CFG_DIR/leafy.conf" ]; then
    install -d "$CFG_DIR"
    if ! "$BIN_UI" --write-default-config "$CFG_DIR/leafy.conf" >/dev/null 2>&1; then
        install -m 0644 "$HERE/assets/leafy.conf" "$CFG_DIR/leafy.conf"
    fi
    say "    default config: $CFG_DIR/leafy.conf"
fi

# ---------------------------------------------------------------------------
# 5. A browser: LibreWolf, from the distribution when it has it, else Flathub
# ---------------------------------------------------------------------------
LIBREWOLF=io.gitlab.librewolf-community
have_librewolf() {
    need_cmd librewolf || { need_cmd flatpak && flatpak info "$LIBREWOLF" >/dev/null 2>&1; }
}
install_librewolf() {
    case "$FAMILY" in
        arch) pacman -Si librewolf >/dev/null 2>&1 && run pacman -S --needed --noconfirm librewolf ;;
        fedora) dnf -q info librewolf >/dev/null 2>&1 && run dnf install -y librewolf ;;
        debian) apt-cache show librewolf >/dev/null 2>&1 && run apt-get install -y librewolf ;;
        alpine) apk info -d librewolf 2>/dev/null | grep -q . && run apk add librewolf ;;
        *) false ;;
    esac && return 0
    need_cmd flatpak || ( ASSUME_YES=1; pkg_install "$FAMILY" flatpak ) || return 1
    if [ "$USER_INSTALL" -eq 1 ]; then scope=--user; else scope=--system; fi
    run flatpak remote-add "$scope" --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo &&
        run flatpak install "$scope" -y --noninteractive flathub "$LIBREWOLF"
}
if [ "$BROWSER" -eq 1 ] && [ "$INSTALL_DEPS" -eq 1 ] && ! have_librewolf; then
    say "==> installing LibreWolf (--no-browser leaves it out)"
    install_librewolf || warn "LibreWolf was not installed; Store -> Internet has browsers too"
fi

# The login screen (Settings -> Login & privacy) runs its own copy.
if [ -x /usr/local/lib/leafy-login/leafyui ] && [ "$USER_INSTALL" -eq 0 ]; then
    run sh "$HERE/assets/login/login.sh" refresh "$PREFIX/bin/leafyui" || warn "Leafy Login keeps its older copy; update it in Settings"
fi

case ":$PATH:" in
    *":$PREFIX/bin:"*) ;;
    *) warn "$PREFIX/bin is not in PATH; add it to your shell profile" ;;
esac

say ""
say "Installed:"
say "  $PREFIX/bin/leafyui          compositor + shell"
say "  $PREFIX/bin/leafyctl         control CLI"
say "  $PREFIX/bin/leafy-settings   settings app"
say "  $PREFIX/share/wayland-sessions/leafyui.desktop"
if [ "$ALL_APPS" -eq 0 ]; then
    say ""
    say "More apps (drawing, music studio, film cutting, games, AI...) are in"
    say "Store -> Leafy apps; they are compiled when you ask for them."
fi
say ""
say "Pick LeafyUI on the login screen, or start it from a free TTY:"
say "  leafyui"
say ""
say "Inside an existing X11/Wayland session the same command opens a window"
say "instead, which is handy for development:"
say "  leafyui --nested"
say ""
say "Then, from another terminal:"
say "  leafyctl settings      # or run leafy-settings"
say "  leafyctl glass refraction 0.5"
say "  leafyctl theme seed '#7c9cff'"
say ""
say "To take it all away again: sh $PREFIX/share/leafyui/uninstall.sh"

# ---------------------------------------------------------------------------
# 6. The folder cloned from GitHub did its work: a few GB of build files
# ---------------------------------------------------------------------------
# Only a plain clone with nothing of the user's in it: no change, no commit of
# their own, no other file. (In braces, so that sh has read all of it before
# the file is gone.)
only_a_clone() {
    [ "$KEEP" -eq 0 ] && [ "$BUILD" -eq 1 ] && need_cmd git || return 1
    [ -d "$HERE/.git" ] && [ ! -L "$HERE" ] && [ "$HERE" != "$HOME" ] && [ "$HERE" != / ] || return 1
    case "$(git -C "$HERE" config --get remote.origin.url)" in
        https://github.com/Yum1ou/leafy-ui|https://github.com/Yum1ou/leafy-ui.git) ;;
        *) return 1 ;;
    esac
    # (cargo changes the lock file by itself.)
    git -C "$HERE" checkout -q -- Cargo.lock 2>/dev/null || return 1
    left=$(git -C "$HERE" status --porcelain --ignored) || return 1
    [ -z "$(printf '%s\n' "$left" | grep -v '^!! target/$')" ] || return 1
    own=$(git -C "$HERE" log --oneline --branches HEAD --not --remotes) || return 1
    [ -z "$own" ] && [ -z "$(git -C "$HERE" stash list)" ]
}
{
    if only_a_clone; then
        cd /
        if rm -rf -- "$HERE"; then
            say ""
            say "The downloaded folder is not needed any more and was removed: $HERE"
            say "(--keep leaves it; updates come by themselves, in Settings -> About.)"
        fi
    fi
    exit 0
}
