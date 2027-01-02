# Validasi WhatsApp

## Lingkungan

- Sorela 0.35.0, acuan `7b6c950` dengan perubahan lokal pada integrasi WhatsApp.
- Windows 11 x64 build 26300; WebView2 Runtime 159.0.4402.78.
- Pengujian UI memakai desktop Windows terisolasi dan data sintetis. Pengujian akun nyata sebelumnya memakai build lab dengan profil terpisah.
- Skrip dan hasil tidak menyimpan isi pesan, nama pengirim, QR, atau token dalam laporan.

## Matriks

| Skenario | Hasil | Bukti dan batas |
| --- | --- | --- |
| S01: pengaturan lama | Lulus otomatis | Tes migrasi dan nilai bawaan, termasuk nilai pratinjau tidak dikenal. |
| S02: pemulihan setelah keluar penuh | Lulus pada akun uji | Setelah aplikasi lab dibuka ulang, pesan masuk ke Island sebelum menu WhatsApp dibuka. |
| S03: QR dibatalkan / tautan dicabut | Sebagian | Smoke memakai profil baru tanpa login dan navigasi berhasil. Pencabutan dari HP belum diuji langsung. Status tidak menyatakan login berhasil. |
| S04: satu pengendali | Sebagian | Pemilik tunggal dan pemulihan memakai satu host; pembukaan EXE kedua saat startup belum diuji langsung agar tidak mengganggu sesi aktif. |
| S05: urutan dan tujuan | Lulus otomatis dan sebagian akun nyata | Tes FIFO dan klik kartu UI lulus. Pengguna mengonfirmasi kartu nyata menampilkan nama dan isi dengan rapi serta membuka chat yang tepat. Tiga chat serentak belum diukur. |
| S06: klik kedaluwarsa / muat ulang | Lulus otomatis untuk antrean | Tes ID, pembatalan dan kedaluwarsa lulus. Perubahan tujuan oleh situs belum diuji langsung. |
| S07: pratinjau | Lulus otomatis | Mode Lengkap, Nama dan Privat, penyaringan teks, serta pergantian kartu diuji dengan data sintetis. |
| S08: prioritas dan pembatasan Island | Sebagian | Simulasi UI dan antrean lulus; layar terkunci dan semua kombinasi prioritas belum diuji langsung. |
| S09: izin dan gangguan jaringan | Sebagian | Izin situs dan notifikasi berhasil pada akun uji. Smoke berhasil memuat situs; proses terisolasi dengan lokasi runtime tidak valid dan proxy gagal menghasilkan status kegagalan. Gangguan jaringan saat sesi login belum diuji. |
| S10: DPI dan monitor | Sebagian | Simulasi UI dan penghitungan posisi berdasarkan skala tersedia. Perpindahan antar dua monitor dan seluruh skala belum diuji langsung. |
| S11: privasi Ketikan | Sebagian | Pengecualian input WhatsApp diterapkan sebelum pembuatan entri. Audit menyeluruh dengan input nyata dan perpindahan fokus cepat belum dilakukan. |
| S12: lonjakan dan batas antrean | Lulus otomatis untuk antrean | Batas, urutan, kedaluwarsa dan pembatalan diuji. Penggantian notifikasi oleh situs terlihat pada sesi lab sebelumnya. |
| S13: kegagalan proses | Sebagian | Jalur pemulihan dengan percobaan terbatas tersedia; gangguan proses Windows belum disuntikkan langsung. |
| S14: pembaruan / pemulihan versi | Belum diuji langsung | Profil dipisahkan dari EXE. Pemulihan versi pada instalasi lama belum diuji. |

## Hasil otomatis

- `cargo test --locked --offline --all-targets`: 62 tes aplikasi dan 3 tes probe lulus.
- `cargo test --release --locked --offline`: 62 tes aplikasi dan 3 tes probe lulus pada sumber final.
- Simulasi UI WhatsApp dan seluruh simulasi UI Sorela lulus pada desktop terisolasi. Desktop tersebut tidak menjalankan Explorer, sehingga tray tidak tercakup dalam simulasi.
- `whatsapp-probe.exe --smoke` pada build debug dan rilis: navigasi WebView2 berhasil tanpa akun, pergantian preferensi tema dijalankan, dan host tetap siap. Ini tidak membuktikan skema warna internal WhatsApp mengikuti tema.
- Build rilis tanpa fitur lab berhasil. Pemeriksaan `cargo fmt --all -- --check` menemukan format yang sudah berbeda pada banyak berkas lama; modul WhatsApp baru telah diformat dan diperiksa tersendiri.

### Tampilan simulasi

![Halaman WhatsApp simulasi](whatsapp/page-simulated.png)

![Kartu Island dengan data sintetis](whatsapp/island-simulated.png)

## Bukti akun nyata dan latensi

Pada sesi lab terakhir, log tanpa isi mencatat 4 penerimaan, 4 permintaan tampilan, dan 1 klik berhasil dilaporkan ke situs. P95 penerimaan sampai permintaan tampilan adalah 228,97 ms untuk 4 peristiwa. Ini bukan waktu dari pengiriman sampai piksel terlihat. Jumlah 20 peristiwa untuk target awal belum terpenuhi; ketepatan chat dikonfirmasi pengguna pada pengujian kartu nyata sebelumnya.

## RAM

Skrip `scripts/measure-whatsapp.ps1` menghitung proses aplikasi dan proses WebView2 yang terkait profil, tanpa menulis baris perintah. Sampel lab adaptif terakhir mencakup 11 sampel selama 56 detik (median 507,37 MiB, puncak 516,30 MiB, tanpa penghitung hilang). Sampel sebelumnya mencakup 42 sampel selama 240 detik (median 557,45 MiB, puncak 996,06 MiB) dan 17 sampel selama 90 detik (median 845,69 MiB, puncak 875,72 MiB). Angka adalah private working set gabungan, bukan RAM bersama. Sampel terputus dan kondisi beban tidak setara, sehingga penghematan terhadap mode Normal belum dapat disimpulkan. Label berkas lama yang menyebut 30 menit tidak berarti pengukuran selesai 30 menit.

Untuk mengulang, lihat [panduan integrasi](whatsapp-integration.md). Bandingkan Normal dan Adaptif dengan profil, beban, dan durasi yang sama. Gunakan `scripts/summarize-whatsapp-trace.ps1 -ProcessId <PID>` untuk latensi lab. Log versi lab hanya memuat jenis peristiwa, ID lokal, dan waktu.

## Pemulihan

Jika situs gagal, gunakan **Muat ulang** atau **Notifikasi** pada halaman WhatsApp. Untuk masalah profil, **Lupakan profil** meminta konfirmasi sebelum menghapus data WhatsApp lokal. Jika rilis perlu dipulihkan, tutup Sorela sepenuhnya dan gunakan kembali EXE stabil sebelumnya; pertahankan folder data Sorela. Penautan ulang mungkin diperlukan bila WhatsApp mencabut sesi.
