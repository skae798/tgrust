#!/usr/bin/env bash
set -euo pipefail

usage='Usage: scripts/test-flatpak.sh FINISHED_BUILD_DIRECTORY'
if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    printf '%s\n' "$usage"
    exit 0
fi
if (( $# != 1 )); then
    printf '%s\n' "$usage" >&2
    exit 2
fi
command -v flatpak >/dev/null || { printf '%s\n' 'Required: flatpak' >&2; exit 1; }
build=$(cd -- "$1" && pwd -P)
if [[ ! -x $build/files/bin/tgrust ]] ||
    ! grep -Fxq 'name=io.github.skae798.tgrust' "$build/metadata"; then
    printf '%s\n' 'Expected a finished tgrust Flatpak build directory.' >&2
    exit 1
fi
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
# Only runtime lookup uses the existing installation; no app is installed or run
# through it. The child gets private HOME/XDG data and the Platform, not the SDK.
export TGRUST_FLATPAK_INSTALLATION=${FLATPAK_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/flatpak}
if [[ $TGRUST_FLATPAK_INSTALLATION != /* ]]; then
    printf '%s\n' 'The Flatpak installation path must be absolute.' >&2
    exit 1
fi
export TGRUST_FLATPAK_TOOL=$(command -v flatpak)
export TGRUST_FLATPAK_BUILD=$build
runner=$(mktemp -d /tmp/tgrust-flatpak-check.XXXXXXXX)
trap 'rm -rf -- "$runner"' EXIT
cat > "$runner/demo" <<'DEMO'
#!/usr/bin/env bash
set -euo pipefail
[[ $# == 1 && $1 == --demo ]] || exit 2
: "${XDG_RUNTIME_DIR:?}" "${XDG_DATA_HOME:?}" "${XDG_CONFIG_HOME:?}" "${XDG_CACHE_HOME:?}" "${XDG_STATE_HOME:?}"
test_home=$XDG_RUNTIME_DIR/home
mkdir -p -- "$test_home"
# test-ui.sh supplies a private bus/display and hides physical GPU devices.
# Flatpak maps that display to its own runtime directory; do not override it.
exec env HOME="$test_home" FLATPAK_USER_DIR="$TGRUST_FLATPAK_INSTALLATION" \
    "$TGRUST_FLATPAK_TOOL" build --runtime --readonly --die-with-parent \
    --unshare=network --nodevice=all --nofilesystem=host --nofilesystem=home \
    --socket=wayland --socket=x11 --socket=session-bus --nosocket=pulseaudio \
    --filesystem="$XDG_RUNTIME_DIR" \
    --env=HOME="$test_home" --env=WAYLAND_DEBUG=client \
    --env=XDG_DATA_HOME="$XDG_DATA_HOME" --env=XDG_CONFIG_HOME="$XDG_CONFIG_HOME" \
    --env=XDG_CACHE_HOME="$XDG_CACHE_HOME" --env=XDG_STATE_HOME="$XDG_STATE_HOME" \
    --env=GSK_RENDERER=cairo --env=LIBGL_ALWAYS_SOFTWARE=1 --env=GTK_A11Y=none \
    --env=GIO_USE_VFS=local --env=GSETTINGS_BACKEND=memory \
    "$TGRUST_FLATPAK_BUILD" /app/bin/tgrust --demo
DEMO
chmod 700 "$runner/demo"
"$root/scripts/test-ui.sh" --wayland --demo --binary "$runner/demo"
