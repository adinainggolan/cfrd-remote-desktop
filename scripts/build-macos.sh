#!/usr/bin/env bash
set -euo pipefail

# Build & package CFRD Client (.app + .dmg + .zip) AND CFRD Server for macOS.
# Run this script on macOS (Apple Silicon M1-M4 or Intel).
#
# Usage:
#   ./scripts/build-macos.sh            # build for current Mac architecture
#   ./scripts/build-macos.sh arm64      # build Apple Silicon (M1/M2/M3/M4)
#   ./scripts/build-macos.sh x86_64     # build Intel Mac
#   ./scripts/build-macos.sh universal  # build Universal binaries (arm64 + x86_64)

if [ "$(uname -s)" != "Darwin" ]; then
    echo "ERROR: Script ini harus dijalankan di macOS (atau lewat GitHub Actions runner macos-latest)." >&2
    exit 1
fi

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

MODE="${1:-native}"
APP_NAME="CFRD Remote"
APP_DIR="dist/${APP_NAME}.app"

mkdir -p dist

build_target() {
    local target="$1"
    echo "==> Building cfrd-client & cfrd-server for ${target}..."
    rustup target add "$target" >/dev/null 2>&1 || true
    cargo build --release -p cfrd-client -p cfrd-server --target "$target"
}

ARCH_TAG=""
CLIENT_BIN=""
SERVER_BIN=""

case "$MODE" in
    native)
        HOST_ARCH="$(uname -m)"
        if [ "$HOST_ARCH" = "arm64" ]; then
            ARCH_TAG="arm64"
            TARGET="aarch64-apple-darwin"
        else
            ARCH_TAG="x86_64"
            TARGET="x86_64-apple-darwin"
        fi
        build_target "$TARGET"
        CLIENT_BIN="target/${TARGET}/release/cfrd-client"
        SERVER_BIN="target/${TARGET}/release/cfrd-server"
        ;;
    arm64|aarch64)
        ARCH_TAG="arm64"
        TARGET="aarch64-apple-darwin"
        build_target "$TARGET"
        CLIENT_BIN="target/${TARGET}/release/cfrd-client"
        SERVER_BIN="target/${TARGET}/release/cfrd-server"
        ;;
    x86_64|intel)
        ARCH_TAG="x86_64"
        TARGET="x86_64-apple-darwin"
        build_target "$TARGET"
        CLIENT_BIN="target/${TARGET}/release/cfrd-client"
        SERVER_BIN="target/${TARGET}/release/cfrd-server"
        ;;
    universal)
        ARCH_TAG="universal"
        build_target "aarch64-apple-darwin"
        build_target "x86_64-apple-darwin"
        mkdir -p target/universal-apple-darwin/release
        lipo -create \
            target/aarch64-apple-darwin/release/cfrd-client \
            target/x86_64-apple-darwin/release/cfrd-client \
            -output target/universal-apple-darwin/release/cfrd-client
        lipo -create \
            target/aarch64-apple-darwin/release/cfrd-server \
            target/x86_64-apple-darwin/release/cfrd-server \
            -output target/universal-apple-darwin/release/cfrd-server
        CLIENT_BIN="target/universal-apple-darwin/release/cfrd-client"
        SERVER_BIN="target/universal-apple-darwin/release/cfrd-server"
        ;;
    *)
        echo "Mode tidak dikenal: $MODE (gunakan: native | arm64 | x86_64 | universal)" >&2
        exit 1
        ;;
esac

# Copy & ad-hoc sign macOS server binary
SERVER_OUT="dist/cfrd-server-macos-${ARCH_TAG}"
cp "$SERVER_BIN" "$SERVER_OUT"
chmod +x "$SERVER_OUT"
if command -v codesign >/dev/null 2>&1; then
    codesign --force --sign - "$SERVER_OUT"
fi

echo "==> Packaging ${APP_DIR}..."
rm -rf "$APP_DIR"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"
cp "$CLIENT_BIN" "${APP_DIR}/Contents/MacOS/cfrd-client"
chmod +x "${APP_DIR}/Contents/MacOS/cfrd-client"
cp macos/Info.plist "${APP_DIR}/Contents/Info.plist"

if [ -f "macos/AppIcon.png" ] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    WORK_ICON="$(mktemp -d)"
    ICONSET="${WORK_ICON}/AppIcon.iconset"
    mkdir -p "$ICONSET"
    for sz in 16 32 128 256 512; do
        sips -z "$sz" "$sz" macos/AppIcon.png --out "${ICONSET}/icon_${sz}x${sz}.png" >/dev/null
    done
    sips -z 32 32   macos/AppIcon.png --out "${ICONSET}/icon_16x16@2x.png" >/dev/null
    sips -z 64 64   macos/AppIcon.png --out "${ICONSET}/icon_32x32@2x.png" >/dev/null
    sips -z 256 256 macos/AppIcon.png --out "${ICONSET}/icon_128x128@2x.png" >/dev/null
    sips -z 512 512 macos/AppIcon.png --out "${ICONSET}/icon_256x256@2x.png" >/dev/null
    cp macos/AppIcon.png "${ICONSET}/icon_512x512@2x.png"
    iconutil -c icns "$ICONSET" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"
    rm -rf "$WORK_ICON"
fi

if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$APP_DIR"
fi

ZIP_OUT="dist/CFRD-macOS-${ARCH_TAG}.zip"
rm -f "$ZIP_OUT"
ditto -c -k --sequesterRsrc --keepParent "$APP_DIR" "$ZIP_OUT"

DMG_OUT="dist/CFRD-macOS-${ARCH_TAG}.dmg"
rm -f "$DMG_OUT"
if command -v hdiutil >/dev/null 2>&1; then
    DMG_STAGE="$(mktemp -d)"
    cp -R "$APP_DIR" "${DMG_STAGE}/"
    ln -s /Applications "${DMG_STAGE}/Applications"
    hdiutil create \
        -volname "CFRD Remote" \
        -srcfolder "$DMG_STAGE" \
        -ov -format UDZO \
        "$DMG_OUT" >/dev/null
    rm -rf "$DMG_STAGE"
fi

echo "==> Done! macOS Client & Server artifacts ready:"
ls -lh "$ZIP_OUT" "$DMG_OUT" "$SERVER_OUT" 2>/dev/null || ls -lh "$ZIP_OUT" "$SERVER_OUT"
