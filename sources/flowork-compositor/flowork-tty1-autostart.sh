# Flowork OS - Sovereign TTY1 Autostart
# https://floworkos.com

if [ "${FLOWORK_TTY1_STARTED:-}" != 1 ] && [ "$(tty 2>/dev/null)" = /dev/tty1 ]; then
    export FLOWORK_TTY1_STARTED=1
    export XDG_VTNR=1
    export XDG_SESSION_TYPE=tty
    exec /opt/floworkos/engine/flowork-compositor/flowork-session.sh
fi
