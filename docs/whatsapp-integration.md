# Integrasi WhatsApp

## Pemakaian

1. Buka WhatsApp di sidebar Sorela. Pindai kode QR untuk menautkan perangkat.
2. Notifikasi yang dihasilkan WhatsApp dapat muncul di Sorela Island. Klik notifikasi untuk membuka WhatsApp.
3. Buka Pengaturan → WhatsApp untuk mengatur pratinjau, mode memori, redam saat Fokus, izin situs, penyegaran, dan pengelolaan profil.

## Tampilan dan privasi

- Kanvas WhatsApp memenuhi area di sebelah sidebar tanpa bilah tambahan Sorela.
- WebView2 Runtime diperlukan. Profil tersimpan di %LOCALAPPDATA%\\Sorela\\WhatsApp\\WebView2.
- Notifikasi berasal dari WebView2. Angka belum dibaca berasal dari judul halaman WhatsApp.
- Sorela tidak mengambil teks yang dipilih atau membuat draf Tugas, Catatan, dan Pengingat dari WhatsApp. Sorela tidak memberi AI akses ke riwayat chat.
- Mode Siaga Hemat memangkas penggunaan memori saat tersembunyi. Tidur Otomatis menutup host setelah 15 menit tersembunyi. Mode Performa mengaktifkan GPU.
- Menghapus profil lokal memerlukan konfirmasi di Pengaturan → WhatsApp dan akan memerlukan pemindaian QR ulang.
