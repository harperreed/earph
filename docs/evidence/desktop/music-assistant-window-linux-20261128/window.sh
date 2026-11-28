#!/bin/sh
# ABOUTME: Runs an isolated X11 session on the synthetic credential store's bus.
# ABOUTME: Never captures the framebuffer or the accessible tree during setup.
set -eu
umask 077
export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/xdg XDG_CONFIG_HOME=/tmp/config XDG_CACHE_HOME=/tmp/cache XDG_DATA_HOME=/tmp/data
export DISPLAY=:82 WINIT_UNIX_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe
export GTK_A11Y=1 QT_ACCESSIBILITY=1 ACCESSKIT_BACKEND=unix LC_ALL=C.UTF-8
export EARPH_RUNTIME=/trial/ipc GSETTINGS_SCHEMA_DIR=/tmp/schemas ALSA_CONFIG_PATH=/case/software-output.conf
unset WAYLAND_DISPLAY WAYLAND_SOCKET SSH_AUTH_SOCK
test ! -e /dev/snd && test ! -e /dev/dri
mkdir -m 700 /tmp/home /tmp/xdg /tmp/schemas /tmp/.X11-unix
/usr/lib/x86_64-linux-gnu/glib-2.0/glib-compile-schemas --targetdir=/tmp/schemas /usr/share/glib-2.0/schemas
Xvfb "$DISPLAY" -screen 0 1350x2000x24 -nolisten tcp >/dev/null 2>&1 &
xvfb=$!
trap 'kill "$xvfb" 2>/dev/null || true' EXIT
i=0
until xdpyinfo >/dev/null 2>&1; do i=$((i+1)); test $i -lt 80; sleep .1; done
export DBUS_SESSION_BUS_ADDRESS=unix:path=/session/bus
dbus-daemon --session --fork --address="$DBUS_SESSION_BUS_ADDRESS"
while ! test -f /results/start-window; do sleep .1; done
/usr/bin/python3 -B /case/window.py
