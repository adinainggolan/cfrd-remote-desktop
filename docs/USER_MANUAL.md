# Complete User Manual — CFRD v0.6.0

**Language:** **English** | [Bahasa Indonesia](USER_MANUAL.id.md) | [Back to README](../README.md)

This guide covers installation, configuration, daily usage, security best practices, and troubleshooting for **CFRD (Cloudflare & Tailscale Remote Desktop)** across **Ubuntu/Linux, Windows, macOS, and Android** (both Server and Client).

---

## Table of Contents

1. [Core Concepts & Choosing a Transport](#1-core-concepts--choosing-a-transport)
2. [Server Setup & Operation](#2-server-setup--operation)
   - [2.1 Ubuntu / Linux Server](#21-ubuntu--linux-server)
   - [2.2 Windows Server](#22-windows-server)
   - [2.3 macOS Server (Apple Silicon & Intel)](#23-macos-server-apple-silicon--intel)
   - [2.4 Android Server (Phone / Tablet)](#24-android-server-phone--tablet)
3. [Cloudflare Tunnel & Tailscale Setup](#3-cloudflare-tunnel--tailscale-setup)
   - [3.1 Cloudflare Quick Tunnel (Free, Instant)](#31-cloudflare-quick-tunnel-free-instant)
   - [3.2 Cloudflare Named Tunnel (Permanent Domain)](#32-cloudflare-named-tunnel-permanent-domain)
   - [3.3 Tailscale Direct P2P & Tailscale Serve](#33-tailscale-direct-p2p--tailscale-serve)
4. [Using the Client](#4-using-the-client)
   - [4.1 Client Installation per OS](#41-client-installation-per-os)
   - [4.2 Multi-Profile Manager & Auto-Reconnect](#42-multi-profile-manager--auto-reconnect)
   - [4.3 Video Codecs & Performance Tuning](#43-video-codecs--performance-tuning)
   - [4.4 Two-Way Clipboard Sync](#44-two-way-clipboard-sync)
   - [4.5 Two-Way File Transfer (Upload & Download)](#45-two-way-file-transfer-upload--download)
   - [4.6 Android Touchscreen & Tablet Keyboard Controls](#46-android-touchscreen--tablet-keyboard-controls)
5. [Security & Best Practices](#5-security--best-practices)
6. [Troubleshooting](#6-troubleshooting)

---

## 1. Core Concepts & Choosing a Transport

CFRD consists of two applications:
- **Server (`cfrd-server` / `CFRD Server` APK)**: runs on the device **you want to view and control**.
- **Client (`cfrd-client` / `CFRD Remote` APK)**: runs on the device **you use to connect and control**.

> **Version Compatibility:** `v0.4.0+` uses **Protocol v2** (PBKDF2-HMAC-SHA256). Make sure both Server and Client are running **`v0.4.0+` (recommended `v0.6.0`)**.

### Transport Comparison

| Transport Mode | Required on Server | Required on Client | Best For |
|---|---|---|---|
| **Cloudflare Quick Tunnel** (`--tunnel quick`) | `cloudflared` (bundled in Android Server APK) | Nothing | Instant free public `wss://...trycloudflare.com/ws` URL with zero account setup |
| **Cloudflare Named Tunnel** (`--tunnel named`) | `cloudflared` + Zero Trust Token | Nothing | Permanent custom domain (`wss://remote.example.com/ws`) + optional Cloudflare Access |
| **Tailscale Direct P2P** (`--tunnel tailscale`) | Tailscale app / CLI | Tailscale app | **Lowest latency** direct WireGuard P2P mesh, tailnet-only binding, 1-click peer picker |
| **Tailscale Serve** (`--tunnel tailscale --tailscale-serve`) | Tailscale + HTTPS enabled | Tailscale app | Automatic Let's Encrypt TLS (`wss://machine.tailxxxx.ts.net/ws`) inside your tailnet |
| **Local Wi-Fi / LAN** (`--tunnel none --bind 0.0.0.0`) | Same local network | Same local network | Offline / full local LAN speed (`ws://192.168.x.x:8443/ws`) |

---

## 2. Server Setup & Operation

Download the latest release (`v0.6.0`) from [**GitHub Releases**](https://github.com/adinainggolan/cfrd-remote-desktop/releases/latest).

> **Session Timeout & Multi-Session (`v0.6.0`):** On **Server**, set optional `--session-timeout <min>` (max duration), `--idle-timeout <min>` (inactivity disconnect), and `--max-sessions <1..64>`. On **Client**, click **`+ Tab`** in the toolbar to connect to multiple servers simultaneously.

> **Auto-Start on Boot (`v0.5.0`):** On **Ubuntu, Windows, or macOS**, run `cfrd-server --password "StrongPassword123!" --tunnel tailscale --install-autostart` to register automatic startup on OS boot (check status with `--autostart-status`, remove with `--uninstall-autostart`). On **Android Server APK**, enable the **Start on Boot** checkbox.

### 2.1 Ubuntu / Linux Server

1. Make the binary executable:
   ```bash
   chmod +x cfrd-server-linux-x86_64
   ```
2. Start the server with your preferred transport:
   ```bash
   # Option A: Cloudflare Quick Tunnel (instant public URL)
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel quick

   # Option B: Tailscale Direct P2P (lowest latency)
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel tailscale

   # Option C: External cloudflared systemd service (binds 127.0.0.1:8443)
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!"
   ```
3. **Ubuntu Wayland**: on first launch, approve the GNOME **Screen Sharing & Remote Control** prompt. CFRD saves the portal restore token automatically so subsequent restarts resume silently.
4. **Remote Ubuntu Lock & Unlock**: if the Ubuntu screen locks during a session, the Client automatically opens an **Unlock** dialog — enter your Ubuntu login password (verified via PAM) to unlock and resume streaming.
5. **Safe Self-Restart While Connected Remotely**:
   ```bash
   ./scripts/restart-server-safe.sh --password "StrongPassword123!"
   ```
   *(Writes logs with `0700` permissions to `~/.local/state/cfrd/server.log` and masks the password via `CFRD_HIDE_PASSWORD_LOG=1`.)*

### 2.2 Windows Server

1. Download `cfrd-server-windows-x86_64.exe`.
2. For Cloudflare Tunnel modes, ensure `cloudflared.exe` is in `PATH` (or pass `--cloudflared-bin "C:\path\cloudflared.exe"`).
3. Launch from **PowerShell**:
   ```powershell
   # Cloudflare Quick Tunnel:
   .\cfrd-server-windows-x86_64.exe --password "StrongPassword123!" --tunnel quick

   # Tailscale Direct P2P:
   .\cfrd-server-windows-x86_64.exe --password "StrongPassword123!" --tunnel tailscale

   # Cloudflare Named Tunnel:
   $env:CF_TUNNEL_TOKEN = "eyJhIjoi..."
   .\cfrd-server-windows-x86_64.exe --password "StrongPassword123!" --tunnel named --public-url "https://pc.example.com"
   ```
4. If prompted by **Windows Defender Firewall** (Tailscale/LAN modes), allow access on Private networks.

### 2.3 macOS Server (Apple Silicon & Intel)

1. Download `cfrd-server-macos-universal`.
2. Clear *ad-hoc* Gatekeeper quarantine and mark executable:
   ```bash
   xattr -cr ./cfrd-server-macos-universal
   chmod +x ./cfrd-server-macos-universal
   ```
3. Run in Terminal:
   ```bash
   ./cfrd-server-macos-universal --password "StrongPassword123!" --tunnel quick
   # or:
   ./cfrd-server-macos-universal --password "StrongPassword123!" --tunnel tailscale
   ```
4. **Grant Required macOS Permissions** under **System Settings → Privacy & Security**:
   - **Screen & System Audio Recording**: enable for your Terminal app.
   - **Accessibility**: enable for your Terminal app so remote mouse and keyboard events are accepted.
   - *(Restart the server once after toggling permissions.)*

### 2.4 Android Server (Phone / Tablet)

1. Download and install **`cfrd-server-android-arm64.apk`** (Android 8.0+ / `arm64-v8a`):
   ```bash
   adb install -r cfrd-server-android-arm64.apk
   ```
   *(Or install directly from your phone's File Manager.)*
2. Open **CFRD Server**.
3. **Enable Accessibility Service (Required for touch & keyboard remote control)**:
   - Tap **Activate Touch Control (Accessibility)**.
   - Go to **Installed apps → CFRD Remote Control → ON**.
   - **Android 13 / 14 / 15 Restricted Settings Note:** If the toggle is greyed out because the APK was sideloaded:
     1. Open **Settings → Apps → CFRD Server** (App Info).
     2. Tap the **⋮ (three dots)** menu in the top-right corner → **Allow restricted settings**.
     3. Return to **Accessibility settings** and enable **CFRD Remote Control**.
4. **Battery Optimization (Recommended)**:
   - Open **App Info → CFRD Server → Battery → Unrestricted** so Android does not kill the background capture service.
5. **Configure & Start**:
   - Keep or customize the **Password**.
   - Choose a **Connection Mode**:
     - *Cloudflare Quick Tunnel* (`wss://...trycloudflare.com/ws`)
     - *Cloudflare Named Tunnel (Token)*
     - *Tailscale Direct P2P (WireGuard VPN)* — start the Android Tailscale app first; CFRD auto-detects your `100.x.y.z` VPN IP!
     - *Local Wi-Fi / LAN Only* (`ws://192.168.x.x:8443/ws`)
   - Tap **Start Server**, choose **Entire screen** on Android's screen-cast consent dialog, and tap **Start now**.
6. Copy the displayed **URL** and **Password** into any CFRD Client.

**Remote Desktop → Android Server Input Mapping:**
- **Left Click / Hold / Drag** → Tap, Long-press, & Swipe/Drag
- **Mouse Scroll Wheel** → Smooth vertical/horizontal swipe scroll
- **Right Click** or **`Esc`** → Android **Back**
- **Middle Click** or **`Super` / `Home`** → Android **Home**
- **Mouse Back Button** or **`Alt+Tab`** → Android **Recents**
- **Keyboard Typing / `Backspace` / `Enter` / `Ctrl+A/C/V/X`** → Edits the focused Android text input

---

## 3. Cloudflare Tunnel & Tailscale Setup

### 3.1 Cloudflare Quick Tunnel (Free, Instant)

1. Install `cloudflared` on your desktop Server host: https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/ *(already bundled inside Android Server APK)*.
2. Start `cfrd-server` with `--tunnel quick`.
3. Copy the printed `Client URL : wss://<random>.trycloudflare.com/ws`.

### 3.2 Cloudflare Named Tunnel (Permanent Domain)

1. Sign in to **Cloudflare Zero Trust Dashboard** (https://one.dash.cloudflare.com).
2. Navigate to **Networks → Tunnels → Create a tunnel → Cloudflared**.
3. Name your tunnel (e.g., `remote-pc`) and copy its **Tunnel Token** (`eyJhIjoi...`).
4. Under **Public Hostname**, add a route:
   - **Subdomain & Domain**: e.g., `remote.example.com`
   - **Service Type**: `HTTP`
   - **URL**: `127.0.0.1:8443`
   - Click **Save hostname**.
5. Start `cfrd-server`:
   ```bash
   export CF_TUNNEL_TOKEN="eyJhIjoi..."
   ./cfrd-server-linux-x86_64 \
     --password "StrongPassword123!" \
     --tunnel named \
     --public-url "https://remote.example.com"
   ```
   *(If `cloudflared` already runs as an OS service, simply run `cfrd-server` with default `--tunnel none`.)*
6. *(Optional)* Add a **Cloudflare Access** policy with a **Service Token**, then enable **Cloudflare Access Service Token** in the CFRD Client login screen and provide `CF-Access-Client-Id` and `CF-Access-Client-Secret`.

### 3.3 Tailscale Direct P2P & Tailscale Serve

1. Install and sign in to the same Tailscale tailnet on both **Server** and **Client** (https://tailscale.com/download).
2. **Direct P2P WireGuard Mode (Fastest, Recommended)**:
   ```bash
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel tailscale
   ```
   CFRD automatically resolves your `100.x.y.z` Tailscale IPv4 and **binds exclusively to that Tailscale interface** (zero LAN/public exposure).
3. **Tailscale Serve HTTPS/WSS Mode (Optional)**:
   Enable **MagicDNS** and **HTTPS Certificates** in the Tailscale Admin Console → **DNS**, then run:
   ```bash
   ./cfrd-server-linux-x86_64 --password "StrongPassword123!" --tunnel tailscale --tailscale-serve
   ```
   Clients connect over `wss://<machine>.<tailnet>.ts.net/ws`.

---

## 4. Using the Client

### 4.1 Client Installation per OS

- **Windows**: Run `cfrd-client-windows-x86_64.exe` directly (portable single executable).
- **Ubuntu / Linux**:
  ```bash
  chmod +x cfrd-client-linux-x86_64
  ./cfrd-client-linux-x86_64
  ```
- **macOS (Apple Silicon M1–M4 & Intel)**:
  1. Open `CFRD-macOS-universal.dmg` and drag **`CFRD Remote.app`** into **Applications**.
  2. Clear Gatekeeper quarantine once in Terminal:
     ```bash
     xattr -cr "/Applications/CFRD Remote.app"
     ```
  3. `⌘C`, `⌘V`, `⌘X`, `⌘Z`, and `⌘A` automatically translate to `Ctrl+...` on Linux/Windows hosts, and trackpad 2-finger pinch zooms smoothly.
- **Android (`cfrd-client-android-arm64.apk`)**:
  Install the APK on any Android 8.0+ (`arm64-v8a`) phone or tablet.

### 4.2 Multi-Profile Manager & Auto-Reconnect

1. Choose your transport on the login screen: **Cloudflare Tunnel (WSS)** or **Tailscale (Direct P2P)**.
   - In **Tailscale** mode on desktop, click **Refresh Peer** to list your tailnet devices; **1 click** fills the URL and profile name.
   - Bare Tailscale IPs like `100.88.12.34` automatically expand to `ws://100.88.12.34:8443/ws`; bare `*.ts.net` names expand to `wss://...ts.net/ws` (or `ws://...:port/ws` when a port is included).
2. Name your profile (e.g., `Office PC` or `Android Phone`) and click **Save Profile**.
3. Keep **Auto-Reconnect** checked to recover automatically from brief network drops.

### 4.3 Video Codecs & Performance Tuning

Switch codecs and presets live from the top HUD (or **Menu** on Android) without disconnecting:
- **H.264 Video** *(default)*: lowest bandwidth (~1–4 Mbps via OpenH264 SIMD), smoothest motion over cellular & Cloudflare Tunnel.
- **Delta Tiles (128×128)**: uploads only changed screen blocks; sharpest text for coding, spreadsheets, and reading.
- **MJPEG**: classic full-frame fallback.
- **Quick Presets**:
  - *Smooth Mode* (H.264 / Q50 / 75% scale) — ideal for slow mobile data
  - *Balanced Mode* (H.264 / Q68 / 100%) — everyday use
  - *Sharp Text Mode* (Delta Tiles / Q80 / 100%) — crisp documents & IDEs

### 4.4 Two-Way Clipboard Sync

- **Desktop (Windows / Ubuntu / macOS)**: automatic clipboard sync runs in both directions — simply copy on one machine and paste on the other.
- **Interactive Clipboard Panel (Desktop & Android)**: open **Clipboard** (or **Menu → Clipboard** on Android) to inspect remote clipboard text or send & paste directly via **Send & Paste (Ctrl+V)**.

### 4.5 Two-Way File Transfer (Upload & Download)

1. Click **File** on the top toolbar (or **Menu → File Transfer** on Android).
2. **Download from Server**: browse remote directories and click **Download** — files save to your local `Downloads` folder.
3. **Upload to Server**:
   - **Desktop shortcut**: **Drag & Drop** files directly onto the CFRD window!
   - **Manual (Desktop & Android)**: open the **Local Upload** tab, pick a file, and click **Upload**.

### 4.6 Android Touchscreen & Tablet Keyboard Controls

**Multi-Touch Gestures (Android Client):**

| Gesture | Action |
|---|---|
| **1-finger tap** | Left click |
| **1-finger double-tap** | Snapped double-click (locks coordinates to tap 1 within 36 px) |
| **1-finger double-tap & drag** | Left-button drag (text selection / window dragging) |
| **1-finger long-press (0.45 s)** | Right click (animated circular charging indicator) |
| **2-finger quick tap** | Instant right click |
| **2-finger pinch** | Smooth zoom (`100%`–`500%`) |
| **2-finger drag** | Pan viewport when zoomed, or scroll remote page at `100%` zoom |
| **3-finger quick tap** | Toggle on-screen Quick-Type bar |

**Physical Tablet Keyboards & Touch Bar:**
- Full native tracking of physical **Shift**, **Ctrl**, and **Alt** keys (left & right) on Bluetooth/USB/dock keyboards — `Shift + /` (`?`), `Shift + 1` (`!`), `Shift + Arrows`, `Ctrl+C`, `Ctrl+V`, `Ctrl+A`, `Ctrl+Z`, and `Alt+Tab` work seamlessly.
- Bottom Touch Bar provides sticky **`Ctrl`**, **`Shift`**, and **`Alt`** toggles plus `2xClick`, arrow keys, `Esc`, `Tab`, `Super`, and common shortcuts.

---

## 5. Security & Best Practices

1. **Use Strong Passwords**: use at least 12 mixed characters (or let `cfrd-server` auto-generate a strong password).
2. **Confine or Disable File Transfers**:
   - Restrict file access to a single folder: `--file-root /path/to/sandbox` (`CFRD_FILE_ROOT`)
   - Disable remote file access completely: `--disable-file-transfer` (`CFRD_DISABLE_FILE_TRANSFER=true`)
3. **Hide Passwords in Logs**: set `CFRD_HIDE_PASSWORD_LOG=1` when redirecting output to log files.
4. **Pass Tunnel Tokens via Environment**: prefer `export CF_TUNNEL_TOKEN=...` instead of CLI arguments (CFRD forwards it to `cloudflared` via `TUNNEL_TOKEN` env).
5. **Built-in Abuse Protection (Protocol v2)**: PBKDF2-HMAC-SHA256 (60,000 iterations), per-IP auth rate limiter (5 failures / 60 s), 5 PAM unlock attempts per session, and a 32 concurrent connection cap.

---

## 6. Troubleshooting

| Issue / Error | Cause | Fix |
|---|---|---|
| **`error code: 502`** on Cloudflare hostname | `cfrd-server` is not running or wrong target port | Start `cfrd-server` on port `8443` and verify Cloudflare Public Hostname points to `HTTP` → `127.0.0.1:8443`. |
| **`Protocol version mismatch (server=2, client=1)`** | Mismatched `v0.3.x` and `v0.4.x`/`v0.5.x` binaries | Update both **Server and Client** to **`v0.5.0`**. |
| **Choppy / laggy video** | Limited bandwidth or MJPEG selected | Switch live to **H.264 Video** (*Smooth Mode: Q50 / 75%*), or switch to **Tailscale Direct P2P**. |
| **Android 13/14/15: Accessibility toggle greyed out** | Android sideload *Restricted Settings* guard | Open **App Info → CFRD Server → ⋮ (top-right) → Allow restricted settings**, then enable **CFRD Remote Control**. |
| **Android Server stops in background** | Aggressive OEM battery optimization | Set **App Info → CFRD Server → Battery → Unrestricted**. |
| **macOS: *"CFRD Remote is damaged / cannot be opened"*** | Gatekeeper quarantine on *ad-hoc* signed bundle | Run `xattr -cr "/Applications/CFRD Remote.app"` (or `xattr -cr ./cfrd-server-macos-universal`). |
| **Ubuntu Wayland black screen / portal error** | Portal not approved or launched from headless SSH | Launch from a terminal inside the active desktop session and click **Share** on the portal prompt. |
| **Tailscale peers not listed in Client** | Tailscale daemon stopped or CLI missing | Run `tailscale up` and click **Refresh Peer** (on Android Client, type the `100.x.y.z` IP directly). |
| **Tablet keyboard `Shift` / `Ctrl` / `?` not working** | Older Android Client APK (`<= v0.3.0`) | Upgrade to `cfrd-client-android-arm64.apk` **`v0.5.0`**. |
| **Toolbar hidden during session** | HUD collapsed via `▲` / `Ctrl+Shift+H` | Press **`Ctrl+Shift+H`** (desktop), or **swipe down from the top edge / tap the top pull bar / 4-finger tap** (Android). |
| **Found a bug?** | Need to report an issue | Click **Report Bug** in the Login header, Session Menu, About Developer, or Android Server footer to send a pre-filled **GitHub Issue** directly. |
