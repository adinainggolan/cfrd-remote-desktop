# Panduan Pengguna Lengkap — CFRD v0.6.0

**Bahasa:** [English](USER_MANUAL.md) | **Bahasa Indonesia** | [Kembali ke README](../README.id.md)

Panduan ini membahas instalasi, konfigurasi, cara penggunaan sehari-hari, keamanan, hingga pemecahan masalah (**troubleshooting**) untuk **CFRD (Cloudflare & Tailscale Remote Desktop)** di semua platform: **Ubuntu/Linux, Windows, macOS, dan Android** (Server & Client).

---

## Daftar Isi

1. [Konsep Dasar & Memilih Jalur Koneksi](#1-konsep-dasar--memilih-jalur-koneksi)
2. [Panduan Instalasi & Menjalankan Server](#2-panduan-instalasi--menjalankan-server)
   - [2.1 Server Ubuntu / Linux](#21-server-ubuntu--linux)
   - [2.2 Server Windows](#22-server-windows)
   - [2.3 Server macOS (Apple Silicon & Intel)](#23-server-macos-apple-silicon--intel)
   - [2.4 Server Android (HP / Tablet)](#24-server-android-hp--tablet)
3. [Panduan Setup Cloudflare Tunnel & Tailscale](#3-panduan-setup-cloudflare-tunnel--tailscale)
   - [3.1 Cloudflare Quick Tunnel (Gratis, Instan)](#31-cloudflare-quick-tunnel-gratis-instan)
   - [3.2 Cloudflare Named Tunnel (Domain Permanen)](#32-cloudflare-named-tunnel-domain-permanen)
   - [3.3 Tailscale Direct P2P & Tailscale Serve](#33-tailscale-direct-p2p--tailscale-serve)
4. [Panduan Menggunakan Client](#4-panduan-menggunakan-client)
   - [4.1 Instalasi Client per OS](#41-instalasi-client-per-os)
   - [4.2 Multi-Profil Server & Auto-Reconnect](#42-multi-profil-server--auto-reconnect)
   - [4.3 Memilih Codec Video & Optimasi Kecepatan](#43-memilih-codec-video--optimasi-kecepatan)
   - [4.4 Sinkronisasi Clipboard 2-Arah](#44-sinkronisasi-clipboard-2-arah)
   - [4.5 Transfer File 2-Arah (Upload & Download)](#45-transfer-file-2-arah-upload--download)
   - [4.6 Kontrol Touchscreen & Keyboard Tablet Android](#46-kontrol-touchscreen--keyboard-tablet-android)
5. [Keamanan & Praktik Terbaik](#5-keamanan--praktik-terbaik)
6. [Troubleshooting (Solusi Masalah Umum)](#6-troubleshooting-solusi-masalah-umum)

---

## 1. Konsep Dasar & Memilih Jalur Koneksi

CFRD terdiri dari dua aplikasi terpisah:
- **Server (`cfrd-server` / `CFRD Server` APK)**: dipasang di perangkat **yang ingin dikendalikan**.
- **Client (`cfrd-client` / `CFRD Remote` APK)**: dipasang di perangkat **yang Anda pegang untuk mengendalikan**.

> **Penting:** Mulai versi `v0.4.0` ke atas, CFRD memakai **Protocol v2** (PBKDF2-HMAC-SHA256). Pastikan Server dan Client sama-sama versi **`v0.4.0+` (disarankan `v0.6.0`)**.

### Perbandingan Jalur Koneksi

| Jalur Koneksi | Kebutuhan di Server | Kebutuhan di Client | Kelebihan Utama |
|---|---|---|---|
| **Cloudflare Quick Tunnel** (`--tunnel quick`) | `cloudflared` (otomatis terbawa di Android Server) | Tidak ada | Gratis, tanpa akun Cloudflare, langsung dapat alamat `wss://...trycloudflare.com/ws` |
| **Cloudflare Named Tunnel** (`--tunnel named`) | `cloudflared` + Token Zero Trust | Tidak ada | Alamat domain tetap (`wss://remote.domainanda.com/ws`), bisa ditambah Cloudflare Access |
| **Tailscale Direct P2P** (`--tunnel tailscale`) | Aplikasi / CLI Tailscale | Aplikasi Tailscale | **Latensi terendah** (P2P WireGuard langsung), hanya bisa diakses perangkat dalam tailnet Anda, 1-klik daftar peer |
| **Tailscale Serve** (`--tunnel tailscale --tailscale-serve`) | Tailscale + HTTPS aktif | Aplikasi Tailscale | Menggunakan sertifikat TLS resmi (`wss://nama-pc.tailxxxx.ts.net/ws`) di dalam tailnet |
| **Wi-Fi / LAN Lokal** (`--tunnel none --bind 0.0.0.0`) | Jaringan Wi-Fi/LAN sama | Jaringan Wi-Fi/LAN sama | Tanpa internet, kecepatan penuh jaringan lokal (`ws://192.168.x.x:8443/ws`) |

---

## 2. Panduan Instalasi & Menjalankan Server

Unduh binary versi terbaru (`v0.6.0`) dari halaman [**GitHub Releases**](https://github.com/adinainggolan/cfrd-remote-desktop/releases/latest).

> **Masa Berlaku Sesi & Multisesi (`v0.6.0`):** Di **Server**, Anda dapat mengatur `--session-timeout <menit>` (batas durasi), `--idle-timeout <menit>` (putus otomatis saat idle), dan `--max-sessions <1..64>`. Di **Client**, klik **`+ Sesi`** pada toolbar untuk membuka banyak server sekaligus lewat tab.

> **Mulai Otomatis Saat OS Boot (`v0.5.0`):** Di **Ubuntu, Windows, atau macOS**, jalankan `cfrd-server --password "PasswordKuat123!" --tunnel tailscale --install-autostart` untuk mendaftarkan auto-start saat perangkat menyala (cek dengan `--autostart-status`, hapus dengan `--uninstall-autostart`). Di **Android Server APK**, cukup centang **Start on Boot**.

### 2.1 Server Ubuntu / Linux

1. Beri izin eksekusi:
   ```bash
   chmod +x cfrd-server-linux-x86_64
   ```
2. Jalankan sesuai jalur koneksi yang diinginkan:
   ```bash
   # Opsi A: Cloudflare Quick Tunnel (langsung dapat link publik)
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel quick

   # Opsi B: Tailscale Direct P2P (latensi paling rendah)
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel tailscale

   # Opsi C: External cloudflared systemd service (default port 127.0.0.1:8443)
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!"
   ```
3. **Khusus Ubuntu Wayland**: saat pertama kali dijalankan, akan muncul popup *Screen Sharing & Remote Control* di layar Ubuntu. Klik **Share / Allow**. Token pemulihan (*restore token*) akan otomatis disimpan sehingga restart berikutnya tidak meminta persetujuan ulang.
4. **Remote Lock & Unlock Ubuntu**: jika layar Ubuntu terkunci saat Anda sedang me-remote, Client otomatis menampilkan form **Buka Kunci (Unlock)** — masukkan password login akun Ubuntu Anda untuk membuka layar dan melanjutkan streaming.
5. **Restart Server dengan Aman saat Sedang Di-Remote**:
   Jika Anda sedang meremote PC Ubuntu dan ingin merestart `cfrd-server` tanpa memutus sesi sebelum proses baru hidup:
   ```bash
   ./scripts/restart-server-safe.sh --password "PasswordKuat123!"
   ```
   *(Log otomatis disimpan aman dengan izin `0700` di `~/.local/state/cfrd/server.log` dan password disembunyikan dari log.)*

### 2.2 Server Windows

1. Unduh `cfrd-server-windows-x86_64.exe`.
2. Jika memakai Cloudflare Tunnel, pastikan `cloudflared.exe` terpasang di `PATH` (atau arahkan lewat `--cloudflared-bin "C:\path\cloudflared.exe"`).
3. Buka **PowerShell** dan jalankan:
   ```powershell
   # Cloudflare Quick Tunnel:
   .\cfrd-server-windows-x86_64.exe --password "PasswordKuat123!" --tunnel quick

   # Tailscale Direct P2P:
   .\cfrd-server-windows-x86_64.exe --password "PasswordKuat123!" --tunnel tailscale

   # Cloudflare Named Tunnel:
   $env:CF_TUNNEL_TOKEN = "eyJhIjoi..."
   .\cfrd-server-windows-x86_64.exe --password "PasswordKuat123!" --tunnel named --public-url "https://pc.domainanda.com"
   ```
4. Jika muncul dialog **Windows Defender Firewall** (khusus mode Tailscale/LAN), izinkan akses pada jaringan Private.

### 2.3 Server macOS (Apple Silicon & Intel)

1. Unduh `cfrd-server-macos-universal`.
2. Hapus karantina Gatekeeper (karena tanda tangan *ad-hoc*) dan beri izin eksekusi:
   ```bash
   xattr -cr ./cfrd-server-macos-universal
   chmod +x ./cfrd-server-macos-universal
   ```
3. Jalankan di Terminal:
   ```bash
   ./cfrd-server-macos-universal --password "PasswordKuat123!" --tunnel quick
   # atau:
   ./cfrd-server-macos-universal --password "PasswordKuat123!" --tunnel tailscale
   ```
4. **Berikan 2 Izin Wajib macOS** di **System Settings → Privacy & Security**:
   - **Screen & System Audio Recording**: aktifkan untuk Terminal (atau aplikasi yang menjalankan server).
   - **Accessibility**: aktifkan untuk Terminal agar klik mouse & ketikan keyboard dari client diterima macOS.
   - *(Restart server sekali setelah memberikan izin.)*

### 2.4 Server Android (HP / Tablet)

1. Unduh dan install **`cfrd-server-android-arm64.apk`** (Android 8.0+ / `arm64-v8a`):
   ```bash
   adb install -r cfrd-server-android-arm64.apk
   ```
   *(Atau ketuk file APK langsung dari File Manager HP Anda.)*
2. Buka aplikasi **CFRD Server** di HP.
3. **Aktifkan Layanan Aksesibilitas (Wajib agar bisa diklik & diketik dari jarak jauh)**:
   - Ketuk tombol **Aktifkan Kontrol Sentuh (Accessibility)**.
   - Masuk ke **Aplikasi terinstal (*Installed apps*) → CFRD Remote Control → ON**.
   - **Solusi untuk Android 13 / 14 / 15 jika tombol abu-abu (*Restricted setting*)**:
     1. Buka **Pengaturan HP → Aplikasi → CFRD Server**.
     2. Ketuk ikon **⋮ (titik tiga)** di pojok kanan atas → pilih **Izinkan setelan terbatas (*Allow restricted settings*)**.
     3. Kembali ke **Pengaturan Accessibility** lalu aktifkan **CFRD Remote Control**.
4. **Atur Baterai (Disarankan)**:
   - Buka **Info Aplikasi CFRD Server → Baterai → Tidak dibatasi (*Unrestricted*)** agar Android tidak mematikan server saat layar berpindah ke aplikasi lain.
5. **Konfigurasi & Mulai**:
   - Atur **Password** (atau pakai password acak bawaan).
   - Pilih **Mode Koneksi**:
     - *Cloudflare Quick Tunnel* (`wss://...trycloudflare.com/ws`)
     - *Cloudflare Named Tunnel (Token)*
     - *Tailscale Direct P2P (WireGuard VPN)* — nyalakan aplikasi Tailscale di HP lebih dulu, IP `100.x.y.z` otomatis terdeteksi!
     - *Wi-Fi / LAN Lokal Saja* (`ws://192.168.x.x:8443/ws`)
   - Ketuk **Mulai Server** → pada dialog izin rekam layar Android, pilih **Seluruh layar (*Entire screen*)** → **Mulai sekarang**.
6. Salin **URL** dan **Password** yang tampil, lalu masukkan di aplikasi Client!

**Pemetaan Kontrol dari Client (PC/Laptop) ke HP Android Server:**
- **Klik Kiri / Tahan / Geser** → Sentuh (*Tap*), tahan (*Long-press*), & geser (*Swipe/Drag*)
- **Scroll Mouse** → Geser halaman atas/bawah/samping
- **Klik Kanan** atau **`Esc`** → Tombol **Back** Android
- **Klik Tengah** atau **`Super` / `Home`** → Tombol **Home** Android
- **Tombol Back Mouse** atau **`Alt+Tab`** → **Recents** (Daftar Aplikasi)
- **Ketik Keyboard / `Backspace` / `Enter` / `Ctrl+A/C/V/X`** → Langsung masuk ke kolom teks Android yang fokus

---

## 3. Panduan Setup Cloudflare Tunnel & Tailscale

### 3.1 Cloudflare Quick Tunnel (Gratis, Instan)

1. Pasang `cloudflared` di perangkat Server (desktop): https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/ *(Android Server sudah memiliki `cloudflared` bawaan)*.
2. Jalankan server dengan `--tunnel quick`.
3. Salin alamat `Client URL : wss://<acak>.trycloudflare.com/ws` yang tampil di terminal.

### 3.2 Cloudflare Named Tunnel (Domain Permanen)

1. Login ke **Cloudflare Zero Trust Dashboard** (https://one.dash.cloudflare.com).
2. Buka **Networks → Tunnels → Create a tunnel → Cloudflared**.
3. Beri nama tunnel (misal `remote-pc`), lalu salin **Tunnel Token** (`eyJhIjoi...`).
4. Pada tab **Public Hostname**, tambahkan rute:
   - **Subdomain & Domain**: contoh `remote.domainanda.com`
   - **Service Type**: `HTTP`
   - **URL**: `127.0.0.1:8443`
   - Klik **Save hostname**.
5. Jalankan `cfrd-server`:
   ```bash
   export CF_TUNNEL_TOKEN="eyJhIjoi..."
   ./cfrd-server-linux-x86_64 \
     --password "PasswordKuat123!" \
     --tunnel named \
     --public-url "https://remote.domainanda.com"
   ```
   *(Atau jika `cloudflared` sudah berjalan sebagai service OS, cukup jalankan `cfrd-server` tanpa `--tunnel`.)*
6. *(Opsional)* Untuk keamanan ganda, buat **Cloudflare Access Application** + **Service Token** di dashboard Cloudflare, lalu centang **Gunakan Cloudflare Access Service Token** di Client dan isi `CF-Access-Client-Id` & `CF-Access-Client-Secret`.

### 3.3 Tailscale Direct P2P & Tailscale Serve

1. Pasang dan login akun Tailscale yang sama di **Server** dan **Client** (https://tailscale.com/download).
2. **Mode Direct P2P WireGuard (Paling Cepat & Direkomendasikan)**:
   ```bash
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel tailscale
   ```
   Server otomatis mendeteksi IP `100.x.y.z` dan **hanya mendengarkan di interface Tailscale tersebut** (aman dari jaringan Wi-Fi/LAN luar).
3. **Mode Tailscale Serve HTTPS/WSS (Opsional)**:
   Pastikan **MagicDNS** dan **HTTPS Certificates** aktif di Tailscale Admin Console → **DNS**, lalu jalankan:
   ```bash
   ./cfrd-server-linux-x86_64 --password "PasswordKuat123!" --tunnel tailscale --tailscale-serve
   ```
   Client dapat terhubung lewat `wss://<nama-mesin>.<tailnet>.ts.net/ws`.

---

## 4. Panduan Menggunakan Client

### 4.1 Instalasi Client per OS

- **Windows**: Jalankan langsung `cfrd-client-windows-x86_64.exe` (portable, tanpa installer).
- **Ubuntu / Linux**:
  ```bash
  chmod +x cfrd-client-linux-x86_64
  ./cfrd-client-linux-x86_64
  ```
- **macOS (Apple Silicon M1–M4 & Intel)**:
  1. Buka `CFRD-macOS-universal.dmg`, seret **`CFRD Remote.app`** ke folder **Applications**.
  2. Jalankan sekali di Terminal untuk melewati Gatekeeper *ad-hoc*:
     ```bash
     xattr -cr "/Applications/CFRD Remote.app"
     ```
  3. Pintasan `⌘C`, `⌘V`, `⌘X`, `⌘Z`, `⌘A` otomatis diterjemahkan menjadi `Ctrl+...` pada server Linux/Windows, dan cubit 2 jari di trackpad berfungsi untuk zoom.
- **Android (`cfrd-client-android-arm64.apk`)**:
  Install APK langsung di HP/Tablet Android (Android 8.0+ / `arm64-v8a`).

### 4.2 Multi-Profil Server & Auto-Reconnect

1. Pilih jalur koneksi: **Cloudflare Tunnel (WSS)** atau **Tailscale (Direct P2P)**.
   - Pada mode **Tailscale** di desktop, klik **Refresh Peer** untuk melihat semua perangkat dalam tailnet Anda. **1 klik** pada nama perangkat langsung mengisi URL dan nama profil!
   - Anda juga bisa mengetik singkat `100.88.12.34` (otomatis menjadi `ws://100.88.12.34:8443/ws`) atau `nama-pc.tailxxxx.ts.net`.
2. Isi nama profil (misal `PC Kantor` atau `HP Android`) lalu klik **Simpan Profil**.
3. Centang **Auto-Reconnect otomatis** agar Client menyambung kembali otomatis jika jaringan terputus sementara.

### 4.3 Memilih Codec Video & Optimasi Kecepatan

Anda bisa mengganti codec dan kualitas secara langsung dari toolbar atas (atau menu **Menu** di Android) **tanpa memutus sesi**:
- **H.264 Video (Paling Lancar)** *(default)*: terbaik untuk internet seluler, Cloudflare Tunnel, video, dan scrolling mulus (~1–4 Mbps).
- **Delta Tiles (Teks Tajam)**: hanya mengirim kotak 128×128 piksel yang berubah — teks sangat tajam untuk coding, Excel, dan dokumen.
- **MJPEG**: mode kompatibilitas klasik.
- **Preset cepat**:
  - *Mode Lancar* (H.264 / Q50 / 75% skala) → untuk koneksi lambat / tethering
  - *Mode Seimbang* (H.264 / Q68 / 100%) → pemakaian normal
  - *Mode Teks Tajam* (Delta Tiles / Q80 / 100%) → membaca/menulis teks detail

### 4.4 Sinkronisasi Clipboard 2-Arah

- **Desktop (Windows / Ubuntu / macOS)**: sinkronisasi berjalan otomatis (bisa dimatikan/diaktifkan di pengaturan). Cukup `Ctrl+C` di satu sisi dan `Ctrl+V` di sisi lain.
- **Panel Clipboard Manual (Desktop & Android)**: buka tombol **Clipboard** (atau **Menu → Clipboard** di Android) untuk menyalin teks dari server atau menempel teks lalu mengirim langsung dengan **Kirim & Paste (Ctrl+V)**.

### 4.5 Transfer File 2-Arah (Upload & Download)

1. Klik tombol **File** di toolbar atas (atau **Menu → Transfer File** di Android).
2. **Unduh file dari Server**: buka tab **Remote**, jelajahi folder, lalu klik **Unduh** di samping file. File tersimpan ke folder `Downloads` lokal.
3. **Unggah file ke Server**:
   - **Cara cepat (Desktop)**: cukup seret & lepas (*Drag & Drop*) file dari PC Anda langsung ke jendela CFRD!
   - **Cara manual (Desktop & Android)**: buka tab **Unggah Lokal**, pilih file, lalu klik **Unggah**.

### 4.6 Kontrol Touchscreen & Keyboard Tablet Android

**Gestur Layar Sentuh (Android Client):**

| Gestur | Fungsi |
|---|---|
| **Tap 1 jari** | Klik kiri |
| **Double-tap cepat** | Double-click presisi (koordinat dikunci ke tap pertama dalam radius 36 px) |
| **Double-tap lalu tahan & geser** | Drag tombol kiri (blok teks / geser jendela) |
| **Tahan 1 jari (0,45 detik)** | Klik kanan (dengan animasi cincin melingkar) |
| **Tap 2 jari cepat** | Klik kanan instan |
| **Cubit 2 jari (Pinch)** | Zoom layar `100%`–`500%` |
| **Geser 2 jari** | Geser viewport saat sedang zoom, atau scroll halaman saat zoom `100%` |
| **Tap 3 jari cepat** | Tampilkan / sembunyikan bilah ketik (**Ketik**) |

**Keyboard Fisik Tablet & Touch Bar:**
- Keyboard fisik/Bluetooth/dock tablet Android mendukung penuh tombol **Shift**, **Ctrl**, dan **Alt** (kiri & kanan): `Shift + /` (`?`), `Shift + 1` (`!`), `Shift + Panah`, `Ctrl+C`, `Ctrl+V`, `Ctrl+A`, `Ctrl+Z`, `Alt+Tab`.
- Bilah bawah (*Touch Bar*) menyediakan tombol **sticky `Ctrl`**, **`Shift`**, **`Alt`**, tombol **`2xKlik`**, panah, `Esc`, `Tab`, `Super`, dan shortcut cepat lainnya.

---

## 5. Keamanan & Praktik Terbaik

1. **Gunakan Password Kuat**: minimal 12 karakter kombinasi huruf, angka, dan simbol (atau biarkan server membuat password acak otomatis).
2. **Batasi Akses Folder File**:
   - Batasi hanya ke folder tertentu: `--file-root /path/folder_aman` (`CFRD_FILE_ROOT`)
   - Atau matikan total fitur transfer file: `--disable-file-transfer` (`CFRD_DISABLE_FILE_TRANSFER=true`)
3. **Sembunyikan Password dari Log**: jalankan dengan `CFRD_HIDE_PASSWORD_LOG=1` jika output terminal dicatat ke file log.
4. **Gunakan Environment untuk Token Tunnel**: gunakan `export CF_TUNNEL_TOKEN=...` daripada menaruh token di argumen baris perintah (CFRD juga meneruskannya ke `cloudflared` lewat env `TUNNEL_TOKEN`).
5. **Proteksi Brute-Force Otomatis**: Server memblokir sementara IP yang gagal login 5 kali dalam 60 detik, membatasi 5 kali percobaan unlock PAM per sesi, dan membatasi maksimal 32 koneksi simultan.

---

## 6. Troubleshooting (Solusi Masalah Umum)

| Masalah / Pesan Error | Penyebab | Solusi |
|---|---|---|
| **`error code: 502`** saat akses domain Cloudflare | `cfrd-server` belum jalan atau port di Zero Trust salah | Pastikan `cfrd-server` aktif di port `8443` dan Public Hostname di Cloudflare mengarah ke `HTTP` → `127.0.0.1:8443`. |
| **`Protocol version mismatch (server=2, client=1)`** | Versi Server & Client tidak sama (`v0.3.x` vs `v0.4.x`/`v0.5.x`) | Perbarui **Server dan Client** ke versi yang sama (`v0.5.0`). |
| **Layar patah-patah / lambat** | Bandwidth internet terbatas atau codec MJPEG aktif | Ganti codec ke **H.264 Video** dan pilih preset **Mode Lancar (Q50 / 75%)**, atau gunakan **Tailscale Direct P2P**. |
| **Android 13/14/15: tombol Accessibility CFRD Server abu-abu** | Proteksi sideload Android (*Restricted Settings*) | Buka **Info Aplikasi CFRD Server → menu ⋮ kanan atas → Izinkan setelan terbatas**, lalu aktifkan kembali **CFRD Remote Control**. |
| **Android Server berhenti setelah beberapa menit di background** | Penghemat baterai Android mematikan service | Buka **Info Aplikasi CFRD Server → Baterai → Tidak dibatasi (*Unrestricted*)**. |
| **macOS: *"CFRD Remote is damaged / cannot be opened"*** | Karantina Gatekeeper untuk aplikasi *ad-hoc signed* | Jalankan `xattr -cr "/Applications/CFRD Remote.app"` (atau `xattr -cr ./cfrd-server-macos-universal`) di Terminal. |
| **Ubuntu Wayland gagal inisialisasi / layar hitam** | Portal desktop belum disetujui atau dijalankan dari SSH tanpa sesi grafis | Jalankan dari terminal di dalam sesi desktop Ubuntu (bukan SSH kosong) dan klik **Share** pada popup portal. |
| **Tailscale peer tidak muncul di Client** | Tailscale belum login atau CLI belum terpasang | Jalankan `tailscale up` pada perangkat, lalu klik **Refresh Peer** (di Android, ketik IP `100.x.y.z` secara manual). |
| **Tombol `Shift` / `Ctrl` / `?` tidak berfungsi di Tablet Android** | Menggunakan APK Client lama (`<= v0.3.0`) | Install ulang `cfrd-client-android-arm64.apk` versi **`v0.5.0`**. |
| **Toolbar tersembunyi saat sesi remote** | HUD disembunyikan lewat `▲` / `Ctrl+Shift+H` | Tekan **`Ctrl+Shift+H`** (desktop), atau **geser dari tepi atas / tap pegangan atas / tap 4 jari** (Android). |
| **Menemukan bug?** | Ingin melapor ke developer | Klik **Laporkan Bug** di layar Login, Menu sesi, About Developer, atau bagian bawah Android Server untuk langsung mengirim **GitHub Issue** terisi otomatis. |
