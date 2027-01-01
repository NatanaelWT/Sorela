# Pembaruan Jaringan Sorela 0.33.0

1 Januari 2027 · Windows 11 · Penyederhanaan antarmuka 7 tab menjadi 4 tab tenang tanpa mengurangi detail teknis

## Ringkasan Perubahan 0.33.0

- **4 tab utama yang mudah dipahami:** **`Beranda`** (kecepatan & grafik, kartu Hotspot Windows ringkas, perangkat aktif, situs teratas, dan bilah **`Lihat rincian teknis`** berisi distribusi protokol klik-untuk-filter + kuota arsip `10 GB`), **`Perangkat`** (gabungan kendali Hotspot, kartu `Laptop`, dan daftar klien dengan ikon seragam & label bahasa awam), **`Aktivitas`** (gabungan `Situs & Domain` & `Koneksi Langsung` dengan filter lanjutan, highlight baris aktif, dan panel detail samping kanan), serta **`Arsip & Paket`** (gabungan `Sesi Rekaman` dengan mode `Pilih` + tombol **`⋯`** vektor untuk `Kunci akses file` / `Hapus sesi`, dan `Inspektor Paket (Lanjutan)` 3-tab).
- **Inspektor Paket 3-tab & privasi lokal:** Memilih paket kini membuka tab **`Ringkasan`** berbahasa Indonesia sederhana (tanpa langsung membuka raw `Cookie`/`Authorization` maupun dump HEX). Tab **`Lapisan L2–L7`** dan **`HEX (Mentah)`** tetap 1 klik di sebelahnya, serta popover **`Filter Multi-Protokol`** melayang di atas tabel sehingga tidak mendorong atau memotong panel `HEX` maupun footer aplikasi. `PacketDetailModal` menyertakan strip peringatan lokal kuning pada panel HEX.
- **Konfirmasi AI & bahasa awam:** Menambahkan tombol **`Batal`** + `×` pada `NetworkDisclosureModal`, mengganti istilah teknis (`FIFO`, `MITM`, `Dasar`, `Tidak ditebak`, `Cabut baca`) menjadi bahasa Indonesia sehari-hari, serta tetap mempertahankan skema SQLite v2 dan protokol IPC v4 (`PROTO=4`) tanpa perubahan.
- **Verifikasi visual:** Audit QA 3 putaran di `940×644`, `1280×720`, dan `1600×900` (mode gelap & terang) menghasilkan **18/18 PASS (0 cacat)** dan seluruh unit test (`89/89` aplikasi + `21/21` layanan) lulus.

---

# Pembaruan Jaringan Sorela 0.32.0

31 Desember 2026 · Windows 11 · Rombak penuh antarmuka, arsip FIFO 10 GB tanpa kedaluwarsa waktu, protokol IPC v4, dan dissector pasif L2–L7

## Ringkasan Perubahan 0.32.0

- **Retensi tanpa batas waktu (FIFO 10 GB):** Menetapkan `TIME_EXPIRY_ENABLED = false` sehingga paket, koneksi, domain, dan sesi tidak pernah terhapus berdasarkan usia (`48 jam` / `30 hari`). Data hanya terhapus bila dihapus manual atau segmen tertua tertimpa saat kuota paket bersama `10_000_000_000` B penuh.
- **Dissector pasif L2–L7 (`src/network/dissect.rs`):** Klasifikasi dan pohon lapisan terstruktur untuk `Frame`, `Ethernet II` (termasuk VLAN 802.1Q), `ARP`, `IPv4`/`IPv6`, `ICMP`/`ICMPv6`, `TCP` (flag + opsi), `UDP`, `HTTP`/`WebSocket`, `TLS` (ClientHello SNI/ALPN), `QUIC`, `DNS` (kompresi nama `0xC0` aman dari siklus), `mDNS`, `DHCP`, `SSDP`, `NTP`, `SSH`, dll. Nilai `Cookie`, `Set-Cookie`, `Authorization`, dan `Proxy-Authorization` disembunyikan di pohon HTTP lokal (byte mentah tetap di HEX lokal dan tidak dikirim ke AI).
- **Skema arsip v2 & IPC v4 (`NETWORK_PROTO_VERSION = 4`):** Migrasi aman (`PRAGMA table_info`) menambahkan `link_type`, `app_proto`, `domain_hint`, `info`, `src_mac`, `dst_mac`, `host_hint`, dan `tcp_flags`, menormalisasi label lama `tls_sni` → `sni`, serta menyediakan indeks paginasi kursor `(ts, id)` tanpa batas 100–200 baris. Ekspor `.pcapng` mendukung segmen campuran `LINKTYPE_RAW` dan `LINKTYPE_ETHERNET`.
- **Rombak 7 tab Jaringan + `PacketDetailModal`:** Header dan badge responsif, grafik laju dengan sumbu Y/timestamp, distribusi protokol klik-untuk-filter, kartu `Laptop (Perangkat ini)` tersemat di `Perangkat`, filter multi-protokol 24 protokol (`+ Protokol ▾`), inspektor L2–L7 + HEX/ASCII top-left (dengan toggle `Pohon | HEX` di layar sempit `940×644`), centang sesi untuk ekspor terarah di `Riwayat`, dan jendela **Detail Penuh** hingga `64 KB`.
- **Catatan layanan SCM:** Setelah memperbarui `Sorela.exe` ke `v0.32.0`, jalankan `.\scripts\network-service.ps1 -Action Update` dari PowerShell Administrator agar layanan Windows ikut naik dari protokol `3` ke protokol `4`.

---

# Hasil pengujian Jaringan Sorela 0.31.1

31 Desember 2026 · Windows 11 · Pembaruan lokal pada aplikasi dan layanan

## Tindak lanjut saat perekaman dijeda

Setelah aplikasi dibuka ulang, layanan menerima sesi HP. Pemeriksaan sebelumnya keliru
mengenali daftar kosong yang ditampilkan Windows sebagai `Packet Filters:` diikuti
`None`. Layanan telah diperbarui dan berhasil memulai Packet Monitor pada sesi berizin.
Sebanyak 17 uji layanan lulus, termasuk uji format daftar kosong dan daftar yang berisi
filter lain. Hotspot tetap aktif selama pembaruan.

Pemeriksaan berikutnya menunjukkan bahwa Packet Monitor sudah memilih adaptor Wi-Fi
Direct yang aktif dan memasang filter HP, tetapi penghitungnya tetap nol. Lima ping
uji ke HP berhasil. Npcap yang sudah tersedia di komputer membaca kesepuluh frame
permintaan dan balasan pada adaptor yang sama saat memakai filter khusus HP tersebut.
Layanan yang diperbarui mengutamakan Npcap untuk hotspot jika pustaka tersedia, dengan
verifikasi adaptor dan sambungan sebelum membaca dan sebelum menyimpan. Build ini
lulus 17 uji layanan dan terpasang dengan checksum yang cocok.

Setelah HP tersambung kembali dan izinnya dikonfirmasi, layanan mulai menyimpan
paket pukul 16.43. Penghitung HP naik dari 0 ke 21, lalu ke 86. Unduh dan unggah
tercatat, Riwayat menunjukkan **tersedia**, dan 13 aliran diberi sumber `npcap`.
Pemeriksaan lanjutan membaca 8.932 paket di arsip. Penghitung paket laptop tetap
nol saat hotspot aktif. Uji berjalan tanpa mematikan hotspot atau membuka isi paket.

### Pembacaan arsip oleh Tanya AI

Saat layanan tersambung, alat Tanya AI membaca ringkasan, pemakaian, sesi,
koneksi, domain, serta metadata paket dari arsip layanan. Pembacaan berjalan
di latar belakang dan mengikuti pengaturan privasi Jaringan. Hasil dari
permintaan yang izinnya berubah dibuang sebelum diteruskan ke model. Model
eksternal menerima bidang yang disamarkan secara bawaan. Rincian sensitif
yang dipilih mengikuti dialog persetujuan.

Build desktop lulus 83 uji otomatis dan dua uji Windows yang dijalankan
terpisah. Uji Windows mendeteksi 1/8 perangkat dan mengukur p95 pengambilan
hasil sebesar 14 µs. Berkas desktop dan layanan terpasang cocok dengan
checksum di akar proyek.

### Verifikasi setelah Sorela dibuka ulang

Build desktop yang baru terpasang mulai berjalan pukul 17.01. Setelah izin HP
dikonfirmasi ulang, layanan membuat sesi HP baru dan Riwayat kembali menampilkan
**tersedia**. Arsip menyimpan paket dari dua arah dengan kuota 10 GB.
Pengamatan berikutnya mendapati satu jeda verifikasi sambungan. Status kembali
aktif pada sampel dua detik berikutnya, dan jumlah paket kemudian bertambah
dengan izin yang sama. Layanan melaporkan 89 paket terbuang pada pengamatan ini.

Pembacaan 15 panel terhadap arsip yang sedang terisi membutuhkan paling lama
175,81 ms di pekerja latar belakang, pada Packet Analyzer. Antrean dan
pengambilan hasil memiliki p95 2 µs dan maksimum 29 µs. Pengukuran render
sebelumnya sebesar 38,75 ms dilakukan pada data simulasi.

Uji endpoint AI tiruan di loopback menggunakan transport AI produksi dan
pembaca arsip layanan. Permintaan alat mengambil metadata paket, lalu endpoint
menerima jumlah sampel dan mengembalikan jawaban. Uji ini tidak memakai
penyedia eksternal atau membaca isi mentah paket.

## Temuan terbaru

| Pemeriksaan | Hasil |
| --- | --- |
| Ubin Windows | Windows menampilkan 0/8. [ClientCount](https://learn.microsoft.com/en-us/uwp/api/windows.networking.networkoperators.networkoperatortetheringmanager.clientcount) dan daftar klien dari WinRT juga mengembalikan nol. |
| Sisi privat hotspot | Satu adaptor Wi-Fi Direct aktif. Satu perangkat berstatus `Reachable`. Penghitung byte dari dan ke perangkat bertambah. Hotspot, berbagi internet dan WLAN AutoConfig berjalan. Belum ada bukti bahwa pengacakan MAC, driver atau sambungan internet menyebabkan selisih hitungan. |
| Izin dan layanan | Aplikasi 0.31.1 memakai protokol 3. Layanan lama 0.30.4 hanya mendukung protokol 2. Izin tersimpan lokal, tetapi layanan lama tidak dapat memulai sesi perekaman. |
| Pembaruan | Setelah persetujuan administrator, layanan diperbarui menjadi 0.31.1 dengan protokol 3. Status Windows `Running`, jenis mulai `Manual`. Salinan terpasang cocok dengan checksum hasil build. Akun biasa dapat menghubungi layanan. |
| Sesi terdahulu | Sesi HP berakhir dengan alasan `identity_changed` sebelum layanan diperbarui. Sorela tidak menerapkan kembali izinnya. Saat hanya sesi laptop aktif dan hotspot menyala, layanan mengembalikan `laptop_paused_hs`. |

## Perbaikan

- Perubahan keterjangkauan saja tidak memindahkan identitas perangkat. Perubahan alamat atau bukti koneksi ulang hanya membatalkan sesi HP terkait. Penggantian adaptor tetap membatalkan sesi hotspot. Entri yang hanya tersisa di cache tidak dapat dipakai untuk memberikan izin.
- Status **Merekam** mengikuti konfirmasi sesi dan kesehatan perekam. Aplikasi membedakan sesi yang memperoleh izin, perekaman yang dijeda, dan layanan dengan protokol berbeda.
- Layanan memeriksa ulang bukti sambungan dan membatalkan perekaman jika filter izin gagal. Layanan menolak memulai pada status Packet Monitor yang tidak dikenal. Pekerjaan yang selesai setelah izin dicabut tidak diteruskan ke arsip.
- [Dokumentasi Windows tentang status tetangga](https://learn.microsoft.com/en-us/windows/win32/api/nldef/ne-nldef-nl_neighbor_state) menjelaskan mengapa entri `Stale` tidak dapat menjadi satu-satunya bukti perangkat masih aktif.

## Memeriksa HP setelah pembaruan

1. Simpan pekerjaan lalu pilih **Keluar** dari ikon Sorela di tray. Tombol X hanya menyembunyikan jendela. Buka lagi Sorela agar proses memakai pembaruan. Hotspot boleh tetap menyala.
2. Di **Jaringan → Perangkat**, cocokkan HP yang terhubung. Untuk HP yang memang diizinkan, pilih **Catat izin… → Konfirmasi izin** sekali untuk sambungan itu. Bila perangkat belum terverifikasi, gunakan internet lewat Wi-Fi HP agar Windows memperbarui informasi sambungannya.
3. **Izin tercatat** berarti izin tersimpan. **Merekam** berarti layanan telah mengonfirmasi sesi dan perekam aktif. Periksa kembali setelah ada aktivitas dan satu siklus penyimpanan. Di **Riwayat**, cari baris HP dengan waktu mulai yang baru dan status paket **tersedia**. Status **tanpa paket** berarti belum ada paket tersimpan untuk sesi itu.
4. Jika hanya sesi laptop yang aktif dan hotspot menyala, perekaman paket laptop dijeda untuk menghindari pencampuran trafik. Bila sesi HP berakhir, periksa kembali sambungan sebelum mengizinkan pemantauan. Izin yang sudah berakhir tidak dipulihkan otomatis.

## Verifikasi terkini

| Pengujian 0.31.1 | Hasil pada mesin uji |
| --- | --- |
| Build rilis terkunci | 82 uji aplikasi dan 16 uji layanan lulus. Tiga uji perangkat keras yang dijalankan terpisah juga lulus. |
| Deteksi saat hotspot menyala | Kedua komponen membaca 1/8 dan satu baris perangkat dalam pemeriksaan langsung. Jalur pemantauan latar belakang memperoleh penghitung adaptor. Uji ini tidak memberi izin perekaman. |
| Pengambilan hasil di utas antarmuka | Pada 12 siklus pemeriksaan, persentil ke-95 untuk mengambil hasil dari pekerja latar belakang adalah 16 µs, maksimum 125 µs. Pengukuran ini tidak mencakup waktu menggambar halaman. |
| Uji antarmuka terisolasi | 89 tangkapan layar. Delapan kali navigasi dan penyegaran memerlukan 1,12–2,20 ms per pemanggilan. Satu pengukuran hingga gambar siap memerlukan 38,75 ms. Data simulasi, tanpa mengubah izin perangkat fisik. |
| Alur izin simulasi | Dialog bisa dibatalkan, lalu dibuka lagi. Konfirmasi menambah sesi dan membuat catatan riwayat aktif. Pencabutan izin menutup sesi yang sama dan memperbarui tampilan. |

**Pemeriksaan awal pukul 14.50.** Windows melaporkan nol klien saat adaptor menunjukkan satu perangkat yang baru terjangkau dan lalu lintas dua arah. Sesi HP lama tersimpan secara lokal dari pukul 14.22 hingga 14.29 dengan nol paket. Hasil perekaman setelah pembaruan tercatat di bagian tindak lanjut.

**Berkas terpasang.** Aplikasi dan layanan di komputer cocok dengan salinan rilis dan berkas SHA-256 di akar proyek. Protokol tetap versi 3.

Uji pada dua klien rekaan mencakup perubahan status sementara, koneksi ulang dengan alamat yang sama, dan penggantian IP. Uji layanan menolak perangkat yang tidak terkonfirmasi dan alamat yang berubah. Uji sesi fisik perlu dibedakan dari pengujian ini. Keberhasilan pemeriksaan layanan saja tidak membuktikan paket telah tersimpan.

---

# Riwayat 0.31.0

31 Desember 2026 · Windows x64 · Peningkatan di atas 0.30.4

## Perbaikan Utama pada 0.31.0

- **Deteksi perangkat stabil (hilang-muncul diperbaiki).** Sebelumnya `interfaces.rs` membuang tetangga `NlnsStale`, sehingga HP yang diam ~15–45 detik langsung dianggap `disconnected` (`S-...` berhenti dalam 0–9 detik di `network.sqlite3`). Sekarang Sorela:
  - Membaca `Microsoft-Windows-WLAN-AutoConfig/Operational` (`EventID 20019` asosiasi + `11004`/`8003`/`8008` berhenti) langsung lewat API `wevtapi.dll` tanpa PowerShell, sehingga perangkat terdeteksi terus dan waktu mulai sambungan (`connected_since`) sesuai realitas.
  - Mempertahankan status `NlnsStale` dan *grace window* 90 detik pada adaptor hotspot `LUID` yang sama.
  - Ketika ubin Windows menunjukkan 0/8, pembaca Sorela mendeteksi satu perangkat pada 12 sampel. Penyebab Windows melaporkan nol belum diketahui.
- **Perekaman trafik nyata per perangkat (`PktMon.exe`).**
  - Menambahkan `src/network/capture.rs` di `sorela-network-service.exe` (`NETWORK_PROTO_VERSION = 3`).
  - Memfilter di tingkat kernel (`pktmon filter add -m <MAC>`) dan verifikasi header Ethernet per MAC untuk membatasi paket ke perangkat berizin. Keberhasilan pemisahan pada dua HP fisik masih perlu dibuktikan.
  - Mendukung pembacaan PCAPNG (`if_tsresol` µs/ns) untuk `pktmon etl2pcap`, menghitung `rx_bytes`/`tx_bytes` IP akurat, aliran 5-tuple, DNS, TLS SNI, nama DHCPv4 Option 12, dan arsip segmen bergulir 10 GB.
  - Menghubungkan `ServiceLink` multi-sesi (`Laptop` + semua `HotspotClient` berizin) serta pembacaan data, hapus, cabut akses, dan ekspor PCAPNG terpotong (*chunked*) dari layanan lewat Named Pipe.
  - Memperbaiki *race* startup sehingga sesi laptop otomatis promosi ke `Merekam` setelah layanan merespons.
- **Perbaikan layout Tentang & Donasi.** Baris profil pembuat (`NW · Natanael Wijaya Tiono · Buka GitHub`) pada `ui/about.slint` diperbaiki tingginya agar rata tengah vertikal di mode gelap, terang, dan sempit (`940px`).
- **Status verifikasi `0.31.0` sebelum pembaruan SCM Admin:** `81/81` tes aplikasi + `15/15` tes layanan lulus tanpa peringatan, `STATUS=VERIFIED PROTO=3`, dan diagnostik live `FLIP` lulus `12/12`. Pembaruan biner layanan di `C:\Program Files\Sorela\NetworkService` dan uji perekaman `PktMon` langsung pada HP memerlukan PowerShell Administrator (`.\scripts\network-service.ps1 -Action Update`).

---

# Riwayat 0.30.4

31 Desember 2026 · Windows x64 · Dibandingkan dengan versi 0.30.1

## Temuan di laptop

- **Jendela tersendat.** Versi lama menjalankan empat proses PowerShell untuk memeriksa kemampuan Windows dan satu lagi untuk membaca hotspot. Tiga pengukuran gabungan memerlukan 2.701, 2.287 dan 2.327 milidetik. Pekerjaan itu berulang setiap dua detik pada jalur antarmuka. Dua dari empat pemeriksaan respons jendela versi lama kehabisan waktu pada 3,5 detik.
- **Hotspot menampilkan 0/8.** Saat hotspot aktif, API tethering melaporkan nol dan tidak memberikan baris klien. Adaptor Wi-Fi Direct aktif memperlihatkan satu tetangga IPv4 yang dapat dijangkau. Pada 12 sampel awal, pembaca baru mengembalikan satu baris dan 1/8. Dalam pengujian yang lebih panjang sebelum pemeriksaan ulang ditambahkan, 55 dari 60 pembacaan menunjukkan 1/8. Pemeriksaan khusus terhadap 155 sampel berikutnya menemukan satu peralihan dari status dapat dijangkau ke `Stale` yang menurunkan hitungan sementara ke nol. Pengujian ini tidak membuka sesi perekaman atau mengubah status hotspot.
- **Laju unggah.** Versi sebelumnya menghitung unggah sebesar 15% dari laju gabungan. Versi baru membaca masing-masing penghitung 64 bit untuk arah masuk dan keluar. Indikator ini mencakup adaptor fisik. Angka tersebut tidak mewakili volume satu HP.
- **Respons sesudah perbaikan.** Pada jendela Sorela 0.30.2 yang sedang berjalan, 168 pemeriksaan selama delapan detik selesai tanpa kehabisan waktu. Persentil ke-95 sebesar 0,41 ms dan nilai tertinggi 0,83 ms. Pemeriksaan ini mengukur respons antrean pesan Windows. Pengukuran membuka tab tercantum terpisah di bawah.
- **Trafik hotspot.** Pada 0.30.3, tab Hotspot menampilkan total data dari perangkat dan ke perangkat sejak awal pengamatan. Pengujian langsung mendapati penghitung kedua arah pada adaptor Wi-Fi Direct. Nilai mencakup semua perangkat dan lalu lintas lokal pada adaptor itu. Sorela menyimpan total ini di memori dan menyertakan jumlah serta durasi pengamatan dalam ringkasan AI bila akses diizinkan.

## Cara kerja dan batas deteksi

Jendela mengirim permintaan tanpa menunggu Windows. Pembacaan status, komunikasi layanan dan pencarian riwayat memakai pekerja terpisah. Bila pembacaan sebelumnya masih berjalan, penyegaran berkala tidak ditumpuk. Hasil riwayat dengan filter, generasi sesi atau izin yang sudah berubah diabaikan.

Saat hotspot menyala, Sorela mencocokkan daftar klien WinRT dengan [tabel tetangga Windows](https://learn.microsoft.com/en-us/windows/win32/api/netioapi/nf-netioapi-getipnettable2). Jalur tambahan ini hanya dipakai bila ada satu adaptor virtual hotspot aktif dengan alamat gateway privat yang sesuai. Entri dari jaringan utama, alamat lokal, multicast, broadcast dan entri usang diabaikan. Sorela tidak mengirim permintaan ke perangkat untuk mendeteksi keberadaannya.

Untuk mengurangi kedipan angka ke nol, pekerja latar belakang memeriksa kembali hasil kosong bila sebelumnya hanya ada tamu yang terdeteksi lewat adaptor. Jeda pemeriksaan bertahap berjumlah maksimal 1,95 detik di luar waktu respons Windows. Angka hanya dipulihkan jika ada bukti baru. Saat hotspot mati, adaptor tidak terverifikasi atau sudah ada izin maupun dialog izin, pemeriksaan ini dilewati. Jeda pengamatan memutus kelanjutan izin sekalipun HP yang sama muncul kembali. Saat Windows belum dapat memastikan perangkat masih ada, Sorela tidak menganggap entri lama sebagai perangkat aktif.

**Terdeteksi** berarti ada bukti lokal dari adaptor. Perangkat yang diam dapat hilang dari daftar atau terlambat hilang setelah putus. Nama HP tidak selalu diberikan Windows. Alamat IP dan MAC membantu pengguna mengenali perangkat. Identitas yang meragukan tidak cukup untuk memulai perekaman detail. Status **Izin tercatat** menunjukkan keputusan pengguna untuk sambungan saat itu.

Pada pengujian 0.30.3 selanjutnya, adaptor hotspot tetap aktif. Windows memberi status `Incomplete` dan penghitung byte yang diterima tidak bertambah dalam 23 interval pengamatan. Versi tersebut menampilkan 0/8. Hasil tersebut tidak memastikan apakah HP terputus atau sedang diam. Tidak ada tindakan menyalakan ulang hotspot atau memutus perangkat selama pengujian.

Mulai 0.30.4, bila satu-satunya bukti adalah entri privat dengan alamat perangkat yang valid tetapi berstatus `Incomplete` atau `Stale`, jumlah klien ditampilkan sebagai **Belum terbaca**. Sorela tidak membuat baris perangkat atau izin dari entri itu. Dalam pemeriksaan berikutnya, Windows melaporkan `Unreachable` dalam 24 sampel, tanpa pertambahan byte dari perangkat. Angka saat itu 0/8. Belum ada konfirmasi dari sisi HP mengenai status Wi-Fi pada saat pemeriksaan tersebut.

Kartu **Dari perangkat** memakai selisih byte yang diterima adaptor hotspot. **Ke perangkat** memakai selisih byte yang dikirim adaptor. Sampel pertama menetapkan titik awal. Tanda **—** berarti selisih belum dapat diukur. Pengukuran dimulai ulang saat hotspot mati, adaptor berubah, nilai penghitung mundur atau jeda antarsampel melewati enam detik. Membuka tab setelah hotspot dinyalakan tidak memulihkan jumlah byte sebelum pengamatan pertama.

## Bukti dan keterbatasan

| Aspek | Bukti yang tersedia | Batas |
| --- | --- | --- |
| Antarmuka | Simulasi Slint menghasilkan 83 gambar. Delapan pengukuran buka dan segarkan membutuhkan 1,265–3,382 ms untuk pemrosesan perintah pada 0.30.3. Satu pengukuran hingga penggambaran mengambil 49,21 ms. | Data simulasi. Waktu penggambaran berbeda dari waktu menunggu sampel Windows. |
| Pencarian riwayat | Uji 100.000 koneksi rekaan dan 501 permintaan filter berturut-turut. Hanya pencarian pertama dan terakhir dijalankan. Hasil terakhir memuat 120 baris sesuai filter. Waktu terlama untuk mengirim permintaan atau memeriksa hasil sebesar 0,161 ms. | Pekerjaan latar belakang selesai dalam 677 ms pada mesin ini. Durasi dapat berubah mengikuti ukuran basis data dan beban komputer. |
| Pemantauan laptop | Pengaturan awal mati. Sesi laptop berizin menyimpan sampel TCP IPv4 dan IPv6 dan selisih penghitung adaptor saat hotspot terkonfirmasi mati. Pengujian basis data menolak penulisan terlambat dan mencegah penghitungan ganda. | Koneksi singkat dapat luput di antara sampel. Penguraian IPv6 dan penyamaran alamat dengan port diuji menggunakan data rekaan. Saat hotspot menyala atau status belum diketahui, pencatatan laptop dijeda untuk menghindari atribusi trafik tamu. |
| Izin dan sesi | Uji sambung ulang, cabut izin, penutupan sesi, perubahan identitas, dan waktu deteksi awal. Tombol X mempertahankan sesi berjalan bila ikon tray tersedia. Keluar penuh mengakhiri sesi. | Belum diuji dengan dua HP fisik atau melalui siklus tidur pada perangkat ini. |
| Layanan | Versi 0.30.4 diuji melalui dua rangkaian masing-masing 22 permintaan serta pemeriksaan langsung dari akun biasa ke layanan Windows. Pengujian 0.30.3 mengulangi 33 permintaan berurutan sebanyak 20 kali. Saat pipa lokal belum siap, aplikasi mencoba membuka koneksi kembali sebelum mengirim isi permintaan. Layanan menolak permintaan tanpa izin dan pemisahan yang belum terbukti. Sesi uji terbatas berakhir sendiri sebelum permintaan berikutnya saat detak aplikasi tidak diterima. | Layanan 0.30.4 terpasang dan berjalan dengan jenis mulai Manual. Pembaruan, pemulihan dan pencopotan melalui Windows Service Control Manager belum diuji. |
| Arsip dan analisis | Uji kuota kecil, masa simpan, pembacaan HEX, pencabutan hak baca dan ekspor. Ekspor berjalan di latar belakang. Uji pembatalan karena perubahan izin mempertahankan berkas tujuan sebelumnya, menolak ekspor bersamaan dan membersihkan berkas sementara. Tiga paket rekaan dibuka ulang di tshark dengan panjang terekam 63, 63 dan 31 byte. | Kuota 10 GB belum diuji penuh. Sumber paket langsung, pengukuran per HP dan pencatatan otomatis domain dari trafik nyata belum tersedia. |
| Asisten AI | Alat baca memeriksa izin. Ringkasan disamarkan. Cuplikan yang disetujui dikirim terpisah dari riwayat, tanpa putaran alat lanjutan atau percobaan ulang otomatis. | Enam pengujian lokal menyimulasikan format OpenAI, Gemini, dan Anthropic dengan HTTP 200 dan 503. Setiap kasus menerima satu permintaan tanpa riwayat lama. Layanan AI eksternal tidak dihubungi. |

## Hubungan aplikasi dan layanan pada 0.30.4

Sebelumnya, aplikasi hanya memeriksa versi layanan dan mengirim tanda aktif. Sekarang aplikasi memakai protokol versi 2. Setelah sesi laptop tersimpan dan izin berlaku, aplikasi meminta layanan memulai satu sesi terbatas. Status **sesi laptop** baru muncul setelah layanan memberikan ID sesi. Layanan tidak menerima tanda aktif dari instans lain atau untuk sesi lama. Pengguna yang mencabut akses saat pemeriksaan awal masih berlangsung membatalkan permintaan mulai yang tertunda.

Uji melalui 22 permintaan lokal ke proses terpisah memeriksa keadaan sebelum izin, mulai, perpanjangan, penolakan kendali dari instans lain, penggantian sesi, penonaktifan, dan keluar aplikasi. Tiga sesi uji ditutup dengan alasan `session_changed`, `user_disabled`, dan `app_exit`. Dalam uji terpisah, layanan menolak permintaan tanpa izin dan pemisahan tamu yang belum terbukti. Sesi yang tidak lagi memperoleh tanda aktif sudah ditutup di basis data layanan sebelum permintaan berikutnya.

Pengujian kedua menghubungkan pengelola desktop dengan proses layanan rilis melalui pipa lokal khusus uji. Pengujian mengaktifkan pemantauan pada basis data rekaan tanpa menjalankan pembaca koneksi. Dua kali mengaktifkan pemantauan tetap menghasilkan satu sesi. Ketiga sesi pada proses layanan ditutup dengan alasan `user_disabled`, `read_revoked`, dan `app_exit`. Saat proses layanan uji berakhir dengan sesi masih aktif, catatan ditutup dengan alasan `service_shutdown`.

Layanan menyimpan status sesi terbatas. Aplikasi desktop masih mengumpulkan metadata TCP laptop dan selisih byte adaptor sesuai izin. Penyimpanan paket langsung belum aktif. Ketika layanan tidak ada, pemantauan lokal tetap dapat dipakai sesuai batas di atas. Dengan persetujuan pengguna, layanan 0.30.4 dipasang melalui Windows Service Control Manager. Hasil verifikasi pada laptop ini meliputi hal berikut.

- Layanan `SorelaNetworkService` berstatus **Running** dengan jenis mulai **Manual** dan pemilik pipa sesuai akun Windows pengguna. Checksum SHA-256 aplikasi serta layanan terpasang cocok dengan hasil build.
- Akun biasa dapat memeriksa versi dan status melalui pipa lokal. Layanan menolak protokol lama dan menolak permintaan tanpa persetujuan dengan kode `consent_required`.
- Pada satu putaran berisi 20 permintaan baca lokal, median waktu balasan 5,83 ms dan waktu maksimum 6,11 ms. Jumlah sesi aktif tetap nol sebelum dan sesudah pengujian. Tidak ada lalu lintas pengguna yang direkam dalam pengujian ini.
- Jenis mulai Manual berarti layanan perlu dijalankan kembali setelah Windows dimulai ulang. Pemasangan tidak mengubah preferensi mulai otomatis aplikasi desktop.

## Hasil uji rilis

Pada 0.30.4, sebanyak 94 pengujian otomatis lulus, terdiri atas 81 pengujian aplikasi dan 13 pengujian layanan. Pemeriksaan langsung Windows dijalankan terpisah karena hasilnya mengikuti perangkat yang tersedia. Uji pemeriksaan ulang membuktikan bahwa angka nol permanen tetap nol, sedangkan angka satu hanya kembali setelah ada pembacaan baru. Pengujian dengan pergantian keadaan Windows yang dikendalikan pada HP fisik masih diperlukan untuk memastikan hasil pada seluruh siklus sambung ulang.

## Mengulangi pemeriksaan

Gunakan direktori build dan direktori uji yang terpisah dari data pengguna. Perintah berikut dijalankan dari akar proyek.

```powershell
$env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'SorelaBuild\target'
cargo test --release --locked
cargo test --release --locked -- --ignored --nocapture --test-threads=1
.\scripts\network-service.ps1 -Action Status
.\scripts\network-service.ps1 -Action Verify
```

Pengujian bertanda `ignored` di atas membaca status perangkat secara lokal dan mencetak jumlah serta waktu. Jalankan hanya pada komputer uji yang diizinkan. Untuk inspeksi tampilan gunakan fitur `ui-test` dengan direktori `RK_SHOTS` tersendiri. Bangun kembali versi produksi tanpa fitur tersebut sebelum mengganti aplikasi pengguna.

Verifikasi biner memeriksa checksum bila tersedia, hasil pemeriksaan mandiri, kesiapan basis data sementara, dan kecocokan protokol. Pengujian menolak checksum yang sengaja dibuat salah. Skrip pemasangan memerlukan administrator. Tindakan `Install` mendaftarkan layanan dengan jenis mulai manual dan menjalankannya untuk sesi Windows saat itu. Tindakan `Update` mempertahankan pemilik dan keadaan berjalan kecuali administrator memilih pemilik lain secara eksplisit. Layanan yang berjalan tetap memerlukan izin pemantauan aplikasi. Pemasangan telah diuji pada SCM asli. Pembaruan dan pemulihan belum dijalankan di laptop ini.

## Peta kode

| Modul | Fungsi |
| --- | --- |
| [`src/network/core.rs`](../../src/network/core.rs) | Kontrak protokol IPC berversi (`NETWORK_PROTO_VERSION = 2`), kuota `10_000_000_000` B (10 GB desimal), retensi `48 jam` / `30 hari`, timeout heartbeat `5 dtk`, validasi MAC/IP/nama berkas buram, dan estimasi durasi arsip. |
| [`src/network/pcapng.rs`](../../src/network/pcapng.rs) | Penulis/pembaca **PCAPNG** murni Rust (SHB, IDB, EPB), *parser* pasif IPv4/IPv6/TCP/UDP/DNS/TLS SNI (tanpa sertifikat/MITM), deteksi `Terpotong`, *HEX dump* gaya Wireshark, dan ekspor rentang tersedia. |
| [`src/network/store.rs`](../../src/network/store.rs) | Database **`network.sqlite3`** terpisah dari `sorela.sqlite3` dengan foreign key, indeks pencarian, segmen buram (`sorela-net-archive/seg-*.sng`), penimpaan otomatis tertua (10 GB), retensi 48 jam & 30 hari per pengamatan, *crash recovery* tanpa menghidupkan izin lama, `read_revoked`, agregasi lokal, ekspor PCAPNG, dan penghapusan terkontrol. |
| [`src/network/sessions.rs`](../../src/network/sessions.rs) | Sesi laptop dimulai saat peluncuran bila sudah diaktifkan. Membuka tray setelah berhenti tidak memulai sesi baru. Tiap sambungan ulang mendapat identitas baru. Pencabutan izin, hotspot mati atau hilangnya detak aplikasi mengakhiri sesi terkait. |
| [Pemeriksaan Windows](../../src/network/windows_net.rs), [hotspot](../../src/network/hotspot.rs), [adaptor](../../src/network/interfaces.rs) | API WinRT, daftar koneksi dan tabel tetangga Windows. Deteksi lewat adaptor terbatas pada jaringan privat hotspot yang teridentifikasi. |
| [Pekerja latar belakang](../../src/network/worker.rs) | Pemeriksaan berkala, komunikasi layanan, pembacaan riwayat sesuai tab dan pencatatan metadata ketika diizinkan. |
| [Pengendali sesi layanan](../../src/network/service_link.rs) | Urutan pemeriksaan, mulai, perpanjangan dan berhenti. Membatalkan permintaan yang tertinggal saat izin berubah. |
| [`src/network/ipc.rs`](../../src/network/ipc.rs) | Named pipe Windows (`PIPE_REJECT_REMOTE_CLIENTS` + SDDL untuk `SYSTEM` dan SID pengguna pemilik) dengan batas frame `4 MiB`. |
| [`src/network/disclosure.rs`](../../src/network/disclosure.rs) | Alias sementara (`Laptop`, `HP A`, ...), penyamaran IPv4/IPv6/MAC/URL/domain/kredensial/hex, pembungkus anti *prompt injection* `[DATA_TAK_TEPERCAYA]`, persetujuan satu kali terikat `(provider, model, endpoint, snippet_hash, access_gen)`. |
| [`src/network/mod.rs`](../../src/network/mod.rs) | Koordinator desktop (`NetworkManager`) dengan mode nyata & simulasi deterministik untuk `ui-test`. |
| [`src/bin/sorela-network-service.rs`](../../src/bin/sorela-network-service.rs) | Biner layanan pendamping terpisah (`--version`, `--check`, `--selftest`, `--run-pipe`, `--service`). |
| [`scripts/network-service.ps1`](../../scripts/network-service.ps1) | Skrip admin (`Status`, `Verify`, `Install`, `Update`, `Rollback`, `Uninstall`, `-RemoveData`) ke `C:\Program Files\Sorela\NetworkService` dengan pembatasan akses data, verifikasi biner dan pemulihan jika pembaruan gagal. |
| [`ui/network.slint`](../../ui/network.slint), [`ui/tools_hub.slint`](../../ui/tools_hub.slint), [`ui/ai.slint`](../../ui/ai.slint), [`ui/app.slint`](../../ui/app.slint) | Halaman **Jaringan** (indeks `16`, kartu ke-5 di Alat Desktop), 7 tab (**Ringkasan, Koneksi, Hotspot, Perangkat, Aktivitas web, Packet Analyzer, Riwayat**), modal izin perangkat, modal pratinjau AI satu kali, modal hapus rekaman, dan kontrol privasi `Akses Jaringan (baca)`. |
| [`src/native.rs`](../../src/native.rs) | Menu tray menampilkan indikator sesi jaringan aktif, **`Buka Jaringan`**, dan **`Hentikan perekaman`** (tidak mematikan hotspot). |
| [`src/ai.rs`](../../src/ai.rs), [`src/main.rs`](../../src/main.rs) | 5 alat baca saja (`network_overview`, `network_usage`, `network_search`, `network_packet`, `network_evidence`), penyaringan path arsip dari ringkasan Ruang Disk, dan penyamaran riwayat/prompt sebelum dikirim ke penyedia eksternal. |
