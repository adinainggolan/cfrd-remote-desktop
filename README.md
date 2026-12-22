![CFRD v0.3.0 — Cloudflare Remote Desktop](docs/banner.jpg)

# CFRD — Cloudflare Remote Desktop (Rust)

[![Support me on Ko-fi](https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/adinainggolan) [![Support via PayPal](https://img.shields.io/badge/Support%20via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/prp1402)

Aplikasi Remote Desktop **Multi-Platform** (Server & Client) berbasis **Rust** yang memanfaatkan **Cloudflare Tunnel** (`cloudflared`) sebagai jalur komunikasi terenkripsi (`wss://`) tanpa perlu port forwarding, IP publik, atau VPN.

### Server (`cfrd-server` — Perangkat yang Di-Remote)
- **Ubuntu / Linux** (`dist/cfrd-server-linux-x86_64`): Deteksi otomatis **Wayland** (`xdg-desktop-portal` + PipeWire/GStreamer) dan **X11** (`x11rb` + `XTest`), lock/unlock PAM, clipboard 2-arah, dan transfer file.
- **Windows** (`dist/cfrd-server-windows-x86_64.exe`): Native Win32 GDI screen capture + render kursor + `SendInput` (mouse/keyboard) + Win32 Clipboard + transfer file.
- **macOS** (`dist/cfrd-server-macos-universal`): Native Universal (Apple Silicon M1–M4 & Intel) via CoreGraphics + `CGEventPost` + `pbpaste`/`pbcopy` + `caffeinate` (anti-sleep) + transfer file.
- **Android** (`dist/cfrd-server-android-arm64.apk`, package `com.cfrd.server`): Aplikasi native Android (`MediaProjection` + `AccessibilityService` + Rust OpenH264 JNI + `cloudflared` arm64 bawaan) — mendukung Cloudflare Quick Tunnel, Named Tunnel, atau Wi-Fi/LAN lokal, klik/geser/scroll/ketik, clipboard 2-arah, dan transfer file.

### Client (`cfrd-client` — Perangkat Pengendali)
- **Windows** (`dist/cfrd-client-windows-x86_64.exe`): GUI native Windows (`eframe`/`egui` + OpenH264 SIMD).
- **Ubuntu / Linux** (`dist/cfrd-client-linux-x86_64`): GUI native Ubuntu mendukung **Wayland & X11** (single binary portable).
- **macOS** (`dist/CFRD-macOS-universal.dmg` / `CFRD Remote.app`): GUI native macOS **Universal (Apple Silicon M1–M4 & Intel)** lengkap dengan Retina HiDPI, trackpad pinch-to-zoom, shortcut `⌘C/V/X/Z/A`, clipboard 2-arah, dan drag-and-drop upload file.
- **Android** (`dist/cfrd-client-android-arm64.apk`, package `com.cfrd.remote`): Aplikasi native Android (`arm64-v8a`, OpenGL ES) dengan mesin gesture touchscreen lengkap:
  - **Tap 1 jari** → Klik kiri
  - **Double-tap cepat** → Double-click presisi (koordinat dikunci ke tap pertama)
  - **Double-tap lalu tahan & geser** → Drag / seleksi teks / geser jendela
  - **Tahan 1 jari (0,5 detik)** → Klik kanan (dengan indikator cincin animasi)
  - **Tap 2 jari** → Klik kanan instan
  - **Cubit 2 jari (Pinch)** → Zoom 100–500%
  - **Geser 2 jari** → Scroll (atau geser viewport saat sedang zoom)
  - **Tap 3 jari** → Tampilkan / sembunyikan keyboard virtual

Semua client terhubung langsung ke Cloudflare Tunnel melalui `wss://` — **tidak perlu memasang `cloudflared` di sisi client**.

---

## Arsitektur

```
[ Windows / Ubuntu / macOS / Android Client ]
        │  WebSocket + TLS (wss://remote.example.com/ws)
        │  Auth: HMAC-SHA256 Challenge-Response
        │  Video: H.264 Video / Delta Tiles (128x128 GPU partial) / MJPEG
        │  Input: Mouse, Multi-Touch Gesture, Keyboard, Clipboard 2-Arah & File Transfer
        ▼
[ Cloudflare Edge Network / Zero Trust Tunnel ]
        ▲  Outbound Encrypted Tunnel (QUIC/HTTP2)
        │
[ cloudflared ]
        │  ws://127.0.0.1:8443/ws
        ▼
[ Multi-OS Server (cfrd-server / com.cfrd.server) ]
   ├── Ubuntu  : Wayland Portal + PipeWire / X11 x11rb + XTest
   ├── Windows : Win32 GDI + SendInput + Win32 Clipboard
   ├── macOS   : CoreGraphics + CGEventPost + pbpaste/pbcopy
   └── Android : MediaProjection + AccessibilityService + JNI OpenH264
```

### Fitur Utama
- **Multi-Codec Live Switch**: **H.264 Video** (default, hemat bandwidth ~1–4 Mbps via OpenH264 SIMD), **Delta Tiles** (128×128 GPU partial upload, teks tajam), dan **MJPEG**.
- **Sinkronisasi Clipboard 2-Arah**: copy–paste teks lintas perangkat di semua OS (Ubuntu, Windows, macOS, Android).
- **Transfer File 2-Arah**: jelajahi folder server untuk **Unduh** file, **Unggah** dari perangkat lokal (termasuk *Drag & Drop* di Windows/Ubuntu/macOS), lengkap dengan progress bar.
- **Auto-Reconnect & Multi-Profil Server**: simpan beberapa server dan sambung ulang otomatis jika koneksi jaringan terputus sementara.
- **Remote Lock & Unlock Ubuntu**: mendeteksi otomatis saat layar Ubuntu terkunci dan menyediakan form verifikasi password login Ubuntu (PAM) langsung dari client.

---

## Cara Menjalankan Server

### 1. Server Ubuntu
```bash
./dist/cfrd-server-linux-x86_64 --password "PasswordRahasia123" --tunnel quick
```
Jika Anda sedang me-remote PC Ubuntu ini dan ingin me-restart server dengan aman tanpa terkunci keluar:
```bash
./scripts/restart-server-safe.sh --password "PasswordRahasia123"
```

### 2. Server Windows
Jalankan di PowerShell / Command Prompt:
```powershell
.\cfrd-server-windows-x86_64.exe --password "PasswordRahasia123" --tunnel quick
```
Atau dengan Cloudflare Named Tunnel (Zero Trust):
```powershell
.\cfrd-server-windows-x86_64.exe --password "PasswordRahasia123" --tunnel named --tunnel-token "<TOKEN>" --public-url "https://remote.example.com"
```

### 3. Server macOS (Apple Silicon & Intel)
```bash
chmod +x ./cfrd-server-macos-universal
./cfrd-server-macos-universal --password "PasswordRahasia123" --tunnel quick
```
> Berikan izin **Screen Recording** dan **Accessibility** di *System Settings → Privacy & Security* pada Mac yang ingin di-remote.

### 4. Server Android (`cfrd-server-android-arm64.apk`)
1. Install `dist/cfrd-server-android-arm64.apk` di HP/Tablet Android (Android 8.0+ / `arm64-v8a`):
   ```bash
   adb install -r dist/cfrd-server-android-arm64.apk
   ```
2. Buka **CFRD Server**:
   - Tekan **Aktifkan Kontrol Sentuh (Accessibility)** → aktifkan **CFRD Remote Control** agar client bisa mengklik, menggeser, scroll, dan mengetik di HP tersebut. *(Catatan Android 13+: jika opsi redup/restricted, buka Info Aplikasi CFRD Server → menu ⋮ kanan atas → "Izinkan setelan terbatas / Allow restricted settings".)*
   - Pilih mode **Cloudflare Quick Tunnel** (otomatis dapat alamat `wss://...trycloudflare.com/ws`), **Named Tunnel**, atau **Wi-Fi / LAN Lokal**.
   - Tekan **Mulai Server** dan setujui dialog berbagi layar Android (`MediaProjection`).
3. Salin **Cloudflare URL** (atau **Wi-Fi / LAN URL**) dan **Password** ke aplikasi Client CFRD di Windows/macOS/Ubuntu/Android!

---

## Cara Menjalankan Client

- **Windows**: Jalankan `dist/cfrd-client-windows-x86_64.exe`.
- **Ubuntu**: `chmod +x dist/cfrd-client-linux-x86_64 && ./dist/cfrd-client-linux-x86_64`.
- **macOS**: Buka `dist/CFRD-macOS-universal.dmg`, seret **`CFRD Remote.app`** ke folder **Applications**. Jika Gatekeeper memblokir saat pertama dibuka:
  ```bash
  xattr -cr "/Applications/CFRD Remote.app"
  ```
- **Android**: Install `dist/cfrd-client-android-arm64.apk` (`adb install -r dist/cfrd-client-android-arm64.apk`).

---

## Cara Build dari Source

```bash
# 1. Server & Client Ubuntu
./scripts/build-ubuntu.sh
./scripts/build-client-ubuntu.sh

# 2. Cross-compile Server & Client Windows dari Ubuntu
./scripts/build-server-windows.sh
./scripts/build-windows.sh

# 3. Client & Server Android APK dari Ubuntu
./scripts/build-android.sh
./scripts/build-android-server.sh

# 4. Client & Server macOS Universal (dijalankan di Mac atau otomatis via GitHub Actions)
./scripts/build-macos.sh universal
```

## Struktur Workspace

- [`crates/cfrd-protocol`](crates/cfrd-protocol): Protokol biner WebSocket, autentikasi HMAC-SHA256, clipboard, transfer file, dan pemetaan input lintas-platform.
- [`crates/cfrd-server`](crates/cfrd-server): Library & biner Server lintas-OS (**Ubuntu** Wayland/X11, **Windows** Win32 GDI/SendInput, **macOS** CoreGraphics/CGEventPost, encoder H.264/DeltaTiles/MJPEG, PAM lock/unlock, clipboard & file server).
- [`crates/cfrd-android-server`](crates/cfrd-android-server): Native Rust JNI library (`cdylib`) yang menghubungkan Android `MediaProjection` + `AccessibilityService` ke engine `cfrd-server`.
- [`crates/cfrd-client`](crates/cfrd-client): Library + aplikasi desktop GUI untuk **Windows**, **Ubuntu**, dan **macOS** (`eframe`/`egui`, OpenH264, `zune-jpeg`, `arboard`, transfer file, multi-profil).
- [`crates/cfrd-android`](crates/cfrd-android): Entrypoint native Android Client (`NativeActivity`, `cdylib`) untuk **Android arm64-v8a**.
- [`android/`](android): Manifest & resource untuk APK **CFRD Client** (`com.cfrd.remote`).
- [`android-server/`](android-server): Manifest, Accessibility config, dan sumber Java untuk APK **CFRD Server** (`com.cfrd.server`).
- [`macos/`](macos): `Info.plist` & ikon 512×512 untuk paket `CFRD Remote.app` & `.dmg`.

---

## ☕ Support / Donasi

Jika **CFRD** membantu pekerjaan atau proyek Anda, Anda bisa mendukung pengembangan selanjutnya lewat **Ko-fi** atau **PayPal**:

[![Support me on Ko-fi](https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/adinainggolan) [![Support via PayPal](https://img.shields.io/badge/Support%20via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/prp1402)

- Ko-fi: https://ko-fi.com/adinainggolan
- PayPal: https://paypal.me/prp1402
