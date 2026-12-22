#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export JAVA_HOME="${JAVA_HOME:-$HOME/.local/jdk}"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/.local/android}"
export ANDROID_SDK_ROOT="$ANDROID_HOME"

NDK_DIR="${ANDROID_NDK_HOME:-}"
if [ -z "$NDK_DIR" ]; then
    NDK_DIR="$(ls -d "$ANDROID_HOME"/ndk/* 2>/dev/null | sort -V | tail -n 1 || true)"
fi
BUILD_TOOLS_DIR="$(ls -d "$ANDROID_HOME"/build-tools/* 2>/dev/null | sort -V | tail -n 1 || true)"
PLATFORM_JAR="$(ls "$ANDROID_HOME"/platforms/android-*/android.jar 2>/dev/null | sort -V | tail -n 1 || true)"

if [ -z "$NDK_DIR" ] || [ -z "$BUILD_TOOLS_DIR" ] || [ -z "$PLATFORM_JAR" ]; then
    echo "ERROR: Android SDK / NDK / Build-Tools tidak ditemukan di $ANDROID_HOME" >&2
    exit 1
fi

TOOLCHAIN="$NDK_DIR/toolchains/llvm/prebuilt/linux-x86_64"
export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$JAVA_HOME/bin:$BUILD_TOOLS_DIR:$TOOLCHAIN/bin:$PATH"

API_LEVEL=26
export CC_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android${API_LEVEL}-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android${API_LEVEL}-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN/bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN/bin/aarch64-linux-android${API_LEVEL}-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_AR="$TOOLCHAIN/bin/llvm-ar"
export ANDROID_NDK_HOME="$NDK_DIR"
export CARGO_HTTP_MULTIPLEXING=false

echo "[1/4] Compiling Rust Android native library (aarch64-linux-android)..."
cargo build \
    --manifest-path crates/cfrd-android/Cargo.toml \
    --target aarch64-linux-android \
    --release

SO_PATH="crates/cfrd-android/target/aarch64-linux-android/release/libcfrd_android.so"
if [ ! -f "$SO_PATH" ]; then
    echo "ERROR: Built library not found at $SO_PATH" >&2
    exit 1
fi

echo "[2/4] Compiling CfrdNativeActivity & preparing APK resources..."
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

mkdir -p "$WORK_DIR/classes" "$WORK_DIR/apk_root/lib/arm64-v8a"
"$JAVA_HOME/bin/javac" \
    --release 8 \
    -classpath "$PLATFORM_JAR" \
    -d "$WORK_DIR/classes" \
    android/src/com/cfrd/remote/CfrdNativeActivity.java

"$BUILD_TOOLS_DIR/d8" \
    --min-api 26 \
    --lib "$PLATFORM_JAR" \
    --output "$WORK_DIR/apk_root" \
    $(find "$WORK_DIR/classes" -name '*.class')

cp "$SO_PATH" "$WORK_DIR/apk_root/lib/arm64-v8a/libcfrd_android.so"

# Bundle libc++_shared.so if libcfrd_android.so links against it dynamically
if "$TOOLCHAIN/bin/llvm-readelf" -d "$SO_PATH" | grep -q 'libc++_shared.so'; then
    LIBCXX="$TOOLCHAIN/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so"
    if [ -f "$LIBCXX" ]; then
        cp "$LIBCXX" "$WORK_DIR/apk_root/lib/arm64-v8a/libc++_shared.so"
        echo "  Bundled libc++_shared.so"
    fi
fi

"$BUILD_TOOLS_DIR/aapt2" compile --dir android/res -o "$WORK_DIR/res.zip"
"$BUILD_TOOLS_DIR/aapt2" link \
    -I "$PLATFORM_JAR" \
    --manifest android/AndroidManifest.xml \
    -R "$WORK_DIR/res.zip" \
    -o "$WORK_DIR/unaligned.apk" \
    --auto-add-overlay

(
    cd "$WORK_DIR/apk_root"
    zip -q -0 -r "$WORK_DIR/unaligned.apk" lib classes.dex
)

echo "[3/4] Aligning & signing APK..."
"$BUILD_TOOLS_DIR/zipalign" -f -p 4 "$WORK_DIR/unaligned.apk" "$WORK_DIR/aligned.apk"

KEYSTORE="${CFRD_ANDROID_KEYSTORE:-$ANDROID_HOME/cfrd-debug.keystore}"
KS_PASS="${CFRD_ANDROID_KEYSTORE_PASS:-android}"
KEY_ALIAS="${CFRD_ANDROID_KEY_ALIAS:-cfrd}"
KEY_PASS="${CFRD_ANDROID_KEY_PASS:-$KS_PASS}"

if [ -n "${CFRD_ANDROID_KEYSTORE_B64:-}" ]; then
    KEYSTORE="$WORK_DIR/ci-release.keystore"
    printf '%s' "$CFRD_ANDROID_KEYSTORE_B64" | base64 -d > "$KEYSTORE"
    echo "  Using persistent signing keystore from CFRD_ANDROID_KEYSTORE_B64"
elif [ ! -f "$KEYSTORE" ]; then
    "$JAVA_HOME/bin/keytool" -genkeypair \
        -keystore "$KEYSTORE" \
        -storepass "$KS_PASS" \
        -alias "$KEY_ALIAS" \
        -keypass "$KEY_PASS" \
        -keyalg RSA \
        -keysize 2048 \
        -validity 10000 \
        -dname "CN=CFRD Remote Desktop, O=CFRD"
fi

mkdir -p dist
"$BUILD_TOOLS_DIR/apksigner" sign \
    --ks "$KEYSTORE" \
    --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "pass:$KS_PASS" \
    --key-pass "pass:$KEY_PASS" \
    --out dist/cfrd-client-android-arm64.apk \
    "$WORK_DIR/aligned.apk"

"$BUILD_TOOLS_DIR/apksigner" verify --verbose dist/cfrd-client-android-arm64.apk
rm -f dist/cfrd-client-android-arm64.apk.idsig

echo "[4/4] Done! Android APK ready at:"
ls -lh dist/cfrd-client-android-arm64.apk
