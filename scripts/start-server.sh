#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${CFRD_PORT:-8443}"

ARGS=(
  --tunnel "${CFRD_TUNNEL:-none}"
  --bind "${CFRD_BIND:-127.0.0.1}"
  --port "$PORT"
)

if [ -n "${CFRD_PUBLIC_URL:-}" ]; then
  ARGS+=(--public-url "$CFRD_PUBLIC_URL")
fi

if [ -n "${CFRD_PASSWORD:-}" ]; then
  ARGS+=(--password "$CFRD_PASSWORD")
fi

exec "$ROOT_DIR/dist/cfrd-server-linux-x86_64" "${ARGS[@]}" "$@"
