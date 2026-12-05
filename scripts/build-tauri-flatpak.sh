#!/usr/bin/env bash
set -euo pipefail

usage='Использование: build-tauri-flatpak.sh [путь к пакету.flatpak]'
if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    printf '%s\n' "$usage"
    exit 0
fi
if (( $# > 1 )); then
    printf '%s\n' "$usage" >&2
    exit 2
fi

for tool in flatpak-builder flatpak git cargo node npm tar flock realpath mktemp appstreamcli gzip grep python3; do
    if ! command -v "$tool" >/dev/null; then
        printf 'Требуется %s. См. сборку Flatpak в docs/guide.md.\n' "$tool" >&2
        exit 1
    fi
done
if ! appstreamcli compose --help >/dev/null 2>&1; then
    printf '%s\n' 'Требуется модуль AppStream Compose (Fedora: appstream-compose). См. docs/guide.md.' >&2
    exit 1
fi

app_id=io.github.skae798.tgrust.preview
root=$(git -C "$(dirname -- "${BASH_SOURCE[0]}")" rev-parse --show-toplevel)
python3 "$root/scripts/verify-flatpak-bundle.py" --check-tools
revision=$(git -C "$root" rev-parse HEAD)
bundle=$(realpath -m -- "${1:-tgrust-preview.flatpak}")
cache_dir="${XDG_CACHE_HOME:-$HOME/.cache}/tgrust-tauri-flatpak"

mkdir -p -- "$cache_dir"
exec 9>"$cache_dir/build.lock"
flock 9

stage=$(mktemp -d "$cache_dir/source.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
mkdir -- "$stage/source"
git -C "$root" archive "$revision" Cargo.toml Cargo.lock LICENSE data src patches desktop frontend | tar -x -C "$stage/source"
git -C "$root" show "$revision:packaging/flatpak/$app_id.yml" > "$stage/$app_id.yml"
# Reject invalid source metadata before vendoring dependencies or starting the SDK.
appstreamcli validate --no-net "$stage/source/data/$app_id.metainfo.xml"
(
    cd -- "$stage/source"
    npm --prefix frontend ci
    npm --prefix frontend run build
    rm -rf -- frontend/node_modules
    mkdir -p .cargo
    cargo vendor --locked vendor > .cargo/config.toml
    # Keep source provenance in the offline SDK build without assigning a native
    # updater build number to the Flatpak package.
    printf '\n[env]\nTGRUST_SOURCE_REVISION = { value = "%s", force = true }\n' \
        "${revision:0:12}" >> .cargo/config.toml
)

flatpak-builder --user --disable-rofiles-fuse --force-clean \
    --state-dir="$cache_dir/builder" --repo="$cache_dir/repo" \
    "$cache_dir/build" "$stage/$app_id.yml"
catalog="$cache_dir/build/files/share/app-info/xmls/$app_id.xml.gz"
appstreamcli validate --no-net "$catalog"
if ! gzip -cd -- "$catalog" | grep -F -- "<id>$app_id</id>" >/dev/null; then
    printf '%s\n' 'Каталог AppStream не содержит tgrust. Пакет не создан.' >&2
    exit 1
fi
flatpak build-bundle "$cache_dir/repo" "$bundle" "$app_id" \
    --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo
python3 "$root/scripts/verify-flatpak-bundle.py" --preview "$bundle"
printf 'Пакет из коммита %s: %s\n' "${revision:0:12}" "$bundle"
