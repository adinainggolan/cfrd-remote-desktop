#!/usr/bin/env bash
set -euo pipefail

# Safe detached restart for cfrd-server while remoting through it!
# Only terminates the currently running old PID(s), waits cleanly for exit,
# then launches the new binary detached from the terminal.
#
# Usage:
#   ./scripts/restart-server-safe.sh --password "YourPassword"

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${ROOT_DIR}/dist/cfrd-server-linux-x86_64"
LOG_DIR="${XDG_STATE_HOME:-$HOME/.local/state}/cfrd"
mkdir -p "$LOG_DIR"
chmod 700 "$LOG_DIR"
LOG="${LOG_DIR}/server.log"

if [ ! -x "$BIN" ]; then
    echo "ERROR: Binary tidak ditemukan di $BIN" >&2
    exit 1
fi

# Capture ONLY the exact PIDs of currently running cfrd-server processes (never matches our own shell)
OLD_PIDS="$(ps -eo pid=,args= | awk -v bin="$BIN" '$2 == bin {print $1}' | tr '\n' ' ' | xargs || true)"

echo "Old cfrd-server PID(s): ${OLD_PIDS:-<none>}"
echo "Menjadwalkan restart aman cfrd-server dalam 1 detik..."
echo "Log server baru: $LOG"

setsid -f bash -c '
    OLD_PIDS="$1"
    BIN="$2"
    LOG="$3"
    shift 3

    sleep 1
    if [ -n "$OLD_PIDS" ]; then
        for pid in $OLD_PIDS; do
            kill -TERM "$pid" 2>/dev/null || true
        done
        for _ in $(seq 1 40); do
            still_alive=0
            for pid in $OLD_PIDS; do
                if kill -0 "$pid" 2>/dev/null; then
                    still_alive=1
                fi
            done
            [ "$still_alive" -eq 0 ] && break
            sleep 0.2
        done
        for pid in $OLD_PIDS; do
            kill -KILL "$pid" 2>/dev/null || true
        done
        sleep 0.3
    fi

    umask 077
    CFRD_HIDE_PASSWORD_LOG=1 exec "$BIN" "$@" > "$LOG" 2>&1
' _ "$OLD_PIDS" "$BIN" "$LOG" "$@" </dev/null >/dev/null 2>&1
