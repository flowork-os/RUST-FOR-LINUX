case $- in
    *i*) ;;
    *) return 0 ;;
esac

session_uid=$(id -u 2>/dev/null) || return 0
[ "$session_uid" -ge 1000 ] || return 0

cmdline=" $(cat /proc/cmdline 2>/dev/null || true) "
case "$cmdline" in
    *" flowork.session=smithay-tty3 "*) ;;
    *) return 0 ;;
esac

[ "$(tty 2>/dev/null || true)" = "/dev/tty3" ] || return 0

export FLOWORK_SESSION_TTY=3
export XDG_VTNR=3
export XDG_SESSION_TYPE=tty
export SLINT_BACKEND=winit-femtovg-wgpu
session_log="${XDG_RUNTIME_DIR:-/tmp}/flowork-session-mode-tty3.log"
printf 'Starting Flowork DRM session on /dev/tty3\n' | tee -a "$session_log" >/dev/tty3
printf 'Starting Flowork DRM session on /dev/tty3\n' >> "$session_log" 2>/dev/null || true
printf 'Starting Flowork DRM session on /dev/tty3\n' > /dev/console 2>/dev/null || true
/opt/floworkos/engine/flowork-compositor/flowork-session.sh 2>&1 |
    tee -a "$session_log" >/dev/tty3
session_rc=${PIPESTATUS[0]}
printf 'Flowork DRM session exited (status %s). See %s\n' "$session_rc" "$session_log" |
    tee -a "$session_log" >/dev/tty3
printf 'Flowork DRM session exited (status %s). See %s\n' "$session_rc" "$session_log" > /dev/console 2>/dev/null || true
return "$session_rc"
