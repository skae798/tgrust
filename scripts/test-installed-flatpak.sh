#!/usr/bin/env bash
set -euo pipefail

usage='Usage: scripts/test-installed-flatpak.sh [--preview] [--ipc-wayland] PACKAGE.flatpak [EXPECTED_REVISION]'
preview=0
ipc=0
while (( $# )); do
    case "$1" in
        --preview) preview=1 ;;
        --ipc-wayland) ipc=1 ;;
        --help|-h) printf '%s\n' "$usage"; exit 0 ;;
        --*) printf '%s\n' "$usage" >&2; exit 2 ;;
        *) break ;;
    esac
    shift
done
if (( ipc && !preview )); then
    printf '%s\n' 'Wayland IPC checks require --preview.' >&2
    exit 2
fi
if (( $# < 1 || $# > 2 )); then printf '%s\n' "$usage" >&2; exit 2; fi
if (( ipc && $# != 2 )); then
    printf '%s\n' 'IPC checks require the expected source revision.' >&2
    exit 2
fi
export TGRUST_FLATPAK_TEST_IPC=$ipc
export TGRUST_FLATPAK_TEST_APP_ID=io.github.skae798.tgrust
export TGRUST_FLATPAK_TEST_BINARY=tgrust
if (( preview )); then TGRUST_FLATPAK_TEST_APP_ID+=.preview; TGRUST_FLATPAK_TEST_BINARY=tgrust-tauri; fi
export TGRUST_FLATPAK_EXPECT_REVISION=${2:-}
if [[ -n $TGRUST_FLATPAK_EXPECT_REVISION && ! $TGRUST_FLATPAK_EXPECT_REVISION =~ ^[0-9a-f]{12,40}$ ]]; then
    printf '%s\n' 'Expected a 12–40 character lowercase source revision.' >&2
    exit 2
fi
for tool in bwrap flatpak python3 realpath readlink desktop-file-validate dbus-run-session; do
    command -v "$tool" >/dev/null || { printf 'Required: %s\n' "$tool" >&2; exit 1; }
done
if (( ipc )); then
    for tool in node tauri-driver WebKitWebDriver mutter xvfb-run timeout; do
        command -v "$tool" >/dev/null || { printf 'Required for IPC: %s\n' "$tool" >&2; exit 1; }
    done
fi
export TGRUST_FLATPAK_TEST_HOST_NETNS
TGRUST_FLATPAK_TEST_HOST_NETNS=$(readlink /proc/self/ns/net)
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
bundle=$(realpath -e -- "$1")
# Only reuse runtime files. Never install into or modify this installation.
runtime_installation=$(realpath -e -- "${TGRUST_FLATPAK_RUNTIME_DIR:-${FLATPAK_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/flatpak}}")
if [[ ! -f $bundle || ! -d $runtime_installation/runtime ]]; then
    printf '%s\n' 'Expected a bundle and an existing Flatpak runtime installation.' >&2
    exit 1
fi
profile=$(mktemp -d /tmp/tgrust-installed-flatpak.XXXXXXXX)
printf 'Isolated installation and logs: %s\n' "$profile"
mkdir -- "$profile/home" "$profile/runtime" "$profile/data" "$profile/config" \
    "$profile/cache" "$profile/state" "$profile/installation" "$profile/etc"
chmod 700 "$profile/runtime"
# Keep artifacts for inspection. No existing installation or profile is cleared.
# Hide physical GPU devices before any GI decoding or Flatpak/portal activation.
# Runtime lookup is read-only, and installation cannot fetch remote dependencies.
exec bwrap --bind / / --ro-bind "$runtime_installation" "$runtime_installation" \
    --dev /dev --proc /proc --unshare-pid --unshare-ipc --unshare-net \
    --die-with-parent --new-session -- \
    env -u DISPLAY -u WAYLAND_DISPLAY -u WAYLAND_SOCKET -u XAUTHORITY \
    -u DBUS_SESSION_BUS_ADDRESS -u DBUS_SESSION_BUS_PID -u DBUS_STARTER_ADDRESS \
    -u DBUS_STARTER_BUS_TYPE -u AT_SPI_BUS_ADDRESS -u TG_API_ID -u TG_API_HASH \
    -u GH_TOKEN -u GITHUB_TOKEN -u SSH_AUTH_SOCK -u GPG_AGENT_INFO \
    HOME="$profile/home" XDG_RUNTIME_DIR="$profile/runtime" \
    XDG_DATA_HOME="$profile/data" XDG_CONFIG_HOME="$profile/config" \
    XDG_CACHE_HOME="$profile/cache" XDG_STATE_HOME="$profile/state" \
    FLATPAK_USER_DIR="$profile/installation" FLATPAK_SYSTEM_DIR="$runtime_installation" \
    FLATPAK_CONFIG_DIR="$profile/etc" GIO_USE_VFS=local GSETTINGS_BACKEND=memory \
    bash -s -- "$root" "$bundle" "$profile" <<'CHECK'
set -euo pipefail
ulimit -c 0
root=$1
bundle=$2
profile=$3
verify_options=()
if [[ $TGRUST_FLATPAK_TEST_BINARY == tgrust-tauri ]]; then verify_options+=(--preview); fi
python3 "$root/scripts/verify-flatpak-bundle.py" "${verify_options[@]}" "$bundle" > "$profile/bundle.json"
flatpak --user install --bundle --noninteractive --no-deps --no-related "$bundle" \
    > "$profile/install.log" 2>&1
app_id=$TGRUST_FLATPAK_TEST_APP_ID
flatpak --user info --show-ref --show-runtime "$app_id" > "$profile/installed.txt"
desktop="$FLATPAK_USER_DIR/exports/share/applications/$app_id.desktop"
desktop-file-validate "$desktop"
test -s "$FLATPAK_USER_DIR/exports/share/metainfo/$app_id.metainfo.xml"
if [[ $TGRUST_FLATPAK_TEST_BINARY == tgrust-tauri ]]; then
    # GTK3/Glycin must decode system SVGs through the nested Flatpak portal.
    # Running this in the registered temporary ref catches the packaging seam.
    dbus-run-session -- flatpak --user run --command=python3 --die-with-parent \
        --unshare=network --nodevice=all --nofilesystem=host --nofilesystem=home \
        --socket=session-bus --nosocket=pulseaudio --no-a11y-bus "$app_id" \
        -c 'import gi; gi.require_version("GdkPixbuf", "2.0"); from gi.repository import GdkPixbuf; image = GdkPixbuf.Pixbuf.new_from_file("/usr/share/icons/Adwaita/scalable/status/image-missing.svg"); assert image.get_width() > 0 and image.get_height() > 0; print("Sandboxed runtime SVG decoded")' \
        >"$profile/svg-loader.log" 2>&1 || { cat "$profile/svg-loader.log" >&2; exit 1; }
fi
cat > "$profile/demo" <<'DEMO'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && $1 == --demo ]] || exit 2
# test-ui.sh supplies the private HOME, displays, bus and GPU isolation.
test_home=$XDG_RUNTIME_DIR/home
mkdir -p -- "$test_home"
launch=(env HOME="$test_home" flatpak --user run --die-with-parent --unshare=network --nodevice=all \
    --nofilesystem=host --nofilesystem=home --socket=wayland --socket=x11 \
    --socket=session-bus --nosocket=pulseaudio --no-a11y-bus \
    --filesystem="$XDG_RUNTIME_DIR" --env=HOME="$test_home" \
    --env=XDG_DATA_HOME="$XDG_DATA_HOME" --env=XDG_CONFIG_HOME="$XDG_CONFIG_HOME" \
    --env=XDG_CACHE_HOME="$XDG_CACHE_HOME" --env=XDG_STATE_HOME="$XDG_STATE_HOME" \
    --env=GSK_RENDERER=cairo --env=LIBGL_ALWAYS_SOFTWARE=1 --env=GTK_A11Y=none \
    --env=GIO_USE_VFS=local --env=GSETTINGS_BACKEND=memory --env=WAYLAND_DEBUG=client \
    "$TGRUST_FLATPAK_TEST_APP_ID" )
if [[ -n ${TGRUST_FLATPAK_EXPECT_REVISION:-} ]]; then
    version=$("${launch[@]}" --version)
    printf '%s\n' "$version"
    short=${TGRUST_FLATPAK_EXPECT_REVISION:0:12}
    expected="^tgrust[[:space:]][^[:space:]]+[[:space:]]\\($short\\)$"
    if [[ $TGRUST_FLATPAK_TEST_BINARY == tgrust-tauri ]]; then expected="^tgrust-tauri[[:space:]][^[:space:]]+[[:space:]]preview[[:space:]]\\($short\\)$"; fi
    if [[ ! $version =~ $expected ]]; then
        printf '%s\n' 'Flatpak CLI version does not match the expected source revision.' >&2
        exit 1
    fi
fi
exec "${launch[@]}" --demo
DEMO
if (( TGRUST_FLATPAK_TEST_IPC )); then
    # WebKit automation uses TCP, shared only within this private network namespace.
    # Refuse to open an automation listener on the owner's host network.
    export TGRUST_FLATPAK_TEST_PRIVATE_NETNS
    TGRUST_FLATPAK_TEST_PRIVATE_NETNS=$(readlink /proc/self/ns/net)
    [[ $TGRUST_FLATPAK_TEST_PRIVATE_NETNS != "$TGRUST_FLATPAK_TEST_HOST_NETNS" ]] || {
        printf '%s\n' 'IPC test requires an isolated network namespace.' >&2; exit 1;
    }
    cat > "$profile/webdriver-app" <<'AUTOMATION'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && $1 == --demo ]] || exit 2
[[ $(readlink /proc/self/ns/net) == "${TGRUST_FLATPAK_TEST_PRIVATE_NETNS:-}" ]] || exit 2
automation=(--env=TAURI_WEBVIEW_AUTOMATION=true --env=TAURI_AUTOMATION=true)
for key in WEBKIT_INSPECTOR_SERVER WEBKIT_INSPECTOR_HTTP_SERVER; do
    if [[ -v $key ]]; then automation+=("--env=$key=${!key}"); fi
done
exec flatpak --user run --die-with-parent --share=network --nodevice=all \
    --nofilesystem=host --nofilesystem=home --socket=wayland --socket=x11 \
    --socket=session-bus --nosocket=pulseaudio --no-a11y-bus \
    --filesystem="$XDG_RUNTIME_DIR" --env=HOME="$HOME" \
    --env=XDG_DATA_HOME="$XDG_DATA_HOME" --env=XDG_CONFIG_HOME="$XDG_CONFIG_HOME" \
    --env=XDG_CACHE_HOME="$XDG_CACHE_HOME" --env=XDG_STATE_HOME="$XDG_STATE_HOME" \
    --env=LIBGL_ALWAYS_SOFTWARE=1 --env=GTK_A11Y=none --env=GIO_USE_VFS=local \
    --env=GSETTINGS_BACKEND=memory --env=WAYLAND_DEBUG=client "${automation[@]}" \
    "$TGRUST_FLATPAK_TEST_APP_ID" --demo
AUTOMATION
    chmod 700 "$profile/webdriver-app"
fi
chmod 700 "$profile/demo"
"$root/scripts/test-ui.sh" --wayland --demo --binary "$profile/demo" > "$profile/wayland.log" 2>&1
if (( TGRUST_FLATPAK_TEST_IPC )); then
    "$root/scripts/test-tauri.sh" --wayland "$profile/webdriver-app" > "$profile/wayland-ipc.log" 2>&1
    printf '%s\n' 'Installed Preview WebKit IPC passed on Wayland (native picker automation excluded).'
fi
cat "$profile/bundle.json" "$profile/installed.txt"
printf '%s\n' 'Installed bundle preferred Wayland with X11 available.'
if [[ -n $TGRUST_FLATPAK_EXPECT_REVISION ]]; then
    printf 'Verified installed Flatpak CLI source: %s\n' "$TGRUST_FLATPAK_EXPECT_REVISION"
fi
CHECK
