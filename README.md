# CFRD — Cloudflare Remote Desktop (Rust)

Aplikasi Remote Desktop berbasis **Rust** yang memanfaatkan **Cloudflare Tunnel** (`cloudflared`) sebagai jalur komunikasi terenkripsi (`wss://`) tanpa perlu port forwarding, IP publik, atau VPN.

- **Server (`cfrd-server`)**: berjalan di **Ubuntu** (deteksi otomatis **Wayland** via `xdg-desktop-portal` + PipeWire/GStreamer dan **X11** via `x11rb` + `XTest`, dukungan penuh lock/unlock screen PAM, clipboard 2-arah, dan transfer file).
- **Client Multi-Platform (`cfrd-client`)**:
  - **Windows** (`dist/cfrd-client-windows-x86_64.exe`): GUI native Windows (`eframe`/`egui` + OpenH264 SIMD).
  - **Ubuntu / Linux** (`dist/cfrd-client-linux-x86_64`): GUI native Ubuntu mendukung **Wayland & X11** (single binary portable).
  - **macOS** (`dist/CFRD-macOS-universal.dmg` / `CFRD Remote.app`): GUI native macOS **Universal (Apple Silicon M1–M4 & Intel)** lengkap dengan Retina HiDPI, trackpad pinch-to-zoom, shortcut `⌘C/V/X/Z/A`, clipboard 2-arah (`NSPasteboard`), dan drag-and-drop upload file.
  - **Android** (`dist/cfrd-client-android-arm64.apk`): Aplikasi native Android (`arm64-v8a`, OpenGL ES) dengan gesture touchscreen, pinch-to-zoom 100–500%, double-tap snapping, safe-area navigasi, Quick-Type keyboard virtual, dan panel tombol cepat.

Semua client terhubung langsung ke Cloudflare Tunnel melalui `wss://` — **tidak perlu memasang `cloudflared` di sisi client**.

---

## Arsitektur

```
[ Windows / Ubuntu / macOS / Android Client ]
        │  WebSocket + TLS (wss://remote.example.com/ws)
        │  Auth: HMAC-SHA256 Challenge-Response
        │  Video: H.264 Video / Delta Tiles (128x128 GPU partial) / MJPEG
        │  Input: Mouse, Touch, Pinch-Zoom, Keyboard, Clipboard 2-Arah & File Transfer
        ▼
[ Cloudflare Edge Network / Zero Trust Tunnel ]
        ▲  Outbound Encrypted Tunnel (QUIC/HTTP2)
        │
[ cloudflared ]
        │  ws://127.0.0.1:8443/ws
        ▼
[ Ubuntu Server (cfrd-server) ]
   ├── Wayland : xdg-desktop-portal (RemoteDesktop + ScreenCast) + PipeWire
   └── X11     : x11rb (GetImage + XTest FakeInput)
```

### Fitur Utama
- **Multi-Codec Live Switch**: **H.264 Video** (default, hemat bandwidth ~1–4 Mbps via OpenH264 SIMD), **Delta Tiles** (128×128 GPU partial upload, teks tajam), dan **MJPEG**.
- **Sinkronisasi Clipboard 2-Arah**: copy–paste teks lintas perangkat (Windows/Ubuntu/macOS auto-sync + panel Clipboard di Android).
- **Transfer File 2-Arah**: jelajahi folder Ubuntu untuk **Unduh** file, **Unggah** dari perangkat lokal (termasuk *Drag & Drop* di Windows/Ubuntu/macOS), lengkap dengan progress bar.
- **Auto-Reconnect & Multi-Profil Server**: simpan beberapa server dan sambung ulang otomatis jika koneksi jaringan terputus sementara.
- **Remote Lock & Unlock Ubuntu**: mendeteksi otomatis saat layar Ubuntu terkunci dan menyediakan form verifikasi password login Ubuntu (PAM) langsung dari client.

---

## Cara Menjalankan

### 1. Di Ubuntu (Server)
```bash
./dist/cfrd-server-linux-x86_64 --password "PasswordRahasia123"
```
Jika Anda sedang me-remote PC Ubuntu ini dan ingin me-restart server dengan aman tanpa terkunci keluar:
```bash
./scripts/restart-server-safe.sh --password "PasswordRahasia123"
```

### 2. Di Windows (Client)
Salin `dist/cfrd-client-windows-x86_64.exe` ke PC Windows dan jalankan langsung.

### 3. Di Ubuntu / Linux (Client)
```bash
chmod +x dist/cfrd-client-linux-x86_64
./dist/cfrd-client-linux-x86_64
```

### 4. Di macOS (Client — Apple Silicon M1–M4 & Intel)
1. **Opsi A — Build langsung di Mac** (butuh [Rust](https://rustup.rs) & Xcode Command Line Tools `xcode-select --install`):
   ```bash
   # Build sesuai arsitektur Mac Anda (menghasilkan dist/CFRD Remote.app & .dmg)
   ./scripts/build-macos.sh

   # Atau buat Universal Binary untuk Apple Silicon + Intel sekaligus:
   ./scripts/build-macos.sh universal
   ```
2. **Opsi B — Download dari GitHub Actions**:
   - Push repo ke GitHub → workflow `Build CFRD Binaries` otomatis mem-build artifact **`cfrd-client-macos-universal`** (`CFRD-macOS-universal.dmg` & `.zip`) di runner `macos-14`.
3. Buka `CFRD-macOS-*.dmg`, seret **`CFRD Remote.app`** ke folder **Applications**.
4. Karena aplikasi ditandatangani *ad-hoc* (tanpa Apple Developer ID berbayar), jika macOS Gatekeeper memblokir saat pertama kali dibuka, jalankan sekali di Terminal Mac:
   ```bash
   xattr -cr "/Applications/CFRD Remote.app"
   ```
   Lalu buka **CFRD Remote** seperti biasa (`⌘C` / `⌘V` / `⌘X` / `⌘Z` / `⌘A` otomatis diterjemahkan menjadi `Ctrl+...` di Ubuntu, dan cubit 2 jari di trackpad untuk zoom).

### 5. Di Android (Client APK)
Salin `dist/cfrd-client-android-arm64.apk` ke HP/Tablet Android (Android 8.0+ / arm64-v8a) dan install, atau lewat ADB:
```bash
adb install -r dist/cfrd-client-android-arm64.apk
```

---

## Cara Build dari Source

```bash
# 1. Server Ubuntu (dist/cfrd-server-linux-x86_64)
./scripts/build-ubuntu.sh

# 2. Client Ubuntu (dist/cfrd-client-linux-x86_64)
./scripts/build-client-ubuntu.sh

# 3. Cross-compile Client Windows dari Ubuntu (dist/cfrd-client-windows-x86_64.exe)
./scripts/build-windows.sh

# 4. Client Android APK dari Ubuntu (dist/cfrd-client-android-arm64.apk)
./scripts/build-android.sh

# 5. Client macOS .app + .dmg (dijalankan di Mac atau otomatis via GitHub Actions)
./scripts/build-macos.sh universal
```

## Struktur Workspace

- [`crates/cfrd-protocol`](crates/cfrd-protocol): Protokol biner WebSocket, autentikasi HMAC-SHA256, clipboard, transfer file, dan pemetaan input lintas-platform.
- [`crates/cfrd-server`](crates/cfrd-server): Server Ubuntu (Wayland Portal + PipeWire, X11 x11rb + XTest, encoder H.264/DeltaTiles/MJPEG, lock/unlock PAM, clipboard & file server).
- [`crates/cfrd-client`](crates/cfrd-client): Library + aplikasi desktop GUI untuk **Windows**, **Ubuntu**, dan **macOS** (`eframe`/`egui`, OpenH264, `zune-jpeg`, `arboard`, transfer file, multi-profil).
- [`crates/cfrd-android`](crates/cfrd-android): Entrypoint native Android (`NativeActivity`, `cdylib`) yang membungkus `cfrd-client` untuk **Android arm64-v8a**.
- [`macos/`](macos): `Info.plist` & ikon 512×512 untuk paket `CFRD Remote.app` & `.dmg`.
- [`android/`](android): `AndroidManifest.xml` & ikon launcher untuk paket APK.
