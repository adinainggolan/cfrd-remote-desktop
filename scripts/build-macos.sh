#!/usr/bin/env bash
set -euo pipefail

# Build & package CFRD Client for macOS (.app bundle + .dmg + .zip).
# Run this script on macOS (Apple Silicon M1-M4 or Intel).
#
# Usage:
#   ./scripts/build-macos.sh            # build for current Mac architecture
#   ./scripts/build-macos.sh arm64      # build Apple Silicon (M1/M2/M3/M4)
#   ./scripts/build-macos.sh x86_64     # build Intel Mac
#   ./scripts/build-macos.sh universal  # build Universal binary (arm64 + x86_64)

if [ "$(uname -s)" != "Darwin" ]; then
    echo "ERROR: Script ini harus dijalankan di macOS (atau lewat GitHub Actions runner macos-14)." >&2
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
    echo "==> Building cfrd-client for ${target}..."
    rustup target add "$target" >/dev/null 2>&1 || true
    cargo build --release -p cfrd-client --target "$target"
}

ARCH_TAG=""
BIN_PATH=""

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
        BIN_PATH="target/${TARGET}/release/cfrd-client"
        ;;
    arm64|aarch64)
        ARCH_TAG="arm64"
        TARGET="aarch64-apple-darwin"
        build_target "$TARGET"
        BIN_PATH="target/${TARGET}/release/cfrd-client"
        ;;
    x86_64|intel)
        ARCH_TAG="x86_64"
        TARGET="x86_64-apple-darwin"
        build_target "$TARGET"
        BIN_PATH="target/${TARGET}/release/cfrd-client"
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
        BIN_PATH="target/universal-apple-darwin/release/cfrd-client"
        ;;
    *)
        echo "Mode tidak dikenal: $MODE (gunakan: native | arm64 | x86_64 | universal)" >&2
        exit 1
        ;;
esac

echo "==> Packaging ${APP_DIR}..."
rm -rf "$APP_DIR"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"
cp "$BIN_PATH" "${APP_DIR}/Contents/MacOS/cfrd-client"
chmod +x "${APP_DIR}/Contents/MacOS/cfrd-client"
cp macos/Info.plist "${APP_DIR}/Contents/Info.plist"

# Build macOS .icns icon from 512x512 PNG using native sips + iconutil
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

# Ad-hoc code sign (required on Apple Silicon macOS)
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

echo "==> Done! macOS artifacts ready:"
ls -lh "$ZIP_OUT" "$DMG_OUT" 2>/dev/null || ls -lh "$ZIP_OUT"
