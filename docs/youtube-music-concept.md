# YouTube Music di Sorela

Rancangan awal untuk Windows. Implementasi yang sekarang ada di `docs/youtube-music.md`. Batas login Google dan syarat identitas sesi Island yang berhasil diterapkan dijelaskan di dokumen implementasi itu. Bagian roadmap di bawah masih mencatat tujuan rancangan dan tidak boleh dibaca sebagai kemampuan yang sudah tersedia.

## Alur utama

1. Buka **YouTube Music** tepat di bawah WhatsApp. Sorela baru menyiapkan satu WebView2 saat menu pertama kali dipilih.
2. Cari dan putar lagu melalui halaman resmi. Pencarian, rekomendasi, pustaka, antrean, dan daftar putar tetap dikelola YouTube Music sesuai akses akun.
3. Pindah ke Agenda atau WhatsApp. Sorela mempertahankan pemutar yang sama. Selama situs mengizinkan pemutaran berlanjut, musik tetap terdengar. Ikon kecil di sidebar menandakan ada audio.
4. Dari Island, klik judul untuk kembali ke halaman musik. Klik tombol putar atau jeda untuk mengontrol sesi yang teridentifikasi tanpa membawa jendela ke depan.
5. Klik **×** untuk menyembunyikan Sorela ke tray bila tersedia. **Tutup pemutar** menghentikan sesi musik internal dan membebaskan WebView musik. **Keluar dari Sorela** juga menutup pemutar internal. Pemutar di browser eksternal tetap dikelola browser.

## Tampilan

| Area | Perilaku yang diusulkan |
| --- | --- |
| Sidebar | Ikon musik, label YouTube Music, dan indikator audio. Saat sidebar diringkas, ikon tetap dapat diklik. |
| Halaman musik | Satu bilah ringkas dengan Kembali, Maju, Muat ulang, Bisukan, dan menu lainnya. Sisanya untuk situs resmi, termasuk kontrol pemutar bawaan. |
| Menu lainnya | Buka di browser, Tutup pemutar, Pengaturan, dan Lupakan profil dengan konfirmasi terpisah. |
| Island ringkas | Pakai area media yang sudah ada. Tampilkan judul pendek, tombol sebelumnya, putar atau jeda, dan berikutnya jika didukung. |
| Island diperluas | Judul, artis, sumber, waktu dan progres jika tersedia. Sembunyikan informasi yang tidak diberikan oleh sesi. |
| WhatsApp masuk | Kartu tampil sesuai antrean dan privasi WhatsApp. Klik kartu membuka chat. Klik area musik membuka musik. Notifikasi tidak mengambil alih pemutaran. |

Gunakan warna, jarak, tombol, dan tipografi Sorela pada bingkai. Teruskan preferensi terang atau gelap ke WebView2. Tampilan situs mengikuti pilihan yang didukung YouTube Music. Di layar sempit, pindahkan tindakan sekunder ke menu lainnya. Saat dialog Sorela terbuka, sembunyikan tampilan native di belakangnya dan pertahankan sesi.

## Dua hal yang perlu dibuktikan lebih dulu

### Akun Google dan pemutaran

Uji apakah halaman resmi dapat dimuat, memulai pemutaran atas klik pengguna, dan mempertahankannya ketika berpindah halaman, diminimalkan, atau masuk tray. Catat hasil per kondisi. Jangan menyimpulkan keberhasilan login atau pemutaran dari keberhasilan navigasi.

Google membatasi OAuth melalui WebView tertanam. Jangan membuat alur OAuth tertanam sendiri. Bila situs menolak akses akun atau pemutaran, tampilkan **Buka di browser** untuk membuka situs resmi dengan akun browser. Ini membuka jendela terpisah. Login browser tidak otomatis masuk ke profil internal. Jangan memindahkan cookie atau menjanjikan pemutaran ulang pada posisi yang sama. Bila hanya jalur eksternal yang berfungsi, laporkan bahwa target pemutaran internal belum tercapai.

### Kontrol yang tepat

Saat ini `src/media.rs` membaca dan mengirim perintah ke `GetCurrentSession()`. Sesi ini bisa berubah setelah Island menggambar judul. Pastikan dulu apakah WebView2 mengekspos sesi media Windows yang dapat dibedakan dari browser, WhatsApp, dan aplikasi lain.

- Pertahankan mode media Windows saat pengguna belum memilih musik Sorela. Saat pemutar internal dapat dikenali, tawarkan **Sematkan YouTube Music** pada pemilih sumber Island.
- Simpan referensi sesi dan nomor generasi bersama informasi yang ditampilkan. Periksa kembali identitas dan kemampuan sesi ketika tombol ditekan. Batalkan perintah lama bila sesi telah berubah.
- Informasi audio WebView2 cukup untuk indikator suara dan tombol bisukan khusus halaman. Informasi itu tidak membuktikan identitas sesi Windows, judul lagu, atau status jeda.
- Bila sumber ambigu, tampilkan **Buka pemutar** dan **Bisukan** untuk WebView musik. Kontrol media Windows umum tetap berlabel sumber Windows. Jangan mengirim tombol multimedia global sebagai pengganti kontrol khusus musik.

## Memori dan privasi

| Kondisi | Keputusan bawaan |
| --- | --- |
| Sorela dimulai | Tidak memuat musik dan tidak memutar otomatis. WhatsApp tetap mengikuti preferensinya sendiri. |
| Musik terlihat atau sedang diputar | Satu WebView musik. Pertahankan pemutar dan hindari suspend. |
| Musik tersembunyi dan terkonfirmasi dijeda selama 5 menit | Turunkan target memori WebView2 bila didukung. Lima menit adalah usulan awal. Pertahankan antrean. |
| Buffering, transisi lagu, atau status tidak diketahui | Jangan menutup atau menangguhkan sesi hanya karena tidak terdengar audio. |
| Pengguna menutup pemutar | Lepas kontrol, acara, dan referensi sesi. Simpan profil agar bisa dipakai lagi. |

Pisahkan profil musik dari WhatsApp dan browser, misalnya di `%LOCALAPPDATA%\Sorela\YouTubeMusic\WebView2`. Cegah input halaman dan dialog akun masuk ke Ketikan sebelum entri dibuat. Jangan menyimpan kueri, kredensial, cookie, atau riwayat lagu dalam log Sorela maupun konteks AI. Sediakan opsi **Sembunyikan judul di Island**. Pemutaran dan iklan mengikuti layanan resmi. Sorela tidak mengunduh atau mengekstrak musik.

## Tahapan pengerjaan

1. **Kelayakan** — Buat prototipe terisolasi dengan perlindungan input. Periksa pemutaran, pemulihan sesi, batas login, dan identitas sesi Windows. Putuskan kemampuan yang layak ditampilkan berdasarkan hasil.
2. **Halaman** — Tambahkan `ui/youtube_music.slint`, navigasi di `ui/app.slint`, dan pengendali di `src/youtube_music.rs`. Gunakan kembali pola tema, ukuran, DPI, dan fokus WhatsApp. Pisahkan aturan navigasi, izin, profil, dan siklus hidup kedua layanan.
3. **Island** — Perluas `src/media.rs`, `src/main.rs` dan `ui/island.slint`. Uji perubahan sesi saat klik, sumber bersamaan, kedatangan kartu WhatsApp, dan Island yang dimatikan. Pemutar internal harus bisa bekerja ketika Island dimatikan.
4. **Pengaturan dan pemulihan** — Simpan preferensi di `src/store.rs`. Uji jaringan putus, bangun dari tidur, WebView2 tidak tersedia, serta penutupan profil musik tanpa mengeluarkan WhatsApp.
5. **Validasi dan rilis** — Bandingkan RAM privat dan CPU untuk WhatsApp saja, kedua halaman aktif, musik di tray, dan setelah pemutar ditutup. Gunakan profil serta beban sebanding dan periksa 20 kali perpindahan halaman. Verifikasi tidak ada audio ganda atau perintah yang salah sasaran. Setelah implementasi disetujui dan siap, terbitkan kode, EXE, dan checksum di GitHub. Pengguna memperbarui instalasi PC secara manual.

## Rujukan

- [YouTube Music untuk desktop dan aplikasi web](https://support.google.com/youtubemusic/answer/9231765?co=GENIE.Platform%3DDesktop&hl=en)
- [Kebijakan Google OAuth untuk browser tertanam](https://developers.google.com/identity/protocols/oauth2/policies)
- [WebView2 dan status audio](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_8)
- [WebView2 dan target memori](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/winrt/microsoft_web_webview2_core/corewebview2)
