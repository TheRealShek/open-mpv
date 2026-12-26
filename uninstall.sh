#!/bin/sh
# Remove files created by the per-user source installation. RPM installations
# must be removed with the package manager instead.
set -eu

APP_ID="io.github.TheRealShek.Kina"
OLD_ID="io.github.TheRealShek.OpenMpv"
LEGACY_APP_ID="dev.thakur.OpenMpv"
PREFIX="${HOME}/.local"
SRC_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)

usage() {
    cat <<'EOF'
Usage: ./uninstall.sh [--prefix PATH]

Remove a source installation without changing the user's default applications.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --prefix)
            [ "$#" -ge 2 ] || { echo "--prefix requires a path" >&2; exit 2; }
            PREFIX=$2
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

case "$PREFIX" in
    /*) ;;
    *) echo "--prefix must be an absolute path" >&2; exit 2 ;;
esac

DATA_DIR="${PREFIX%/}/share"
APP_DIR="${DATA_DIR}/applications"
ICON_DIR="${DATA_DIR}/icons/hicolor/scalable/apps"
HICOLOR_DIR="${DATA_DIR}/icons/hicolor"

# shellcheck source=packaging/source-ownership.sh
. "${SRC_DIR}/packaging/source-ownership.sh"
check_source_ownership "${PREFIX%/}/bin" "$DATA_DIR"

rm -f "${PREFIX%/}/bin/open-mpv" \
    "${APP_DIR}/${OLD_ID}.desktop" \
    "${ICON_DIR}/${OLD_ID}.svg" \
    "${DATA_DIR}/metainfo/${OLD_ID}.metainfo.xml" \
    "${PREFIX%/}/bin/kina" \
    "${APP_DIR}/${APP_ID}.desktop" \
    "${APP_DIR}/${LEGACY_APP_ID}.desktop" \
    "${ICON_DIR}/${APP_ID}.svg" \
    "${ICON_DIR}/${LEGACY_APP_ID}.svg" \
    "${HICOLOR_DIR}/16x16/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/24x24/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/32x32/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/48x48/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/64x64/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/128x128/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/256x256/apps/${APP_ID}.png" \
    "${HICOLOR_DIR}/512x512/apps/${APP_ID}.png" \
    "${DATA_DIR}/metainfo/${APP_ID}.metainfo.xml" \
    "${DATA_DIR}/licenses/kina/LICENSE" \
    "${DATA_DIR}/licenses/kina/LICENSE.lucide"
rmdir "${DATA_DIR}/licenses/kina" 2>/dev/null || true
rm -f "${DATA_DIR}/licenses/open-mpv/LICENSE" "${DATA_DIR}/licenses/open-mpv/LICENSE.lucide"
rmdir "${DATA_DIR}/licenses/open-mpv" 2>/dev/null || true

update-desktop-database "${APP_DIR}" 2>/dev/null || true
gtk-update-icon-cache -f -t -q "${DATA_DIR}/icons/hicolor" 2>/dev/null || true

echo "Removed Kina. Default applications were unchanged."
