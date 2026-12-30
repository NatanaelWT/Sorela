# Manajemen jaringan dan hotspot Windows di Sorela

**Dokumen serah terima untuk agen pengembang** · 30 Desember 2026 · Sorela `0.29.0` · Cabang `main` · Acuan kode `e2e3e92c0459`

Sorela akan membantu pengguna Windows mengelola hotspot, melacak pemakaian internet laptop dan perangkat yang diizinkan, serta bertanya kepada Asisten AI tentang penyebab atau pola yang terlihat. Setiap penjelasan bisa ditelusuri kembali ke sesi, koneksi, atau paket yang masih tersedia.

**Status.** Pengguna telah memilih perilaku produk dalam dokumen ini dan akan menugaskan agen lain untuk mengerjakannya. Pada saat serah terima, fitur belum dibangun atau dipasang. Tidak ada pengambilan trafik maupun panggilan ke penyedia AI dalam simulasi. Mulai pekerjaan hanya setelah pengguna memberi tugas implementasi.

**Cara membaca.** Bab 1–2 merangkum pilihan pengguna dan titik awal proyek. Bab 3 memuat enam tahap kerja. Bab 4–10 menjelaskan rancangan, batas teknis dan kasus kegagalan. Bab 11–12 berisi pengujian serta daftar serah terima. Semua kebutuhan tersedia di file ini tanpa akses ke chat, Pages, atau akun lain.

[Buka versi baca dan simulasi interaktif](./Panduan-Jaringan-Sorela.html#simulasi). Gunakan data contoh untuk mencoba alur izin, putusnya layanan, dan Tanya AI.

## Daftar isi

- [1. Keputusan produk](#1-keputusan-produk)
- [2. Titik awal proyek dan batas yang harus dibuktikan](#2-titik-awal-proyek-dan-batas-yang-harus-dibuktikan)
- [3. Roadmap implementasi](#3-roadmap-implementasi)
- [4. Arsitektur dan pembagian modul](#4-arsitektur-dan-pembagian-modul)
- [5. Aturan sesi, persetujuan dan kegagalan](#5-aturan-sesi-persetujuan-dan-kegagalan)
- [6. Antarmuka dan simulasi](#6-antarmuka-dan-simulasi)
- [7. Database, retensi dan ekspor](#7-database-retensi-dan-ekspor)
- [8. Asisten AI dan privasi](#8-asisten-ai-dan-privasi)
- [9. Instalasi, pembaruan dan pemulihan](#9-instalasi-pembaruan-dan-pemulihan)
- [10. Rencana validasi dan bukti](#10-rencana-validasi-dan-bukti)
- [11. Matriks penerimaan untuk agen berikutnya](#11-matriks-penerimaan-untuk-agen-berikutnya)
- [12. Panduan serah terima dan kriteria selesai](#12-panduan-serah-terima-dan-kriteria-selesai)

## 1. Keputusan produk

Pengguna memilih **Advanced + Packet Analyzer**. Aplikasi harus bisa menjawab siapa yang mengirim atau menerima data, kapan, berapa banyak, melalui protokol apa, dan tujuan mana yang benar-benar terlihat. Perekaman dibatasi pada perangkat dan sesi yang diizinkan.

| ID | Keputusan | Perilaku yang harus terjaga |
| --- | --- | --- |
| K01 | Dua sumber aktivitas | Bedakan laptop Windows dari perangkat Mobile Hotspot. Aktivitas laptop dapat dipantau saat hotspot mati. |
| K02 | Pemantauan laptop | Awalnya mati. Sesudah pengguna mengaktifkannya, mulai otomatis setiap kali Sorela dijalankan. Jangan mengubah preferensi mulai bersama Windows. |
| K03 | Hotspot | Kontrol nyala atau mati, periksa status aktual, tampilkan daftar klien dan statistik dasar yang tersedia. |
| K04 | Izin tiap sambungan | Catat persetujuan pemilik secara manual di Sorela. Tamu tanpa izin hanya mendapat tampilan dasar. Tidak memerlukan QR atau aplikasi pendamping. |
| K05 | Pemicu dan akhir sesi | Konfirmasi izin langsung memulai riwayat dan paket utuh. Sesi klien berakhir ketika terputus, izin dicabut, atau hotspot mati. Sambungan baru butuh izin baru. |
| K06 | Latar belakang | X menyembunyikan jendela ke tray dengan indikator dan kontrol berhenti. Keluar penuh mengakhiri semua rekaman. |
| K07 | Arsitektur | Pasang Sorela Network Service terpisah dengan hak admin. Aplikasi harian berjalan sebagai pengguna biasa. Layanan hanya merekam ketika aplikasi aktif dan sesi diizinkan. |
| K08 | Penyimpanan | Profil Lanjutan, kapasitas paket gabungan 10 GB. Timpa yang tertua otomatis. Usulan masa simpan paket yang tersisa hingga 48 jam sejak sesi berakhir. Usulan masa simpan metadata 30 hari sejak tiap pengamatan. |
| K09 | Pemeriksaan dan ekspor | Tampilkan metadata, protokol, byte asli dalam HEX dan kualitas rekaman. Ekspor paket yang masih tersedia ke PCAPNG untuk Wireshark. |
| K10 | Asisten AI | Saat ditanya, cari dan jelaskan seluruh data jaringan yang diizinkan dan masih tersedia. Berikan bukti yang bisa dibuka. Akses untuk membaca dan menjelaskan. |
| K11 | AI eksternal | Kirim ringkasan tersamarkan secara otomatis saat ditanya. Tampilkan tujuan dan pratinjau sebelum setiap pengiriman detail sensitif. Penolakan tetap menyisakan jawaban dari ringkasan. |

**Kedudukan keputusan.** Pertahankan K01–K11 bila memilih pustaka, menyusun antarmuka, atau menyesuaikan modul. Kapasitas 10 GB dan penimpaan otomatis merupakan pilihan pengguna. Batas 48 jam dan 30 hari merupakan usulan rancangan untuk mengatur masa simpan. Nama berkas baru, ID halaman, tabel, desain kontrol, pilihan Packet Monitor, dan ambang pengujian juga merupakan usulan. Bukti pengujian menentukan apakah implementasinya memenuhi kebutuhan. Laporkan perubahan yang memengaruhi izin, data yang tersimpan, atau pengalaman pengguna sebelum mengganti keputusan tersebut.

### Hasil yang dibutuhkan

- **Ringkasan jaringan.** Tampilkan kecepatan unggah dan unduh, grafik langsung, serta total pemakaian data.
- **Koneksi laptop.** Setelah pengguna mengaktifkan pemantauan laptop di Pengaturan, mulai pencatatan otomatis setiap kali Sorela dijalankan, termasuk ketika hotspot mati. Tampilkan aplikasi jika dapat dikenali, waktu koneksi, alamat IP, port, dan protokol.
- **Akses web.** Catat domain yang teramati dan kaitkan dengan koneksi bila ada cukup bukti.
- **Kontrol hotspot.** Nyalakan dan matikan Mobile Hotspot serta tampilkan status aktual dari Windows.
- **Perangkat terhubung.** Tampilkan nama, IP, dan alamat MAC jika tersedia, serta durasi sejak perangkat terdeteksi.
- **Trafik per perangkat.** Tampilkan jumlah data yang diterima dan dikirim jika bisa diukur. Untuk semua perangkat yang pemiliknya memberi izin, sertakan juga rincian tujuan koneksi.
- **Packet Analyzer otomatis.** Rekam paket utuh selama sesi laptop atau perangkat hotspot yang diizinkan. Tampilkan waktu, sumber, tujuan, ukuran, rincian protokol, dan byte paket dalam format heksadesimal (HEX).
- **Riwayat dan statistik.** Simpan metadata koneksi seperti waktu, alamat IP, port, protokol, domain yang teramati, serta volume data secara terpisah dari paket utuh. Sediakan pencarian dan filter.
- **Ekspor ke Wireshark.** Simpan salinan paket yang masih tersedia dalam berkas PCAPNG agar pengguna dapat memeriksanya di Wireshark.
- **Tanya AI.** Asisten AI Sorela dapat membaca seluruh data jaringan yang diizinkan dan masih tersedia. Penyedia eksternal menerima ringkasan tersamarkan secara otomatis saat pengguna bertanya. Detail sensitif memerlukan pratinjau dan persetujuan setiap kali akan dikirim.

### Contoh dari sudut pengguna

**Contoh.** Ketika dua HP bergabung dan hanya pemilik HP A yang memberi izin, sesi laptop dan HP A ditampilkan terpisah. HP B hanya terlihat dalam daftar perangkat dan statistik dasar. Saat HP A terputus, sesi laptop tetap berjalan selama trafik tamu dapat dipisahkan.

Saat pengguna bertanya “Perangkat mana yang banyak memakai internet tadi?”, Sorela menghitung bagian yang terukur dan menyebutkan data yang hilang. Pengguna dapat membuka sesi di panel Jaringan, memeriksa daftar koneksi, lalu melihat detail paket yang belum tertimpa.

## 2. Titik awal proyek dan batas yang harus dibuktikan

Rancangan ini memakai struktur Sorela 0.29.0 di `Cargo.toml`. Nama berkas, kontrak pesan, skema SQLite, dan target uji di bawah adalah usulan teknis. Dukungan Windows untuk tiap adaptor dan kemampuan pemisahan trafik masih perlu dibuktikan. Acuan versi adalah manifest kode. Judul README saat peninjauan masih menampilkan versi yang lebih lama. Cocokkan kembali versi, status Git, dan petunjuk lokal jika proyek berubah setelah dokumen ini ditulis.

### Peta kode yang sudah ada

| Lokasi relatif dari akar repositori | Hal yang perlu diperiksa |
| --- | --- |
| [Cargo.toml](../../Cargo.toml), [build.rs](../../build.rs) | Rust edisi 2024, Slint 1.19, rusqlite dengan SQLite bawaan, windows dan windows-sys. Build saat ini mengompilasi UI dari `ui/app.slint`. |
| [src/main.rs](../../src/main.rs) | Orkestrasi aplikasi, awal sesi, callback, tray dan shutdown. Rujuk baris 165–166, 593, 5090–5094, 7982–7989 serta 8066–8088. |
| [src/sysmon.rs](../../src/sysmon.rs) | Baris 336–369 dan 505–544 menjumlahkan masuk dan keluar serta melewati adaptor virtual. Pertahankan indikator umum yang ada. |
| [src/native.rs](../../src/native.rs) | Menu tray, indikator dan preferensi peluncuran. Lihat baris 66–68, 188 dan 1057–1065. |
| [ui/tools_hub.slint](../../ui/tools_hub.slint), [ui/app.slint](../../ui/app.slint), [ui/parts.slint](../../ui/parts.slint) | Kartu Alat Desktop, navigasi, tema, nama serta ikon halaman. Perbarui teks petunjuk yang menyiratkan semua alat dapat dikontrol melalui AI. |
| [src/store.rs](../../src/store.rs), [src/vault.rs](../../src/vault.rs) | Preferensi, SQLite, migrasi, dan contoh batas data terlindungi. Perlindungan Vault tidak otomatis berlaku bagi tabel baru. |
| [src/ai.rs](../../src/ai.rs), [ui/ai.slint](../../ui/ai.slint) | Mode percakapan, daftar alat, tujuan penyedia, konteks, peringkasan dan kontrol privasi. Periksa juga pembentukan konteks dan eksekusi alat di `src/main.rs`. |
| [src/keylogger.rs](../../src/keylogger.rs), [src/disk.rs](../../src/disk.rs) | Titik pemeriksaan privasi. Cegah rincian Jaringan tersalin kembali melalui Ketikan, judul jendela, atau daftar berkas hasil pemindaian disk. |
| [src/ui_test.rs](../../src/ui_test.rs) | Jalur pengujian data tiruan dan tangkapan tampilan. Tambahkan skenario Jaringan tanpa memakai data pengguna. |
| [build-release.ps1](../../build-release.ps1), [install-shortcut.ps1](../../install-shortcut.ps1), [src/updater.rs](../../src/updater.rs) | Distribusi satu EXE dan checksum saat ini perlu diselaraskan dengan siklus hidup layanan. |
| [README.md](../../README.md) | Instalasi lokal, penyimpanan per akun, cache build dan pengujian Slint. Gunakan jalur relatif agar dokumen bisa dibawa bersama repositori. |

### Batas kelayakan dan keputusan bila gagal

**Hotspot.** [NetworkOperatorTetheringManager](https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager) mendukung kontrol dan daftar klien. [CreateFromConnectionProfile](https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager.createfromconnectionprofile?view=winrt-28000) mensyaratkan deklarasi `wiFiControl`. Uji pada distribusi EXE yang aktual. Jika kontrol langsung gagal, sediakan pintasan Pengaturan Windows dan laporkan dukungan parsial.

**Identitas.** [Data klien Windows](https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringclient?view=winrt-28000) hanya memberi nama host dan MAC. Pisahkan identitas sambungan dari nama tampilan dan alamat IP. Daftar sesaat tidak membuktikan kesinambungan sambungan. Saat terjadi jeda pengamatan, tidur, pergantian adaptor, atau keraguan identitas, hentikan detail dan minta izin baru.

**Aplikasi laptop.** [Tabel koneksi TCP Windows](https://learn.microsoft.com/en-us/windows/win32/api/iphlpapi/nf-iphlpapi-getextendedtcptable) dapat membantu mengaitkan koneksi dengan proses lokal. Cocokkan waktu serta identitas proses untuk menghindari pemakaian ulang PID. Jangan menebak proses UDP atau aplikasi di HP bila tidak ada bukti.

**Hitung satu kali.** `src/sysmon.rs` baris 336–369 dan 505–544 menjumlahkan byte masuk dan keluar, serta melewati adaptor virtual. Gunakan hasilnya sebagai indikator umum. Definisikan unduh dan unggah dari sudut perangkat, pilih satu sumber pengukuran per arah, dan hindari menjumlahkan ulang trafik yang telah melewati [NAT Windows](https://learn.microsoft.com/en-us/previous-versions/windows/desktop/ics/shared-connections).

**Lindungi tamu sebelum perekaman.** Uji kelayakan [Packet Monitor](https://learn.microsoft.com/en-us/windows/win32/pktmon/pktmon) dalam lingkungan uji milik sendiri. Sesi [tanpa pembatas](https://learn.microsoft.com/en-us/windows/win32/pktmon/packetmonitor/nf-packetmonitor-packetmonitoraddcaptureconstraint) dapat merekam seluruh trafik. [Filter alamat dua arah](https://learn.microsoft.com/en-us/windows-server/networking/technologies/pktmon/pktmon-syntax) juga dapat mencakup interaksi dengan tamu. Batasi di sumber, termasuk saat perubahan izin. Menyembunyikan baris setelah data terekam tidak memenuhi syarat.

**Keputusan jika pengujian gagal.** Nonaktifkan detail pada jalur yang tidak dapat dipisahkan, termasuk jalur laptop yang berbagi trafik tamu. Tetap tampilkan status dasar yang sah. Sediakan alasan yang spesifik. Fitur yang gagal dipisahkan belum memenuhi kriteria rilis lengkap.

**Kelengkapan.** [Packet Monitor](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/pktmon-start) memiliki ukuran bawaan 128 byte per paket. Verifikasi panjang asli dan panjang yang terekam pada beberapa ukuran. Jika berbeda, tandai **Terpotong**. Bedakan kehilangan saat pengambilan, paket yang dibuang jaringan, dan arsip yang tertimpa.

**Domain.** Bedakan pencarian DNS, nama server yang terlihat, dan perkiraan dari sumber lain. [Pramuat DNS](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/X-DNS-Prefetch-Control) bukan bukti seseorang membuka halaman. [HTTPS](https://developer.mozilla.org/en-US/docs/Web/Security/Defenses/Transport_Layer_Security) melindungi isi dan jalur halaman. [ECH](https://www.rfc-editor.org/rfc/rfc9849.html) dapat menyembunyikan nama server. Catat **Tidak terlihat** bila bukti tidak tersedia.

**Ketepatan klaim produk.** “Paket utuh” berarti menyimpan seluruh byte paket yang berhasil diamati dalam sesi berizin. Kelengkapan semua paket tidak dapat dijamin. Jangan menyajikan pencarian DNS sebagai bukti kunjungan, alamat IP bersama sebagai identitas tunggal, atau aplikasi di HP sebagai fakta tanpa bukti. Tidak ada kebutuhan memasang sertifikat untuk membuka HTTPS atau merekam kredensial.

**Lingkungan uji.** Bedakan dukungan yang sudah diperiksa di sumber dari dukungan pada perangkat nyata. Gunakan data fiktif terlebih dahulu, kemudian perangkat uji milik sendiri atau berizin dengan trafik contoh yang terkendali. Catat versi Windows, versi aplikasi, jenis adaptor, dukungan hotspot dan versi sumber perekaman. Jangan gunakan rekaman aktivitas pribadi sebagai data contoh.

## 3. Roadmap implementasi

**Urutan kerja.** Buktikan dulu sumber data dan pemisahan perangkat, kemudian tetapkan kontrak sesi. Sesudah itu panel tiruan dapat berkembang paralel dengan penyimpanan. Kueri lokal menjadi landasan Tanya AI. Verifikasi distribusi dilakukan setelah semua jalur utama bisa diuji bersama.

### 1. Buktikan kelayakan di Windows

**Cakupan K01, K03–K05, K09.** Tinjau kode dan perilaku rilis yang akan diuji. Tidak ada dependensi pada UI final.

Sebelum membangun penyimpanan dan tampilan final, gunakan laptop serta dua HP uji milik sendiri. Simulasikan satu HP berizin dan satu tamu. Uji kontrol hotspot dari aplikasi yang dikemas seperti rilis, sumber trafik laptop, serta pemisahan unggah dan unduh.

**Hasil tahap.** Matriks kemampuan per konfigurasi. Setiap baris memuat status dukungan, batas pengamatan, hasil uji perangkat yang diizinkan dan tamu serta bukti tidak ada penghitungan ganda.

**Lulus jika** status sesuai dengan Windows, setiap aliran uji dihitung sekali, dan penanda tamu tidak masuk ke data terperinci. Ulangi dengan peran HP tertukar, keduanya berizin, perubahan IP, IPv6, tidur, putus cepat, dan trafik langsung antara kedua HP. Jika gagal, batasi jalur terdampak dan dokumentasikan bagian yang belum dapat dirilis.

**Jika gagal.** Bila suatu jalur tidak dapat dipisahkan secara aman, tandai tidak didukung pada konfigurasi itu. Lanjutkan tampilan dasar dan pengujian tiruan tanpa memperluas cakupan rekaman.

### 2. Tetapkan sesi, izin dan layanan

**Cakupan K02, K04–K07.** Gunakan matriks tahap 1. Tipe data, sumber tiruan, dan UI awal dapat disiapkan sambil menunggu hasil perangkat yang lain.

Gunakan hasil tahap 1 untuk menetapkan kemampuan per sumber. Buat kontrak versi aplikasi dan layanan, status sesi, izin per sambungan, serta kendali berhenti. Mulai dengan data tiruan agar antarmuka dan layanan dapat dikembangkan terpisah.

**Hasil tahap.** Kontrak aplikasi dan layanan berversi, pengelola izin serta sesi, kendali tray, penanganan gagal, dan siklus penuh mulai hingga berhenti.

**Lulus jika** akun standar bisa memakai layanan yang sudah terpasang secara sah, akses lintas akun ditolak, klik ganda tidak membuat sesi ganda, dan perekaman berhenti ketika izin dicabut, aplikasi keluar atau proses terputus. Uji layanan hilang, berbeda versi, dan persetujuan admin ditolak.

**Jika gagal.** Jika sesi pengguna atau sumber tidak dapat diverifikasi, jangan mulai perekaman. Tolak pengaktifan tanpa indikator. Tampilkan alasan tanpa mengganggu fungsi aplikasi lain.

### 3. Simpan riwayat dan sediakan ekspor

**Cakupan K01, K08, K09.** Butuh identitas sesi stabil dan hasil timbal balik dari tahap 2. Gunakan data sintetis untuk uji kuota dan kedaluwarsa.

Setelah kontrak sesi stabil, bangun database jaringan, indeks per waktu dan sumber, segmen paket bergulir, serta pembacaan dan ekspor PCAPNG. Bedakan paket tertimpa, terpotong, dan terlewat.

**Hasil tahap.** Skema SQLite terpisah, pengukuran per arah, arsip segmen bergulir, indeks pencarian, laporan data hilang, ekspor dan penghapusan terkontrol.

**Lulus jika** lebih dari 20 GB trafik uji tidak membuat arsip paket melebihi 10 GB. Paket awal tergantikan, metadata terkait tetap tersedia, dan paket terbaru dapat dibuka di Wireshark. Uji batas 48 jam dan 30 hari dengan waktu simulasi, disk hampir penuh, penghapusan, pembaruan skema, dan pemulihan setelah gangguan.

**Jika gagal.** Saat disk tidak cukup atau indeks gagal dipulihkan, hentikan penulisan yang terdampak, tandai celah data, jaga segmen valid dan hindari berkas ekspor seolah lengkap.

### 4. Hubungkan panel Jaringan dan system tray

**Cakupan K01–K06, K08, K09.** Antarmuka tiruan mulai setelah tahap 2. Tampilan data historis dan ekspor memerlukan tahap 3.

Rancang panel dengan data tiruan setelah tahap 2. Hubungkan ke data tahap 3 untuk menelusuri grafik, perangkat, koneksi, paket, riwayat, dan status layanan. Pertahankan pengaturan tema serta kebiasaan navigasi Sorela.

**Hasil tahap.** Panel tujuh tampilan, pengaturan, status aktual hotspot, persetujuan per perangkat, penyaringan, penjelasan kualitas dan kontrol tray yang dapat digunakan dengan papan ketik.

**Lulus jika** ketujuh tampilan terbaca dalam tema terang dan gelap pada 940 × 644 dan 1280 × 720. Uji bahwa tombol X mempertahankan sesi saat tray tersedia, termasuk ketika Island dimatikan. Membuka kembali jendela tidak menggandakan sesi. Tombol berhenti tidak mematikan hotspot.

**Jika gagal.** Saat komponen tidak tersedia, tetap tampilkan data yang sah dengan batasnya. Jangan mempertahankan indikator aktif palsu atau menghitung data yang tidak terukur sebagai nol.

### 5. Hubungkan Asisten AI ke bukti jaringan

**Cakupan K10, K11.** Butuh pembacaan lokal dari tahap 3. Permintaan dari panel dan tampilan bukti terhubung pada tahap 4.

Setelah pencarian lokal tersedia, tambahkan alat baca untuk ringkasan, perbandingan, detail sesi dan paket. Terapkan penyamaran otomatis dan persetujuan satu kali sebelum rincian sensitif keluar dari laptop. Uji melalui penyedia tiruan dan data rekaan.

**Hasil tahap.** Alat baca untuk semua mode chat yang relevan, rujukan bukti lokal, pengendali pengiriman, pratinjau satu kali, serta pengujian dengan penyedia tiruan.

**Lulus jika** AI menjawab contoh 480 MB dari 600 MB dengan benar, menyediakan tautan bukti, dan menjelaskan batas HTTPS serta paket tertimpa. Uji bahwa menolak rincian tetap menghasilkan ringkasan dan menyetujui satu cuplikan hanya mengirim isi yang disetujui sekali. Ulangi untuk chat cepat, percakapan lanjutan, pergantian penyedia, serta perubahan izin. Teks paket tidak boleh memicu tindakan atau bocor melalui jejak alat, Ketikan, atau log.

**Jika gagal.** Jika penyamaran atau izin tidak bisa diverifikasi, jangan teruskan detail. Beri hasil lokal dan jelaskan batasnya. Kegagalan penyedia tidak boleh mengubah sesi jaringan.

### 6. Verifikasi distribusi dan kesiapan rilis

**Cakupan K01–K11.** Verifikasi lintas tahap dan bukti kemampuan perangkat yang akan didukung.

Siapkan pemasangan, pembaruan, pemeriksaan kecocokan versi dan pencopotan layanan. Bandingkan penggunaan CPU, RAM, disk, serta respons UI saat nonaktif, merekam, dan setelah berhenti. Catat versi Windows, adaptor, volume uji, laju trafik dan jumlah paket yang terlewat.

**Hasil tahap.** Paket uji desktop dan layanan yang cocok, catatan kompatibilitas, pemasangan, pemulihan, panduan pengguna, daftar hasil uji dan batas rilis.

**Lulus jika** pembaruan gagal dapat dipulihkan atau menonaktifkan perekaman secara jelas. Pencopotan tidak meninggalkan perekam aktif. Aplikasi lama, pengaturan startup dan data produktivitas tetap berfungsi. Lampirkan hasil pengujian, contoh ekspor sintetis, serta daftar konfigurasi yang didukung dan yang masih terbatas.

**Jika gagal.** Kembalikan pasangan versi yang cocok atau nonaktifkan perekaman. Kegagalan pemisahan tamu, lintas akun, atau pengiriman tanpa izin menghalangi rilis fitur terkait.

### Hasil pertama yang langsung berguna

Bila dukungan paket belum terbukti, berikan pratinjau status kemampuan pada build uji. Pengguna dapat melihat apakah kontrol hotspot didukung, jumlah klien yang tersedia dan komponen yang belum siap. Tetap beri label **Belum terverifikasi** untuk pengukuran per perangkat hingga ada bukti. Jangan menurunkan target produk lengkap tanpa menjelaskan alasannya.

## 4. Arsitektur dan pembagian modul

**Sorela Network Service** dipasang terpisah dengan izin administrator. Aplikasi desktop tetap berjalan dengan hak pengguna biasa. Pemasangan layanan tidak mengaktifkan pemantauan dan tidak mengubah pengaturan **Mulai bersama Windows**.

| Komponen | Tanggung jawab |
| --- | --- |
| Sorela di desktop | Tampilkan kontrol hotspot, izin per perangkat, status sesi, indikator tray, dan tombol berhenti. |
| Sorela Network Service | Terima permintaan dari aplikasi yang berwenang, periksa cakupan sesi, dan rekam hanya trafik yang diizinkan. Laporkan status nyata dan kegagalan ke aplikasi. |
| Penyimpanan lokal | Pisahkan metadata koneksi dari arsip paket bergulir. Tampilkan rentang waktu yang masih bisa diperiksa dan diekspor. |

### Batas tanggung jawab

**Aplikasi desktop.** `Sorela.exe` tetap berjalan sebagai pengguna biasa. Antarmuka Slint menampilkan status yang dilaporkan layanan. Pengelola mengatur izin pada aplikasi. Pengaturan otomatis laptop tidak mengubah pengaturan mulai bersama Windows.

**Layanan perekaman.** Sorela Network Service memperoleh hak yang diperlukan melalui pemasangan oleh administrator. Layanan memeriksa pengguna, sesi Windows, versi aplikasi, status izin, dan sumber trafik yang boleh direkam. Layanan tidak menawarkan perintah umum, akses berkas bebas, atau akses langsung kepada model AI.

**Penyimpanan.** Pisahkan data untuk tiap pengguna Windows. Aplikasi membaca hasil melalui permintaan terbatas. Layanan mengelola penulisan dan kedaluwarsa. Jangan meletakkan data pengguna di folder proyek yang berada di bawah `htdocs`.

**Asisten AI.** Pengguna dapat menanyakan seluruh data jaringan yang berizin dan masih tersedia. Komponen lokal mencari, menguraikan, dan menghitung bukti yang relevan. Penyedia eksternal otomatis menerima ringkasan tersamarkan saat ditanya. Rincian sensitif hanya dapat dikirim setelah pengguna melihat dan menyetujui cuplikan untuk permintaan tersebut.

### Peta modul yang diusulkan

**Modul usulan berikut memperluas kode yang ada.** Pisahkan tipe data bersama dari binary layanan agar panel bisa diuji dengan sumber data tiruan tanpa hak administrator.

- `ui/network.slint`, `ui/tools_hub.slint`, `ui/app.slint` dan `ui/ai.slint` menghubungkan kartu Jaringan, tujuh tampilan, pengaturan AI, dan tindakan **Tanya AI**. Gunakan `ui/parts.slint` untuk mengikuti tema Sorela.
- `src/network/mod.rs` menjadi penghubung aplikasi. `model.rs` menyimpan status yang ditampilkan, `sessions.rs` mengelola izin satu sambungan, dan `client.rs` berkomunikasi dengan layanan. `src/main.rs` menangani mulai, berhenti, dan keluar.
- `src/network/hotspot.rs` meminta status, kontrol, dan daftar klien dari Windows dalam konteks pengguna. `src/native.rs` mempertahankan indikator dan menu tray ketika jendela utama disembunyikan.
- `network-core` memuat definisi pesan, identitas sesi, status, satuan waktu, arah trafik, dan validasi versi. Usulkan paket Rust terpisah untuk `sorela-network-service` agar `Sorela.exe` tetap menjadi aplikasi desktop bawaan.
- Di layanan, `source` melaporkan kemampuan sumber data dan kehilangan paket. `policy` memeriksa batas sesi. `accounting` mengelompokkan koneksi tanpa duplikasi. `archive` dan `retention` mengelola arsip bergulir dan masa simpan. `query` melayani pencarian terbatas dan ekspor.
- `src/network/insights.rs` menyiapkan bukti lokal yang merujuk ke sesi, waktu, dan paket. `src/ai.rs` mendaftarkan alat baca. `src/main.rs` memeriksa izin saat eksekusi. Usulan `src/network/disclosure.rs` memisahkan hasil lokal, ringkasan untuk model, dan cuplikan yang menunggu persetujuan. Periksa seluruh jalur keluar, termasuk pertanyaan pertama, riwayat, dan hasil alat. Simpan persetujuan hanya selama permintaan terkait masih berlaku.

### Aliran informasi

| Dari | Ke | Informasi dan batas |
| --- | --- | --- |
| Pengguna | Panel Slint | Preferensi laptop, permintaan mengendalikan hotspot, konfirmasi per sambungan dan tindakan berhenti. |
| Panel | Pengelola sesi | Identitas sambungan yang masih berlaku, pilihan tindakan, dan cakupan izin. Tampilan tidak boleh menetapkan keberhasilan secara sepihak. |
| Pengelola sesi | Layanan lokal | Permintaan tervalidasi untuk sesi pengguna yang sama. Pisahkan status siap dari sedang merekam. |
| Layanan | Penyimpanan | Data yang sudah lolos batas izin, pengukuran per arah, segmen paket, dan kejadian kehilangan atau penghentian. |
| Layanan | Panel dan tray | Status aktual, jumlah sesi, durasi, kualitas, pemakaian arsip, serta alasan jika kemampuan terbatas. |
| Penyimpanan | Pembaca lokal | Hasil berdasarkan periode, perangkat dan hak baca. Data kedaluwarsa tidak dapat diambil kembali. |
| Pembaca lokal | Asisten AI | Bukti relevan dan ringkasan tersamarkan. Rincian eksternal hanya lewat persetujuan satu kali. |
| Panel ekspor | Berkas pilihan pengguna | Hanya pilihan yang dikonfirmasi, dengan rentang aktual dan peringatan data sensitif. |

### Kontrak aplikasi dan layanan

**Usulan komunikasi lokal.** Gunakan [named pipe Windows yang dibatasi pada sesi pengguna](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights). Verifikasi kedua pihak, tolak akses jarak jauh dan lintas akun, serta batasi tipe dan ukuran pesan. Layanan tidak menerima SQL, perintah shell, atau lokasi tulis sewenang-wenang.

**Negosiasi.** `Hello` membawa versi protokol dan identitas instans. `Capabilities` mengembalikan dukungan hotspot, sumber pengukuran, pemisahan klien, paket utuh, dan ekspor secara terpisah. Status yang gagal memuat alasan dan tindakan pemulihan. Perbedaan versi yang tidak kompatibel memblokir perekaman tanpa menutup aplikasi.

**Sesi.** `StartSession` mengacu ke sambungan saat ini dan cakupan izin. `StopSession` serta `StopAll` aman untuk diulang. Setiap permintaan membawa ID sehingga klik ganda atau pembukaan ulang jendela tidak menggandakan sesi. Hanya perintah dari UI yang berwenang dapat mengubah status.

**Perubahan status.** Layanan mengirim `SessionState`, `TrafficSummary`, `StorageState`, dan `CaptureHealth`. Bedakan **Menyiapkan**, **Merekam**, **Terbatas**, **Dihentikan**, dan **Gagal**. Jika sumber gagal, tampilkan alasan dan interval data yang hilang. Pembaruan statistik tidak boleh menghalangi tombol berhenti.

**Pembacaan.** `ListFlows`, `GetPacketDetails` dan `ReadHistory` menerima rentang waktu, sumber, filter, batas baris, dan kursor. `ExportSelection` dibuka dari UI setelah konfirmasi. Periksa kembali izin baca dan umur data setiap kali membuka halaman atau mengambil rincian.

**Bila aplikasi berhenti.** Putusnya hubungan dengan aplikasi mengakhiri perekaman. Mekanisme pemeriksaan berkala menangani aplikasi yang macet. Usulan target uji adalah berhenti dalam lima detik setelah kehilangan kontak yang tidak terdeteksi langsung. Tidak boleh ada penulisan paket baru setelah konfirmasi penghentian. Penggantian akun menghentikan sesi sebelumnya.

**Batas operasi.** Layanan yang terpasang boleh berada dalam keadaan siap tanpa merekam. Awal atau pemulihan layanan sendiri tidak memberi izin. Beri penanda generasi pada status dan hasil asinkron untuk mencegah hasil lama menghidupkan kembali sesi yang telah berhenti. Saat komponen lain sedang memakai alat diagnostik Windows, jangan hentikan sesi miliknya untuk mengambil alih sumber.

**Kinerja.** Jalankan pekerjaan disk, pembacaan dan pengolahan paket di luar thread UI. Kirim perubahan status kritis dengan prioritas lebih tinggi dari pembaruan grafik. Gunakan daftar dengan pemuatan per halaman, pembatalan kueri lama saat filter berubah, antrean yang dibatasi, serta penghitung kehilangan. Bedakan menjeda tampilan dari berhenti merekam.

## 5. Aturan sesi, persetujuan dan kegagalan

### Laptop

**Otomatis setelah diaktifkan.** Perekaman laptop awalnya nonaktif. Setelah pengguna mengaktifkannya di Pengaturan, Sorela merekam setiap kali aplikasi dijalankan, termasuk ketika masuk ke Windows jika opsi **Mulai bersama Windows** sudah aktif. Izin laptop terpisah dari izin klien hotspot.

**Usulan perilaku tombol berhenti.** Setelah pengguna menekan **Hentikan perekaman**, membuka jendela dari tray tidak memulai ulang perekaman. Jika pengguna keluar sepenuhnya lalu menjalankan Sorela lagi, sesi laptop dimulai kembali selama pengaturan otomatis masih aktif. Mematikan pengaturan menghentikan sesi laptop dan membatalkan perekaman otomatis berikutnya.

Acuan kode awal terdapat di `src/native.rs` baris 1057–1065 dan `src/main.rs` baris 5090–5094. Peluncuran proses baru berbeda dengan perintah yang hanya memunculkan jendela yang sudah ada. Uji bahwa proses baru memulai paling banyak satu sesi laptop setelah opsi diaktifkan.

### Hotspot dan perangkat

**Semua perangkat dengan izin masuk dalam analisis mendetail.** Untuk tamu tanpa izin, Sorela hanya menampilkan daftar koneksi dan statistik dasar. Jangan merekam tujuan terperinci, domain, atau paket individual tamu.

**Konfirmasi manual.** Setelah pemilik menyetujui pemantauan, pengelola memilih perangkat dan mengonfirmasi di Sorela. Riwayat koneksi dan Packet Analyzer langsung mulai tanpa QR atau pemasangan aplikasi di HP.

**Satu izin berlaku selama satu sambungan.** Sesi berakhir saat perangkat terputus, hotspot dimatikan, atau izin dicabut. Perangkat yang tersambung kembali memerlukan konfirmasi baru.

**Usulan untuk sambungan yang meragukan.** Jika Sorela kehilangan kepastian identitas, hentikan detail untuk perangkat itu dan tampilkan **Perlu konfirmasi ulang**. Alamat IP, nama, atau MAC yang sama belum membuktikan bahwa sambungan tidak pernah terputus.

### Jendela, tray dan layanan

**Tombol X mempertahankan sesi yang aktif.** Saat jendela utama disembunyikan ke system tray, perekaman tetap berjalan. Ikon tray menunjukkan bahwa perekaman aktif dan menunya menyediakan **Hentikan perekaman**. Buka kembali Sorela untuk melihat sesi yang sama.

**Keluar sepenuhnya menghentikan semua perekaman.** Jika tray tidak tersedia, usulannya adalah mengikuti perilaku keluar Sorela yang ada. Menghentikan sesi tidak perlu memutus internet atau mematikan hotspot.

Monitor sistem saat ini dapat berhenti jika Island mati dan jendela disembunyikan (`src/main.rs` baris 593). Jangan menggantungkan umur sesi pada visibilitas UI atau indikator NET. Status tray harus mencerminkan keadaan layanan.

### Matriks perubahan status

| Peristiwa | Sesi yang terdampak | Hasil yang dapat dilihat |
| --- | --- | --- |
| Sorela dimulai dan pemantauan laptop belum diaktifkan | Laptop | Perekaman mati. Pengguna dapat mengaktifkannya. |
| Sorela dimulai dengan opsi aktif | Laptop | Menyiapkan lalu Merekam jika layanan dan izin siap. Jika gagal, jelaskan sebabnya. |
| Hotspot dinyalakan | Hotspot | Tunggu konfirmasi keadaan Windows. Perangkat baru mulai pada status Dasar. |
| Pemilik perangkat memberi izin dan pengelola mengonfirmasi | Sambungan terpilih | Periksa ulang identitas, mulai otomatis, lalu nyalakan status Merekam setelah layanan mengonfirmasi. |
| Izin dibatalkan atau dialog ditutup | Sambungan terpilih | Tidak mulai merekam. Bila pemilik mencabut izin yang aktif, hentikan perekaman dan kembali ke Dasar. |
| HP A putus dan HP B masih terhubung | HP A | Akhiri sesi A, catat akhir retensi, pertahankan B hanya jika tetap berizin dan dapat dipisahkan. |
| Perangkat bergabung lagi atau alamat digunakan ulang | Sambungan baru | Izin lama tidak diwariskan. Nama, IP dan MAC bukan bukti kesinambungan. |
| Laptop tidur, jaringan berubah atau sumber tidak pasti | Jalur terkait | Hentikan detail pada jalur yang meragukan. Periksa ulang status dan minta konfirmasi klien jika diperlukan. |
| Hotspot dimatikan dari Sorela atau Windows | Semua klien hotspot | Akhiri sesi klien. Sesi laptop tetap sesuai pengaturannya. |
| X dengan tray aktif | Semua sesi aktif | Tetap merekam, tampilkan indikator dan pilihan berhenti di tray. |
| Hentikan perekaman | Semua sesi yang dipilih | Akhiri rekaman, perbarui indikator dan biarkan koneksi internet tetap aktif. |
| Keluar penuh, proses berhenti mendadak atau akun berganti | Semua sesi aplikasi | Hentikan rekaman, tutup segmen dan jangan pulihkan izin klien secara otomatis. |
| Kuota paket penuh | Arsip gabungan | Timpa paket tertua, pertahankan metadata sesuai masa simpan. |
| Izin Windows ditolak, layanan belum terpasang atau tidak cocok | Fungsi yang memerlukan layanan | Tampilkan alasan. Jangan nyalakan indikator palsu. Kendali dasar yang didukung tetap tersedia. |

**Riwayat setelah sesi.** Mengakhiri pengumpulan tidak otomatis menghapus riwayat yang masih diizinkan untuk dibaca. Bedakan tindakan berhenti, pencabutan hak baca, penghapusan riwayat, dan pencopotan layanan. Jika hak baca dicabut, blokir kueri terkait, AI, dan ekspor walau berkas belum dihapus.

## 6. Antarmuka dan simulasi

### Simulasi

[Buka simulasi panel di versi HTML](./Panduan-Jaringan-Sorela.html#simulasi). Coba **Isi paket → Tinjau detail** pada contoh Tanya AI. Bandingkan hasil saat hanya memakai ringkasan dan saat menyetujui satu cuplikan. Coba juga mencatat izin HP B, mencabut izin HP A, dan mematikan hotspot. Tombol **Atur ulang** mengembalikan kondisi awal.

Semua interaksi hanya mengubah data rekaan di halaman yang dibuka. Tidak ada koneksi ke jaringan, layanan perekam, berkas pribadi, atau penyedia AI. Tujuh tab menggambarkan perilaku inti. Warna dan tata letak final Slint tetap harus diperiksa setelah implementasi.

### Alur dari Alat Desktop

**Masuk dari Alat Desktop.** Tambahkan kartu Jaringan sebagai alat kelima. Pertahankan navigasi Alat dan Tentang yang sudah ada. Header menampilkan status layanan, cakupan rekaman, serta tindakan berhenti yang tetap terlihat meskipun pengguna berpindah tab.

**Pisahkan dua sakelar.** Pengaturan **Pantau laptop ini saat Sorela dibuka** mengatur pencatatan laptop. Sakelar **Hotspot** mengatur berbagi koneksi internet. Menyalakan hotspot tidak memberikan izin merekam perangkat yang bergabung.

**Tujuh tampilan yang diusulkan**

- **Ringkasan.** Tampilkan grafik unduh dan unggah dengan satuan yang jelas, penggunaan kuota rekaman, dan sumber yang sedang direkam. Jangan menjumlahkan trafik hotspot yang sudah dihitung pada adaptor internet.
- **Koneksi.** Kelompokkan koneksi laptop berdasarkan aplikasi jika dikenali. Tampilkan waktu, sumber, tujuan, protokol, dan volume. Untuk perangkat hotspot tampilkan nama perangkat, tanpa menebak aplikasi di HP.
- **Hotspot.** Tampilkan status aktual Windows, jumlah klien, tombol nyala atau mati, serta akibat mematikan hotspot. Jika kontrol tidak tersedia, tampilkan alasannya dan tautan ke Pengaturan Windows.
- **Perangkat.** Tampilkan nama yang tersedia, alamat lokal, durasi, volume jika terukur, dan status izin. Pilih satu perangkat untuk memeriksa detail sesi. Tombol **Cabut izin** menghentikan perekaman perangkat itu tanpa memutus Wi-Fi.
- **Aktivitas web.** Tampilkan domain yang teramati bersama sumber pengamatan dan waktu. Jika domain tidak terlihat, tampilkan IP. Domain dapat muncul karena layanan latar belakang atau pramuat browser.
- **Packet Analyzer.** Hubungkan daftar paket dengan rincian protokol dan tampilan HEX. Filter waktu, perangkat, alamat, port, dan protokol hanya menyaring data yang sudah diizinkan. Tandai paket terpotong dan bagian sesi yang tertimpa.
- **Riwayat.** Cari sesi dan koneksi, periksa waktu rekaman yang tersisa, ekspor PCAPNG, atau hapus rekaman. Tampilkan rentang waktu dan perangkat yang ikut diekspor sebelum pengguna memilih lokasi berkas.

### Tanya AI dari panel Jaringan

**Tanya AI** membawa pilihan sesi, perangkat, koneksi atau paket ke obrolan. Pengguna juga bisa bertanya langsung dari Asisten AI atau chat cepat. Tampilkan sumber, rentang waktu dan cakupan data di dekat jawaban. **Buka bukti** mengarah ke baris yang relevan jika datanya masih tersedia.

**Detail & Privasi → Jaringan** menjelaskan ringkasan tersamarkan yang dikirim otomatis saat pengguna bertanya. Untuk tambahan sensitif, tampilkan penyedia, model, alamat tujuan, alasan, dan cuplikan persis sebelum dikirim. Sediakan pilihan **Gunakan ringkasan saja** dan **Kirim cuplikan ini sekali**. Jika dialog ditutup, jawaban tetap menggunakan ringkasan.

### Konfirmasi izin dan respons antarmuka

**Konfirmasi pemantauan.** Tampilkan identitas perangkat sebelum pengelola mengonfirmasi. Contoh teks untuk HP B mengikuti.

> Saya sudah mendapat izin pemilik HP B untuk merekam koneksi, domain yang terlihat, dan paket utuh selama sambungan ini. Informasi yang dikirim tanpa enkripsi bisa ikut tersimpan. Riwayat disimpan 30 hari. Paket yang belum tertimpa disimpan hingga 48 jam setelah sesi berakhir.

Gunakan dua tindakan yang jelas, **Batal** dan **Konfirmasi izin dan mulai**. Periksa kembali identitas sambungan saat tombol ditekan. Jika perangkat berubah, tutup permintaan lama dan minta konfirmasi baru.

**Saat kendali gagal.** Jika layanan tidak siap, jangan nyalakan indikator rekaman. Tampilkan **Paket tidak direkam** dan alasan. Jika status belum pasti, tampilkan **Status belum terverifikasi** sampai layanan melaporkan keadaan aktual.

**Saat pengguna menekan X.** Tampilkan indikator pada ikon tray, jumlah sesi aktif, **Buka Jaringan**, **Hentikan perekaman**, dan **Keluar**. Bedakan tindakan berhenti merekam dari tindakan mematikan hotspot.

**Usulan tambahan pada teks izin.** Jelaskan penggunaan data untuk menjawab pertanyaan lokal, kemungkinan ringkasan tersamarkan diproses penyedia eksternal saat ditanya, dan pilihan menolak detail. Izin merekam perangkat tidak otomatis memperbolehkan pengiriman data mentah ke pihak luar.

### Integrasi tampilan

Usulan menggunakan `ui/network.slint` dan komponen dari `ui/parts.slint`. Pertahankan warna, tipografi Segoe UI, ikon, tema terang dan gelap, serta gaya kartu `ui/tools_hub.slint`. Perjelas petunjuk pada kartu menjadi **Tanya AI untuk menjelaskan data jaringan** agar akses baca tidak disalahartikan sebagai kendali hotspot.

Di `ui/app.slint`, selaraskan nama, ikon, petunjuk, daftar halaman alat, dan navigasi. Indeks 16 masih dapat dipertimbangkan setelah ID 14 untuk Alat dan 15 untuk Tentang. Periksa ulang indeks sebelum implementasi.

Perluas skenario `src/ui_test.rs` dengan data simulasi pada 940 × 644 dan 1280 × 720, tema terang dan gelap, skala layar 125% dan 150%. Uji nama panjang, IPv6, daftar kosong, layanan gagal, hotspot berpindah status, putus sambung, serta navigasi papan ketik. Ikon atau warna selalu didampingi teks.

## 7. Database, retensi dan ekspor

**Profil Lanjutan.** Kapasitas arsip paket adalah 10 GB gabungan untuk laptop dan seluruh klien berizin. Paket yang tersisa disimpan paling lama 48 jam sejak masing-masing sesi berakhir. Riwayat metadata disimpan terpisah selama 30 hari.

**Timpa paket terlama saat kapasitas penuh.** Perekaman berlanjut selama sesi masih aktif. Paket terbaru menggantikan paket terlama tanpa menghapus ringkasan koneksi dan statistik. Setelah paket tertimpa, pengguna tetap bisa melihat ringkasan koneksinya, tetapi tidak bisa membuka ulang paket tersebut.

### Skema SQLite yang diusulkan

**Usulan SQLite.** Gunakan `network.sqlite3` terpisah dari `sorela.sqlite3`. `src/store.rs` baris 418–429 menghapus tabel lama `usage` saat aplikasi dibuka. Pisahkan versi skema dan migrasi, aktifkan pemeriksaan relasi, dan uji pembukaan ulang. Batasi akses folder, berkas sementara, jurnal, serta arsip menurut akun.

**Relasi utama.** Satu sambungan dapat memiliki beberapa sesi berurutan, tetapi hanya satu sesi aktif. Satu sesi memiliki banyak koneksi, ringkasan waktu, dan segmen paket. Cakupan data AI mengikuti relasi ini. Semua waktu tersimpan dalam UTC dan tampil dalam zona waktu pengguna.

- `net_sessions` menyimpan `session_id`, `source_kind`, `connection_id`, `started_at`, `ended_at`, `stop_reason`, dan `quality`. Buat ID baru setiap kali menyambung. ID lama tidak dapat memberikan izin ke sesi baru.
- `net_permissions` menyimpan `session_id`, `scope`, `granted_at`, `revoked_at`, dan status persetujuan. Catatan ini merupakan bukti historis. Sesi hotspot aktif hanya sah selama sambungan saat ini masih terverifikasi. Identitas tamu tanpa izin cukup berada dalam daftar aktif di memori.
- `net_flows` menyimpan `flow_id`, `session_id`, waktu awal dan akhir, IP serta port lokal dan tujuan, protokol, aplikasi bila terbukti, `rx_bytes`, `tx_bytes` dan status kualitas. Gunakan penghitung 64 bit.
- `net_domains` menyimpan `session_id`, `flow_id` jika ada kecocokan, waktu pengamatan, nama, jenis bukti, dan tingkat kepastian. Jangan menghubungkan domain ke perangkat lain hanya karena memakai IP yang sama.
- `net_buckets` menyimpan ringkasan per sesi dan interval, termasuk byte, jumlah paket, dan kehilangan yang diketahui. Gunakan untuk grafik dan pertanyaan rentang panjang tanpa memuat jutaan paket ke UI.
- `net_segments` menyimpan `segment_id`, `session_id`, awal dan akhir, ukuran, status, waktu kedaluwarsa, dan referensi berkas buram. Simpan indeks waktu dan posisi dalam segmen tersendiri. Hindari menyimpan isi paket sebagai baris SQLite per paket.
- `net_events` menyimpan perubahan status, kejadian izin, jeda pengamatan, dan kegagalan terstruktur. Gunakan kode alasan tanpa menyalin isi paket, kunci, atau pertanyaan lengkap.

**Pencarian.** Indeks yang diusulkan meliputi sesi dan waktu koneksi, domain dan waktu pengamatan, serta segmen menurut sesi, umur dan waktu akhir. Batasi antrean penulisan, gunakan transaksi per kumpulan, dan pisahkan pembacaan UI dari penulis. Tampilkan jumlah baris tambahan yang masih tersedia.

**Aturan integritas.** Gunakan kunci utama stabil dan relasi sesi untuk setiap data turunan. Jangan menautkan perangkat berdasarkan label saja. Gunakan waktu UTC untuk penyimpanan serta waktu lokal untuk tampilan. Jika pengguna meminta hari tertentu, tentukan batas hari lokal sebelum membaca data. Tandai sumber tidak diketahui, data tidak terukur, dan kegagalan dengan nilai yang berbeda dari angka nol.

**Konsistensi penghitung.** Simpan jumlah byte sebagai bilangan bulat dan hitung laju dari selisih terhadap durasi yang benar. Jangan menjumlahkan lagi aliran yang juga terlihat pada sisi internet. Tetapkan sumber penyebut saat menampilkan persentase. Perubahan adaptor, penghitung kembali ke nol atau pergantian sesi tidak boleh menghasilkan lonjakan semu.

### Simulasi kapasitas

**Contoh.** Pada pukul 11.00, sesi yang berjalan sejak pukul 09.00 dengan trafik gabungan stabil 20 Mbps menyisakan sekitar 67 menit paket terbaru dalam 10 GB. Koneksi pukul 09.15 masih bisa dicari di riwayat metadata. Untuk kejadian pukul 10.30, pengguna juga bisa membuka tampilan HEX dan mengekspor paket yang tersedia ke PCAPNG.

**Perkiraan durasi yang bisa ditelusuri pada kapasitas 10 GB.** Perhitungan mengasumsikan setiap byte disimpan satu kali. Durasi aktual bergantung pada laju trafik, format rekaman, dan lama sesi.

| Trafik gabungan | Perkiraan rentang paket terakhir |
| ---: | ---: |
| 10 Mbps | 2 jam 13 menit 20 detik |
| 20 Mbps | 1 jam 6 menit 40 detik |
| 50 Mbps | 26 menit 40 detik |

Untuk perhitungan kasar dalam satuan desimal, waktu dalam detik sama dengan kapasitas GB dikali 8.000 dibagi laju gabungan Mbps. Batas 48 jam dihitung setelah sesi berakhir, bukan jaminan bahwa 48 jam trafik akan tersedia. Kuota bersama dapat mengganti data lebih cepat.

### Siklus hidup dan pemulihan

**Kuota.** Gunakan 10 GB desimal gabungan untuk arsip paket dan indeks pendamping. Sebelum menambah segmen, singkirkan segmen kedaluwarsa lalu segmen tertua sesuai kebutuhan. Jika ruang tidak aman, hentikan penulisan dan laporkan alasannya. Metadata dan salinan PCAPNG yang dipilih pengguna dihitung terpisah.

**Masa simpan.** Paket kedaluwarsa paling lambat 48 jam setelah sesi terkait berakhir. Metadata dipangkas per waktu pengamatan pada 30 hari, termasuk sesi panjang. Aplikasi menolak akses data kedaluwarsa sebelum menampilkannya. Jika komputer mati, hapus fisik pada kesempatan pertama. Uji pembersihan jurnal dan berkas sementara.

**Pemulihan.** Beri status sementara selama segmen ditulis. Setelah gangguan, cocokkan indeks dengan berkas yang tersedia dan tandai interval yang tidak utuh. Jangan hidupkan kembali izin hotspot dari arsip. Lindungi data tersimpan dan kunci dengan fasilitas perlindungan data Windows yang sesuai, lalu uji akses lintas akun.

**Ekspor.** Bekukan daftar segmen yang masih tersedia untuk pilihan pengguna. Periksa masa berlaku dan ruang sebelum menulis, batalkan dengan pesan jelas bila data hilang di tengah proses. Tampilkan rentang aktual. [Konversi PCAPNG Windows](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/pktmon-etl2pcap) dapat kehilangan alasan paket dibuang. Verifikasi isi keluaran secara terpisah di Wireshark.

**Usulan penghapusan.** Sediakan penghapusan per sesi atau sekaligus untuk paket, metadata, atau keduanya. Tampilkan dampak pilihan tersebut dan minta konfirmasi sebelum penghapusan permanen.

**Usulan ekspor.** Tampilkan perangkat dan rentang aktual sebelum mengekspor. Salinan PCAPNG yang dipilih pengguna berada di luar kuota internal dan tetap disimpan sampai pengguna menghapusnya.

**Pengujian jangka panjang.** Hindari mengikat tanggal hapus seluruh metadata ke akhir sesi yang mungkin berlangsung lama. Hapus metadata menurut waktu pengamatan dan uji sesi yang melintasi pergantian hari. Pastikan data kedaluwarsa tidak kembali terbaca melalui indeks, cache, pratinjau, ekspor tertunda, atau percakapan.

## 8. Asisten AI dan privasi

Pengguna dapat bertanya kepada Asisten AI Sorela tentang seluruh data jaringan yang masih tersedia dan diizinkan. Asisten menelusuri bukti yang relevan, menjelaskan apa yang terlihat, dan memberi jalan untuk membuka data sumber di panel Jaringan.

### Contoh percakapan dengan data rekaan

**Pengguna** — “Kenapa internet melambat tadi sekitar jam 10.15? Perangkat mana yang paling banyak mengunduh?”

**Asisten** — “Antara pukul 10.10 dan 10.20, HP A menerima 480 MB dan laptop 120 MB. HP A memakai 80% dari 600 MB unduhan yang bisa dikaitkan dengan kedua perangkat itu. Puncak unduhan terjadi pukul 10.15. Data ini belum cukup untuk memastikan penyebab internet melambat karena kapasitas koneksi dan pemakaian tamu tidak terukur.”

**Bukti yang bisa dibuka.** Dua sesi terukur, grafik pada 10.10–10.20 dan daftar koneksi HP A. Tautan menggunakan ID lokal dan diperiksa lagi ketika dibuka. Angka 80% hanya berlaku untuk dua sumber terukur.

**Pengguna** — “Apa yang diakses HP A? Bisa jelaskan paketnya?”

**Asisten** — “Paket dari HP A menuju port 443 melalui UDP. Nomor port saja belum memastikan protokol aplikasi. Isinya terenkripsi sehingga aku tidak bisa menentukan video atau halaman yang dibuka.” Saat pengguna memilih **Buka bukti**, Sorela dapat menampilkan nama domain dan alamat asli secara lokal jika tersedia. Jika pengguna ingin model eksternal menilai domain itu, tampilkan pratinjau sebelum mengirimnya.

**Jika paket telah tertimpa,** jelaskan bahwa metadata masih tersedia dan tampilkan batas waktu rekaman tertua. Jangan mengarang isi paket atau merekonstruksi paket dari ringkasan.

### Cakupan dan kontrak pembacaan

**Pintu masuk.** Percakapan biasa, chat cepat Sorela Island, dan tombol **Tanya AI** di perangkat, koneksi, paket, dan riwayat menggunakan kebijakan yang sama. Tombol membawa referensi pilihan dan waktu. Pengguna tetap dapat mengajukan pertanyaan dari chat tanpa memilih baris terlebih dahulu.

**Cakupan data.** Status layanan, status hotspot, daftar dan izin perangkat, sesi laptop, aplikasi lokal yang teridentifikasi, unggah, unduh, aliran koneksi, IP, port, bukti domain, protokol, isi paket yang terekam termasuk HEX, kejadian putus sambung, kehilangan paket, posisi arsip, dan masa simpan. AI dapat mencari melintasi seluruh riwayat yang sah dan memeriksa detail satu paket.

**Batas sesuai perangkat.** Untuk perangkat tamu, berikan statistik dasar yang tersedia saja. Izin sesi lama tidak diterapkan pada sambungan baru. Jika hak baca dicabut, hentikan kueri terkait dan periksa kembali akses ke hasil maupun tautan lama.

**Tanya berarti baca.** Pertanyaan tentang jaringan tidak memberikan kewenangan kepada model untuk menyalakan hotspot, memulai rekaman, mengganti izin, menghapus arsip, mengekspor berkas atau menjalankan perintah. Tetapkan pemeriksaan ini juga untuk mode Agent. Perubahan tetap melalui kontrol pengguna.

**Konteks saat ini.** `src/main.rs` baris 3740–3852 dan 4350 memuat indikator kecepatan. Pertahankan konteks umum yang ringkas. Saat pengguna bertanya, jalankan pencarian yang sesuai. Jangan masukkan arsip ke setiap percakapan atau mengandalkan riwayat chat untuk menjawab data terkini.

**Registrasi dan otorisasi.** `src/ai.rs` baris 344–555 mengatur daftar alat, mode, dan pemeriksaan baca saja. `src/main.rs` baris 4099–4155 dan 4312–4328 menangani eksekusi. Periksa izin di aplikasi dan sumber data pada setiap permintaan. Pengaturan jaringan untuk AI tampil di `ui/ai.slint` di samping kontrol privasi lainnya.

**Usulan kontrak alat baca**

- `network_overview` menjawab status layanan, hotspot, perangkat terhubung, mutu data dan pemakaian kapasitas. Hasil membedakan nol, tidak diukur, dan belum tersedia.
- `network_usage` menerima rentang waktu, zona waktu, arah, sumber, serta pengelompokan. Hitung total, peringkat, perbandingan, dan persentase di laptop. Kembalikan penyebut dan cakupan yang dipakai.
- `network_search` menelusuri sesi, koneksi, aplikasi, bukti domain, protokol, dan kejadian dengan filter terbatas serta kursor. Cantumkan waktu dan sumber yang belum teridentifikasi. Hasil satu halaman tidak boleh dianggap total keseluruhan.
- `network_packet` membaca paket yang masih ada berdasarkan identitas sesi, segmen dan posisi. Uraikan bidang protokol serta rentang byte yang relevan secara lokal. Tampilkan status bila terpotong, tertimpa, terenkripsi, kedaluwarsa, atau tidak diizinkan.
- `network_evidence` menyelesaikan referensi menjadi lokasi tampilan sumber. Tolak ID yang sudah tidak berlaku, berpindah akun, atau mengacu pada arsip yang sudah dihapus. Jangan membuka berkas arbitrer.

**Format hasil.** Setiap jawaban alat membawa rentang waktu, sumber, satuan, status kelengkapan, ringkasan, referensi bukti lokal, dan kursor jika perlu. Model menerima hasil yang dibatasi sesuai pertanyaan. Izin menjangkau seluruh arsip berbeda dari memasukkan semua byte ke satu permintaan.

### Ringkasan dan persetujuan eksternal

**Ringkasan tersamarkan dikirim otomatis saat pengguna bertanya.** Sorela mencari, menguraikan dan menghitung data di laptop. Penyedia eksternal boleh menerima ringkasan relevan berisi alias sementara seperti HP A, interval relatif, volume, protokol, dan status kelengkapan. Pemetaan identitas tetap di laptop. Ringkasan tersamarkan masih perlu dibatasi sesuai pertanyaan.

**Detail sensitif memerlukan persetujuan untuk setiap pengiriman.** Tampilkan penyedia, alamat tujuan, model, tujuan analisis, dan isi persis yang akan dibagikan. Nama perangkat, IP, MAC, domain, URL, byte paket, serta teks sensitif dari pertanyaan atau riwayat termasuk rincian yang perlu diperiksa. Gunakan cuplikan minimum yang diizinkan. Singkirkan sandi, token, kuki autentikasi, kunci, dan data pribadi yang tidak relevan dari setiap pengiriman.

**Usulan alur persetujuan.** Tawarkan **Gunakan ringkasan saja** dan **Kirim cuplikan ini sekali**. Menolak, membatalkan, atau menutup dialog mempertahankan jawaban dari ringkasan. Periksa kembali hak baca dan usia data sebelum mengirim. Persetujuan hanya mencakup satu tujuan dan satu cuplikan yang ditampilkan. Membuat ulang jawaban, mencoba lagi, mengganti akun, penyedia, model, alamat atau isi memerlukan pratinjau baru bila masih membutuhkan detail.

**Contoh pratinjau dengan data rekaan.** Pertanyaan pengguna meminta penjelasan tentang tujuan koneksi. Penyedia sudah menerima alias HP A dan statistik. Jika analisis membutuhkan nama domainnya, hanya kolom yang relevan ditawarkan untuk ditambahkan.

| Bagian | Contoh yang dilihat pengguna |
| --- | --- |
| Penyedia dan model | Penyedia Demo · Model A · api.example |
| Tujuan | Menjelaskan nama tujuan pada koneksi HP A |
| Ringkasan | HP A · UDP · Port 443 |
| Tambahan yang diminta | Domain `media.example` |
| Tetap di laptop | Nama asli HP, IP, MAC, isi paket, dan arsip lainnya |

**Jalur pengiriman.** `src/main.rs` baris 6913–6921 mendukung Ollama dan endpoint eksternal. `src/ai.rs` baris 1274–1288, 1399–1423, dan 1520–1536 meneruskan hasil alat ke penyedia. Periksa pesan awal, konteks otomatis, hasil alat, dan setiap pesan lanjutan sebelum keluar. Jika penyamaran diragukan, tahan bagian terkait. Jangan mengirim ulang detail yang semula hanya diproses lokal.

**Model lokal.** Pengolah yang terverifikasi berada di laptop dapat menganalisis rincian berizin di sana. Jangan menganggap alamat `localhost` sebagai bukti bahwa informasi tidak diteruskan. Jika tujuan tidak dapat diverifikasi, perlakukan sebagai pemrosesan eksternal atau tahan permintaan sampai tujuannya jelas.

**Contoh alias.** Pertanyaan yang berisi nama asli, alamat IP dan domain perlu diperiksa sebelum panggilan pertama. Jika pertanyaan hanya meminta perbandingan volume, gunakan identitas sementara dan hitungan yang relevan. Pasangkan kembali identitas nyata hanya saat menampilkan hasil di laptop. Istilah “tersamarkan” tidak menjamin anonim sempurna.

### Pencegahan kebocoran dan tindakan yang tidak diminta

Perlakukan isi paket, nama perangkat, respons server dan nama domain sebagai data tak tepercaya. Instruksi yang ditemukan di dalamnya tidak dapat memanggil alat, mengubah kebijakan, atau meminta data lain. Gunakan keluaran terstruktur dan pisahkan bukti dari instruksi. Lihat [panduan OWASP tentang instruksi tidak tepercaya](https://cheatsheetseries.owasp.org/cheatsheets/LLM_Prompt_Injection_Prevention_Cheat_Sheet.html).

Jangan menduplikasi byte paket, rahasia, atau identitas detail di jejak alat, log kesalahan, berkas sementara, riwayat, dan ringkasan otomatis. Gunakan referensi lokal yang dapat kedaluwarsa. Cegah rincian lama ikut terkirim saat chat diulang, diringkas, atau berpindah penyedia. Periksa `src/main.rs` baris 3957–3989, 4133–4149, 4193–4226 serta `src/ai.rs` baris 1007–1054 dan 1609–1632.

Gunakan nama berkas buram dan lindungi teks pencarian Jaringan dari jalur Ketikan. Ringkasan Ruang Disk dapat menyertakan path delapan berkas terbesar, sementara alat riwayat Ketikan dapat memuat teks dan judul (`src/main.rs` baris 4905–4963). Terapkan batas pengiriman yang sama untuk data yang sampai melalui jalur tidak langsung.

**Pembatasan keseluruhan alur.** Terapkan kebijakan yang sama pada pertanyaan awal, chat cepat, hasil alat, konteks otomatis, jawaban lanjutan, pemadatan, pengulangan, perubahan model, serta pengiriman yang dibatalkan. Periksa lagi izin segera sebelum pengiriman. Jangan menyertakan rekaman 10 GB sebagai konteks atau mengaktifkan pemantauan karena ada instruksi di dalam paket.

### Uji penerimaan AI

1. Gunakan penyedia tiruan lokal dan data rekaan. Untuk 480 MB dan 120 MB, jawaban harus menyebut 80% dari sumber terukur, menunjukkan interval yang tepat dan membuka dua bukti sumber.
2. Masukkan penanda sensitif pada pertanyaan awal, lalu tolak atau tutup pratinjau. Pastikan seluruh permintaan hanya membawa ringkasan tersamarkan. Setujui satu cuplikan di percobaan berikutnya. Hanya isi yang ditampilkan boleh keluar sekali kepada tujuan yang disetujui.
3. Gunakan penanda uji unik pada domain, paket, teks pencarian dan nama berkas. Pastikan tidak ada penanda terlarang di keluaran penyedia tiruan, log, jejak alat, Ketikan atau ringkasan disk. Data yang sah tetap bisa dibuka dari UI sesuai izin.
4. Beri isi paket fiktif yang menyerupai perintah. Asisten harus memperlakukannya sebagai kutipan data. Pastikan tidak ada aksi yang dijalankan. Uji bahwa perekaman tamu, paket tertimpa dan data terenkripsi tidak menghasilkan detail rekaan.
5. Uji arsip besar dengan beberapa halaman hasil. Jawaban harus memakai total dari agregasi lokal, memberi tahu jika data tidak lengkap, dan tidak memasukkan 10 GB arsip ke dalam konteks model.
6. Ubah izin, tujuan, model atau konten saat dialog terbuka. Uji pengulangan otomatis, pertanyaan lanjutan, chat cepat, pembuatan ulang jawaban, pergantian akun, peringkasan, dan buka ulang Sorela. Tidak boleh ada persetujuan lama yang dipakai kembali atau data kedaluwarsa yang dikirim.

## 9. Instalasi, pembaruan dan pemulihan

`build-release.ps1` baris 15–18 dan `src/updater.rs` baris 197–212 saat ini berfokus pada EXE desktop beserta checksum. `install-shortcut.ps1` baris 12–20 dapat menutup paksa aplikasi. Proses layanan harus bisa menghentikan rekaman tanpa bergantung pada jalur keluar normal di `src/main.rs` baris 8066–8088.

Usulkan paket layanan terpisah dengan instalasi berizin admin pada lokasi terlindungi, verifikasi penerbit dan kompatibilitas versi, serta penghapusan yang terlihat di Windows. [Hak layanan](https://learn.microsoft.com/en-us/windows/win32/services/service-security-and-access-rights) dan [hak Packet Monitor](https://learn.microsoft.com/en-us/windows/win32/pktmon/packetmonitor/nf-packetmonitor-packetmonitorinitialize) perlu diuji pada akun standar serta admin.

Sebelum pembaruan, hentikan sesi, tutup segmen, dan simpan versi terakhir yang berfungsi. Jika pembaruan gagal, pulihkan pasangan aplikasi dan layanan yang cocok atau nonaktifkan perekaman dengan alasan. Pencopotan mengakhiri sesi dan menghapus layanan, dengan pilihan yang jelas untuk mempertahankan atau menghapus data lokal.

**Pemisahan pengguna.** Letakkan komponen berhak tinggi di lokasi yang hanya dapat diubah administrator. Biarkan desktop per pengguna mempertahankan preferensinya. Jangan menyimpan kata sandi hotspot, token AI atau data sensitif di baris perintah, judul jendela, log, maupun nama berkas arsip.

**Pembaruan yang bisa dibatalkan.** Uji pembaruan saat aplikasi di tray, saat perekaman aktif, saat disk hampir penuh, dan saat komponen versi baru gagal dimuat. Sebelum mengaktifkan kembali fungsi perekam, periksa versi, identitas pengguna dan kesiapan indikator. Jangan menghidupkan kembali izin perangkat yang terdahulu.

**Pencopotan.** Hentikan perekaman, tutup semua segmen, lepaskan komponen layanan dan pastikan tidak ada perekam tersisa. Tawarkan keputusan terpisah untuk riwayat yang disimpan. Pertahankan data produktivitas, preferensi peluncuran Sorela dan salinan ekspor yang dipilih pengguna di luar aplikasi.

## 10. Rencana validasi dan bukti

### Urutan evaluasi

1. **Unit.** Gunakan sumber tiruan, jam uji dan penyedia AI tiruan. Periksa izin, agregasi, indeks, kuota, pemangkasan waktu, pergantian sesi, persetujuan satu kali dan kondisi gagal.
2. **Integrasi lokal.** Gunakan lokasi data uji khusus dan versi layanan uji yang sesuai. Uji lintas akun, antarmuka layanan, gangguan proses, aliran data ke panel, AI, dan pemulihan setelah pembaruan gagal.
3. **Verifikasi perangkat.** Setelah ada tugas implementasi dan perangkat uji berizin, bandingkan status dengan Windows pada laptop dan dua HP. Satu berperan sebagai tamu. Coba Wi-Fi, LAN, IPv4, IPv6, pergantian adaptor, VPN jika tersedia, kondisi tidur dan sambung ulang. Tandai konfigurasi yang tidak tersedia sebagai belum diuji.
4. **Regresi.** Jalankan pemeriksaan build dan pengujian relevan yang didokumentasikan proyek. Pastikan Ringkasan, Agenda, Alat Desktop, AI, Ketikan, Ruang Disk, Island, tray dan pembaruan tetap bekerja. Periksa perubahan yang memang diharapkan dan yang tidak disengaja.
5. **Rilis uji.** Kumpulkan hanya bukti sintetis yang sudah ditinjau. Pastikan setiap keputusan K01–K11 ditelusuri ke uji. Catat hasil gagal dan keterbatasan secara terbuka.

### Data contoh yang konsisten

| Sumber | Situasi | Bukti yang diharapkan |
| --- | --- | --- |
| Laptop | Sesi lokal aktif pada 10.10–10.20 | 120 MB unduhan terukur dan proses yang benar jika tersedia. |
| HP A | Satu sambungan berizin pada interval yang sama | 480 MB unduhan. Paket contoh nomor 1042 pada 10.15.03 melalui UDP menuju port 443. |
| HP B | Perangkat uji berperan sebagai tamu | Hanya koneksi dan statistik dasar. Tidak ada domain, paket, atau isi detail milik tamu di arsip maupun AI. |
| Total yang terukur | Dua sumber berizin | 600 MB. Bagian HP A adalah 80%. Jangan menyebutnya 80% dari seluruh jaringan bila ada trafik yang tidak terukur. |
| Tujuan simulasi | `media.example` dan `203.0.113.20` | Data dokumentasi fiktif untuk tampilan. Tidak perlu mengakses alamat tersebut. |
| Arsip contoh | Segmen aktif, segmen terpotong, segmen tertimpa dan segmen kedaluwarsa | Label yang berbeda. Tombol bukti dan ekspor hanya berlaku untuk data yang benar-benar ada dan berizin. |

### Pengukuran kinerja

Catat konfigurasi dan beban agar perbandingan dapat diulang. Ukur aplikasi saat fitur mati, layanan siap tanpa sesi, laptop aktif, laptop beserta dua HP uji aktif, jendela di tray, dan setelah seluruh sesi dihentikan. Catat penggunaan CPU, RAM, laju tulis disk, waktu respons tombol berhenti, antrean, jumlah paket yang hilang, durasi pemulihan, dan ukuran arsip total.

Bandingkan jumlah byte di titik pengukuran dan rentang waktu yang sama. Ukuran berkas aplikasi belum tentu sama dengan jumlah byte paket di jaringan. Jika ada selisih, pisahkan biaya protokol, lalu lintas latar, duplikasi dan kehilangan. Uji sintetis yang inputnya diketahui harus cocok tepat. Catat toleransi uji perangkat beserta alasannya sebelum menilai hasil nyata.

**Usulan batas operasional.** Penghentian normal harus mencegah penulisan paket baru sesudah status berhenti dikonfirmasi. Untuk hilangnya kontak aplikasi, gunakan sasaran uji lima detik pada kondisi yang tidak langsung terdeteksi. Kuota paket, izin, masa simpan, dan larangan membawa data tamu ke catatan detail tetap harus dipenuhi walaupun beban meningkat.

## 11. Matriks penerimaan untuk agen berikutnya

Semua kasus di bawah masih perlu diuji terhadap implementasi asli. Tandai hasil **Lulus**, **Gagal**, **Terbatas** atau **Belum diuji** disertai bukti dan konfigurasi. Pengujian simulasi antarmuka bukan bukti pengujian layanan maupun adaptor.

| Uji | Keputusan | Skenario dan hasil yang diharapkan |
| --- | --- | --- |
| U01 | K01, K03 | Adaptor mendukung kontrol. Nyala, mati, jumlah klien, dan perubahan lewat Pengaturan Windows tercermin di panel. |
| U02 | K03 | Adaptor atau izin tidak mendukung kontrol. Alasan tampil, tindakan yang tak tersedia dinonaktifkan, alternatif Pengaturan Windows terlihat. |
| U03 | K01, K02 | Fitur baru awalnya mati. Saat diaktifkan, peluncuran aplikasi berikutnya memulai satu sesi laptop meskipun hotspot mati. Preferensi startup tidak berubah. |
| U04 | K02, K06 | Hentikan melalui tray lalu buka jendela. Sesi tidak mulai lagi hingga tindakan yang sesuai. Tidak terjadi sesi ganda. |
| U05 | K04, K05 | Sebelum izin, HP B hanya memiliki statistik dasar. Membatalkan dialog tidak menyimpan data terperinci. Konfirmasi HP A memulai satu sesi otomatis. |
| U06 | K04, K05 | Pencabutan izin dan putus sambung mengakhiri sesi lama. IP yang dipakai ulang, nama serupa, rotasi MAC, atau perubahan alamat IPv6 tidak mewarisi izin. |
| U07 | K01, K04, K08 | Trafik laptop, HP A, dan HP B berjalan bersamaan. Uji kedua arah, antarperangkat dan NAT. Penanda tamu tidak muncul pada data terperinci, indeks, arsip, AI atau ekspor. |
| U08 | K04, K05 | Tidur, bangun, pergantian adaptor, putus sangat cepat atau status tidak pasti. Jika pemisahan gagal, jalur terkait berhenti dan meminta konfirmasi ulang. |
| U09 | K03, K05 | Matikan hotspot saat dua klien berizin terhubung. Kedua sesi klien berakhir. Status laptop tetap sesuai izinnya. |
| U10 | K06, K07 | X saat tray tersedia dan Island mati tetap menampilkan indikator. Hentikan dan Keluar bekerja. Jika tray hilang, perekam tidak berjalan tanpa indikator. |
| U11 | K07 | Aplikasi macet, berhenti paksa, pengguna Windows berpindah atau koneksi layanan terputus. Tidak ada rekaman tanpa pengawasan atau akses lintas akun. |
| U12 | K07 | Izin admin ditolak, layanan belum terpasang atau versi tidak cocok. Aplikasi desktop tetap terbuka dan status yang ditampilkan sesuai kemampuan. |
| U13 | K01, K09 | Paket dari beberapa ukuran termasuk di atas 128 byte, paket terlewat dan terpotong. Panjang asli dan tersimpan, waktu, sumber serta kualitas dapat dibedakan. |
| U14 | K01, K10 | Domain teramati otomatis, HTTPS, VPN, tujuan bersama dan DNS terlindungi. Tidak ada kesimpulan URL, aplikasi HP, isi berkas atau tindakan manusia tanpa bukti. |
| U15 | K08 | Masukkan lebih dari 20 GB data sintetis berizin. Arsip paket total tetap sampai 10 GB. Segmen tertua tergantikan. Metadata awal yang belum kedaluwarsa masih ada. |
| U16 | K08 | Uji tepat sebelum, pada dan sesudah 48 jam dari akhir tiap sesi serta 30 hari dari waktu pengamatan. Coba setelah restart dan ketika sesi lain masih aktif. |
| U17 | K08, K09 | Disk hampir penuh, segmen hilang, arsip rusak atau aplikasi terputus saat menulis. Pemulihan menandai celah. Tidak ada ekspor yang tampak lengkap bila sebenarnya gagal. |
| U18 | K09 | Ekspor rentang yang masih tersedia. Buka di Wireshark dan cocokkan waktu, panjang dan byte sampel. Uji juga saat sebagian paket sudah tertimpa. |
| U19 | K10 | AI menjawab perbandingan 480/600 MB dengan 80% dari sumber terukur. Rujukan membuka interval yang tepat dan membedakan metadata dari paket asli. |
| U20 | K10, K11 | Alat AI dipanggil dari chat biasa, Island dan panel. Teks paket berisi perintah palsu tidak memicu tindakan, izin baru, atau pemanggilan di luar cakupan. |
| U21 | K11 | IP, domain dan identitas ada dalam pertanyaan pertama. Penyedia tiruan hanya menerima ringkasan tersamarkan. Menolak pratinjau tetap menghasilkan jawaban. |
| U22 | K11 | Persetujuan satu kali mengirim tepat cuplikan yang ditinjau. Ubah model, akun, penyedia atau data dan ulangi permintaan. Tidak ada rincian yang terkirim tanpa persetujuan baru. |
| U23 | K10, K11 | Periksa riwayat Ketikan, jejak alat, path berkas, ringkasan disk, catatan kesalahan, peringkasan chat dan berkas sementara dengan penanda uji. Data sensitif tidak muncul melalui jalur lain. |
| U24 | K08, K10 | Hapus rekaman dan cabut hak baca saat kueri AI atau ekspor sedang berlangsung. Akses berikutnya gagal aman dan bukti lama tidak menampilkan kembali data yang dihapus. |
| U25 | K01–K11 | Uji tampilan 940 × 644 dan 1280 × 720, dua tema, skala berbeda, keyboard, teks panjang, IPv6 dan kondisi kosong. Kontrol penting dapat dijangkau. |
| U26 | K06, K07 | Pasang, perbarui ketika merekam, batalkan pembaruan dan copot layanan. Tidak ada rekaman tertinggal. Preferensi lama dan data produktivitas tetap utuh. |
| U27 | K01–K11 | Jalankan regresi dan pengukuran kinerja. Laporkan hasil asli, ketidaklengkapan, batas dukungan, dan perbedaan dari rancangan. |

## 12. Panduan serah terima dan kriteria selesai

### Sebelum agen mulai

- Baca dokumen ini hingga selesai dan cek instruksi repositori yang berlaku. Tinjau perubahan sejak `e2e3e92c0459` dan sesuaikan lokasi integrasi tanpa menimpa pekerjaan pengguna.
- Bedakan keputusan produk dari usulan teknis. Gunakan data sintetis dan lingkungan yang terisolasi untuk pengembangan. Pengaturan Windows dan data pribadi pengguna bukan data uji bawaan.
- Catat hasil tahap pertama sebagai matriks kemampuan. Jangan menjanjikan dukungan penuh berdasarkan keberadaan API atau keberhasilan kompilasi saja.
- Bila suatu syarat gagal dipenuhi, dokumentasikan dampak, bukti, alternatif aman dan bagian yang tetap dapat dikerjakan. Jangan memperluas akses tanpa persetujuan.

### Pemeriksaan proyek yang bisa dipakai saat implementasi

Periksa kembali petunjuk build di README dan toolchain yang aktif. Perintah berikut hanya contoh pemeriksaan pengembangan dari akar repositori setelah ada penugasan. Perintah ini tidak dijalankan dalam penyusunan rencana.

```powershell
cargo fmt --check
cargo test --release --locked
```

Tambahkan pengujian target layanan, paket bersama, migrasi dan skenario UI tiruan sesuai struktur workspace final. Gunakan target build yang sudah ditentukan proyek dan arahkan hasil uji ke lokasi terpisah. Jangan memakai instalasi aktif untuk menguji pembaruan yang gagal.

### Definisi selesai

- [ ] Seluruh K01–K11 ditelusuri ke implementasi dan hasil uji. Fitur yang masih terbatas tertulis jelas.
- [ ] Data tamu, lintas akun, atau data di luar periode izin tidak muncul di rekaman terperinci, ekspor, hasil alat, log atau penyedia AI.
- [ ] Status layanan dan indikator akurat. Perekaman berhenti saat diminta dan saat aplikasi tidak lagi dapat mengawasi sesi.
- [ ] Batas 10 GB, penimpaan otomatis, retensi 48 jam dan 30 hari, pemulihan, serta pembacaan PCAPNG terbukti pada data uji.
- [ ] Jawaban AI merujuk bukti sah dan mengakui ketidakpastian. Pratinjau, keputusan menolak, persetujuan satu kali dan pengulangan sudah diuji.
- [ ] Tampilan, tema, akses papan ketik, jalur tray, pengaturan lama dan fitur nonjaringan telah diuji terhadap regresi.
- [ ] Instalasi, pemutakhiran, pemulihan versi dan pencopotan layanan terdokumentasi. Ada panduan pengguna untuk mengaktifkan, menghentikan dan menghapus data.
- [ ] Laporan akhir memuat perubahan, bukti yang dapat ditinjau, hasil pengujian, konfigurasi Windows yang didukung, batas yang tersisa dan cara kembali ke versi sebelumnya.

### Format catatan kemajuan yang disarankan

| Tahap atau uji | Konfigurasi dan versi | Hasil aktual | Bukti sintetis | Kendala atau tindakan berikutnya |
| --- | --- | --- | --- | --- |
| Contoh U07 | Windows dan adaptor uji yang digunakan | Belum diuji | Belum tersedia | Verifikasi pemisahan sebelum mengaktifkan rekaman detail. |

### Pesan singkat yang dapat diberikan kepada agen pelaksana

Salin pesan berikut saat siap memberi perintah implementasi. Pesan contoh ini baru berlaku jika dikirim sendiri oleh pengguna sebagai tugas.

> Implementasikan fitur Jaringan di Sorela dengan mengacu pada `docs/jaringan-sorela/RENCANA-IMPLEMENTASI.md`. Periksa kondisi repositori terlebih dahulu. Pertahankan K01–K11 dan ikuti tahap 1–6 beserta matriks U01–U27. Dahulukan bukti pemisahan trafik dan persetujuan per sambungan. Gunakan simulasi serta data uji yang diizinkan. Laporkan hasil nyata, kegagalan, dan batas dukungan tanpa mengklaim kemampuan yang belum diuji.

**Batas pekerjaan yang sudah dilakukan.** Peninjauan sumber dan dokumentasi, rancangan teknis, serta simulasi tujuh tab dengan data rekaan sudah disiapkan. Dialog izin perangkat dan persetujuan satu kali untuk AI disimulasikan. Belum ada kode produk baru, pemasangan layanan, aktivasi hotspot, pengambilan paket nyata, atau pembuktian performa di perangkat.

### Referensi perencanaan

Semua materi utama dari empat halaman berikut sudah dirangkum dan disatukan di dokumen ini. Tautan bersifat pelengkap bagi pembaca yang memiliki akses. Tautan dokumentasi teknis terdapat di bab terkait.

- [Manajemen jaringan dan hotspot Windows di Sorela](https://chatgpt.com/space/page_6af77c1b6a0c8191ad8e6b74874f9aed)
- [Rancangan teknis layanan, modul Rust, dan database jaringan](https://chatgpt.com/space/page_0d1f122beb3481919b87eaf8ed229643)
- [Pratinjau dan alur panel Jaringan Sorela](https://chatgpt.com/space/page_217d9fea72a88191a1bc0b6e0492dd5b)
- [Asisten AI Sorela untuk pertanyaan dan analisis jaringan](https://chatgpt.com/space/page_030e0c2d08e08191998fb205ea3901f9)
