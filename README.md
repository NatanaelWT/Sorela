# Sorela 0.33.0

*Sela tenang untuk fokus, jendela, suara, dan jaringan.*

Aplikasi produktivitas lokal untuk Windows x64 (sebelumnya **RuangKerja**), ditulis dalam Rust dengan antarmuka Slint dan SQLite.

## Mulai

Pasang ke `%LOCALAPPDATA%\Programs\Sorela\Sorela.exe` dan buat shortcut Start Menu dengan `.\install-shortcut.ps1`, atau buka `Sorela.exe` langsung dari folder proyek. Aplikasi desktop ini tidak memerlukan Apache, MySQL, atau browser.

- Di **Ringkasan**, tulis agenda cepat lalu tekan Enter, lihat catatan yang disematkan, pengingat aktif, dan **Waktu Kerja Harian** (stopwatch kumulatif `JJ:MM:DD` yang otomatis tersimpan & terjeda saat dibuka ulang, **Atur** untuk target harian bawaan **8 jam** / `Tanpa` / `4j–16j`, koreksi **`−15m` / `+15m`**, reset dengan konfirmasi, *Awake*, suara latar *Hujan*/*Brown*/*Angin*, serta grafik riwayat 7 hari). Sorela otomatis terbuka layar penuh (*maximized*) saat dijalankan.
- Di **Agenda**, tugas, catatan, dan pengingat digabung dalam satu daftar dengan filter **Semua**, **Perlu**, **Jadwal**, **Disematkan**, dan **Selesai**. Satu editor mendukung mode **Bisa dicentang**, **Pengingat** (Sekali/Harian/Hari kerja/Mingguan), **Sematkan**, pratinjau Markdown (`# Judul`, daftar, checklist `- [ ]` / `- [x]`), tenggat, label, **Salin**, dan **Ekspor `.md`**.
- Di **Ruang Kerja** (gabungan **Peluncur** dan **Jendela**), susun aplikasi ke bidang tata letak per monitor (**Penuh**, **Dua kolom**, **Dua baris**, **Tiga kolom**, **Utama kiri**, **Empat bidang**, **Utama tengah**) dengan **drag-and-drop** dari rak aplikasi ke bidang, **tukar posisi antar bidang**, **geser garis pemisah (*splitter*)** pada pola berbobot, dropdown **Profil Google Chrome**, **Tangkap jendela terbuka**, serta tombol **Luncurkan** untuk membuka seluruh aplikasi lintas monitor sekaligus ke koordinat masing-masing. Tab **Pintasan** menyimpan daftar pintasan lama dan tab **Sematan & Zona** mengelola Always on Top (`Win + T`), preset tata letak, dan pintasan `Ctrl + Alt + 1–4`.
- Di **Pengaturan**, tersedia sakelar **Mulai bersama Windows**, **Tema** (*Terang*, *Gelap*, atau *Otomatis sore 17:30–05:30*), **Jam tenang**, **Sorela Island** (bilah atas penuh `28 px` di Monitor 1 dengan timer kerja, hingga 3 ruang kerja cepat, telemetri `CPU`/`RAM`/`DSK`/`NET`/`GPU`, media SMTC/slot kontekstual pintar, dan shortcut **`Alt + Q`** untuk Chat AI Cepat), **Pembaruan (GitHub Releases)** dengan pengecekan otomatis dan verifikasi SHA-256 sebelum memasang, fitur latar belakang, serta **Keluar dari aplikasi**.

- Di **Ruang Disk** (gaya WizTree, tanpa UAC/Admin), pindai drive (`C:\`, `D:\`, dll.) atau folder pilihan secara paralel memakai Win32 `FindFirstFileExW`. Tersedia tab **Pohon & Peta** (tabel folder + *squarified treemap* berwarna per kategori file dengan hover tooltip & klik ganda untuk *zoom*), **File Terbesar** (500 file terbesar dengan filter ekstensi), **Tipe File** (ringkasan per ekstensi — klik untuk memfilter), **Ekspor CSV**, buka di Explorer, salin path, dan hapus aman ke **Recycle Bin** dengan konfirmasi.
- **Alat Desktop → Jaringan** dirapikan menjadi **4 tab jelas** (**Beranda**, **Perangkat**, **Aktivitas**, **Arsip & Paket**) tanpa menghilangkan detail teknis. **Beranda** menyajikan laju unduh/unggah *real-time*, status Hotspot Windows, perangkat aktif, situs teratas, dan bilah **Lihat rincian teknis** (distribusi protokol klik-untuk-filter + kuota arsip). **Perangkat** menyatukan kendali Hotspot dengan kartu **Laptop (Perangkat ini)** serta daftar klien dengan izin per sambungan. **Aktivitas** menggabungkan **Situs & Domain** dan **Koneksi Langsung** lengkap dengan filter lanjutan dan panel detail samping. **Arsip & Paket** menyatukan **Sesi Rekaman** (mode **Pilih** untuk ekspor `.pcapng` terarah dan menu **⋯** per sesi) dengan **Inspektor Paket (Lanjutan)** 3-tab (**Ringkasan** bahasa sederhana, **Lapisan L2–L7**, dan **HEX (Mentah)**). Semua paket dan riwayat disimpan lokal **tanpa batas kedaluwarsa waktu** hingga dihapus manual atau kuota paket bersama **10 GB** penuh.
- **Sorela Network Service** menggunakan protokol **4** sejak Sorela `0.32.0`. Skema arsip v2 mendukung indeks protokol/L7 dan paginasi kursor. Perekaman hotspot memakai Npcap bila tersedia untuk mempertahankan frame Ethernet II, MAC, dan ARP, dengan Packet Monitor sebagai cadangan. Windows memulai layanan secara otomatis setelah boot. `install-shortcut.ps1`, pembaruan aplikasi, dan tindakan layanan di halaman Jaringan meminta UAC jika perlu memasang, memperbarui, atau mengaktifkan layanan. Membuka Sorela dan menyambung kembali ke layanan berjalan tanpa UAC. Izin perekaman HP dikonfirmasi di Sorela untuk setiap sambungan hotspot.
- **Deteksi hotspot** menggabungkan daftar klien Windows, bukti sambungan WLAN dan tabel tetangga adaptor Wi-Fi Direct. Jika ubin Windows menunjukkan 0/8, Sorela masih dapat menampilkan perangkat yang terdeteksi di adaptor hotspot. Status izin dan status perekam ditampilkan terpisah.
- **Packet Analyzer** menampilkan tabel gaya Wireshark dengan *infinite scroll* / paginasi kursor (`50` baris awal, memuat otomatis saat digulir atau lewat tombol **Muat lebih banyak**), filter multi-protokol (`HTTP`, `HTTPS`, `TLS`, `QUIC`, `DNS`, `mDNS`, `DHCP`, `ARP`, `ICMP`, `ICMPv6`, `SSDP`, `NTP`, `SSH`, `FTP`, `SMTP`, `IMAP`, `POP3`, `WebSocket`, `SMB`, `RDP`, `STUN`, `TCP`, `UDP`, `Lainnya`), inspektor lapisan L2–L7 yang bisa dilipat/dibuka + dump HEX/ASCII, jendela **Detail Penuh** (hingga `64 KB`), dan ekspor `.pcapng` terarah (mendukung campuran `LINKTYPE_RAW` & `LINKTYPE_ETHERNET`). Header HTTP polos sensitif (`Cookie`, `Set-Cookie`, `Authorization`, `Proxy-Authorization`) disembunyikan di tampilan terstruktur dan tetap aman dari AI eksternal. [Laporan pengujian jaringan](docs/jaringan-sorela/LAPORAN-IMPLEMENTASI.md) menjelaskan dukungan yang sudah diuji dan batasnya.

## Jendela

Versi 0.2.0 menambahkan dua fungsi Windows di menu **Jendela**. Jalankan `Sorela.exe --jendela` untuk membuka halaman ini langsung ketika aplikasi belum berjalan. Pengaturan ini disimpan di bagian `[windows]` dalam `pengaturan.toml`.

| Tindakan | Cara menggunakan |
|---|---|
| Sematkan atau lepas jendela aktif | Tekan **Win + T**. |
| Kelola / lepas sematan satu per satu | Klik **Kelola** pada kartu Always on Top untuk melihat daftar jendela yang sedang disematkan dan melepasnya satu per satu, atau **Lepas semua**. |
| Tata jendela dengan mouse | Tahan **Shift**, seret bilah judul jendela aplikasi lain, lalu lepaskan tombol mouse di zona yang disorot sebelum melepas Shift. Pilih **Ctrl + seret** jika diinginkan. |
| Tata jendela dengan keyboard | Tekan **Ctrl + Alt + 1** hingga **4** memakai angka baris atas sesuai nomor zona. |
| Kembali ke posisi awal | Tekan **Ctrl + Alt + 0** saat jendela yang bersangkutan aktif. Posisi sebelum pemindahan pertama disimpan sampai dipulihkan, jendela ditutup, atau Sorela keluar. |

Pilih satu dari enam pola. Pola awal **Utama di kiri** membagi 60% lebar untuk jendela kiri dan menempatkan dua jendela di kanan. Pola lain mencakup dua kolom, dua baris, tiga kolom, empat bidang, serta satu bidang utama di tengah. Atur jarak 0–32 piksel dan lebar bidang utama 30–70% pada kedua pola berbobot, lalu klik **+ Simpan** di baris **Preset** (maks. 8 preset favorit) untuk menyimpan & mengganti kombinasi cepat. Tombol angka bekerja pada monitor jendela aktif. Seret memakai monitor tempat kursor berada. Semua monitor memakai pola yang sama. Zona dihitung dari area kerja monitor agar tidak menutupi taskbar.

Always on Top hanya memakai pintasan **Win + T**. Jika `Win + T` sedang dipakai Windows Explorer (fokus taskbar) atau aplikasi lain, kartu menampilkan peringatan. Sematan yang dibuat Sorela dilepas ketika fitur dimatikan atau aplikasi keluar normal. Jendela dengan hak administrator atau batas ukuran minimum dapat menolak pengubahan posisi atau ukuran.

Fitur ini menyediakan tata letak siap pakai. Tidak ada editor zona bebas atau impor otomatis konfigurasi PowerToys. Jika ingin kembali menggunakan PowerToys, matikan kedua sakelar di halaman Jendela lalu aktifkan kembali Always on Top dan FancyZones di PowerToys Settings.

## Audio (Router Speaker)

Versi 0.3.0 menambahkan menu **Audio** untuk menggantikan routing sederhana VoiceMeeter: **1 sumber suara** (output/playback Windows) dialirkan ke **beberapa output sekaligus** (speaker kabel, Bluetooth, HDMI, USB) tanpa driver virtual dan tanpa menyentuh mikrofon. Jalankan `Sorela.exe --audio` untuk membuka halaman ini langsung saat aplikasi belum berjalan. Pengaturan disimpan di bagian `[audio]` dalam `pengaturan.toml` (nonaktif saat pertama dijalankan).

- Pilih **Sumber suara**: defaultnya mengikuti output playback default Windows secara otomatis, atau pilih satu perangkat playback tertentu.
- Centang perangkat pada **Output tujuan** untuk mulai menyalurkan audio ke perangkat tersebut, lengkap dengan pengatur volume 0–100%, **delay kompensasi (0–300 ms)**, tombol **Uji** bunyi per speaker, tombol bisukan/bisukan semua, dan **Grup** preset output (maks. 8). Baris sumber aktif juga memiliki pengatur volume dan bisukan. Tab **Volume app** menampilkan pengatur volume per-aplikasi (beserta ikon aplikasi) pada output default Windows. Perangkat yang menjadi sumber aktif otomatis dilewati agar tidak terjadi gema/duplikasi.
- **Mikrofon tidak disentuh** dan tetap memakai perangkat default Windows.
- *Catatan*: aliran diambil melalui **WASAPI Loopback**, sehingga speaker sumber tetap berbunyi langsung dari Windows; jika speaker sumber dibisukan di Windows Volume Mixer, aliran ke output lain juga ikut senyap. Perangkat Bluetooth biasanya memiliki jeda bawaan lebih tinggi dibanding speaker kabel.

## Penyimpanan

Buka Sorela kembali lewat ikon tray, Dynamic Island, atau jalankan EXE lagi. Secara bawaan, tombol X menyembunyikan jendela agar timer dan pengingat tetap berjalan. Klik kanan ikon tray untuk keluar. Sorela tidak diatur untuk mulai otomatis bersama Windows.

Folder `%LOCALAPPDATA%\Sorela` berisi `sorela.sqlite3` dan `pengaturan.toml` (saat pertama dijalankan, data lama di `%LOCALAPPDATA%\RuangKerja` disalin otomatis tanpa menghapus folder lama). Data ini tidak dienkripsi oleh aplikasi. Untuk membuat cadangan, keluar dari aplikasi terlebih dahulu lalu salin folder tersebut. Folder proyek memiliki aturan `.htaccess` yang menolak akses web jika Apache mengizinkan aturan tersebut. Hindari menyimpan data pribadi di dalam direktori web.

## Pengembangan

Gunakan Rust stable MSVC x64, MSVC Build Tools, dan Windows 11 SDK. VS Code dapat membuka direktori ini sebagai folder proyek dengan ekstensi rust-analyzer dan Slint. Buka ulang editor atau PowerShell lama jika Cargo belum terdeteksi.

Dari PowerShell di folder proyek, tutup Sorela melalui menu Keluar sebelum mengganti EXE. Jalankan perintah berikut.

```powershell
.\build-release.ps1
```

Skrip menaruh hasil kompilasi sementara di `%LOCALAPPDATA%\SorelaBuild\target` dan menyalin EXE rilis ke folder proyek. Jika memakai Cargo langsung, gunakan langkah berikut untuk memanfaatkan cache yang sama.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'SorelaBuild\target'
cargo fmt --check
cargo test --release --locked
cargo run --release --locked
```

Untuk pengujian visual, tutup dulu aplikasi utama. Fitur `ui-test` membuat database uji terpisah dan menyimpan gambar dari semua halaman. Jalankan dari PowerShell dengan direktori keluaran yang terpisah.

```powershell
$env:RK_SHOTS = Join-Path $env:TEMP 'Sorela-UI'
New-Item -ItemType Directory -Path $env:RK_SHOTS -Force | Out-Null
cargo run --release --locked --features ui-test
```

- `build-release.ps1` membangun `Sorela.exe` dan membuat `Sorela.exe.sha256` (lampirkan keduanya pada setiap GitHub Release).
- `install-shortcut.ps1` menyalin `Sorela.exe` ke `%LOCALAPPDATA%\Programs\Sorela\Sorela.exe`, membuat shortcut `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Sorela.lnk`, dan memperbarui kunci autostart bila sebelumnya sudah diaktifkan.

## Susunan kode

| Lokasi | Isi |
|---|---|
| `src/main.rs` | Alur aplikasi, pemuatan data, dan callback antarmuka |
| `src/store.rs` | Skema SQLite, pengaturan, validasi, dan pengujian data |
| `src/focus.rs` | Timer fokus dan istirahat |
| `src/ambient.rs` | Generator suara latar sintetis (Hujan, Brown, Angin) |
| `src/native.rs` | Tray, pintasan, notifikasi, ekstraksi ikon, dan peluncur Windows |
| `src/layout.rs` | Perhitungan area enam tata letak dan validasi pengaturan |
| `src/windows.rs` | Sematan, pemulihan posisi, penanganan seret, dan pratinjau zona Win32 |
| `src/audio.rs` | Router audio WASAPI loopback (1 sumber playback ke banyak output) & mixer per aplikasi |
| `src/updater.rs` | Pemeriksa & pemasang pembaruan GitHub Releases dengan verifikasi SHA-256 |
| `src/ui_test.rs` | Skenario uji antarmuka dengan data sementara |
| `ui/app.slint` | Tata letak layar, masthead, dan dialog |
| `ui/zones.slint` | Pilihan tata letak dan pintasan |
| `ui/audio.slint` | Halaman pengaturan Audio, sumber aktif, dan volume per aplikasi |
| `ui/parts.slint` | Tombol, input, baris, dan komponen yang dipakai ulang |
| `ui/icons/` | Ikon antarmuka SVG |

## Hasil pemeriksaan rilis 0.2.0

Sembilan tes otomatis lulus pada Windows x64 dengan Rust 1.101.0. Tes mencakup koordinat monitor negatif, enam pola, semat dan lepas sematan, pemindahan jendela Win32, dan pemulihan posisi. Pengujian antarmuka dengan profil terpisah memeriksa sepuluh halaman dan penyimpanan pengaturan zona. Pemindahan ke zona 1 serta pemulihan melalui keyboard berhasil diuji pada aplikasi rilis. Seret dengan tombol Shift dan kombinasi dengan tombol Windows belum diuji secara fisik.
