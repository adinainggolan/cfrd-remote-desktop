#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

rustup target add x86_64-pc-windows-gnu >/dev/null 2>&1 || true

if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1 && [ -x "$HOME/.local/bin/zig-cc-windows" ]; then
    export CC_x86_64_pc_windows_gnu="$HOME/.local/bin/zig-cc-windows"
    export CXX_x86_64_pc_windows_gnu="$HOME/.local/bin/zig-cxx-windows"
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$HOME/.local/bin/zig-cc-windows"
    export AR_x86_64_pc_windows_gnu="$HOME/.local/bin/zig-ar"
    export CC="$HOME/.local/bin/zig-cc-linux"
    export CXX="$HOME/.local/bin/zig-cxx-linux"
    export AR="$HOME/.local/bin/zig-ar"
fi

echo "==> Cross-compiling cfrd-server for Windows (x86_64-pc-windows-gnu)..."
cargo build --release -p cfrd-server --target x86_64-pc-windows-gnu

mkdir -p "$ROOT_DIR/dist"
cp "$ROOT_DIR/target/x86_64-pc-windows-gnu/release/cfrd-server.exe" "$ROOT_DIR/dist/cfrd-server-windows-x86_64.exe"
echo "==> Done: $ROOT_DIR/dist/cfrd-server-windows-x86_64.exe"
ls -lh "$ROOT_DIR/dist/cfrd-server-windows-x86_64.exe"
