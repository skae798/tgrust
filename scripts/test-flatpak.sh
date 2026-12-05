#!/usr/bin/env bash
set -euo pipefail

usage='Usage: scripts/test-flatpak.sh [--preview] FINISHED_BUILD_DIRECTORY [EXPECTED_REVISION]'
preview=0
if [[ ${1:-} == --preview ]]; then preview=1; shift; fi
app_id=io.github.skae798.tgrust
binary_name=tgrust
if (( preview )); then app_id+=.preview; binary_name=tgrust-tauri; fi
export TGRUST_FLATPAK_TEST_BINARY=$binary_name
if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    printf '%s\n' "$usage"
    exit 0
fi
if (( $# < 1 || $# > 2 )); then
    printf '%s\n' "$usage" >&2
    exit 2
fi
export TGRUST_FLATPAK_EXPECT_REVISION=${2:-}
if [[ -n $TGRUST_FLATPAK_EXPECT_REVISION && ! $TGRUST_FLATPAK_EXPECT_REVISION =~ ^[0-9a-f]{12,40}$ ]]; then
    printf '%s\n' 'Expected a 12–40 character lowercase source revision.' >&2
    exit 2
fi
command -v flatpak >/dev/null || { printf '%s\n' 'Required: flatpak' >&2; exit 1; }
build=$(cd -- "$1" && pwd -P)
if [[ ! -x $build/files/bin/$binary_name ]] ||
    ! grep -Fxq "name=$app_id" "$build/metadata"; then
    printf '%s\n' 'Expected a finished tgrust Flatpak build directory.' >&2
    exit 1
fi
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
# GNOME 51's GTK3 pixbuf loader re-execs sandboxed SVG decoding through the
# Flatpak portal. That portal needs a registered application ref, even for a
# finished build tree. Validate Preview via a temporary exported bundle/profile;
# the owner's application/runtime installation is never modified.
if (( preview )); then
    package=$(mktemp -d /tmp/tgrust-preview-runtime.XXXXXXXX)
    trap 'rm -rf -- "$package"' EXIT
    architecture=$(flatpak --default-arch)
    flatpak build-export --arch="$architecture" "$package/repo" "$build" master >"$package/export.log" 2>&1
    flatpak build-bundle "$package/repo" "$package/preview.flatpak" "$app_id" master >"$package/bundle.log" 2>&1
    "$root/scripts/test-installed-flatpak.sh" --preview "$package/preview.flatpak" "$TGRUST_FLATPAK_EXPECT_REVISION"
    exit 0
fi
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
launch=(env HOME="$test_home" FLATPAK_USER_DIR="$TGRUST_FLATPAK_INSTALLATION" \
    "$TGRUST_FLATPAK_TOOL" build --runtime --readonly --die-with-parent \
    --unshare=network --nodevice=all --nofilesystem=host --nofilesystem=home \
    --socket=wayland --socket=x11 --socket=session-bus --nosocket=pulseaudio \
    --filesystem="$XDG_RUNTIME_DIR" \
    --env=HOME="$test_home" --env=WAYLAND_DEBUG=client \
    --env=XDG_DATA_HOME="$XDG_DATA_HOME" --env=XDG_CONFIG_HOME="$XDG_CONFIG_HOME" \
    --env=XDG_CACHE_HOME="$XDG_CACHE_HOME" --env=XDG_STATE_HOME="$XDG_STATE_HOME" \
    --env=GSK_RENDERER=cairo --env=LIBGL_ALWAYS_SOFTWARE=1 --env=GTK_A11Y=none \
    --env=GIO_USE_VFS=local --env=GSETTINGS_BACKEND=memory \
    "$TGRUST_FLATPAK_BUILD" "/app/bin/$TGRUST_FLATPAK_TEST_BINARY" )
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
chmod 700 "$runner/demo"
"$root/scripts/test-ui.sh" --wayland --demo --binary "$runner/demo"
if [[ -n $TGRUST_FLATPAK_EXPECT_REVISION ]]; then
    printf 'Verified Flatpak CLI source: %s\n' "$TGRUST_FLATPAK_EXPECT_REVISION"
fi
