#!/usr/bin/env bash
# FPV_Snowcatcher: sets Linux up so the app can use RTL8812BU adapters as receivers.
#
# Run it as your normal user, from a terminal in the app's folder (it asks for your password itself):
#   ./setup-linux.sh                 set up (shows what it will do and asks first)
#   ./setup-linux.sh --remove        undo all of it
#   ./setup-linux.sh --check         only show what is set up
#   ./setup-linux.sh --id 2357:0138  also allow an adapter with this USB ID (any number of --id)
#   --yes                            do not ask
#
# What it changes, all undone by --remove:
#   1. /etc/udev/rules.d/70-fpv-snowcatcher.rules: the logged-in user (and the plugdev group) may open the adapters,
#      so the app needs no root. (70: before 73-seat-late.rules, which gives the uaccess tag its effect.)
#   2. /etc/modprobe.d/fpv-snowcatcher.conf: Linux's own RTL8812BU Wi-Fi drivers (rtw88_8822bu, and the older
#      88x2bu) are kept from loading, so they do not take the adapters. Other Wi-Fi cards are not affected, but an
#      RTL8812BU adapter cannot be used for Wi-Fi on this computer until --remove.
#   3. ~/.local/share/applications/fpv-snowcatcher.desktop: FPV_Snowcatcher in the applications menu.
# Everything it does also goes into setup-linux.log in this folder.

set -u

here=$(cd "$(dirname "$0")" && pwd)
log="$here/setup-linux.log"
rules=/etc/udev/rules.d/70-fpv-snowcatcher.rules
block=/etc/modprobe.d/fpv-snowcatcher.conf
drivers="rtw88_8822bu rtw_8822bu 88x2bu rtl88x2bu"
# the adapters the app knows (README.md, "What you need")
known="0bda:b812 2357:0138 2357:0116 2357:0115 2357:012d"

mode=setup
yes=0
extra=""
while [ $# -gt 0 ]; do
    case "$1" in
        --remove | --undo) mode=remove ;;
        --check) mode=check ;;
        --yes | -y) yes=1 ;;
        --id)
            shift
            id=$(printf '%s' "${1:-}" | tr 'A-F' 'a-f')
            if ! printf '%s' "$id" | grep -Eq '^[0-9a-f]{4}:[0-9a-f]{4}$'; then
                echo "--id needs a USB ID such as 2357:0138" >&2
                exit 2
            fi
            extra="$extra $id"
            ;;
        -h | --help)
            sed -n '2,20p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "unknown option: $1 (--help lists them)" >&2
            exit 2
            ;;
    esac
    shift
done

exec > >(tee -a "$log") 2>&1
echo
echo "== FPV_Snowcatcher setup-linux.sh $mode, $(date '+%Y-%m-%d %H:%M:%S')"
echo "   $(uname -srm); $(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME")"

# the user the menu entry belongs to: the one who ran it, also through sudo
if [ "$(id -u)" -eq 0 ]; then
    sudo=""
    user=${SUDO_USER:-root}
else
    sudo="sudo"
    user=$(id -un)
fi
home=$(getent passwd "$user" | cut -d: -f6)
desktop="$home/.local/share/applications/fpv-snowcatcher.desktop"

# adapters plugged in now: "vid:pid bus/dev driver" (driver: the one holding its Wi-Fi interface, or -)
plugged() {
    for d in /sys/bus/usb/devices/*; do
        [ -f "$d/idVendor" ] || continue
        local id drv=-
        id="$(cat "$d/idVendor"):$(cat "$d/idProduct")"
        for i in "$d"/*:*; do
            [ -L "$i/driver" ] && drv=$(basename "$(readlink "$i/driver")") && break
        done
        local hit=0
        case " $known $extra " in *" $id "*) hit=1 ;; esac
        case " $drivers " in *" $drv "*) hit=1 ;; esac
        [ $hit -eq 1 ] && echo "$id $(cat "$d/busnum")/$(cat "$d/devnum") $drv $(cat "$d/product" 2>/dev/null)"
    done
}

ids_in_rules() {
    [ -f "$rules" ] && grep -o 'idVendor}=="[0-9a-f]*", ATTRS{idProduct}=="[0-9a-f]*"' "$rules" |
        sed -E 's/.*"([0-9a-f]{4})".*"([0-9a-f]{4})"/\1:\2/'
}

loaded_drivers() {
    for m in $drivers; do
        [ -d "/sys/module/$m" ] && printf '%s ' "$m"
    done
}

status() {
    echo
    echo "USB access rule:  $([ -f "$rules" ] && echo "installed ($rules)" || echo "not installed")"
    if [ -f "$rules" ]; then
        echo "   adapters: $(ids_in_rules | tr '\n' ' ')"
    fi
    echo "Wi-Fi drivers:    $([ -f "$block" ] && echo "kept off the adapters ($block)" || echo "not blocked")"
    local l
    l=$(loaded_drivers)
    [ -n "$l" ] && echo "   loaded now: $l"
    echo "Menu entry:       $([ -f "$desktop" ] && echo "$desktop" || echo "none")"
    local p
    p=$(plugged)
    if [ -z "$p" ]; then
        echo "Adapters plugged in: none found"
    else
        echo "Adapters plugged in:"
        while read -r id bd drv name; do
            local node="/dev/bus/usb/$(printf '%03d/%03d' "${bd%/*}" "${bd#*/}")"
            local access="no access yet"
            if [ "$(id -u)" -eq 0 ]; then
                access="(run without sudo to check access)"
            elif [ -r "$node" ] && [ -w "$node" ]; then
                access="this user may open it"
            fi
            echo "   $id  ${name:-?}  driver: $drv  $access"
        done <<<"$p"
    fi
}

if [ "$mode" = check ]; then
    status
    exit 0
fi

ask() {
    [ $yes -eq 1 ] && return 0
    local a
    read -r -p "$1 [y/N] " a </dev/tty
    case "$a" in y | Y | yes | YES) return 0 ;; esac
    return 1
}

if [ "$mode" = remove ]; then
    echo
    echo "This puts back how Linux was before setup-linux.sh:"
    [ -f "$rules" ] && echo "  - remove the USB access rule ($rules)"
    [ -f "$block" ] && echo "  - let Linux's RTL8812BU Wi-Fi drivers use the adapters again ($block)"
    [ -f "$desktop" ] && echo "  - remove FPV_Snowcatcher from the applications menu"
    if [ ! -f "$rules" ] && [ ! -f "$block" ] && [ ! -f "$desktop" ]; then
        echo "  nothing: none of it is set up"
        exit 0
    fi
    ask "Go ahead?" || { echo "Nothing changed."; exit 1; }
    $sudo rm -f "$rules" "$block" || { echo "FAILED: could not remove the system files"; exit 1; }
    rm -f "$desktop"
    $sudo udevadm control --reload-rules 2>/dev/null
    command -v update-desktop-database >/dev/null && update-desktop-database "$home/.local/share/applications" 2>/dev/null
    echo
    echo "Done: everything is undone. Unplug the adapters and plug them back in (or restart) and Linux uses them"
    echo "as Wi-Fi adapters again."
    exit 0
fi

# ---- set up
allow=""
for id in $known $extra $(ids_in_rules) $(plugged | awk '{print $1}'); do
    case " $allow " in *" $id "*) ;; *) allow="$allow $id" ;; esac
done
allow=${allow# }

echo
echo "This sets Linux up for FPV_Snowcatcher:"
echo "  1. lets you use these adapters without root (a udev rule):"
echo "     $allow"
echo "  2. keeps Linux's RTL8812BU Wi-Fi drivers off them (rtw88_8822bu, 88x2bu)."
echo "     Other Wi-Fi cards are not affected, but an RTL8812BU adapter cannot be used for Wi-Fi on this computer"
echo "     until you run ./setup-linux.sh --remove"
echo "  3. adds FPV_Snowcatcher to the applications menu"
p=$(plugged)
if [ -n "$p" ]; then
    echo "Plugged in now:"
    while read -r id bd drv name; do echo "     $id  ${name:-?}  (driver: $drv)"; done <<<"$p"
fi
echo
ask "Go ahead?" || { echo "Nothing changed."; exit 1; }

# 1. udev rule
tmp=$(mktemp)
{
    echo "# FPV_Snowcatcher: RTL8812BU adapters, usable without root by the logged-in user and the plugdev group."
    echo "# Written by setup-linux.sh; removed by setup-linux.sh --remove."
    for id in $allow; do
        echo "SUBSYSTEM==\"usb\", ATTRS{idVendor}==\"${id%:*}\", ATTRS{idProduct}==\"${id#*:}\", TAG+=\"uaccess\", MODE=\"0660\", GROUP=\"plugdev\""
    done
} >"$tmp"
$sudo install -m 644 "$tmp" "$rules" || { rm -f "$tmp"; echo "FAILED: could not write $rules"; exit 1; }
rm -f "$tmp"
echo "1. USB access rule written: $rules"

# 2. keep the Wi-Fi drivers off
tmp=$(mktemp)
{
    echo "# FPV_Snowcatcher: Linux's RTL8812BU Wi-Fi drivers kept from taking the adapters."
    echo "# Written by setup-linux.sh; removed by setup-linux.sh --remove."
    for m in $drivers; do echo "blacklist $m"; done
} >"$tmp"
$sudo install -m 644 "$tmp" "$block" || { rm -f "$tmp"; echo "FAILED: could not write $block"; exit 1; }
rm -f "$tmp"
for m in $(loaded_drivers); do
    $sudo modprobe -r "$m" 2>/dev/null && echo "   unloaded $m" || echo "   $m stays loaded until a restart (the app takes the adapter from it when it opens it)"
done
echo "2. Wi-Fi drivers kept off: $block"
$sudo udevadm control --reload-rules
$sudo udevadm trigger --subsystem-match=usb --action=change 2>/dev/null

# 3. menu entry
chmod +x "$here/fpv-snowcatcher" 2>/dev/null
mkdir -p "$(dirname "$desktop")"
cat >"$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=FPV_Snowcatcher
Comment=Analog 5.8 GHz FPV video from an RTL8812BU USB Wi-Fi adapter
Exec="$here/fpv-snowcatcher"
Path=$here
Icon=$here/icon.png
Terminal=false
Categories=AudioVideo;Video;
EOF
[ "$(id -u)" -eq 0 ] && [ "$user" != root ] && chown "$user": "$desktop" "$(dirname "$desktop")"
command -v update-desktop-database >/dev/null && update-desktop-database "$(dirname "$desktop")" 2>/dev/null
echo "3. Menu entry: FPV_Snowcatcher ($desktop)"

status
echo
echo "Done. Unplug each adapter, wait 10 seconds and plug it into a USB 3 port (usually blue), then start"
echo "FPV_Snowcatcher from the applications menu, or with ./fpv-snowcatcher here."
echo "If you move this folder, run ./setup-linux.sh again so the menu entry finds it."
