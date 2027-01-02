# YouTube Music di Sorela

YouTube Music tersedia sebagai halaman terintegrasi untuk Windows. Sorela memuat situs resmi dalam WebView2 saat halaman pertama kali dibuka. Halaman tetap memakai tata letak Sorela, mengikuti tema aplikasi, dan mempunyai profil sendiri yang terpisah dari WhatsApp.

## Fitur yang tersedia

- Navigasi YouTube Music resmi dengan tombol kembali, maju, segarkan, bisukan halaman, buka di browser, coba lagi, dan tutup pemutar.
- Profil lokal terpisah di `%LOCALAPPDATA%\Sorela\YouTubeMusic\WebView2`. **Lupakan profil** menghapus data login setelah konfirmasi.
- Status audio memakai antarmuka WebView2. Sorela tidak membaca DOM, judul halaman, kueri pencarian, antrean, atau isi akun.
- Sorela Island memakai metadata SMTC ketika Windows melaporkan proses sumber **Sorela** dan WebView halaman musik melaporkan audio aktif. Saat dijeda, metadata dari sesi Sorela yang masih terbuka tetap disamarkan bila preferensi privasi aktif. Tombol Island menargetkan sesi Sorela dan memeriksa identitas sumber lagi sebelum mengirim perintah.
- Preferensi **Judul Island** disimpan pada `[youtube_music]` di `pengaturan.toml`. Bawaan menyamarkan judul dan artis.
- WebView tidak dimulai otomatis bersama Sorela. Memilih halaman YouTube Music memulai satu instance. Setelah halaman tersembunyi selama lima menit dan tidak ada audio, Sorela meminta WebView2 memakai target memori rendah. Sorela mengembalikan target normal saat halaman terlihat. Target tersebut bukan batas RAM yang dijamin.
- Musik tidak dijeda oleh Island atau notifikasi WhatsApp. Pemutaran latar bergantung pada perilaku situs dan WebView2.

## Login dan batasan akun

Kebijakan Google melarang alur OAuth berjalan dalam user-agent tertanam yang dikendalikan aplikasi. Sorela membatalkan navigasi login Google di WebView terintegrasi lalu membuka YouTube Music menggunakan browser bawaan Windows. Login browser eksternal tidak dibagikan ke profil WebView Sorela. Karena itu, fitur akun seperti pustaka pribadi dan Premium belum dapat dijanjikan bekerja di halaman terintegrasi. Situs yang tidak membutuhkan login tetap bisa digunakan sesuai akses layanan. Browser eksternal tetap menjadi jalur akun yang didukung oleh Google.

Sorela tidak menyalin cookie, membaca kredensial, mengekstrak audio, atau mengunduh lagu.

Rujukan teknis resmi: [kebijakan Google OAuth untuk browser tertanam](https://developers.google.com/identity/protocols/oauth2/policies), [status audio WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_8), dan [target penggunaan memori WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_19).

## Privasi input

Pengumpulan Ketikan dinonaktifkan ketika WhatsApp atau YouTube Music sedang dipilih, termasuk selama pemuatan dan login. Sorela menyimpan preferensi penyamaran judul saja. Sorela tidak membuat riwayat lagu atau log pencarian.

## Pengujian

Pemeriksaan otomatis mencakup navigasi dan tata letak halaman pada ukuran standar, tampilan menu, pengaturan penyamaran Island, URL navigasi yang diizinkan, dan pemisahan Google sign-in. Pemeriksaan ini tidak menjalankan login akun Google atau membuktikan status Premium, kualitas pemutaran, atau pemulihan audio di setiap konfigurasi Windows.

```powershell
cargo test --all-targets
cargo test --features ui-test
```
