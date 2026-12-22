#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

if ! command -v cargo >/dev/null 2>&1; then
    echo "Error: cargo not found. Install Rust via https://rustup.rs" >&2
    exit 1
fi

if ! command -v cc >/dev/null 2>&1 && [ -x "$HOME/.local/bin/zig-cc-linux" ]; then
    export CC="$HOME/.local/bin/zig-cc-linux"
    export CXX="$HOME/.local/bin/zig-cxx-linux"
    export AR="$HOME/.local/bin/zig-ar"
fi

echo "==> Building cfrd-server (Ubuntu release binary)..."
cargo build --release -p cfrd-server

mkdir -p "$ROOT_DIR/dist"
cp --remove-destination "$ROOT_DIR/target/release/cfrd-server" "$ROOT_DIR/dist/cfrd-server-linux-x86_64"
echo "==> Done: $ROOT_DIR/dist/cfrd-server-linux-x86_64"
