#!/bin/sh
set -eu

# Flowork OS - Sovereign Desktop Session Supervisor
# https://floworkos.com

compositor=/opt/floworkos/engine/flowork-compositor/flowork-compositor
app_launcher=/opt/floworkos/engine/flowork-compositor/flowork-native-apps.sh
shell=/opt/floworkos/engine/flowork-slint-preview/target/release/flowork-slint-preview

session_vt="${FLOWORK_SESSION_TTY:-}"
case "$session_vt" in
    1|3) ;;
    *)
        echo "Flowork persistent DRM session requires FLOWORK_SESSION_TTY=1 or 3." >&2
        exit 1
        ;;
esac

session_tty="tty$session_vt"
console_device="$(tty 2>/dev/null || true)"
if [ "$console_device" != "/dev/$session_tty" ]; then
    echo "Flowork persistent DRM session must run directly from /dev/$session_tty (got: ${console_device:-no TTY})." >&2
    exit 1
fi

if [ "${XDG_VTNR:-}" != "$session_vt" ] || [ "${XDG_SESSION_TYPE:-}" != tty ]; then
    echo "Flowork persistent DRM session requires the $session_tty login environment." >&2
    exit 1
fi

if [ ! -x "$compositor" ]; then
    echo "Flowork Smithay compositor is not installed at $compositor" >&2
    exit 1
fi

if [ ! -x "$app_launcher" ]; then
    echo "Flowork native app launcher is not installed at $app_launcher" >&2
    exit 1
fi

if [ ! -x "$shell" ]; then
    echo "Flowork Slint shell is not installed at $shell" >&2
    exit 1
fi

export FLOWORK_SHELL_EXECUTABLE="$shell"
runtime_dir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
restart_marker="$runtime_dir/flowork-session.restart"
stop_marker="$runtime_dir/flowork-session.stop"
app_launcher_pid=""
session_log="$runtime_dir/flowork-session.log"
mkdir -p "$runtime_dir" 2>/dev/null || true
printf 'Flowork session starting on %s at %s\n' "$session_tty" "$(date 2>/dev/null || true)" > "$session_log"
printf 'Flowork session starting on /dev/%s\n' "$session_tty" > /dev/console 2>/dev/null || true

report_session_log() {
    if [ -s "$session_log" ]; then
        tail -n 80 "$session_log" > /dev/tty3 2>/dev/null || true
        tail -n 80 "$session_log" > /dev/console 2>/dev/null || true
    fi
}

cleanup_stale_sockets() {
    rm -f "$runtime_dir"/wayland-[0-9]* 2>/dev/null || true
    rm -f "$runtime_dir"/wayland-[0-9]*.lock 2>/dev/null || true
    rm -f "$runtime_dir"/flowork-compositor.sock 2>/dev/null || true
}

stop_native_apps() {
    if [ -n "$app_launcher_pid" ]; then
        kill "$app_launcher_pid" 2>/dev/null || true
        wait "$app_launcher_pid" 2>/dev/null || true
        app_launcher_pid=""
    fi
}

restore_console() {
    if [ -c "$console_device" ]; then
        setterm -blank 0 -powersave off -cursor on < "$console_device" 2>/dev/null || true
        printf '\033[?25h\033[0m' > "$console_device" 2>/dev/null || true
    fi
}

cleanup() {
    stop_native_apps
    restore_console
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

while true; do
    if [ -f "$stop_marker" ]; then
        rm -f "$stop_marker"
        exit 0
    fi

    while [ "$(cat /sys/class/tty/tty0/active 2>/dev/null || true)" != "$session_tty" ]; do
        if [ -f "$stop_marker" ]; then
            rm -f "$stop_marker"
            exit 0
        fi
        sleep 1
    done

    rm -f "$restart_marker"
    cleanup_stale_sockets

    status=0
    XDG_VTNR="$session_vt" "$compositor" --backend drm --session < "$console_device" \
        >> "$session_log" 2>&1 &
    compositor_pid=$!
    "$app_launcher" "$compositor_pid" &
    app_launcher_pid=$!
    wait "$compositor_pid" || status=$?
    printf 'Flowork compositor exited (status %s)\n' "$status" >> "$session_log"
    report_session_log
    stop_native_apps()

    if [ -f "$stop_marker" ]; then
        rm -f "$stop_marker"
        exit 0
    fi

    # Relaunch on restart marker OR clean exit (logout status 0)
    if [ -f "$restart_marker" ] || [ "$status" -eq 0 ]; then
        rm -f "$restart_marker"
        sleep 1
        continue
    fi

    # On crash / non-zero error, delay before retry to prevent tight spin
    sleep 2
done
