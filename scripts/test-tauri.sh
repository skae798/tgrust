#!/usr/bin/env bash
set -euo pipefail
original_args=("$@")
backend=x11
if [[ ${1:-} == --wayland ]]; then backend=wayland; shift; fi
if [[ ${1:-} == --help ]]; then
    printf '%s\n' 'Usage: scripts/test-tauri.sh [--wayland] [BINARY]' 'Runs synthetic Tauri/WebKit smoke checks on a private display and D-Bus. Requires tauri-driver, WebKitWebDriver, Node, Xvfb; Wayland also needs Mutter.'
    exit 0
fi
if (( $# > 1 )); then exit 2; fi
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
binary=$(realpath -- "${1:-$root/target/debug/tgrust-tauri}")
for tool in node tauri-driver WebKitWebDriver dbus-run-session xvfb-run timeout; do
    command -v "$tool" >/dev/null || { printf 'Required: %s\n' "$tool" >&2; exit 1; }
done
if [[ $backend == wayland ]]; then command -v mutter >/dev/null; else command -v xdotool >/dev/null; fi
if [[ -e /dev/dri ]] || compgen -G '/dev/nvidia*' >/dev/null; then
    command -v bwrap >/dev/null || { printf '%s\n' 'Bubblewrap is required to isolate the GPU.' >&2; exit 1; }
    exec bwrap --bind / / --dev /dev --proc /proc --unshare-pid --unshare-ipc --die-with-parent --new-session -- "$BASH" "${BASH_SOURCE[0]}" "${original_args[@]}"
fi
run=$(mktemp -d /tmp/tgrust-tauri-ui.XXXXXXXX)
mkdir -- "$run/home" "$run/data" "$run/config" "$run/cache" "$run/state"
printf 'Isolated demo artifacts: %s\n' "$run"
env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u XAUTHORITY -u GDK_BACKEND \
    -u DBUS_SESSION_BUS_ADDRESS -u AT_SPI_BUS_ADDRESS -u TGRUST_API_ID -u TGRUST_API_HASH \
    HOME="$run/home" XDG_RUNTIME_DIR="$run" XDG_DATA_HOME="$run/data" \
    XDG_CONFIG_HOME="$run/config" XDG_CACHE_HOME="$run/cache" XDG_STATE_HOME="$run/state" \
    LANG=C.UTF-8 LC_ALL=C.UTF-8 GTK_A11Y=none GSETTINGS_BACKEND=memory GIO_USE_VFS=local LIBGL_ALWAYS_SOFTWARE=1 \
    GALLIUM_DRIVER=llvmpipe __GLX_VENDOR_LIBRARY_NAME=mesa \
    __EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json \
    dbus-run-session -- bash -s -- "$root" "$binary" "$run" "$backend" <<'SESSION'
set -euo pipefail
root=$1 binary=$2 run=$3 backend=$4
if [[ $backend == wayland ]]; then
    export WAYLAND_DISPLAY=tgrust-tauri-test
    export WAYLAND_DEBUG=client
    mutter --headless --no-x11 --wayland --wayland-display="$WAYLAND_DISPLAY" --virtual-monitor=1280x900 >"$run/compositor.log" 2>&1 &
    compositor=$!
    trap 'kill "$compositor" 2>/dev/null || true; wait "$compositor" 2>/dev/null || true' EXIT
    for ((attempt=0;attempt<100;attempt++)); do
        [[ ! -S "$run/$WAYLAND_DISPLAY" ]] || break
        kill -0 "$compositor" 2>/dev/null || { cat "$run/compositor.log" >&2; exit 1; }
        sleep 0.1
    done
    [[ -S "$run/$WAYLAND_DISPLAY" ]]
    dbus-update-activation-environment WAYLAND_DISPLAY
else
    export GDK_BACKEND=x11
fi
xvfb-run -a -e "$run/xvfb.log" -s '-screen 0 1600x1000x24 -extension GLX' \
    timeout --signal=TERM --kill-after=5s 120s bash -c '
        dbus-update-activation-environment DISPLAY XAUTHORITY
        exec node "$@"
    ' -- "$root/scripts/test-tauri.mjs" "$binary" "$run"
if [[ $backend == wayland ]]; then
    grep -q 'wl_surface.*commit' "$run/webdriver.log" || { printf '%s\n' 'No Wayland surface was committed.' >&2; exit 1; }
fi
SESSION
