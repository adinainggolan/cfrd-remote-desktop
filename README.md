![CFRD — Cloudflare Remote Desktop](docs/banner.jpg)

# CFRD — Cloudflare Remote Desktop (Rust)

**Language:** **English** | [Bahasa Indonesia](README.id.md)  •  **User Manual:** [English](docs/USER_MANUAL.md) | [Bahasa Indonesia](docs/USER_MANUAL.id.md)

[![Release](https://img.shields.io/github/v/release/adinainggolan/cfrd-remote-desktop?style=for-the-badge&color=22C55E)](https://github.com/adinainggolan/cfrd-remote-desktop/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-3B82F6?style=for-the-badge)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-F38020?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Support on Ko-fi](https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/adinainggolan)
[![Support via PayPal](https://img.shields.io/badge/Support%20via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/prp1402)

**CFRD** is a fast, lightweight, open-source **cross-platform Remote Desktop suite written in Rust** supporting **Cloudflare Tunnel (`cloudflared`)** and **Tailscale WireGuard P2P Mesh** — requiring **no port forwarding and no public IP**.

Both **Server** (host to be controlled) and **Client** (viewer/controller) are supported natively across **Ubuntu / Linux**, **Windows**, **macOS (Apple Silicon M1–M4 & Intel Universal)**, and **Android (`arm64-v8a`)**.

> **Flexible Transport:** Use **Cloudflare Tunnel (`wss://`)** for zero-install client access from anywhere, or **Tailscale (`--tunnel tailscale`)** for direct encrypted WireGuard P2P streaming with minimal latency and 1-click peer discovery.

---

## Security & Privacy First

CFRD is designed from the ground up for secure remote access without exposing your network:

| Security Layer | Protection Implemented in CFRD |
|---|---|
| **Zero Open Ports / No Public IP** | Server binds locally (`127.0.0.1:8443`) behind an outbound **Cloudflare Tunnel**, or exclusively to your private **Tailscale** IP (`100.64.0.0/10`) — never exposed to your router or public Internet. |
| **Transport Encryption** | Full TLS (`wss://`) over Cloudflare Tunnel / Tailscale Serve, or kernel-grade **WireGuard** encryption on Tailscale Direct P2P. |
| **Zero-Knowledge Password Auth (Protocol v2)** | **PBKDF2-HMAC-SHA256 (60,000 iterations)** challenge-response with a fresh 32-byte cryptographic nonce per connection and constant-time comparison. Your password is **never transmitted in plaintext** and **never stored on disk**. |
| **Brute-Force & Resource Protection** | Per-IP auth rate limiter (blocks IP for 60 s after 5 failed attempts), 10 s auth handshake timeout, max 5 PAM unlock attempts per session, and a 32 concurrent connection semaphore cap. |
| **File Transfer Confinement** | All remote file operations are strictly confined to a canonicalized root (`--file-root`), blocking `../` and symlink traversal, or can be disabled completely (`--disable-file-transfer`). |
| **Zero Telemetry & Full Transparency** | 100% open-source Rust codebase (MIT License). No tracking, no mandatory central server, and optional **Cloudflare Access Zero Trust** (`CF-Access-Client-Id` / `Secret`) support on top. |

> See [Security Model (Protocol v2)](#security-model-protocol-v2) below for full technical details.

---

## Table of Contents

- [Security & Privacy First](#security--privacy-first)
- [Architecture](#architecture)
- [Key Features](#key-features)
- [Platform Support & Downloads](#platform-support--downloads)
- [Quick Start — Running the Server](#quick-start--running-the-server)
- [Cloudflare Tunnel Configuration](#cloudflare-tunnel-configuration)
- [Server CLI Options & Environment Variables](#server-cli-options--environment-variables)
- [Running the Client](#running-the-client)
- [Android Touchscreen & Tablet Keyboard Controls](#android-touchscreen--tablet-keyboard-controls)
- [Security Model (Protocol v2)](#security-model-protocol-v2)
- [Building from Source](#building-from-source)
- [Workspace Structure](#workspace-structure)
- [Support / Sponsor](#support--sponsor)
- [License](#license)

---

## Architecture

```text
[ Windows / Ubuntu / macOS / Android Client ]
        │  WebSocket over TLS (wss://remote.example.com/ws)
        │  Auth: Protocol v2 PBKDF2-HMAC-SHA256 (60k iters) Challenge-Response
        │  Video: H.264 (OpenH264 SIMD) / Delta Tiles (128x128) / MJPEG
        │  Control: Mouse, Multi-Touch, Keyboard, 2-Way Clipboard & File Transfer
        ▼
[ Cloudflare Tunnel (WSS)  OR  Tailscale WireGuard Mesh (Direct P2P / Serve) ]
        ▲  Encrypted Outbound Tunnel (QUIC/HTTP2) or Direct P2P WireGuard
        │
[ cloudflared / tailscale ]
        │  ws://127.0.0.1:8443/ws  or  ws://<100.x.y.z>:8443/ws
        ▼
[ CFRD Multi-OS Server (cfrd-server / com.cfrd.server) ]
   ├── Ubuntu  : Wayland (xdg-desktop-portal + PipeWire/GStreamer) & X11 (x11rb + XTest)
   ├── Windows : Native Win32 GDI Capture + Cursor Overlay + SendInput + Win32 Clipboard
   ├── macOS   : CoreGraphics + CGEventPost + pbpaste/pbcopy + caffeinate
   └── Android : MediaProjection + AccessibilityService + Rust OpenH264 JNI + cloudflared
```

---

## Key Features

- **Multi-Tab Client Sessions & Server Session Policies (`v0.6.0`)**:
  - Open and switch between **multiple remote servers simultaneously** via live session tabs (`+ Tab`) inside one Client window (Desktop & Android) without disconnecting active hosts.
  - Optional server session expiration (`--session-timeout <min>`), inactivity auto-disconnect (`--idle-timeout <min>`), and configurable concurrent client cap (`--max-sessions <1..64>`).
- **Pure-Gesture Android Touchscreen & In-App Guide (`v0.6.0`)**:
  - Mode-free direct touchscreen controls (1-finger tap/double-tap/long-press/drag, 2-finger tap right-click, 2-finger scroll with anti-pinch lock, pinch-zoom, zoomed 1-finger pan, 3-finger keyboard, 4-finger/top-edge toolbar) plus a built-in multilingual **Usage & Gesture Guide (`?`)**.
- **Multilanguage UI (`ID` | `EN` | `中文`)**: Instant 100% language switcher across Desktop Client, Android Client, and Android Server APK with automatic OS CJK font loading.
- **Start on OS Boot (Auto-Start)**: 1-command server auto-start installer (`--install-autostart`, `--uninstall-autostart`, `--autostart-status`) supporting **Ubuntu (`systemd --user`)**, **Windows (Startup Registry + hidden launcher)**, **macOS (`LaunchAgent`)**, plus **Android Boot Receiver** toggle in `CFRD Server` APK.
- **Unified Hideable Toolbar, Floating D-Pad & Dynamic Viewport Scaling**:
  - Compact single-row scrollable HUD combining all controls; hide/show via `▲`, `Ctrl+Shift+H` (desktop), or top-edge swipe-down / 4-finger tap (Android) with an auto-fading hint notification.
  - Floating bottom-right **D-Pad (`▲ ▼ ◀ ▶` + `●` Enter)** for effortless navigation on phones and tablets.
  - **Dynamic Resolution Adaptation**: automatically matches the remote stream resolution to the client's viewport/orientation + true **Android Fullscreen** mode.
- **About Developer, Auto-Update Notification & GitHub Bug Reporter**:
  - Automatic background check against **GitHub Releases** with 1-click platform-matched update downloads in Client, Desktop Server, and Android Server APK.
  - Built-in **Bug Reporter** that opens a pre-filled **GitHub Issue** with automatic sanitized diagnostics (never includes passwords or tokens).
- **Dual Transport — Cloudflare Tunnel & Tailscale Mesh**:
  - **Cloudflare Tunnel (`--tunnel quick` / `named`)**: Zero client-side setup, works through any corporate firewall via `wss://`.
  - **Tailscale Direct P2P (`--tunnel tailscale`)**: Binds directly to the host's Tailscale IPv4 (`100.64.0.0/10`, zero LAN exposure) for ultra-low-latency direct WireGuard streaming — or pass `--tailscale-serve` for automatic `wss://<machine>.ts.net/ws` TLS inside your tailnet.
  - **1-Click Tailscale Peer Discovery**: Client login screen switches cleanly between Cloudflare & Tailscale modes and auto-lists online peers from `tailscale status --json` (1 click fills the URL!).
- **Multi-Codec Live Switching**: Switch codecs on the fly without reconnecting:
  - **H.264 Video** *(default)* — low bandwidth (~1–4 Mbps via OpenH264 SIMD), smooth motion over Cloudflare Tunnel.
  - **Delta Tiles (128×128)** — GPU partial texture uploads sending only changed screen blocks; razor-sharp text for coding & office work.
  - **MJPEG** — classic full-frame fallback mode.
  - Live controls for **Quality (20–95)**, **Target FPS (5–60)**, and **Resolution Scale (50% / 75% / 100%)**.
- **Two-Way Clipboard Sync**: Seamless UTF-8 text copy/paste across Ubuntu (Wayland `wl-copy`/`wl-paste`, X11 `xclip`/`xsel`), Windows (Win32 Clipboard), macOS (`pbpaste`/`pbcopy`), and Android (`ClipboardManager`), plus an interactive Clipboard panel on mobile.
- **Two-Way Chunked File Transfer**: Browse remote host directories, **Download** files, or **Upload** local files (including **Drag & Drop** on desktop) in 256 KiB WebSocket chunks with live progress bars and path-traversal confinement.
- **Remote Ubuntu Lock & Unlock (PAM)**: Automatically detects GNOME/Wayland screen lock, displays an in-client unlock prompt, authenticates via PAM, and seamlessly resumes PipeWire streaming.
- **Multi-Profile Server Manager & Auto-Reconnect**: Save multiple remote hosts with per-profile codec/quality presets and automatic exponential reconnect on network blips.
- **Native Android Client & Server APKs**:
  - **Client (`com.cfrd.remote`)**: OpenGL ES native app with a full multi-touch gesture engine and full physical Bluetooth/USB tablet keyboard modifier support (`Shift`, `Ctrl`, `Alt`, shifted symbols `? ! @`).
  - **Server (`com.cfrd.server`)**: Share and control an Android phone/tablet remotely using `MediaProjection` + `AccessibilityService` with statically linked `cloudflared` arm64 bundled inside the APK (plus automatic Wi-Fi/LAN fallback).

---

## Platform Support & Downloads

Pre-built binaries and `SHA256SUMS.txt` are published on the [**GitHub Releases**](https://github.com/adinainggolan/cfrd-remote-desktop/releases/latest) page.

| Platform | Server (Host to Control) | Client (Viewer / Controller) | Native Server Backend |
|---|---|---|---|
| **Ubuntu / Linux (`x86_64`)** | `cfrd-server-linux-x86_64` | `cfrd-client-linux-x86_64` | Wayland Portal + PipeWire & X11 (`x11rb` + `XTest`) |
| **Windows (`x86_64`)** | `cfrd-server-windows-x86_64.exe` | `cfrd-client-windows-x86_64.exe` | Win32 GDI + Cursor + `SendInput` |
| **macOS Universal (M1–M4 & Intel)** | `cfrd-server-macos-universal` | `CFRD-macOS-universal.dmg` / `.zip` | CoreGraphics + `CGEventPost` + `caffeinate` |
| **Android (`arm64-v8a`, Android 8.0+)** | `cfrd-server-android-arm64.apk` | `cfrd-client-android-arm64.apk` | `MediaProjection` + `AccessibilityService` + JNI |

> **Version Compatibility Note:** `v0.4.0` uses **Protocol v2** (PBKDF2-HMAC-SHA256). Make sure both Server and Client are running `v0.4.0` or newer.

---

## Quick Start — Running the Server

### 1. Ubuntu / Linux Server

```bash
chmod +x cfrd-server-linux-x86_64

# Instant public URL via Cloudflare Quick Tunnel (free, no account needed):
./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel quick
```

On **Ubuntu Wayland**, approve the desktop Screen Sharing & Remote Control dialog once — CFRD saves the portal restore token automatically for seamless future restarts.

If you are already remoting into the Ubuntu machine and need to restart the server safely without dropping your session before the new binary starts:

```bash
./scripts/restart-server-safe.sh --password "StrongPassword123!"
```

### 2. Windows Server

Run in PowerShell or Command Prompt:

```powershell
# Quick Tunnel (instant trycloudflare.com URL):
.\cfrd-server-windows-x86_64.exe --password "StrongPassword123!" --tunnel quick

# Named Tunnel (permanent domain via Cloudflare Zero Trust):
.\cfrd-server-windows-x86_64.exe --password "StrongPassword123!" --tunnel named --tunnel-token "<TOKEN>" --public-url "https://remote.example.com"
```

### 3. macOS Server (Apple Silicon M1–M4 & Intel)

```bash
xattr -cr ./cfrd-server-macos-universal
chmod +x ./cfrd-server-macos-universal
./cfrd-server-macos-universal --password "StrongPassword123!" --tunnel quick
```

Grant **Screen Recording** and **Accessibility** permissions to your terminal (or binary) in **System Settings → Privacy & Security**.

### 4. Android Server (`cfrd-server-android-arm64.apk`)

1. Install the APK on your Android 8.0+ (`arm64-v8a`) phone or tablet:
   ```bash
   adb install -r cfrd-server-android-arm64.apk
   ```
2. Open **CFRD Server**:
   - Tap **Activate Touch Control (Accessibility)** and enable **CFRD Remote Control** so remote clients can tap, drag, scroll, navigate, and type.
     > *Android 13+ note:* If the Accessibility toggle is greyed out for a sideloaded APK, open **App Info → CFRD Server → ⋮ (top-right) → Allow restricted settings**, then return to Accessibility settings.
   - Choose **Cloudflare Quick Tunnel**, **Cloudflare Named Tunnel (Token)**, or **Local Wi-Fi / LAN**.
   - Tap **Start Server** and approve the Android Screen Cast (`MediaProjection`) prompt.
3. Copy the displayed **Cloudflare URL** (`wss://...trycloudflare.com/ws`) or **Wi-Fi / LAN URL** (`ws://<ip>:8443/ws`) and **Password** into any CFRD Client.

**Remote Desktop → Android Server input mapping:**
- Left click / hold / drag → Tap / Long-press / Swipe drag
- Mouse scroll wheel → Smooth vertical/horizontal swipe scroll
- Right click or `Esc` → Android **Back**
- Middle click or `Super` / `Home` → Android **Home**
- Mouse Back button or `Alt+Tab` → Android **Recents**
- Keyboard typing, `Backspace`, `Enter`, `Ctrl+A/C/V/X` → Edits the currently focused Android text field

---

## Cloudflare Tunnel Configuration

### Option A — Quick Tunnel (Zero Configuration)

Pass `--tunnel quick` (requires `cloudflared` in `PATH` on desktop; already bundled on Android Server). CFRD automatically prints a ready-to-use `wss://<random>.trycloudflare.com/ws` URL.

### Option B — Permanent Domain (Cloudflare Zero Trust Named Tunnel)

1. In **Cloudflare Zero Trust Dashboard → Networks → Tunnels**, create a tunnel and copy its **Tunnel Token**.
2. Add a **Public Hostname** route:
   - **Subdomain / Domain**: e.g., `remote.example.com`
   - **Service Type**: `HTTP`
   - **URL**: `127.0.0.1:8443`
3. Either run `cloudflared` externally as a system service (and start `cfrd-server` with default `--tunnel none`), **or** let `cfrd-server` manage `cloudflared` directly:
   ```bash
   export CF_TUNNEL_TOKEN="eyJhIjoi..."
   ./cfrd-server-linux-x86_64 \
     --password "StrongPassword123!" \
     --tunnel named \
     --public-url "https://remote.example.com"
   ```
4. *(Optional)* Protect the hostname with **Cloudflare Access** using a **Service Token**, then enter `CF-Access-Client-Id` and `CF-Access-Client-Secret` in the CFRD Client login screen.

### Option C — Tailscale WireGuard Mesh (Direct P2P or HTTPS Serve)

1. Install and sign in to [Tailscale](https://tailscale.com/download) on both the Server and Client devices.
2. Start the CFRD Server in Tailscale mode:
   ```bash
   # Direct P2P over WireGuard (lowest latency, binds exclusively to 100.x.y.z):
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel tailscale

   # Or with automatic TLS inside your tailnet via Tailscale Serve (wss://<machine>.ts.net/ws):
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel tailscale --tailscale-serve
   ```
3. On any CFRD Client, select **Tailscale (Direct P2P)**, click **Refresh Peer** (on desktop) to pick your host in 1 click, or type its `100.x.y.z` / `hostname.ts.net` address directly (also works on Android with the Tailscale VPN app!).

---

## Server CLI Options & Environment Variables

| CLI Flag | Env Variable | Default | Description |
|---|---|---|---|
| `--bind` | `CFRD_BIND` | `127.0.0.1` | Local WebSocket bind address (keep `127.0.0.1` behind Cloudflare Tunnel) |
| `-p, --port` | `CFRD_PORT` | `8443` | Local TCP port for WebSocket (`/ws`) and health endpoint (`/health`) |
| `--password` | `CFRD_PASSWORD` | *(auto-generated)* | Shared password required for client authentication |
| `--tunnel` | `CFRD_TUNNEL` | `none` | Transport mode: `none`, `quick`, `named`, or `tailscale` |
| `--tunnel-token` | `CF_TUNNEL_TOKEN` | — | Cloudflare Named Tunnel token (passed to `cloudflared` via `TUNNEL_TOKEN` env) |
| `--public-url` | `CFRD_PUBLIC_URL` | — | Public HTTPS/WSS hostname displayed in the startup banner |
| `--cloudflared-bin` | `CLOUDFLARED_BIN` | `cloudflared` | Path to the `cloudflared` executable |
| `--tailscale-bin` | `TAILSCALE_BIN` | `tailscale` | Path to the `tailscale` CLI executable (used with `--tunnel tailscale`) |
| `--tailscale-serve` | `CFRD_TAILSCALE_SERVE` | `false` | Expose via `tailscale serve` HTTPS/WSS (`wss://<host>.ts.net/ws`) instead of direct P2P |
| `--backend` | `CFRD_BACKEND` | `auto` | Display backend: `auto`, `wayland`, `x11`, `windows`, `macos`, `dummy` |
| `--codec` | `CFRD_CODEC` | `h264` | Initial codec: `h264`, `delta-tiles`, `mjpeg` |
| `--quality` | `CFRD_QUALITY` | `68` | Initial quality/bitrate level (`20`–`95`) |
| `--fps` | `CFRD_FPS` | `60` | Initial maximum frame rate (`5`–`60`) |
| `--scale` | `CFRD_SCALE` | `100` | Initial resolution scale percentage (`25`–`100`) |
| `--file-root` | `CFRD_FILE_ROOT` | `$HOME` | Confine file browser & file transfers strictly inside this directory |
| `--disable-file-transfer` | `CFRD_DISABLE_FILE_TRANSFER` | `false` | Completely disable remote file listing, upload, and download |
| *(env only)* | `CFRD_HIDE_PASSWORD_LOG` | `false` | Set to `1` to mask the password in startup logs |

---

## Running the Client

- **Windows**: Double-click `cfrd-client-windows-x86_64.exe`, enter your server URL (e.g., `https://remote.example.com` or `wss://remote.example.com/ws`) and password, and click **Connect**.
- **Ubuntu / Linux**:
  ```bash
  chmod +x cfrd-client-linux-x86_64
  ./cfrd-client-linux-x86_64
  ```
- **macOS (Apple Silicon & Intel)**:
  1. Open `CFRD-macOS-universal.dmg` and drag **`CFRD Remote.app`** into **Applications**.
  2. Because the app is *ad-hoc* signed, clear macOS Gatekeeper quarantine once in Terminal:
     ```bash
     xattr -cr "/Applications/CFRD Remote.app"
     ```
  3. Supports Retina HiDPI, trackpad pinch-to-zoom, automatic `⌘C/V/X/Z/A` → `Ctrl+...` mapping, two-way `NSPasteboard` clipboard sync, and drag-and-drop file uploads.
- **Android (`cfrd-client-android-arm64.apk`)**:
  ```bash
  adb install -r cfrd-client-android-arm64.apk
  ```

---

## Android Touchscreen & Tablet Keyboard Controls

### Multi-Touch Gesture Engine

| Gesture | Action |
|---|---|
| **1-finger tap** | Left click |
| **1-finger double-tap** | Snapped double-click (locks coordinates to tap 1 within 36 px for reliable icon/file opening) |
| **1-finger double-tap & drag** | Left-button drag (select text / drag windows even in Pan mode) |
| **1-finger long-press (0.45 s)** | Right click (with animated circular charging indicator) |
| **2-finger quick tap** | Instant right click at midpoint |
| **2-finger pinch** | Smooth zoom (`100%`–`500%`) anchored to pinch midpoint |
| **2-finger drag** | Pan viewport when zoomed in, or scroll remote page at `100%` zoom |
| **3-finger quick tap** | Toggle on-screen Quick-Type keyboard bar |

### Physical Tablet Keyboards & Virtual Keyboards
- Full native tracking of physical **Shift**, **Ctrl**, and **Alt** keys (left & right) on Bluetooth/USB/dock tablet keyboards — `Shift + /` (`?`), `Shift + 1` (`!`), `Shift + Arrows`, `Ctrl+C`, `Ctrl+V`, `Ctrl+X`, `Ctrl+Z`, `Ctrl+A`, and `Alt+Tab` work directly.
- Shifted symbols (`? ! @ # $ % ^ & * ( ) _ + { } | : " ~ < >`) work seamlessly from both hardware keyboards and Android soft keyboards (Gboard / Samsung Keyboard).
- Bottom Touch Bar includes sticky **`Ctrl`**, **`Shift`**, and **`Alt`** modifier toggles plus quick keys (`Esc`, `Tab`, `Enter`, `Bksp`, `Super`, arrow keys, and common shortcuts).

---

## Security Model (Protocol v2)

- **Key Derivation & Authentication**: Password-derived keys use **PBKDF2-HMAC-SHA256 (60,000 iterations)** with domain separation; sessions authenticate via a 32-byte random nonce **HMAC-SHA256 challenge-response** (the plaintext password is never transmitted over the wire).
- **Transport Encryption**: End-to-end TLS (`wss://`) through Cloudflare Edge / Zero Trust Tunnel, with optional **Cloudflare Access Service Token** headers.
- **Brute-Force & DoS Protection**:
  - Per-IP authentication rate limiter (5 failed attempts within 60 s triggers a 60 s block).
  - Per-session unlock attempt limit (5 failed PAM unlocks).
  - Concurrent TCP connection cap (`32` connections) and 16 MiB maximum WebSocket frame limit.
- **File Transfer Sandboxing**: Remote file browsing, upload, and download are confined to `--file-root` (defaulting to `$HOME`) with canonicalized symlink/path-traversal protection, client-side download filename sanitization, or complete opt-out via `--disable-file-transfer`.
- **Operational Hygiene**: Named tunnel tokens are passed via `TUNNEL_TOKEN` environment variables (never exposed in command-line process listings), `restart-server-safe.sh` enforces `umask 077` + `chmod 700` logs + `CFRD_HIDE_PASSWORD_LOG=1`, and both Android APKs disable cloud backup (`android:allowBackup="false"`).

---

## Building from Source

### Prerequisites
- **Rust** (stable toolchain via [rustup.rs](https://rustup.rs))
- **NASM** (recommended on Linux/macOS x86_64 for OpenH264 SIMD assembly)
- **Android builds**: Android SDK Platform 34, Build-Tools 34, NDK r26, JDK 17+, and `rustup target add aarch64-linux-android`

### Build Commands

```bash
# Run all workspace unit & E2E tests
cargo test --workspace

# 1. Ubuntu Server & Client
./scripts/build-ubuntu.sh
./scripts/build-client-ubuntu.sh

# 2. Cross-compile Windows Server & Client from Ubuntu (uses Zig/MinGW)
./scripts/build-server-windows.sh
./scripts/build-windows.sh

# 3. Android Client APK & Android Server APK (signed arm64-v8a, no Gradle needed)
./scripts/build-android.sh
./scripts/build-android-server.sh

# 4. macOS Universal Client (.app/.dmg/.zip) & Server (run on macOS or GitHub Actions)
./scripts/build-macos.sh universal
```

All platforms are also built and published automatically on every `v*` git tag via [`.github/workflows/release.yml`](.github/workflows/release.yml).

---

## Workspace Structure

- [`crates/cfrd-protocol`](crates/cfrd-protocol) — Binary WebSocket protocol, Protocol v2 PBKDF2 + HMAC-SHA256 authentication, clipboard/file messages, and cross-platform input keycode mappings.
- [`crates/cfrd-server`](crates/cfrd-server) — Multi-OS server library & CLI binary (Ubuntu Wayland/X11, Windows Win32, macOS CoreGraphics, OpenH264/DeltaTiles/MJPEG encoder, PAM lock/unlock, clipboard, confined file server, `cloudflared` manager).
- [`crates/cfrd-client`](crates/cfrd-client) — Cross-platform GUI library & desktop binary for Windows, Ubuntu, and macOS (`eframe`/`egui`, OpenH264, `zune-jpeg`, multi-touch gesture engine, clipboard sync, file manager, multi-profile config).
- [`crates/cfrd-android`](crates/cfrd-android) — Android Client native entrypoint (`NativeActivity`, `cdylib`) wrapping `cfrd-client` + patched `egui-winit` for hardware tablet keyboard modifiers.
- [`crates/cfrd-android-server`](crates/cfrd-android-server) — Android Server Rust JNI library (`cdylib`) bridging Android `MediaProjection` + `AccessibilityService` to `cfrd-server`.
- [`android/`](android) — Manifest & launcher icon for the **CFRD Client** APK (`com.cfrd.remote`).
- [`android-server/`](android-server) — Manifest, Accessibility service config, and pure Android SDK Java sources for the **CFRD Server** APK (`com.cfrd.server`).
- [`macos/`](macos) — `Info.plist` & app icon assets for `CFRD Remote.app` and `.dmg`.
- [`docs/`](docs) — Complete User Manuals ([English](docs/USER_MANUAL.md) / [Bahasa Indonesia](docs/USER_MANUAL.id.md)) & release banner.
- [`scripts/`](scripts) — Reproducible build & safe-restart scripts for all platforms.

---

## Support / Sponsor

If **CFRD** saves you time or helps your workflow, consider supporting future development:

[![Support on Ko-fi](https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/adinainggolan) [![Support via PayPal](https://img.shields.io/badge/Support%20via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/prp1402)

- **Ko-fi**: https://ko-fi.com/adinainggolan
- **PayPal**: https://paypal.me/prp1402

---

## License

Licensed under the **MIT License**.
