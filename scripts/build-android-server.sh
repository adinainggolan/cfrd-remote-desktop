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

echo "[1/6] Compiling Rust Android Server library (aarch64-linux-android)..."
cargo build \
    --manifest-path crates/cfrd-android-server/Cargo.toml \
    --target aarch64-linux-android \
    --release

SO_PATH="crates/cfrd-android-server/target/aarch64-linux-android/release/libcfrd_android_server.so"
if [ ! -f "$SO_PATH" ]; then
    echo "ERROR: Built library not found at $SO_PATH" >&2
    exit 1
fi

echo "[2/6] Ensuring static cloudflared-linux-arm64 binary..."
CF_ARM64="${CFRD_CLOUDFLARED_ARM64:-$ANDROID_HOME/cloudflared-linux-arm64}"
if [ ! -f "$CF_ARM64" ]; then
    echo "  Downloading cloudflared-linux-arm64..."
    mkdir -p "$(dirname "$CF_ARM64")"
    curl -4 -fSL -o "$CF_ARM64" \
        "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-arm64"
    chmod +x "$CF_ARM64"
fi

echo "[3/6] Compiling Android resources & generating R.java..."
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

mkdir -p "$WORK_DIR/gen" "$WORK_DIR/classes" "$WORK_DIR/dex" "$WORK_DIR/apk_root/lib/arm64-v8a"

"$BUILD_TOOLS_DIR/aapt2" compile --dir android-server/res -o "$WORK_DIR/res.zip"
"$BUILD_TOOLS_DIR/aapt2" link \
    -I "$PLATFORM_JAR" \
    --manifest android-server/AndroidManifest.xml \
    -R "$WORK_DIR/res.zip" \
    --java "$WORK_DIR/gen" \
    -o "$WORK_DIR/unaligned.apk" \
    --auto-add-overlay

echo "[4/6] Compiling Java sources & converting to DEX (min-api 26)..."
JAVA_FILES=()
while IFS= read -r f; do
    JAVA_FILES+=("$f")
done < <(find "$WORK_DIR/gen" android-server/src -name '*.java' | sort)

javac --release 11 \
    -cp "$PLATFORM_JAR" \
    -d "$WORK_DIR/classes" \
    "${JAVA_FILES[@]}"

CLASS_FILES=()
while IFS= read -r f; do
    CLASS_FILES+=("$f")
done < <(find "$WORK_DIR/classes" -name '*.class' | sort)

"$BUILD_TOOLS_DIR/d8" \
    --min-api 26 \
    --release \
    --lib "$PLATFORM_JAR" \
    --output "$WORK_DIR/dex" \
    "${CLASS_FILES[@]}"

echo "[5/6] Packaging DEX, Rust JNI library, libc++_shared.so & cloudflared..."
cp "$WORK_DIR/dex/classes.dex" "$WORK_DIR/apk_root/classes.dex"
cp "$SO_PATH" "$WORK_DIR/apk_root/lib/arm64-v8a/libcfrd_android_server.so"
cp "$CF_ARM64" "$WORK_DIR/apk_root/lib/arm64-v8a/libcloudflared.so"
chmod 755 "$WORK_DIR/apk_root/lib/arm64-v8a/libcloudflared.so"

if "$TOOLCHAIN/bin/llvm-readelf" -d "$SO_PATH" | grep -q 'libc++_shared.so'; then
    LIBCXX="$TOOLCHAIN/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so"
    if [ -f "$LIBCXX" ]; then
        cp "$LIBCXX" "$WORK_DIR/apk_root/lib/arm64-v8a/libc++_shared.so"
        echo "  Bundled libc++_shared.so"
    fi
fi

(
    cd "$WORK_DIR/apk_root"
    zip -q -r "$WORK_DIR/unaligned.apk" classes.dex lib
)

echo "[6/6] Aligning & signing Android Server APK..."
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
OUT_APK="dist/cfrd-server-android-arm64.apk"
"$BUILD_TOOLS_DIR/apksigner" sign \
    --ks "$KEYSTORE" \
    --ks-key-alias "$KEY_ALIAS" \
    --ks-pass "pass:$KS_PASS" \
    --key-pass "pass:$KEY_PASS" \
    --out "$OUT_APK" \
    "$WORK_DIR/aligned.apk"

"$BUILD_TOOLS_DIR/apksigner" verify --verbose "$OUT_APK"
rm -f "${OUT_APK}.idsig"

echo "Done! Android Server APK ready at:"
ls -lh "$OUT_APK"
