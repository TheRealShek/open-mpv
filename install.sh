#!/bin/sh
# Build and install Kina. Packaging can stage an existing release build
# with --no-build --prefix /usr --destdir <buildroot>.
set -eu

APP_ID="io.github.TheRealShek.Kina"
OLD_ID="io.github.TheRealShek.OpenMpv"
LEGACY_APP_ID="dev.thakur.OpenMpv"
SRC_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
PREFIX="${HOME}/.local"
DESTDIR=""
BUILD=true
SET_DEFAULT=false

usage() {
    cat <<'EOF'
Usage: ./install.sh [OPTIONS]

Options:
  --prefix PATH     Installation prefix (default: ~/.local)
  --destdir PATH    Stage files below PATH for packaging
  --no-build        Install the existing target/release/kina binary
  --set-default     Make Kina the default for supported media
  -h, --help        Show this help
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --prefix)
            [ "$#" -ge 2 ] || { echo "--prefix requires a path" >&2; exit 2; }
            PREFIX=$2
            shift 2
            ;;
        --destdir)
            [ "$#" -ge 2 ] || { echo "--destdir requires a path" >&2; exit 2; }
            DESTDIR=$2
            shift 2
            ;;
        --no-build)
            BUILD=false
            shift
            ;;
        --set-default)
            SET_DEFAULT=true
            shift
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
case "$PREFIX" in
    *[!A-Za-z0-9_./-]*)
        echo "--prefix may contain only letters, digits, '_', '.', '/' and '-'" >&2
        exit 2
        ;;
esac
case "$DESTDIR" in
    ""|/*) ;;
    *) echo "--destdir must be an absolute path" >&2; exit 2 ;;
esac
if [ -n "$DESTDIR" ] && [ "$SET_DEFAULT" = true ]; then
    echo "--set-default cannot be used with a staged installation" >&2
    exit 2
fi

INSTALL_BIN_DIR="${PREFIX%/}/bin"
INSTALL_DATA_DIR="${PREFIX%/}/share"
BIN_DIR="${DESTDIR}${INSTALL_BIN_DIR}"
APP_DIR="${DESTDIR}${INSTALL_DATA_DIR}/applications"
ICON_DIR="${DESTDIR}${INSTALL_DATA_DIR}/icons/hicolor/scalable/apps"
HICOLOR_DIR="${DESTDIR}${INSTALL_DATA_DIR}/icons/hicolor"
METAINFO_DIR="${DESTDIR}${INSTALL_DATA_DIR}/metainfo"
LICENSE_DIR="${DESTDIR}${INSTALL_DATA_DIR}/licenses/kina"

# Preflight every write/removal before building or changing installed files.
# shellcheck source=packaging/source-ownership.sh
. "${SRC_DIR}/packaging/source-ownership.sh"
check_source_ownership "$BIN_DIR" "${DESTDIR}${INSTALL_DATA_DIR}"

if [ "$BUILD" = true ]; then
    cargo build --release --locked --manifest-path "${SRC_DIR}/Cargo.toml"
fi

if [ ! -x "${SRC_DIR}/target/release/kina" ]; then
    echo "target/release/kina does not exist; build it or omit --no-build" >&2
    exit 1
fi

mkdir -p "${BIN_DIR}" "${APP_DIR}" "${ICON_DIR}" "${METAINFO_DIR}" "${LICENSE_DIR}"
install -m 755 "${SRC_DIR}/target/release/kina" "${BIN_DIR}/kina"
install -m 644 "${SRC_DIR}/data/${APP_ID}.svg" "${ICON_DIR}/${APP_ID}.svg"
for icon_size in 16 24 32 48 64 128 256 512; do
    icon_src="${SRC_DIR}/data/hicolor/${icon_size}x${icon_size}/apps/${APP_ID}.png"
    icon_dst="${HICOLOR_DIR}/${icon_size}x${icon_size}/apps"
    mkdir -p "${icon_dst}"
    install -T -m 644 "${icon_src}" "${icon_dst}/${APP_ID}.png"
done
install -m 644 "${SRC_DIR}/data/${APP_ID}.metainfo.xml" \
    "${METAINFO_DIR}/${APP_ID}.metainfo.xml"
install -m 644 "${SRC_DIR}/LICENSE" "${LICENSE_DIR}/LICENSE"
install -m 644 "${SRC_DIR}/data/icons/LICENSE.lucide" "${LICENSE_DIR}/LICENSE.lucide"
sed "s|@BINDIR@|${INSTALL_BIN_DIR}|" "${SRC_DIR}/data/${APP_ID}.desktop" \
    > "${APP_DIR}/${APP_ID}.desktop"
chmod 644 "${APP_DIR}/${APP_ID}.desktop"

# Keep existing MIME defaults working without a second launcher.
ln -sfnT kina "${BIN_DIR}/open-mpv"
sed '/^\[Desktop Entry\]$/a NoDisplay=true' "${APP_DIR}/${APP_ID}.desktop" |
    install -m 644 /dev/stdin "${APP_DIR}/${OLD_ID}.desktop"

# Remove the pre-release application ID so upgrading an existing source
# install does not leave a duplicate launcher behind.
rm -f "${ICON_DIR}/${OLD_ID}.svg" "${METAINFO_DIR}/${OLD_ID}.metainfo.xml" \
    "${APP_DIR}/${LEGACY_APP_ID}.desktop" \
    "${ICON_DIR}/${LEGACY_APP_ID}.svg"

rm -f "${DESTDIR}${INSTALL_DATA_DIR}/licenses/open-mpv/LICENSE" "${DESTDIR}${INSTALL_DATA_DIR}/licenses/open-mpv/LICENSE.lucide"
rmdir "${DESTDIR}${INSTALL_DATA_DIR}/licenses/open-mpv" 2>/dev/null || true

if [ -z "$DESTDIR" ]; then
    update-desktop-database "${INSTALL_DATA_DIR}/applications" 2>/dev/null || true
    gtk-update-icon-cache -f -t -q "${INSTALL_DATA_DIR}/icons/hicolor" 2>/dev/null || true
fi

if [ "$SET_DEFAULT" = true ]; then
    # This list mirrors the desktop entry and config's supported extensions.
    for mime in image/jpeg image/png image/apng image/webp image/avif \
        image/bmp image/gif image/svg+xml image/svg+xml-compressed \
        image/heif image/jxl image/tiff image/jp2 image/x-jp2-codestream \
        image/vnd.microsoft.icon image/x-win-bitmap image/x-tga image/qoi \
        image/x-exr image/x-dds image/vnd.ms-dds image/x-portable-anymap \
        image/x-portable-bitmap image/x-portable-graymap \
        image/x-portable-pixmap image/x-xbitmap image/x-xpixmap \
        video/mp4 video/x-matroska video/webm video/quicktime \
        video/vnd.avi video/x-msvideo; do
        xdg-mime default "${APP_ID}.desktop" "$mime"
    done
fi

echo "Installed ${BIN_DIR}/kina."
if [ "$SET_DEFAULT" = false ] && [ -z "$DESTDIR" ]; then
    echo "Default applications were unchanged; use --set-default to select Kina for supported media."
fi
