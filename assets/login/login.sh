#!/bin/sh
# Leafy Login: the login screen for greetd. Settings run this as root
# (`pkexec`); by hand: sudo sh login.sh install USER /usr/local/bin/leafyui
#
#   install USER BINARY   greetd, a copy of LeafyUI for the login screen and a
#                         folder for USER's look. The login screen in use now
#                         stays as it is.
#   enable                use Leafy Login from the next start on
#   disable               back to what was there before
#   refresh BINARY        a newer LeafyUI
#   remove                disable, and take it all away
set -eu
LIB=/usr/local/lib/leafy-login
VAR=/var/lib/leafy-login
CONF=/etc/greetd/config.toml
die() { echo "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
[ "$(id -u)" -eq 0 ] || die "root is needed"

init() {
    if [ -d /run/systemd/system ]; then echo systemd
    elif have rc-update; then echo openrc
    elif have dinitctl; then echo dinit
    elif [ -d /var/service ] || [ -d /etc/runit/runsvdir/default ]; then echo runit
    else echo none; fi
}
greeter() {
    for u in greeter _greeter greetd _greetd; do
        if grep -q "^$u:" /etc/passwd; then echo "$u"; return; fi
    done
}
# The copy is the login screen's own: an older LeafyUI installed over the
# newer one, or a broken build, does not lock anybody out.
copy_bin() {
    [ -f "$1" ] && [ -x "$1" ] || die "no LeafyUI at $1"
    "$1" --help 2>/dev/null | grep -q -- --login || die "$1 is too old for Leafy Login"
    install -m 0755 "$1" "$LIB/leafyui.new"
    mv -f "$LIB/leafyui.new" "$LIB/leafyui"
}

do_install() {
    user=$1
    case "$user" in ''|*/*|.*) die "whose look?" ;; esac
    id "$user" >/dev/null 2>&1 || die "no such user: $user"
    if ! have greetd; then
        if have pacman; then
            pkgs=greetd
            [ "$(init)" = systemd ] || pkgs="greetd greetd-$(init)"
            # shellcheck disable=SC2086
            pacman -S --needed --noconfirm $pkgs
        elif have xbps-install; then xbps-install -Sy greetd
        elif have apk; then apk add greetd greetd-openrc greetd-agreety
        elif have apt-get; then DEBIAN_FRONTEND=noninteractive apt-get install -y greetd
        elif have dnf; then dnf install -y greetd
        elif have zypper; then zypper -n install greetd
        fi
    fi
    have greetd || die "greetd could not be installed"
    guser=$(greeter)
    if [ -z "$guser" ]; then
        guser=greeter
        nologin=$(command -v nologin || echo /bin/false)
        if have useradd; then useradd -r -M -d "$VAR/home" -s "$nologin" "$guser"
        else adduser -S -D -H -h "$VAR/home" -s "$nologin" "$guser"; fi
        install -d -m 0755 "$VAR"
        echo "$guser" > "$VAR/added-user"
    fi
    # The graphics card and the input devices where no logind hands them out.
    if [ "$(init)" != systemd ]; then
        for g in video input render seat _seatd; do
            grep -q "^$g:" /etc/group || continue
            if have usermod; then usermod -aG "$g" "$guser"; else addgroup "$guser" "$g"; fi
        done
    fi
    install -d -m 0755 "$LIB" "$VAR" "$VAR/users"
    install -d -m 0700 -o "$guser" "$VAR/home"
    # The user's own: the look follows the desktop without asking for root.
    install -d -m 0755 -o "$user" "$VAR/users/$user"
    copy_bin "$2"
    cat > "$LIB/start.sh.new" <<'START'
#!/bin/sh
# Started by greetd. Three failures in a row: a text login instead.
D=/var/lib/leafy-login/home
export HOME="$D" XDG_CONFIG_HOME="$D/config" XDG_CACHE_HOME="$D/cache" XDG_DATA_HOME="$D/data"
if [ -z "${XDG_RUNTIME_DIR:-}" ] || [ ! -w "$XDG_RUNTIME_DIR" ]; then
    XDG_RUNTIME_DIR="$D/run"
    mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
    export XDG_RUNTIME_DIR
fi
if [ -z "${XDG_SESSION_ID:-}" ] && [ -S /run/seatd.sock ]; then export LIBSEAT_BACKEND=seatd; fi
unset WAYLAND_DISPLAY DISPLAY
n=0
while [ "$n" -lt 3 ]; do
    t=$(date +%s)
    /usr/local/lib/leafy-login/leafyui --login > "$D/login.log" 2>&1 && exit 0
    if [ $(($(date +%s) - t)) -gt 20 ]; then n=1; else n=$((n + 1)); fi
    sleep 1
done
for g in agreety /usr/sbin/agreety /usr/libexec/agreety; do
    command -v "$g" >/dev/null 2>&1 && exec "$g" --cmd "/bin/sh -l"
done
sleep 5
exit 1
START
    chmod 0755 "$LIB/start.sh.new"
    mv -f "$LIB/start.sh.new" "$LIB/start.sh"
    # The same virtual terminal as the distribution's own setting.
    vt=
    [ -f "$CONF" ] && vt=$(sed -n 's/^[[:space:]]*vt[[:space:]]*=[[:space:]]*//p' "$CONF" | head -n1)
    if [ -z "$vt" ]; then [ "$(init)" = systemd ] && vt=1 || vt=7; fi
    cat > "$LIB/greetd.toml" <<TOML
# Leafy Login
[terminal]
vt = $vt

[default_session]
command = "$LIB/start.sh"
user = "$guser"
TOML
    echo "installed"
}

ours() { [ -f "$CONF" ] && grep -q "leafy-login/start.sh" "$CONF"; }

do_enable() {
    [ -x "$LIB/leafyui" ] && [ -f "$LIB/greetd.toml" ] || die "install it first"
    ours && { echo "already in use"; return; }
    rm -f "$VAR/previous.toml" "$VAR/previous-dm"
    [ -f "$CONF" ] && cp -p "$CONF" "$VAR/previous.toml"
    install -d /etc/greetd
    was=
    case "$(init)" in
        systemd)
            was=$(basename "$(readlink -f /etc/systemd/system/display-manager.service 2>/dev/null || true)")
            case "$was" in
                greetd.service) ;;
                ?*.service) systemctl disable "$was" ;;
                *) was=none ;;
            esac
            echo "$was" > "$VAR/previous-dm"
            cp "$LIB/greetd.toml" "$CONF"
            systemctl enable greetd.service
            ;;
        openrc)
            for d in display-manager sddm lightdm gdm lxdm ly greetd; do
                if rc-update show default 2>/dev/null | awk '{print $1}' | grep -qx "$d"; then was=$d; break; fi
            done
            echo "${was:-none}" > "$VAR/previous-dm"
            cp "$LIB/greetd.toml" "$CONF"
            if [ "$was" != greetd ]; then
                [ -z "$was" ] || rc-update del "$was" default
                rc-update add greetd default
            fi
            ;;
        dinit)
            for d in sddm lightdm gdm lxdm ly greetd; do
                if [ -e "/etc/dinit.d/boot.d/$d" ]; then was=$d; break; fi
            done
            echo "${was:-none}" > "$VAR/previous-dm"
            cp "$LIB/greetd.toml" "$CONF"
            if [ "$was" != greetd ]; then
                [ -z "$was" ] || dinitctl disable "$was"
                dinitctl enable greetd
            fi
            ;;
        runit)
            sv=/var/service; svd=/etc/sv
            [ -d "$sv" ] || { sv=/etc/runit/runsvdir/default; svd=/etc/runit/sv; }
            [ -d "$svd/greetd" ] || die "no $svd/greetd"
            for d in sddm lightdm gdm lxdm ly greetd; do
                if [ -e "$sv/$d" ]; then was=$d; break; fi
            done
            echo "${was:-none}" > "$VAR/previous-dm"
            cp "$LIB/greetd.toml" "$CONF"
            if [ "$was" != greetd ]; then
                # (Taking it away stops it: only from the next start on.)
                [ -z "$was" ] || touch "$svd/$was/down"
                # (runsv leaves a service with a `down` file alone until the
                # next start, when it is gone.)
                if [ ! -e "$sv/greetd" ]; then
                    touch "$svd/greetd/down"
                    ln -s "$svd/greetd" "$sv/greetd"
                    sleep 6
                    rm -f "$svd/greetd/down"
                fi
            fi
            ;;
        *) die "this system's services are not known here; $LIB/greetd.toml is ready for greetd" ;;
    esac
    # A short press of the power button puts to sleep on the login screen too.
    for d in /etc/elogind /etc/systemd; do
        [ -d "$d" ] || continue
        ls "$d"/logind.conf.d/*login.conf >/dev/null 2>&1 && break
        install -d "$d/logind.conf.d"
        printf '[Login]\nHandlePowerKey=suspend\nHandlePowerKeyLongPress=poweroff\n' > "$d/logind.conf.d/leafy-login.conf"
        break
    done
    echo "in use from the next start"
}

# Is this login screen (still) installed?
there() {
    case "$(init)" in
        systemd) systemctl cat "$1" >/dev/null 2>&1 ;;
        openrc) [ -e "/etc/init.d/$1" ] ;;
        dinit) [ -e "/etc/dinit.d/$1" ] || [ -e "/usr/lib/dinit.d/$1" ] ;;
        runit) [ -d "/etc/sv/$1" ] || [ -d "/etc/runit/sv/$1" ] ;;
        *) false ;;
    esac
}

do_disable() {
    ours || { echo "not in use"; return; }
    was=none
    [ -f "$VAR/previous-dm" ] && was=$(cat "$VAR/previous-dm")
    # It may have been removed in the meantime: another one that is here, or
    # the plain text login.
    gone=0
    case "$was" in
        greetd|greetd.service)
            # (What greetd started: its program has to exist.)
            cmd=$(sed -n 's/^[[:space:]]*command[[:space:]]*=[[:space:]]*"\([^" ]*\).*/\1/p' "$VAR/previous.toml" 2>/dev/null | head -n1)
            { [ -n "$cmd" ] && have "$cmd"; } || gone=1
            ;;
        none) ;;
        *) there "$was" || gone=1 ;;
    esac
    if [ "$gone" -eq 1 ]; then
        echo "the login screen before ($was) is not installed any more"
        was=none
        for d in sddm plasmalogin gdm gdm3 lightdm lxdm ly; do
            if there "$d"; then
                was=$d
                [ "$(init)" != systemd ] || was=$d.service
                echo "using $d instead"
                break
            fi
        done
    fi
    if [ -f "$VAR/previous.toml" ]; then cp -p "$VAR/previous.toml" "$CONF"; else rm -f "$CONF"; fi
    case "$was" in
        greetd|greetd.service) ;;
        none) echo "no login screen: a text login from the next start on" ;;
    esac
    if [ "$was" != greetd ] && [ "$was" != greetd.service ]; then
        case "$(init)" in
            systemd) systemctl disable greetd.service; [ "$was" = none ] || systemctl enable "$was" ;;
            openrc) rc-update del greetd default; [ "$was" = none ] || rc-update add "$was" default ;;
            dinit) dinitctl disable greetd; [ "$was" = none ] || dinitctl enable "$was" ;;
            runit)
                sv=/var/service; svd=/etc/sv
                [ -d "$sv" ] || { sv=/etc/runit/runsvdir/default; svd=/etc/runit/sv; }
                rm -f "$sv/greetd"
                [ "$was" = none ] || rm -f "$svd/$was/down"
                ;;
        esac
    fi
    rm -f /etc/systemd/logind.conf.d/leafy-login.conf /etc/elogind/logind.conf.d/leafy-login.conf
    [ "$was" = none ] || echo "the one before is back from the next start"
}

case "${1:-}" in
    install) do_install "${2:-}" "${3:-}" ;;
    enable) do_enable ;;
    disable) do_disable ;;
    refresh) [ -d "$LIB" ] || exit 0; copy_bin "${2:-}" ;;
    remove)
        do_disable
        # (The account only when it was made here and nobody uses it now.)
        if [ -f "$VAR/added-user" ] && ! have greetd; then
            u=$(cat "$VAR/added-user")
            if have userdel; then userdel "$u" 2>/dev/null || true; else deluser "$u" 2>/dev/null || true; fi
        fi
        # (The login screen is changed back already: a leftover is no failure.)
        rm -rf /usr/local/lib/leafy-login /var/lib/leafy-login || true
        ;;
    *) die "install USER BINARY | enable | disable | refresh BINARY | remove" ;;
esac
