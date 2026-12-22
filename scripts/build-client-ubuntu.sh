#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"

echo "[1/2] Building cfrd-client for Ubuntu Linux (x86_64, Wayland + X11)..."
cargo build --release -p cfrd-client

mkdir -p dist
cp target/release/cfrd-client dist/cfrd-client-linux-x86_64
chmod +x dist/cfrd-client-linux-x86_64

echo "[2/2] Done! Binary ready at:"
ls -lh dist/cfrd-client-linux-x86_64
echo ""
echo "Jalankan client Ubuntu dengan:"
echo "  ./dist/cfrd-client-linux-x86_64"
