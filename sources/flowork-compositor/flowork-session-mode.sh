case $- in
    *i*) ;;
    *) return 0 ;;
esac

case "${USER:-}" in
    mrflow|flowork) ;;
    *) return 0 ;;
esac

cmdline=" $(cat /proc/cmdline 2>/dev/null || true) "
case "$cmdline" in
    *" flowork.session=smithay-tty1 "*) session_vt=1 ;;
    *" flowork.session=smithay-tty3 "*) session_vt=3 ;;
    *) return 0 ;;
esac

session_tty="tty$session_vt"
[ "$(tty 2>/dev/null || true)" = "/dev/$session_tty" ] || return 0

export FLOWORK_SESSION_TTY="$session_vt"
export XDG_VTNR="$session_vt"
export XDG_SESSION_TYPE=tty
export SLINT_BACKEND=winit-femtovg-wgpu
exec /opt/floworkos/engine/flowork-compositor/flowork-session.sh
