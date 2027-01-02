# Integrasi WhatsApp

## Pemakaian

1. Buka **WhatsApp** di sidebar Sorela. WebView2 membuka situs resmi untuk menautkan perangkat dengan QR.
2. Gunakan **Notifikasi → Izinkan** pada bilah Sorela bila izin situs belum diberikan. Aktifkan juga notifikasi desktop di pengaturan WhatsApp Web jika tersedia. Perubahan izin memuat ulang halaman.
3. Pesan yang menghasilkan notifikasi situs masuk ke Island ketika Island tersedia. Klik kartu untuk membuka WhatsApp dan chat terkait. Jika tujuan klik sudah tidak berlaku, pilih chat dari halaman WhatsApp.
4. Atur **Pengaturan → WhatsApp → Pratinjau di Island**: Lengkap, Nama, atau Privat. Mode Lengkap menjadi bawaan. Jam tenang, layar terkunci, layar penuh sesuai pengaturan Island, dan Island yang dimatikan membatasi tampilan kartu.
5. **Pengaturan → WhatsApp → Penggunaan memori** menyediakan mode Adaptif dan Normal. Pilih Normal bila notifikasi terlambat saat WhatsApp tersembunyi. Setelah pertama membuka WhatsApp, Sorela mencoba memulihkan profil saat dijalankan. Menutup ke tray mempertahankan sesi; keluar penuh menutup WebView2. **Lupakan profil** menghapus profil lokal dan memerlukan penautan ulang. Untuk mencabut tautan dari akun, gunakan menu Perangkat tertaut di HP.

## Tampilan dan navigasi

- WhatsApp dibuka di ruang kerja Sorela dengan sidebar, judul, dan bilah tindakan Sorela. Bilah menyediakan Kembali, Maju, Muat ulang, Notifikasi, Pengaturan, dan Lupakan profil.
- Warna latar WebView dan preferensi skema warna WebView2 mengikuti tema Sorela. WhatsApp mengatur tampilan bagian dalam situsnya sendiri; bila tema situs dipilih secara manual, pengaturan itu dapat mengesampingkan preferensi WebView. Pilih tema sistem di pengaturan tampilan WhatsApp jika tersedia.
- Sorela tidak menyuntikkan CSS atau membaca struktur percakapan. Perubahan desain WhatsApp dikelola oleh situs resmi.

## Batas dan privasi

- Satu profil lokal per pengguna Windows, di `%LOCALAPPDATA%\Sorela\WhatsApp\WebView2`. WebView2 Runtime Evergreen diperlukan.
- Status navigasi tidak membuktikan akun sudah login. Halaman resmi menentukan status penautan.
- Sorela menerima notifikasi nonpersisten yang diberikan WebView2. Microsoft menyatakan Web Push tidak tersedia di WebView2. WhatsApp menentukan kapan notifikasi dibuat; notifikasi dapat dibatasi oleh pengaturan situs, chat yang dibisukan, fokus, jaringan, atau perubahan situs.
- Isi kartu disimpan sementara di memori. Sorela tidak membaca riwayat chat, menyimpan isi kartu ke SQLite, atau memberikan akses chat kepada AI. Input di halaman WhatsApp dikecualikan dari Ketikan sebelum entri dibuat.
- Antrean menerima hingga 64 kartu menunggu, menampilkan satu kartu selama 4 detik, dan membuang kartu yang menunggu lebih dari 5 menit. Pengingat mendapat giliran lebih dahulu. Kelebihan kapasitas dihitung tanpa menyimpan isi.
- Target memori WebView2 diturunkan saat halaman tidak terlihat. Target ini adalah petunjuk kepada runtime, bukan batas RAM. Hasil bergantung pada runtime dan beban situs.

## Struktur

| Berkas | Peran |
| --- | --- |
| `src/whatsapp.rs` | Host COM pada thread UI, navigasi, izin, siklus hidup notifikasi, dan target memori. |
| `src/whatsapp_ui.rs` | Siklus hidup profil, posisi native berdasarkan DPI, pemulihan, dan integrasi Slint. |
| `src/whatsapp_queue.rs` | Antrean, umur kartu, pratinjau, dan pengujian murni. |
| `ui/whatsapp.slint`, `ui/app.slint` | Halaman dan pengaturan. |
| `ui/island.slint`, `src/main.rs` | Kartu, prioritas, tindakan, dan pemulihan jendela. |
| `src/keylogger.rs` | Pengecualian input WhatsApp sebelum pencatatan. |

## Pengujian

```powershell
cargo test --locked --bin sorela
cargo build --locked --release --bin sorela
cargo build --locked --features whatsapp-lab --bin sorela
```

Build `whatsapp-lab` memakai data terpisah di `%LOCALAPPDATA%\SorelaBuild\WhatsAppAppLab`, menonaktifkan Ketikan dan pembaruan otomatis, serta memakai mutex aplikasi yang sama. Keluar penuh dari Sorela biasa sebelum menjalankannya. Jalankan `sorela.exe --whatsapp` dari hasil build lab, tautkan akun uji, lalu periksa kartu saat tampil dan saat ke tray. Build biasa tidak memakai data lab.

Probe terisolasi dibangun dengan `cargo build --locked --bin whatsapp-probe`. Jalankan probe untuk menautkan akun uji; `--hidden` memulai dalam keadaan diminimalkan dan `--low` memilih target memori rendah. Probe menyimpan profil tersendiri di `%LOCALAPPDATA%\SorelaBuild\WhatsAppProbe`; log hanya mencatat waktu dan jenis peristiwa.

`whatsapp-probe.exe --smoke` menjalankan pemeriksaan tanpa dialog dan tanpa akun tertaut, memakai profil baru di `%LOCALAPPDATA%\SorelaBuild\WhatsAppSmoke`. Pemeriksaan menunggu navigasi situs resmi dan mencoba pergantian tema WebView. Ini tidak menguji pengiriman pesan atau login.

Untuk simulasi UI tanpa mengambil fokus desktop pengguna, bangun `cargo build --locked --features ui-test --bin sorela`, lalu jalankan `scripts/check-whatsapp-ui.ps1 -Executable <path-sorela.exe>`. Tambahkan `-Full` untuk seluruh simulasi UI.

Build lab mencatat jenis peristiwa, ID lokal, waktu monoton, dan apakah judul atau isi tersedia di `%LOCALAPPDATA%\SorelaBuild\WhatsAppAppLab\events.csv`. Jalankan `.\scripts\summarize-whatsapp-trace.ps1 -ProcessId <PID>` untuk melihat jumlah peristiwa dan persentil ke 95 dari penerimaan sampai permintaan tampilan. Angka ini belum mengukur waktu piksel benar-benar terlihat atau memastikan chat tujuan benar; periksa keduanya secara manual. Pisahkan sesi pengukuran agar ID tidak bercampur.

Untuk pengukuran proses:

```powershell
.\scripts\measure-whatsapp.ps1 -AppProcessId <PID> -ProfilePath <folder-WebView2> -Phase tray-low -DurationSeconds 1800
```

Bandingkan kondisi normal dan rendah dengan beban yang sama. Skrip menghitung PID WebView2 berdasarkan folder profil dan hubungan proses; tidak mencatat baris perintah. Pisahkan hasil uji akun nyata dari simulasi. Lihat laporan validasi untuk hasil dan batas yang belum teruji.

## Rujukan

- [Laporan validasi](whatsapp-validation.md)
- [Microsoft: perbedaan Edge dan WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/browser-features)
- [Microsoft: notifikasi WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_24)
- [Microsoft: preferensi skema warna WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2profile)
