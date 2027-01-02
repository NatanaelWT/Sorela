# Integrasi WhatsApp

## Pemakaian

1. Buka **WhatsApp** di sidebar Sorela. WebView2 resmi membuka `https://web.whatsapp.com` dengan kanvas penuh (*edge-to-edge*) tanpa bilah navigasi browser. Pindai kode QR untuk menautkan perangkat.
2. Izin notifikasi situs diberikan otomatis saat profil pertama kali disiapkan agar tidak muncul banner izin browser. Bila ingin menonaktifkan atau mengubah izin, buka tombol **`⋯` → Izin notifikasi**.
3. Pesan yang menghasilkan notifikasi situs muncul bergantian di **Sorela Island**, sedangkan jumlah pesan belum dibaca `(N)` dari judul halaman tampil sebagai badge di **Sidebar** dan chip ringkas di **Sorela Island**. Klik kartu atau chip untuk membuka WhatsApp.
4. **Jembatan Produktivitas (`+ Tugas`, `+ Catatan`, `+ Pengingat` / `Ctrl+Shift+T`)**: blok teks pesan penting di chat, lalu tekan tombol di bilah mikro (atau `Ctrl+Shift+T` saat fokus berada di chat). Hanya teks yang sedang diblok saat tombol/pintasan ditekan yang dimasukkan ke draf Tugas/Catatan/Pengingat Sorela.
5. Atur **Pengaturan → WhatsApp**:
   - **Pratinjau di Island**: *Lengkap*, *Nama*, atau *Privat*.
   - **Mode memori & daya**:
     - **Siaga Hemat** (bawaan): menonaktifkan proses GPU WebView, membatasi heap V8 & cache, dan memangkas *working set* + mengaktifkan EcoQoS/`MEMORY_PRIORITY_LOW` setelah 15 detik tersembunyi. Notifikasi Island tetap instan.
     - **Tidur Otomatis**: seperti Siaga Hemat, namun menutup mesin WebView2 sepenuhnya setelah 15 menit tersembunyi (**0 MB** RAM tambahan). Sesi login tetap tersimpan di disk; membuka menu WhatsApp menghidupkannya kembali.
     - **Performa**: proses GPU aktif untuk pemutaran video berat dan transisi penuh.
   - **Redam notifikasi saat Fokus**: menahan popup kartu Island selama timer **Waktu Kerja Harian** berjalan sambil tetap memperbarui angka badge.
6. Menu **`⋯`** pada bilah mikro menyediakan **Segarkan**, **Redam saat Fokus**, **Izin notifikasi**, **Pengaturan**, dan **Putuskan profil** (menghapus profil lokal di `%LOCALAPPDATA%\Sorela\WhatsApp\WebView2`).

## Tampilan & penyatuan

- Kanvas WhatsApp menempel langsung di sisi kanan Sidebar Sorela dengan bilah mikro kontekstual `34 px` (indikator status, pemakaian RAM langsung, tombol `+ Tugas` / `+ Catatan` / `+ Pengingat`, dan menu `⋯`).
- *Zero-DOM-read CSS skinning* disuntikkan via `AddScriptToExecuteOnDocumentCreated` agar lebar penuh (`100vw × 100vh`), menyembunyikan banner unduh aplikasi, memakai scrollbar tipis `6 px`, serta menyelaraskan variabel warna dengan tema **Obsidian Carbon** (gelap) dan **Quartz Alabaster** (terang) milik Sorela.
- `ICoreWebView2Settings` mematikan status bar URL, menu klik-kanan bawaan browser (menu konteks reply/copy/react milik WhatsApp tetap berfungsi), DevTools, zoom, autofill, serta tombol akselerator browser.

## Batas dan privasi

- Satu profil lokal per pengguna Windows di `%LOCALAPPDATA%\Sorela\WhatsApp\WebView2`. Memerlukan WebView2 Runtime Evergreen.
- Sesi login (Cookies, IndexedDB, LocalStorage) tetap tersimpan otomatis saat Sorela ditutup, PC di-restart (`WM_QUERYENDSESSION`/`WM_ENDSESSION`), aplikasi diperbarui, maupun saat berpindah mode memori (`Siaga Hemat` / `Tidur Otomatis` / `Performa`). Sorela menunggu proses `msedgewebview2.exe` selesai *flush* sebelum keluar atau menyalakan ulang host. Sesi hanya terhapus jika Anda menekan **`⋯` → Putuskan profil**, keluar dari perangkat tertaut di HP, atau perangkat tidak tersinkron dalam batas kedaluwarsa WhatsApp.
- Sorela **tidak** membaca atau menyimpan riwayat percakapan di SQLite, dan **tidak** memberi akses chat kepada AI. Angka badge hanya diambil dari prefiks `(N)` pada `DocumentTitleChanged`; teks untuk `+ Tugas`/`+ Catatan`/`+ Pengingat` hanya membaca `window.getSelection()` saat pengguna mengklik tombol atau menekan `Ctrl+Shift+T`.
- Input di halaman WhatsApp tetap dikecualikan dari fitur **Ketikan**.
- `WebMessageReceived` hanya menerima sinyal konstan `"sorela-capture-task"` dari origin resmi `https://web.whatsapp.com`.
- Antrean kartu menampung hingga 64 kartu menunggu (4 detik tampil, kedaluwarsa 5 menit). Jam tenang, layar terkunci, layar penuh (sesuai pengaturan Island), **Redam saat Fokus**, dan Island nonaktif menahan tampilan kartu.

## Struktur

| Berkas | Peran |
| --- | --- |
| `src/whatsapp.rs` | Host COM WebView2 *chromeless*, *skinning* CSS, pembatasan Chromium, *working-set trim* + EcoQoS, `DocumentTitleChanged`, dan `request_selection`. |
| `src/whatsapp_ui.rs` | *Lazy start*, mode memori (`hemat` / `sleep` / `full`), *polling* RAM tiap 5 detik, siklus hidup profil, dan sinkronisasi Slint. |
| `src/whatsapp_queue.rs` | Antrean FIFO, umur kartu, pratinjau privasi, dan pengujian unit. |
| `ui/whatsapp.slint`, `ui/app.slint` | Kanvas *edge-to-edge*, bilah mikro `34 px`, menu sekunder, dan kartu Pengaturan. |
| `ui/island.slint`, `src/main.rs` | Badge unread, kartu notifikasi Island, *bridge* draf Tugas/Catatan/Pengingat, dan peredaman Fokus. |
| `src/keylogger.rs` | Pengecualian input WhatsApp sebelum pencatatan. |

## Pengujian

```powershell
cargo test --release --locked --bin sorela
.\build-release.ps1
.\scripts\check-whatsapp-ui.ps1 -Executable <path-sorela-ui-test.exe>
```

Build `whatsapp-lab` memakai data terpisah di `%LOCALAPPDATA%\SorelaBuild\WhatsAppAppLab` dan menonaktifkan Ketikan serta pembaruan otomatis.

## Rujukan

- [Laporan validasi](whatsapp-validation.md)
- [Microsoft: WebView2 environment options](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2environmentoptions)
- [Microsoft: notifikasi WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/reference/win32/icorewebview2_24)
