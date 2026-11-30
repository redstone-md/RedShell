#!/usr/bin/env bash
# Headless screenshot helper for RedShell (Linux, X11).
#
# Starts a private Xvfb server, launches a redshell binary on it with an
# isolated REDSHELL_HOME, resizes the window to fill the screen, replays a
# list of input actions with xdotool and writes a PNG of the window.
#
# Usage:
#   scripts/screenshot.sh -o OUT.png [options] [--] [ACTION...]
#
# Options:
#   -o PATH     output PNG (required)
#   -d DISPLAY  X display to start Xvfb on (default :99); must be free
#   -s WxH      screen and window size (default 1440x900)
#   -b PATH     redshell binary (default: $CARGO_TARGET_DIR or ./target, debug build)
#   -H DIR      REDSHELL_HOME for the run (default: a fresh temp directory)
#   -w SECS     seconds to wait after launch before replaying actions (default 3)
#   -a SECS     seconds to wait after the last action before capturing (default 1.5)
#   -k          keep Xvfb and redshell running after capture (prints their PIDs)
#
# Actions (applied in order, each followed by a short pause):
#   ctrl+shift+p      any xdotool key combo (same as key:ctrl+shift+p)
#   key:Return        explicit key combo
#   type:ls --color   type literal text
#   sleep:2           wait N seconds
#   move:X,Y          move the pointer (hover effects)
#   click:X,Y         left click at window coordinates
#
# Examples:
#   scripts/screenshot.sh -o /tmp/main.png
#   scripts/screenshot.sh -o /tmp/palette.png ctrl+shift+p
#   scripts/screenshot.sh -o /tmp/ls.png -H /tmp/rs-home 'type:ls --color' Return sleep:1
#
# Requires: Xvfb, xdotool, xprop and xdpyinfo (x11-utils), import (imagemagick) and a Vulkan
# driver (mesa-vulkan-drivers provides lavapipe for software rendering).
#
# Why the "wake" step: gpui's X11 backend only drains the xcb event queue when
# the connection fd becomes readable. On a bare Xvfb (no window manager, no
# input) the initial MapNotify can end up queued inside xcb with nothing else
# arriving, so the refresh loop never starts and the window stays black. A
# property change on the window produces a new event, which wakes the loop
# without affecting the UI. It is sent after launch and after every action.
set -euo pipefail

out=""
display=":99"
geometry="1440x900"
binary=""
home=""
launch_wait=3
settle_wait=1.5
keep=0

while getopts "o:d:s:b:H:w:a:kh" opt; do
    case "$opt" in
        o) out="$OPTARG" ;;
        d) display="$OPTARG" ;;
        s) geometry="$OPTARG" ;;
        b) binary="$OPTARG" ;;
        H) home="$OPTARG" ;;
        w) launch_wait="$OPTARG" ;;
        a) settle_wait="$OPTARG" ;;
        k) keep=1 ;;
        h)
            sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'
            exit 0
            ;;
        *) exit 2 ;;
    esac
done
shift $((OPTIND - 1))

die() {
    echo "screenshot.sh: $*" >&2
    exit 1
}

[[ -n "$out" ]] || die "missing -o OUT.png (see -h)"
[[ "$geometry" =~ ^([0-9]+)x([0-9]+)$ ]] || die "bad size '$geometry', expected WxH"
width="${BASH_REMATCH[1]}"
height="${BASH_REMATCH[2]}"
for tool in Xvfb xdpyinfo xdotool xprop import; do
    command -v "$tool" >/dev/null || die "'$tool' not found"
done

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
if [[ -z "$binary" ]]; then
    binary="${CARGO_TARGET_DIR:-$repo_root/target}/debug/redshell"
fi
[[ -x "$binary" ]] || die "redshell binary not found at '$binary' (build it or pass -b)"

if [[ -z "$home" ]]; then
    home="$(mktemp -d -t redshell-shot.XXXXXX)"
fi
mkdir -p "$home" "$(dirname "$out")"

display_num="${display#:}"
if [[ -e "/tmp/.X${display_num}-lock" ]]; then
    die "display $display is already in use"
fi

xvfb_pid=""
app_pid=""
cleanup() {
    if [[ "$keep" -eq 1 ]]; then
        return
    fi
    [[ -n "$app_pid" ]] && kill "$app_pid" 2>/dev/null || true
    [[ -n "$xvfb_pid" ]] && kill "$xvfb_pid" 2>/dev/null || true
    wait 2>/dev/null || true
}
trap cleanup EXIT

Xvfb "$display" -screen 0 "${width}x${height}x24" -nolisten tcp >/dev/null 2>&1 &
xvfb_pid=$!
export DISPLAY="$display"
for _ in $(seq 50); do
    xdpyinfo >/dev/null 2>&1 && break
    sleep 0.1
done
xdpyinfo >/dev/null 2>&1 || die "Xvfb did not start on $display"

# Park the pointer in the bottom-right corner so it does not hover anything.
xdotool mousemove "$((width - 1))" "$((height - 1))"

REDSHELL_HOME="$home" "$binary" >"$home/screenshot-app.log" 2>&1 &
app_pid=$!

window=""
for _ in $(seq 100); do
    window="$(xdotool search --classname dev.redshell.RedShell 2>/dev/null | head -n1 || true)"
    [[ -n "$window" ]] && break
    if ! kill -0 "$app_pid" 2>/dev/null; then
        status=0
        wait "$app_pid" || status=$?
        app_pid=""
        tail -n 5 "$home/screenshot-app.log" >&2
        die "redshell exited with status $status before showing a window"
    fi
    sleep 0.1
done
[[ -n "$window" ]] || die "redshell window did not appear"

wake_count=0
wake() {
    wake_count=$((wake_count + 1))
    xprop -id "$window" -f _REDSHELL_WAKE 32c -set _REDSHELL_WAKE "$wake_count"
}

xdotool windowmove "$window" 0 0 windowsize "$window" "$width" "$height"
# Input goes through XTEST (synthetic XSendEvent keys lose Shift when typing),
# so the window needs the keyboard focus.
xdotool windowfocus "$window"
# Move the pointer once the window is in place so gpui sees a real position
# instead of a stale one that would leave a hover highlight mid-screen.
xdotool mousemove "$((width / 2))" "$((height / 2))" mousemove "$((width - 1))" "$((height - 1))"
wake
sleep "$launch_wait"
wake

for action in "$@"; do
    case "$action" in
        type:*) xdotool type --delay 30 "${action#type:}" ;;
        sleep:*) sleep "${action#sleep:}" ;;
        move:*)
            xy="${action#move:}"
            xdotool mousemove "${xy%,*}" "${xy#*,}"
            ;;
        click:*)
            xy="${action#click:}"
            xdotool mousemove "${xy%,*}" "${xy#*,}" click 1
            ;;
        key:*) xdotool key "${action#key:}" ;;
        *) xdotool key "$action" ;;
    esac
    sleep 0.4
    wake
done

sleep "$settle_wait"
wake
sleep 0.3
import -window root -crop "${width}x${height}+0+0" +repage "$out"
echo "$out"

if [[ "$keep" -eq 1 ]]; then
    echo "DISPLAY=$display xvfb_pid=$xvfb_pid redshell_pid=$app_pid window=$window"
fi
