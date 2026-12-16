#!/bin/sh
set -eu

compositor_pid="${1:?Usage: flowork-native-apps.sh COMPOSITOR_PID}"
runtime_dir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
profile_root="${FLOWORK_NATIVE_PROFILE_ROOT:-$HOME/.local/share/flowork-native}"
app_log="${FLOWORK_NATIVE_APP_LOG:-$runtime_dir/flowork-native-apps.log}"
chrome="${FLOWORK_CHROME_EXECUTABLE:-/usr/local/bin/google-chrome}"
code="${FLOWORK_CODE_EXECUTABLE:-/usr/bin/code}"
mrflow="${FLOWORK_MRFLOW_EXECUTABLE:-/usr/local/bin/mrflow}"
connector="${FLOWORK_CONNECTOR_EXECUTABLE:-/usr/local/bin/mrflow-router}"
terminal="${FLOWORK_TERMINAL_EXECUTABLE:-/usr/bin/alacritty}"
if [ -n "${FLOWORK_CHROME_PROFILE_DIR:-}" ]; then
    chrome_profile="$FLOWORK_CHROME_PROFILE_DIR"
elif [ -n "${FLOWORK_NATIVE_PROFILE_ROOT:-}" ]; then
    chrome_profile="$profile_root/chrome"
else
    chrome_profile="$HOME/.local/share/flowork/tty3-chrome-profile"
fi
code_profile="$profile_root/code"
dashboard_url="http://127.0.0.1:20128/dashboard"
app_pids=""

mkdir -p "$(dirname "$app_log")" "$chrome_profile" "$code_profile" || {
    echo "Could not create native app profiles or log directory." >&2
    exit 1
}

log() {
    printf '%s\n' "$*" >> "$app_log"
}

stop_apps() {
    for pid in $app_pids; do
        /bin/kill -TERM -- "-$pid" 2>/dev/null || true
    done
    for pid in $app_pids; do
        wait "$pid" 2>/dev/null || true
    done
}

trap stop_apps EXIT
trap 'exit 0' HUP INT TERM

wayland_display=""
attempt=0
while kill -0 "$compositor_pid" 2>/dev/null && [ "$attempt" -lt 120 ]; do
    for socket in "$runtime_dir"/wayland-*; do
        if [ -S "$socket" ]; then
            wayland_display="${socket##*/}"
            break
        fi
    done
    [ -n "$wayland_display" ] && break
    attempt=$((attempt + 1))
    sleep 0.25
done

if [ -z "$wayland_display" ]; then
    log "ERROR: compositor exited or did not create a Wayland socket; native apps were not started."
    exit 1
fi

export WAYLAND_DISPLAY="$wayland_display"
export XDG_RUNTIME_DIR="$runtime_dir"
export XDG_SESSION_TYPE=wayland
export GDK_BACKEND=wayland
unset DISPLAY XAUTHORITY
log "Starting core apps on $WAYLAND_DISPLAY (native Wayland; X11 disabled)."

start_app() {
    name="$1"
    executable="$2"
    shift 2
    if [ ! -x "$executable" ]; then
        log "ERROR: $name executable is missing or not executable: $executable"
        return 1
    fi
    if ! command -v setsid >/dev/null 2>&1; then
        log "ERROR: cannot start $name because setsid is unavailable."
        return 1
    fi
    setsid "$executable" "$@" >> "$app_log" 2>&1 &
    pid=$!
    app_pids="$app_pids $pid"
    log "Started $name (pid $pid)."
}

start_user_service() {
    service="$1"
    if ! command -v systemctl >/dev/null 2>&1; then
        log "ERROR: cannot start $service because systemctl is unavailable."
        return 1
    elif ! systemctl --user start "$service"; then
        log "ERROR: failed to start core service $service."
        return 1
    else
        log "Ensured core service $service is running."
    fi
}

for service in \
    flowork-active-triggers.service \
    flowork-neural-bus.service \
    flowork-sysd.service \
    flowork-edits.service \
    flowfs-indexer.service \
    mrflow-router.service \
    9router.service
do
    if ! start_user_service "$service"; then
        log "ERROR: core runtime startup incomplete; refusing to present a partial Flowork session."
        exit 1
    fi
done

start_app "Chrome with the 9Router dashboard" "$chrome" \
    --ozone-platform=wayland \
    --disable-vulkan \
    --disable-features=Vulkan,VulkanFromANGLE \
    "--user-data-dir=$chrome_profile" \
    --no-first-run \
    --no-default-browser-check \
    --new-window \
    "$dashboard_url" || exit 1
start_app "VS Code" "$code" \
    --ozone-platform=wayland \
    "--user-data-dir=$code_profile" \
    --new-window || exit 1
start_app "MrFlow" "$terminal" \
    --class mrflow-agent,mrflow-agent \
    --hold \
    -T MrFlow \
    -e "$mrflow" || exit 1
start_app "MrFlow Connector" "$connector" || exit 1

while kill -0 "$compositor_pid" 2>/dev/null; do
    sleep 1
done
