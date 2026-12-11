#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf '%s\n' \
        'Usage: scripts/test-ui.sh [--wayland] [FILTER ...]' \
        '       scripts/test-ui.sh [--wayland] --demo [--binary PATH]' \
        'Runs GTK tests or a bounded demo on a private display and D-Bus session.' \
        'All modes require Xvfb; Wayland also requires Mutter and checks its preference.'
}

original_args=("$@")
backend=x11
mode=tests
binary=
filters=()
while (( $# )); do
    case "$1" in
        --wayland) backend=wayland ;;
        --demo) mode=demo ;;
        --binary)
            if (( $# < 2 )); then usage >&2; exit 2; fi
            binary=$2
            [[ $binary == /* ]] || binary="$PWD/$binary"
            shift
            ;;
        --help|-h) usage; exit 0 ;;
        -*) usage >&2; exit 2 ;;
        *) filters+=("$1") ;;
    esac
    shift
done
if [[ -n $binary && $mode != demo ]] ||
    [[ $mode == demo && ${#filters[@]} != 0 ]]; then
    usage >&2
    exit 2
fi
for tool in dbus-run-session dbus-update-activation-environment timeout xvfb-run; do
    command -v "$tool" >/dev/null || { printf 'Required: %s\n' "$tool" >&2; exit 1; }
done
if [[ $backend == wayland ]]; then
    command -v mutter >/dev/null || { printf '%s\n' 'Required: mutter' >&2; exit 1; }
fi

# A private display does not isolate the physical GPU. Do not let GTK,
# activated portals or the headless compositor open the desktop's devices.
# Check devices rather than an environment marker, so a failed sandbox can
# never silently fall back to running with the host GPU.
if [[ -e /dev/dri ]] || compgen -G '/dev/nvidia*' >/dev/null; then
    command -v bwrap >/dev/null || {
        printf '%s\n' 'Required with GPU devices present: bubblewrap. No UI was launched.' >&2
        exit 1
    }
    exec bwrap --bind / / --dev /dev --proc /proc --unshare-pid --unshare-ipc \
        --die-with-parent --new-session -- "$BASH" "${BASH_SOURCE[0]}" "${original_args[@]}"
fi

# Do not enumerate the host NVIDIA EGL driver, even with its devices hidden.
# Mesa supplies the software renderer required by headless Mutter.
mesa_egl=/usr/share/glvnd/egl_vendor.d/50_mesa.json
if [[ ! -r $mesa_egl ]]; then
    printf '%s\n' 'Required: Mesa EGL vendor configuration. No UI was launched.' >&2
    exit 1
fi

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
runtime=$(mktemp -d /tmp/tgrust-ui.XXXXXXXX)
cleanup() {
    local result=$?
    if (( result == 0 )); then
        rm -rf -- "$runtime"
    else
        printf 'UI check failed; isolated logs: %s\n' "$runtime" >&2
    fi
}
trap cleanup EXIT
mkdir -- "$runtime/home" "$runtime/data" "$runtime/config" "$runtime/cache" "$runtime/state"
# GTK file choosers and activated portal helpers also consult HOME directly.
# Preserve Rust's tool locations before giving the child a private home.
tool_cargo_home=${CARGO_HOME:-$HOME/.cargo}
tool_rustup_home=${RUSTUP_HOME:-$HOME/.rustup}
# These changes apply only to the child session, never to GNOME or the launcher.
env -u DISPLAY -u XAUTHORITY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u GDK_BACKEND \
    -u DBUS_SESSION_BUS_ADDRESS -u DBUS_SESSION_BUS_PID -u DBUS_STARTER_ADDRESS \
    -u DBUS_STARTER_BUS_TYPE -u AT_SPI_BUS_ADDRESS \
    HOME="$runtime/home" CARGO_HOME="$tool_cargo_home" RUSTUP_HOME="$tool_rustup_home" \
    XDG_RUNTIME_DIR="$runtime" XDG_DATA_HOME="$runtime/data" \
    XDG_CONFIG_HOME="$runtime/config" XDG_CACHE_HOME="$runtime/cache" XDG_STATE_HOME="$runtime/state" \
    GTK_A11Y=none GSETTINGS_BACKEND=memory GIO_USE_VFS=local \
    GSK_RENDERER=cairo LIBGL_ALWAYS_SOFTWARE=1 GALLIUM_DRIVER=llvmpipe \
    __GLX_VENDOR_LIBRARY_NAME=mesa __EGL_VENDOR_LIBRARY_FILENAMES="$mesa_egl" \
    dbus-run-session -- bash -s -- "$backend" "$mode" "$binary" "${filters[@]}" <<'SESSION'
set -euo pipefail
backend=$1
mode=$2
binary=$3
shift 3
if [[ $backend == wayland ]]; then
    # No forced GTK backend: verify Wayland is preferred over a private Xvfb.
    export WAYLAND_DISPLAY=tgrust-test
    mutter --headless --no-x11 --wayland --wayland-display="$WAYLAND_DISPLAY" \
        --virtual-monitor=1024x768 >"$XDG_RUNTIME_DIR/compositor.log" 2>&1 &
    compositor=$!
    trap 'kill "$compositor" 2>/dev/null || true; wait "$compositor" 2>/dev/null || true' EXIT
    for ((attempt=0; attempt<100; attempt++)); do
        [[ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || break
        if ! kill -0 "$compositor" 2>/dev/null; then
            cat "$XDG_RUNTIME_DIR/compositor.log" >&2
            exit 1
        fi
        sleep 0.1
    done
    if [[ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]; then
        cat "$XDG_RUNTIME_DIR/compositor.log" >&2
        exit 1
    fi
    # This is the private bus. Never pass --systemd: GNOME must stay untouched.
    dbus-update-activation-environment WAYLAND_DISPLAY
else
    export GDK_BACKEND=x11
fi
# X11 is deliberately available in both modes, as in a GNOME/Wayland session.
# The Wayland demo must still create a Wayland surface to pass.
display_command=(xvfb-run -a -e "$XDG_RUNTIME_DIR/xvfb.log" -s '-screen 0 1920x1440x24 -extension GLX' bash -c '
    set -e
    dbus-update-activation-environment DISPLAY XAUTHORITY
    if [[ -n ${GDK_BACKEND:-} ]]; then
        dbus-update-activation-environment GDK_BACKEND
    fi
    exec "$@"
' --)
if [[ $mode == tests ]]; then
    test_options=(--ignored --nocapture --test-threads=1)
    if [[ $backend == x11 ]]; then
        # GtkMediaFile preparation did not complete on protected Xvfb without
        # GLX. Keep sustained-frame scenes on Wayland, with the GPU guard intact.
        # CI runs these scenes separately; no assertions are bypassed there.
        test_options+=(--skip media_viewer::playback_tests)
        printf '%s\n' 'Video frame scenes require: scripts/test-ui.sh --wayland media_viewer::playback_tests'
    fi
    if (( $# )); then
        "${display_command[@]}" timeout --signal=TERM --kill-after=5s 180s \
            cargo test --locked -- "${test_options[@]}" "$@" 2>&1 | tee "$XDG_RUNTIME_DIR/ui-tests.log"
    else
        # Reset the GTK main context periodically. Every process also verifies
        # that its own graphical fixtures released their native windows.
        lifecycle=zz_gtk_lifecycle::gui_fixtures_release_native_windows
        cargo test --locked -- "${test_options[@]}" --list >"$XDG_RUNTIME_DIR/ui-tests.list"
        grep -Fxq "$lifecycle: test" "$XDG_RUNTIME_DIR/ui-tests.list"
        mapfile -t cases < <(sed -n -e "/^$lifecycle: test$/d" -e 's/: test$//p' "$XDG_RUNTIME_DIR/ui-tests.list")
        (( ${#cases[@]} > 0 ))
        run_cases() {
            "${display_command[@]}" timeout --signal=TERM --kill-after=5s 180s \
                cargo test --locked -- "${test_options[@]}" --exact "$@" "$lifecycle" \
                2>&1 | tee -a "$XDG_RUNTIME_DIR/ui-tests.log"
        }
        batch=()
        for case_name in "${cases[@]}"; do
            case "$case_name" in
                ui::notification_tests::*|ui::poll_answers::tests::*)
                    if (( ${#batch[@]} )); then run_cases "${batch[@]}"; batch=(); fi
                    run_cases "$case_name"
                    ;;
                *)
                    batch+=("$case_name")
                    if (( ${#batch[@]} == 24 )); then run_cases "${batch[@]}"; batch=(); fi
                    ;;
            esac
        done
        if (( ${#batch[@]} )); then run_cases "${batch[@]}"; fi
    fi
    bash scripts/check-ui-test-log.sh "$XDG_RUNTIME_DIR/ui-tests.log"
else
    if [[ -z $binary ]]; then
        # Compile before the bounded run, so a slow build cannot count as a demo.
        cargo build --locked
        demo_command=(cargo run --locked -- --demo)
    else
        demo_command=("$binary" --demo)
    fi
    if [[ $backend == wayland ]]; then export WAYLAND_DEBUG=client; fi
    set +e
    "${display_command[@]}" timeout --signal=INT --kill-after=3s 8s "${demo_command[@]}" \
        >"$XDG_RUNTIME_DIR/demo.log" 2>&1
    result=$?
    set -e
    if [[ $result != 0 && $result != 124 ]]; then
        tail -80 "$XDG_RUNTIME_DIR/demo.log" >&2
        exit 1
    fi
    if [[ $backend == wayland ]]; then
        # A live surface proves the executable opened a Wayland window.
        if ! grep -q 'wl_surface.*commit' "$XDG_RUNTIME_DIR/demo.log"; then
            tail -80 "$XDG_RUNTIME_DIR/demo.log" >&2
            exit 1
        fi
        printf '%s\n' 'Demo preferred Wayland with X11 available and GDK_BACKEND unset.'
    else
        printf '%s\n' 'Demo completed its bounded run on isolated Xvfb.'
    fi
fi
SESSION
