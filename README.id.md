![CFRD — Cloudflare Remote Desktop](docs/banner.jpg)

# CFRD — Cloudflare Remote Desktop (Rust)

**Bahasa:** [English](README.md) | **Bahasa Indonesia**  •  **Panduan Lengkap:** [Bahasa Indonesia](docs/USER_MANUAL.id.md) | [English](docs/USER_MANUAL.md)

[![Release](https://img.shields.io/github/v/release/adinainggolan/cfrd-remote-desktop?style=for-the-badge&color=22C55E)](https://github.com/adinainggolan/cfrd-remote-desktop/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-3B82F6?style=for-the-badge)](LICENSE)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-F38020?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Support on Ko-fi](https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/adinainggolan)
[![Support via PayPal](https://img.shields.io/badge/Support%20via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/prp1402)

**CFRD** adalah aplikasi **Remote Desktop lintas platform** yang cepat, ringan, dan open-source berbasis **Rust** dengan dukungan **Cloudflare Tunnel (`cloudflared`)** dan **Tailscale WireGuard P2P Mesh** — **tanpa perlu port forwarding dan tanpa IP publik**.

Baik **Server** (perangkat yang di-remote) maupun **Client** (perangkat pengendali) sudah mendukung secara native **Ubuntu / Linux**, **Windows**, **macOS (Universal Apple Silicon M1–M4 & Intel)**, dan **Android (`arm64-v8a`)**.

> **Dua Pilihan Transport Fleksibel:** Gunakan **Cloudflare Tunnel (`wss://`)** agar client bisa terhubung dari mana saja tanpa instalasi tambahan, atau **Tailscale (`--tunnel tailscale`)** untuk koneksi P2P WireGuard langsung berlatensi rendah lengkap dengan daftar peer otomatis 1-klik.

---

## Keamanan & Privasi Utama

CFRD dirancang sejak awal untuk akses remote yang aman tanpa mengekspos jaringan lokal Anda:

| Lapisan Keamanan | Proteksi yang Diterapkan di CFRD |
|---|---|
| **Tanpa Port Terbuka / Tanpa IP Publik** | Server hanya mendengarkan secara lokal (`127.0.0.1:8443`) di balik koneksi keluar **Cloudflare Tunnel**, atau eksklusif di IP privat **Tailscale** (`100.64.0.0/10`) — tidak pernah membuka port di router/internet publik. |
| **Enkripsi Transport Penuh** | Menggunakan enkripsi TLS (`wss://`) di Cloudflare Tunnel / Tailscale Serve, atau enkripsi **WireGuard** langsung di Tailscale Direct P2P. |
| **Autentikasi Tanpa Kirim Password (Protokol v2)** | Challenge-response **PBKDF2-HMAC-SHA256 (60.000 iterasi)** dengan nonce kriptografis 32-byte baru di setiap koneksi dan verifikasi *constant-time*. Password **tidak pernah dikirim dalam teks biasa** dan **tidak disimpan di disk**. |
| **Proteksi Brute-Force & Limit Koneksi** | Pembatasan otomatis per-IP (blokir 60 detik setelah 5 kali gagal login), timeout handshake 10 detik, batas 5 kali percobaan unlock PAM per sesi, dan batas maksimal 32 koneksi simultan. |
| **Isolasi Transfer File** | Semua akses file dibatasi ketat ke folder akar terkanonisasi (`--file-root`) untuk mencegah celah *path traversal* (`../`/symlink), atau dapat dimatikan total (`--disable-file-transfer`). |
| **Tanpa Telemetri & 100% Open Source** | Kode Rust terbuka penuh (Lisensi MIT), tanpa pelacakan, tanpa server pihak ketiga wajib, serta mendukung lapisan tambahan **Cloudflare Access Zero Trust** (`CF-Access-Client-Id` / `Secret`). |

> Lihat detail teknis lengkap di bagian [Model Keamanan (Protokol v2)](#model-keamanan-protokol-v2) di bawah.

---

## Daftar Isi

- [Keamanan & Privasi Utama](#keamanan--privasi-utama)
- [Arsitektur](#arsitektur)
- [Fitur Utama](#fitur-utama)
- [Dukungan Platform & Unduhan](#dukungan-platform--unduhan)
- [Panduan Cepat — Menjalankan Server](#panduan-cepat--menjalankan-server)
- [Konfigurasi Cloudflare Tunnel](#konfigurasi-cloudflare-tunnel)
- [Opsi CLI & Variabel Environment Server](#opsi-cli--variabel-environment-server)
- [Menjalankan Client](#menjalankan-client)
- [Kontrol Touchscreen & Keyboard Tablet Android](#kontrol-touchscreen--keyboard-tablet-android)
- [Model Keamanan (Protokol v2)](#model-keamanan-protokol-v2)
- [Cara Build dari Source](#cara-build-dari-source)
- [Struktur Workspace](#struktur-workspace)
- [Dukungan / Donasi](#dukungan--donasi)
- [Lisensi](#lisensi)

---

## Arsitektur

```text
[ Client: Windows / Ubuntu / macOS / Android ]
        │  WebSocket + TLS (wss://remote.example.com/ws)
        │  Auth: Protokol v2 PBKDF2-HMAC-SHA256 (60.000 iterasi) Challenge-Response
        │  Video: H.264 (OpenH264 SIMD) / Delta Tiles (128x128) / MJPEG
        │  Kontrol: Mouse, Multi-Touch, Keyboard, Clipboard 2-Arah & Transfer File
        ▼
[ Cloudflare Tunnel (WSS)  ATAU  Tailscale WireGuard Mesh (P2P / Serve) ]
        ▲  Tunnel Terenkripsi Keluar (QUIC/HTTP2) atau P2P WireGuard Langsung
        │
[ cloudflared / tailscale ]
        │  ws://127.0.0.1:8443/ws  atau  ws://<100.x.y.z>:8443/ws
        ▼
[ Server Multi-OS CFRD (cfrd-server / com.cfrd.server) ]
   ├── Ubuntu  : Wayland (xdg-desktop-portal + PipeWire/GStreamer) & X11 (x11rb + XTest)
   ├── Windows : Native Win32 GDI Capture + Kursor + SendInput + Win32 Clipboard
   ├── macOS   : CoreGraphics + CGEventPost + pbpaste/pbcopy + caffeinate
   └── Android : MediaProjection + AccessibilityService + Rust OpenH264 JNI + cloudflared
```

---

## Fitur Utama

- **Multisesi Tab di Client & Masa Berlaku Sesi di Server (`v0.6.0`)**:
  - Buka dan berpindah antar **banyak server sekaligus lewat Tab (`+ Sesi`)** dalam 1 aplikasi Client (Desktop & Android) tanpa memutus koneksi server lainnya.
  - Kontrol masa berlaku sesi opsional di server: batas durasi maksimal (`--session-timeout <menit>`), auto-putus saat idle (`--idle-timeout <menit>`), dan batas jumlah client simultan (`--max-sessions <1..64>`).
- **Touchscreen Gestur Murni Android & Panduan Bawaan (`v0.6.0`)**:
  - Kontrol touchscreen 100% berbasis gestur tanpa tombol mode di menu bar (ketuk/double-tap/tahan 1 jari, ketuk 2 jari klik kanan, geser 2 jari scroll anti-jitter, cubit zoom, pan 1 jari saat zoom, ketuk 3 jari keyboard) lengkap dengan **Panduan Penggunaan & Gestur (`?`)** di dalam aplikasi.
- **Multibahasa 100% (`ID` | `EN` | `中文`)**: Pengganti bahasa instan menyeluruh (Bahasa Indonesia, English, 中文) di Client Desktop, Android Client, dan Android Server APK lengkap dengan pemuat font CJK otomatis.
- **Start on OS Boot (Mulai Otomatis Saat Startup)**: 1 perintah untuk memasang auto-start server (`--install-autostart`, `--uninstall-autostart`, `--autostart-status`) di **Ubuntu (`systemd --user`)**, **Windows (Registry Startup)**, **macOS (`LaunchAgent`)**, serta checkbox **Start on Boot** di **Android Server APK**.
- **Toolbar Gabungan Bisa Disembunyikan, D-Pad & Resolusi Adaptif**:
  - Toolbar tunggal 1 baris yang bisa digeser kanan-kiri; sembunyikan/munculkan lewat tombol `▲`, pintasan `Ctrl+Shift+H` (desktop), atau geser dari tepi atas / tap 4 jari (Android) lengkap dengan notifikasi panduan otomatis.
  - **D-Pad melayang (`▲ ▼ ◀ ▶` + `●` Enter)** di sudut kanan bawah untuk navigasi mudah di HP/tablet.
  - **Resolusi Adaptif Otomatis**: layar server menyesuaikan ukuran layar/orientasi client secara dinamis + mode **Layar Penuh (Fullscreen)** di Android.
- **About Developer, Notifikasi Auto-Update & Bug Reporter GitHub**:
  - Cek otomatis **GitHub Releases** di background dengan notifikasi & tombol unduh 1-klik sesuai OS pada Client, Server Desktop, maupun Android Server APK.
  - **Bug Reporter** bawaan yang langsung membuka form **GitHub Issues** terisi otomatis dengan info diagnostik sistem (dijamin tanpa password atau token).
- **Dua Jalur Koneksi — Cloudflare Tunnel & Tailscale Mesh**:
  - **Cloudflare Tunnel (`--tunnel quick` / `named`)**: Tanpa setup tambahan di sisi client, tembus firewall lewat `wss://`.
  - **Tailscale Direct P2P (`--tunnel tailscale`)**: Bind eksklusif ke IPv4 Tailscale host (`100.64.0.0/10`, tidak terekspos ke LAN) untuk streaming P2P WireGuard ultra-cepat — atau tambahkan `--tailscale-serve` untuk alamat TLS `wss://<mesin>.ts.net/ws`.
  - **Pemilih Peer Tailscale 1-Klik**: Layar login client menyediakan pilihan Cloudflare / Tailscale dan otomatis mendeteksi daftar perangkat online dari `tailscale status --json`.
- **Ganti Codec Secara Live (Multi-Codec)**: Ubah codec kapan saja tanpa memutus koneksi:
  - **H.264 Video** *(default)* — sangat hemat bandwidth (~1–4 Mbps via OpenH264 SIMD), gerakan mulus melewati Cloudflare Tunnel.
  - **Delta Tiles (128×128)** — pembaruan parsial GPU yang hanya mengirim blok layar yang berubah; teks sangat tajam untuk coding dan kerja kantor.
  - **MJPEG** — mode full-frame klasik sebagai cadangan.
  - Pengaturan live untuk **Kualitas (20–95)**, **Target FPS (5–60)**, dan **Skala Resolusi (50% / 75% / 100%)**.
- **Sinkronisasi Clipboard 2-Arah**: Copy–paste teks UTF-8 lintas perangkat di Ubuntu (Wayland `wl-copy`/`wl-paste`, X11 `xclip`/`xsel`), Windows (Win32 Clipboard), macOS (`pbpaste`/`pbcopy`), dan Android (`ClipboardManager`), lengkap dengan panel Clipboard khusus di perangkat mobile.
- **Transfer File 2-Arah (Chunked)**: Jelajahi direktori perangkat remote, **Unduh** file, atau **Unggah** file lokal (termasuk **Drag & Drop** di desktop) dalam potongan 256 KiB lengkap dengan progress bar dan proteksi path traversal.
- **Remote Lock & Unlock Ubuntu (PAM)**: Mendeteksi otomatis saat layar Ubuntu Wayland terkunci, menampilkan form buka kunci langsung di client, memverifikasi password login via PAM, dan menyambung kembali streaming PipeWire secara mulus.
- **Multi-Profil Server & Auto-Reconnect**: Simpan banyak profil server dengan pengaturan codec/kualitas masing-masing serta sambung ulang otomatis jika jaringan terputus sesaat.
- **Aplikasi Native Android Client & Server (APK)**:
  - **Client (`com.cfrd.remote`)**: Aplikasi native OpenGL ES dengan mesin gesture multi-touch lengkap dan dukungan penuh tombol modifier keyboard fisik/Bluetooth tablet (`Shift`, `Ctrl`, `Alt`, simbol `? ! @`).
  - **Server (`com.cfrd.server`)**: Bagikan dan kendalikan layar HP/tablet Android dari jarak jauh menggunakan `MediaProjection` + `AccessibilityService` dengan `cloudflared` arm64 bawaan di dalam APK (plus fallback otomatis ke Wi-Fi/LAN lokal).

---

## Dukungan Platform & Unduhan

Binary siap pakai beserta file checksum `SHA256SUMS.txt` tersedia di halaman [**GitHub Releases**](https://github.com/adinainggolan/cfrd-remote-desktop/releases/latest).

| Platform | Server (Perangkat Di-Remote) | Client (Pengendali) | Backend Server Native |
|---|---|---|---|
| **Ubuntu / Linux (`x86_64`)** | `cfrd-server-linux-x86_64` | `cfrd-client-linux-x86_64` | Wayland Portal + PipeWire & X11 (`x11rb` + `XTest`) |
| **Windows (`x86_64`)** | `cfrd-server-windows-x86_64.exe` | `cfrd-client-windows-x86_64.exe` | Win32 GDI + Kursor + `SendInput` |
| **macOS Universal (M1–M4 & Intel)** | `cfrd-server-macos-universal` | `CFRD-macOS-universal.dmg` / `.zip` | CoreGraphics + `CGEventPost` + `caffeinate` |
| **Android (`arm64-v8a`, Android 8.0+)** | `cfrd-server-android-arm64.apk` | `cfrd-client-android-arm64.apk` | `MediaProjection` + `AccessibilityService` + JNI |

> **Catatan Kompatibilitas Versi:** `v0.4.0` menggunakan **Protokol v2** (PBKDF2-HMAC-SHA256). Pastikan **Server dan Client** sama-sama menggunakan `v0.4.0` atau lebih baru.

---

## Panduan Cepat — Menjalankan Server

### 1. Server Ubuntu / Linux

```bash
chmod +x cfrd-server-linux-x86_64

# Langsung dapat alamat publik via Cloudflare Quick Tunnel (gratis, tanpa akun):
./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel quick
```

Di **Ubuntu Wayland**, setujui dialog izin *Screen Sharing & Remote Control* sekali saja — CFRD otomatis menyimpan *restore token* agar restart berikutnya tidak perlu persetujuan ulang.

Jika Anda sedang me-remote PC Ubuntu ini dan ingin me-restart server dengan aman tanpa kehilangan akses:

```bash
./scripts/restart-server-safe.sh --password "PasswordKuat123!"
```

### 2. Server Windows

Jalankan di PowerShell atau Command Prompt:

```powershell
# Quick Tunnel (otomatis dapat URL trycloudflare.com):
.\cfrd-server-windows-x86_64.exe --password "PasswordKuat123!" --tunnel quick

# Named Tunnel (domain permanen via Cloudflare Zero Trust):
.\cfrd-server-windows-x86_64.exe --password "PasswordKuat123!" --tunnel named --tunnel-token "<TOKEN>" --public-url "https://remote.example.com"
```

### 3. Server macOS (Apple Silicon M1–M4 & Intel)

```bash
xattr -cr ./cfrd-server-macos-universal
chmod +x ./cfrd-server-macos-universal
./cfrd-server-macos-universal --password "PasswordKuat123!" --tunnel quick
```

Berikan izin **Screen Recording** dan **Accessibility** untuk terminal/aplikasi Anda di **System Settings → Privacy & Security**.

### 4. Server Android (`cfrd-server-android-arm64.apk`)

1. Install APK di HP/Tablet Android 8.0+ (`arm64-v8a`):
   ```bash
   adb install -r cfrd-server-android-arm64.apk
   ```
2. Buka **CFRD Server**:
   - Tekan **Aktifkan Kontrol Sentuh (Accessibility)** lalu aktifkan **CFRD Remote Control** agar client dapat mengklik, menggeser, scroll, navigasi, dan mengetik.
     > *Catatan Android 13+:* Jika tombol aksesibilitas redup karena install APK manual (*sideload*), buka **Info Aplikasi → CFRD Server → menu ⋮ kanan atas → Izinkan setelan terbatas (Allow restricted settings)**, lalu kembali ke pengaturan Accessibility.
   - Pilih mode **Cloudflare Quick Tunnel**, **Cloudflare Named Tunnel (Token)**, atau **Wi-Fi / LAN Lokal**.
   - Tekan **Mulai Server** dan setujui dialog izin berbagi layar (`MediaProjection`).
3. Salin **Cloudflare URL** (`wss://...trycloudflare.com/ws`) atau **Wi-Fi / LAN URL** (`ws://<ip>:8443/ws`) dan **Password** ke aplikasi Client CFRD.

**Pemetaan Kontrol dari Client ke Android Server:**
- Klik kiri / tahan / geser → Tap / Long-press / Swipe drag
- Scroll roda mouse → Geser halaman atas/bawah/samping secara halus
- Klik kanan atau `Esc` → Tombol **Back** Android
- Klik tengah atau `Super` / `Home` → Tombol **Home** Android
- Tombol Back mouse atau `Alt+Tab` → **Recents**
- Ketikan keyboard, `Backspace`, `Enter`, `Ctrl+A/C/V/X` → Masuk ke kolom teks Android yang sedang fokus

---

## Konfigurasi Cloudflare Tunnel

### Opsi A — Quick Tunnel (Tanpa Konfigurasi)

Cukup tambahkan `--tunnel quick` (butuh `cloudflared` terpasang di `PATH` untuk desktop; sudah otomatis terbawa di Android Server APK). CFRD akan langsung menampilkan URL siap pakai `wss://<acak>.trycloudflare.com/ws`.

### Opsi B — Domain Permanen (Cloudflare Zero Trust Named Tunnel)

1. Di **Cloudflare Zero Trust Dashboard → Networks → Tunnels**, buat tunnel baru dan salin **Tunnel Token**-nya.
2. Tambahkan rute **Public Hostname**:
   - **Subdomain / Domain**: misalnya `remote.example.com`
   - **Service Type**: `HTTP`
   - **URL**: `127.0.0.1:8443`
3. Anda bisa menjalankan `cloudflared` sebagai layanan terpisah di OS (jalankan `cfrd-server` dengan default `--tunnel none`), **atau** biarkan `cfrd-server` menjalankan `cloudflared` secara otomatis:
   ```bash
   export CF_TUNNEL_TOKEN="eyJhIjoi..."
   ./cfrd-server-linux-x86_64 \
     --password "PasswordKuat123!" \
     --tunnel named \
     --public-url "https://remote.example.com"
   ```
4. *(Opsional)* Tambahkan lapisan keamanan **Cloudflare Access** dengan **Service Token**, lalu isi `CF-Access-Client-Id` dan `CF-Access-Client-Secret` di menu login Client CFRD.

### Opsi C — Tailscale WireGuard Mesh (Direct P2P atau HTTPS Serve)

1. Pasang dan login [Tailscale](https://tailscale.com/download) di perangkat Server dan Client Anda.
2. Jalankan Server CFRD dalam mode Tailscale:
   ```bash
   # Direct P2P lewat WireGuard (latensi paling rendah, bind khusus ke 100.x.y.z):
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel tailscale

   # Atau dengan TLS otomatis di dalam tailnet via Tailscale Serve (wss://<mesin>.ts.net/ws):
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel tailscale --tailscale-serve
   ```
3. Di aplikasi Client CFRD, pilih jalur **Tailscale (Direct P2P)**, klik **Refresh Peer** (di desktop) untuk memilih perangkat dengan 1 klik, atau ketik langsung alamat `100.x.y.z` / `hostname.ts.net` (juga jalan di Android bersama aplikasi Tailscale VPN!).

---

## Opsi CLI & Variabel Environment Server

| Flag CLI | Variabel Env | Default | Keterangan |
|---|---|---|---|
| `--bind` | `CFRD_BIND` | `127.0.0.1` | Alamat bind WebSocket lokal (biarkan `127.0.0.1` saat memakai Cloudflare Tunnel) |
| `-p, --port` | `CFRD_PORT` | `8443` | Port TCP lokal untuk WebSocket (`/ws`) dan health check (`/health`) |
| `--password` | `CFRD_PASSWORD` | *(acak otomatis)* | Password autentikasi client |
| `--tunnel` | `CFRD_TUNNEL` | `none` | Mode transport: `none`, `quick`, `named`, atau `tailscale` |
| `--tunnel-token` | `CF_TUNNEL_TOKEN` | — | Token Cloudflare Named Tunnel (diteruskan ke `cloudflared` via env `TUNNEL_TOKEN`) |
| `--public-url` | `CFRD_PUBLIC_URL` | — | Domain publik HTTPS/WSS untuk ditampilkan pada banner server |
| `--cloudflared-bin` | `CLOUDFLARED_BIN` | `cloudflared` | Lokasi biner `cloudflared` |
| `--tailscale-bin` | `TAILSCALE_BIN` | `tailscale` | Lokasi CLI `tailscale` (digunakan saat `--tunnel tailscale`) |
| `--tailscale-serve` | `CFRD_TAILSCALE_SERVE` | `false` | Ekspos lewat `tailscale serve` HTTPS/WSS (`wss://<host>.ts.net/ws`) |
| `--backend` | `CFRD_BACKEND` | `auto` | Backend layar: `auto`, `wayland`, `x11`, `windows`, `macos`, `dummy` |
| `--codec` | `CFRD_CODEC` | `h264` | Codec awal: `h264`, `delta-tiles`, `mjpeg` |
| `--quality` | `CFRD_QUALITY` | `68` | Kualitas/bitrate awal (`20`–`95`) |
| `--fps` | `CFRD_FPS` | `60` | Batas FPS maksimal awal (`5`–`60`) |
| `--scale` | `CFRD_SCALE` | `100` | Persentase skala resolusi awal (`25`–`100`) |
| `--file-root` | `CFRD_FILE_ROOT` | `$HOME` | Membatasi akses jelajah & transfer file hanya di dalam folder ini |
| `--disable-file-transfer` | `CFRD_DISABLE_FILE_TRANSFER` | `false` | Menonaktifkan fitur daftar file, unggah, dan unduh sepenuhnya |
| *(hanya env)* | `CFRD_HIDE_PASSWORD_LOG` | `false` | Set ke `1` untuk menyembunyikan password dari log startup |

---

## Menjalankan Client

- **Windows**: Jalankan `cfrd-client-windows-x86_64.exe`, masukkan URL server (contoh: `https://remote.example.com` atau `wss://remote.example.com/ws`) dan password, lalu klik **Hubungkan**.
- **Ubuntu / Linux**:
  ```bash
  chmod +x cfrd-client-linux-x86_64
  ./cfrd-client-linux-x86_64
  ```
- **macOS (Apple Silicon & Intel)**:
  1. Buka `CFRD-macOS-universal.dmg` lalu seret **`CFRD Remote.app`** ke folder **Applications**.
  2. Karena aplikasi ditandatangani *ad-hoc*, jalankan perintah berikut sekali di Terminal jika macOS Gatekeeper memblokir:
     ```bash
     xattr -cr "/Applications/CFRD Remote.app"
     ```
  3. Mendukung layar Retina HiDPI, cubit 2 jari di trackpad untuk zoom, pemetaan otomatis `⌘C/V/X/Z/A` → `Ctrl+...`, sinkronisasi clipboard 2-arah `NSPasteboard`, dan drag-and-drop unggah file.
- **Android (`cfrd-client-android-arm64.apk`)**:
  ```bash
  adb install -r cfrd-client-android-arm64.apk
  ```

---

## Kontrol Touchscreen & Keyboard Tablet Android

### Mesin Gesture Multi-Touch

| Gestur | Aksi |
|---|---|
| **Tap 1 jari** | Klik kiri |
| **Double-tap 1 jari** | Double-click presisi (koordinat dikunci ke tap pertama dalam radius 36 px agar buka ikon/folder akurat) |
| **Double-tap lalu tahan & geser** | Drag tombol kiri (seleksi teks / geser jendela, aktif juga di mode Geser/Pan) |
| **Tahan 1 jari (0,45 detik)** | Klik kanan (disertai indikator cincin animasi melingkar) |
| **Tap 2 jari cepat** | Klik kanan instan di titik tengah kedua jari |
| **Cubit 2 jari (Pinch)** | Zoom halus (`100%`–`500%`) berpusat di titik cubitan |
| **Geser 2 jari** | Geser layar saat sedang zoom, atau scroll halaman remote saat zoom `100%` |
| **Tap 3 jari cepat** | Tampilkan / sembunyikan bilah keyboard Quick-Type |

### Keyboard Fisik Tablet & Keyboard Virtual
- Pelacakan native tombol fisik **Shift**, **Ctrl**, dan **Alt** (kiri & kanan) pada keyboard Bluetooth/USB/dock tablet Android — kombinasi `Shift + /` (`?`), `Shift + 1` (`!`), `Shift + Panah`, `Ctrl+C`, `Ctrl+V`, `Ctrl+X`, `Ctrl+Z`, `Ctrl+A`, dan `Alt+Tab` langsung bekerja.
- Simbol bershift (`? ! @ # $ % ^ & * ( ) _ + { } | : " ~ < >`) bekerja baik dari keyboard fisik maupun keyboard virtual (Gboard / Samsung Keyboard).
- Bilah bawah (*Touch Bar*) menyediakan tombol toggle sticky **`Ctrl`**, **`Shift`**, dan **`Alt`** beserta tombol cepat (`Esc`, `Tab`, `Enter`, `Bksp`, `Super`, panah, dan shortcut umum).

---

## Model Keamanan (Protokol v2)

- **Derivasi Kunci & Autentikasi**: Kunci diturunkan menggunakan **PBKDF2-HMAC-SHA256 (60.000 iterasi)** dengan pemisahan domain; sesi diautentikasi memakai *challenge-response* **HMAC-SHA256** dengan nonce acak 32-byte (password asli tidak pernah dikirim lewat jaringan).
- **Enkripsi Transport**: TLS penuh (`wss://`) melewati Cloudflare Edge / Zero Trust Tunnel, dengan dukungan header opsional **Cloudflare Access Service Token**.
- **Proteksi Brute-Force & DoS**:
  - Rate limiter autentikasi per-IP (5 kali gagal dalam 60 detik memblokir IP selama 60 detik).
  - Batas percobaan buka kunci PAM per-sesi (maksimal 5 kali gagal).
  - Batas koneksi TCP simultan (`32` koneksi) dan batas ukuran frame WebSocket maksimal 16 MiB.
- **Sandboxing Transfer File**: Jelajah folder, unggah, dan unduh dibatasi ketat di dalam `--file-root` (default `$HOME`) dengan kanonikalisasi symlink/proteksi *path traversal*, sanitasi nama file unduhan di sisi client, atau bisa dimatikan total lewat `--disable-file-transfer`.
- **Keamanan Operasional**: Token Named Tunnel dikirim lewat variabel environment `TUNNEL_TOKEN` (tidak muncul di daftar proses `ps`), `restart-server-safe.sh` menerapkan `umask 077` + izin folder log `0700` + `CFRD_HIDE_PASSWORD_LOG=1`, dan kedua APK Android menonaktifkan backup cloud (`android:allowBackup="false"`).

---

## Cara Build dari Source

### Prasyarat
- **Rust** (toolchain stable lewat [rustup.rs](https://rustup.rs))
- **NASM** (disarankan di Linux/macOS x86_64 untuk akselerasi SIMD OpenH264)
- **Build Android**: Android SDK Platform 34, Build-Tools 34, NDK r26, JDK 17+, dan `rustup target add aarch64-linux-android`

### Perintah Build

```bash
# Jalankan seluruh unit & E2E test workspace
cargo test --workspace

# 1. Server & Client Ubuntu
./scripts/build-ubuntu.sh
./scripts/build-client-ubuntu.sh

# 2. Cross-compile Server & Client Windows dari Ubuntu (memakai Zig/MinGW)
./scripts/build-server-windows.sh
./scripts/build-windows.sh

# 3. APK Client & Server Android (arm64-v8a bertanda tangan, tanpa Gradle)
./scripts/build-android.sh
./scripts/build-android-server.sh

# 4. Client (.app/.dmg/.zip) & Server macOS Universal (dijalankan di macOS atau GitHub Actions)
./scripts/build-macos.sh universal
```

Seluruh platform juga di-build dan dipublikasikan otomatis pada setiap push tag `v*` lewat [`.github/workflows/release.yml`](.github/workflows/release.yml).

---

## Struktur Workspace

- [`crates/cfrd-protocol`](crates/cfrd-protocol) — Protokol WebSocket biner, autentikasi Protokol v2 PBKDF2 + HMAC-SHA256, pesan clipboard/file, serta pemetaan keycode lintas-platform.
- [`crates/cfrd-server`](crates/cfrd-server) — Library & biner Server lintas-OS (Ubuntu Wayland/X11, Windows Win32, macOS CoreGraphics, encoder OpenH264/DeltaTiles/MJPEG, PAM lock/unlock, clipboard, file server terisolasi, dan manajer `cloudflared`).
- [`crates/cfrd-client`](crates/cfrd-client) — Library GUI & aplikasi desktop untuk Windows, Ubuntu, dan macOS (`eframe`/`egui`, OpenH264, `zune-jpeg`, mesin gesture multi-touch, sinkronisasi clipboard, manajer file, konfigurasi multi-profil).
- [`crates/cfrd-android`](crates/cfrd-android) — Entrypoint native Android Client (`NativeActivity`, `cdylib`) yang membungkus `cfrd-client` + `egui-winit` terpatch untuk tombol modifier keyboard fisik tablet.
- [`crates/cfrd-android-server`](crates/cfrd-android-server) — Library Rust JNI Android Server (`cdylib`) yang menghubungkan Android `MediaProjection` + `AccessibilityService` ke `cfrd-server`.
- [`android/`](android) — Manifest & ikon launcher untuk APK **CFRD Client** (`com.cfrd.remote`).
- [`android-server/`](android-server) — Manifest, konfigurasi layanan Accessibility, dan sumber Java Android SDK murni untuk APK **CFRD Server** (`com.cfrd.server`).
- [`macos/`](macos) — `Info.plist` & aset ikon untuk paket `CFRD Remote.app` dan `.dmg`.
- [`docs/`](docs) — Panduan Pengguna Lengkap ([Bahasa Indonesia](docs/USER_MANUAL.id.md) / [English](docs/USER_MANUAL.md)) & banner rilis.
- [`scripts/`](scripts) — Skrip build lintas-platform & skrip safe-restart server.

---

## Dukungan / Donasi

Jika **CFRD** bermanfaat untuk pekerjaan atau proyek Anda, Anda dapat mendukung pengembangan selanjutnya melalui:

[![Support on Ko-fi](https://img.shields.io/badge/Support%20on-Ko--fi-FF5E5B?style=for-the-badge&logo=ko-fi&logoColor=white)](https://ko-fi.com/adinainggolan) [![Support via PayPal](https://img.shields.io/badge/Support%20via-PayPal-00457C?style=for-the-badge&logo=paypal&logoColor=white)](https://paypal.me/prp1402)

- **Ko-fi**: https://ko-fi.com/adinainggolan
- **PayPal**: https://paypal.me/prp1402

---

## Lisensi

Dirilis di bawah **Lisensi MIT**.
