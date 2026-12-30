# Laporan Implementasi — Manajemen Jaringan & Hotspot Windows di Sorela (v0.30.1)

**Tanggal:** 30 Desember 2026 · **Cabang:** `main` · **Versi target:** `0.30.1` (dari acuan `0.29.0` / `e2e3e92c0459`)

Laporan ini melacak realisasi `RENCANA-IMPLEMENTASI.md` (keputusan **K01–K11**, **Tahap 1–6**, dan matriks penerimaan **U01–U27**) secara jujur berdasarkan hasil pengujian aktual di komputer pengembang (Windows NT `10.0.26300.0`, akun **non-admin** `ADMIN=False`, tanpa dua HP uji fisik terpasang).

---

## 1. Matriks Kemampuan Tahap 1 (Lingkungan Uji Aktual)

| Kemampuan | Status | Bukti / Catatan Aktual |
| --- | --- | --- |
| Windows version | Terverifikasi | `Microsoft Windows NT 10.0.26300.0` |
| Hak shell saat pengujian | Non-admin | `ADMIN=False` — layanan admin tidak dipasang paksa tanpa UAC pengguna |
| Packet Monitor (`PktMon.exe`) | Tersedia | `C:\WINDOWS\system32\PktMon.exe` terdeteksi |
| Wireshark (`tshark.exe`) | Tersedia | `C:\Program Files\Wireshark\tshark.exe` terdeteksi (siap memvalidasi berkas `.pcapng`) |
| WinRT Mobile Hotspot API | Tersedia | `NetworkOperatorTetheringManager` mengembalikan status aktual `STATE=Off CLIENTS=0 MAX=8` |
| Adaptor fisik / virtual | Terdeteksi | `Wi-Fi` (`Intel(R) Wi-Fi 6 AX201 160MHz`, Up, 144.4 Mbps), `Local Area Connection* 10` (Wi-Fi Direct Virtual Adapter #2), `vEthernet (WSL)`, `Tailscale`, `TAP-Windows Adapter V9` |
| Tabel koneksi laptop (`GetExtendedTcpTable` / `GetExtendedUdpTable`) | Lulus (non-admin) | Membaca socket TCP/UDP lokal beserta PID/nama proses tanpa menebak proses UDP tak terbaca |
| Pemisahan trafik tamu hotspot di sumber (`PktMon`) | **Belum diuji (fisik)** | Gate keamanan (`build_scoped_pktmon_filters`) **memblokir** perekaman detail klien hotspot sampai verifikasi 2 HP fisik + layanan admin selesai |

---

## 2. Peta Modul yang Diimplementasikan

| Modul | Peran & Kepatuhan |
| --- | --- |
| [`src/network/core.rs`](../../src/network/core.rs) | Kontrak protokol IPC berversi (`NETWORK_PROTO_VERSION = 1`), kuota `10_000_000_000` B (10 GB desimal), retensi `48 jam` / `30 hari`, timeout heartbeat `5 dtk`, validasi MAC/IP/nama berkas buram, dan estimasi durasi arsip (K08). |
| [`src/network/pcapng.rs`](../../src/network/pcapng.rs) | Penulis/pembaca **PCAPNG** murni Rust (SHB, IDB, EPB), *parser* pasif IPv4/IPv6/TCP/UDP/DNS/TLS SNI (tanpa sertifikat/MITM), deteksi `Terpotong`, *HEX dump* gaya Wireshark, dan ekspor rentang tersedia (K09). |
| [`src/network/store.rs`](../../src/network/store.rs) | Database **`network.sqlite3`** terpisah dari `sorela.sqlite3` dengan foreign key, indeks pencarian, segmen buram (`sorela-net-archive/seg-*.sng`), penimpaan otomatis tertua (10 GB), retensi 48 jam & 30 hari per pengamatan, *crash recovery* tanpa menghidupkan izin lama, `read_revoked`, agregasi lokal, ekspor PCAPNG, dan penghapusan terkontrol (K08, K09). |
| [`src/network/sessions.rs`](../../src/network/sessions.rs) | Mesin status sesi & persetujuan: default laptop mati, auto-start maks. 1 sesi saat peluncuran jika aktif, tombol berhenti tidak restart saat buka tray, `connection_id` ephemereal baru tiap sambung ulang, pencabutan/hotspot mati/heartbeat > 5 dtk mengakhiri sesi (K01–K07). |
| [`src/network/windows_net.rs`](../../src/network/windows_net.rs) | Probe kemampuan Windows nyata, status/kontrol Mobile Hotspot via WinRT + pintasan `ms-settings:network-mobilehotspot`, `GetExtendedTcpTable`/`GetExtendedUdpTable`, dan *isolation gate* `pktmon` (K01, K03, K04). |
| [`src/network/ipc.rs`](../../src/network/ipc.rs) | Named pipe Windows (`PIPE_REJECT_REMOTE_CLIENTS` + SDDL hanya `SYSTEM`, `Administrators`, dan SID pengguna pemilik) dengan batas frame `4 MiB` (K07). |
| [`src/network/disclosure.rs`](../../src/network/disclosure.rs) | Alias sementara (`Laptop`, `HP A`, ...), penyamaran IPv4/IPv6/MAC/URL/domain/kredensial/hex, pembungkus anti *prompt injection* `[DATA_TAK_TEPERCAYA]`, persetujuan satu kali terikat `(provider, model, endpoint, snippet_hash, access_gen)` (K10, K11). |
| [`src/network/mod.rs`](../../src/network/mod.rs) | Koordinator desktop (`NetworkManager`) dengan mode nyata & simulasi deterministik untuk `ui-test`. |
| [`src/bin/sorela-network-service.rs`](../../src/bin/sorela-network-service.rs) | Biner layanan pendamping terpisah (`--version`, `--check`, `--selftest`, `--run-pipe`, `--service`). |
| [`scripts/network-service.ps1`](../../scripts/network-service.ps1) | Skrip admin (`Status`, `Install`, `Update`, `Rollback`, `Uninstall`, `-RemoveData`) ke `C:\Program Files\Sorela\NetworkService` dengan ACL admin-only dan pemulihan otomatis bila selftest gagal. |
| [`ui/network.slint`](../../ui/network.slint), [`ui/tools_hub.slint`](../../ui/tools_hub.slint), [`ui/ai.slint`](../../ui/ai.slint), [`ui/app.slint`](../../ui/app.slint) | Halaman **Jaringan** (indeks `16`, kartu ke-5 di Alat Desktop), 7 tab (**Ringkasan, Koneksi, Hotspot, Perangkat, Aktivitas web, Packet Analyzer, Riwayat**), modal izin perangkat, modal pratinjau AI satu kali, modal hapus rekaman, dan kontrol privasi `Akses Jaringan (baca)`. |
| [`src/native.rs`](../../src/native.rs) | Tooltip & menu tray: indikator sesi jaringan aktif, **`Buka Jaringan`**, dan **`Hentikan perekaman`** (tidak mematikan hotspot) (K06). |
| [`src/ai.rs`](../../src/ai.rs), [`src/main.rs`](../../src/main.rs) | 5 alat baca saja (`network_overview`, `network_usage`, `network_search`, `network_packet`, `network_evidence`), penyaringan path arsip dari ringkasan Ruang Disk, dan penyamaran riwayat/prompt sebelum dikirim ke penyedia eksternal (K10, K11). |

---

## 3. Penelusuran Keputusan K01–K11

| ID | Status | Ringkasan Bukti |
| --- | --- | --- |
| K01 | Lulus (arsitektur & simulasi) | Laptop dan klien hotspot dipisah lewat `SourceKind`; pemetaan koneksi laptop berjalan walau hotspot mati. |
| K02 | Lulus | `Settings.network_monitor_enabled` default `false`; auto-start maks. 1 sesi/peluncuran; tidak menyentuh kunci autostart Windows. |
| K03 | Lulus (API/probe), Terbatas (live toggle belum dijalankan paksa) | Probe WinRT `NetworkOperatorTetheringManager` mengembalikan status nyata + pintasan Pengaturan Windows tersedia. |
| K04 | Lulus | Dialog konfirmasi izin manual wajib per sambungan; tamu tampil `Dasar` tanpa rekaman detail. |
| K05 | Lulus (unit & simulasi) | `connection_id` baru tiap sambung ulang; putus/cabut/hotspot mati mengakhiri sesi; uji unit memvalidasi penolakan dialog usang. |
| K06 | Lulus | Polling & heartbeat terpisah dari visibilitas UI / Sorela Island; tray memuat `Buka Jaringan` + `Hentikan perekaman`; keluar penuh menghentikan semua sesi. |
| K07 | Lulus (biner & IPC ACL), Belum dipasang ke SCM | `sorela-network-service.exe` terpisah + named pipe SDDL + `PIPE_REJECT_REMOTE_CLIENTS` + skrip admin `network-service.ps1`. |
| K08 | Lulus (unit) | Kuota 10 GB desimal menimpa segmen tertua sambil menjaga metadata; retensi 48 jam pascasesi dan 30 hari per pengamatan teruji. |
| K09 | Lulus (unit & `tshark`) | Tampilan protokol + HEX + label `Terpotong`; ekspor PCAPNG nyata dan diverifikasi kompatibel dengan `tshark`. |
| K10 | Lulus (unit & UI) | 5 alat baca saja di semua mode chat (`Agent`/`Plan`/`Ask`) + rujukan bukti + hitungan lokal (480 / 600 MB = 80%). |
| K11 | Lulus (unit & UI) | Penyamaran otomatis prompt/riwayat/tool ke API eksternal + modal pratinjau satu kali terikat tujuan/model/hash/access_gen. |

---

## 4. Matriks Penerimaan U01–U27

| Uji | Status | Catatan |
| --- | --- | --- |
| U01–U02 | Terbatas | Status WinRT nyata terverifikasi (`STATE=Off`); pintasan Pengaturan Windows aktif. Toggle hidup/mati terhadap klien fisik belum dijalankan otomatis agar tidak mengganggu koneksi pengguna. |
| U03–U04 | Lulus | Teruji di `sessions::tests::laptop_autostart_and_stop_do_not_double_or_restart`. |
| U05–U06 | Lulus | Teruji di `sessions::tests::hotspot_reconnect_and_revoke_never_inherit_consent` + modal izin UI. |
| U07 | Terbatas (fisik Belum diuji) | *Gate* `build_scoped_pktmon_filters` memblokir perekaman klien saat pemisahan tamu belum terverifikasi. Uji fisik 2 HP wajib sebelum mengaktifkan `hotspot_isolation_verified`. |
| U08 | Lulus (unit) | `handle_network_uncertainty` mengakhiri sesi hotspot dan mewajibkan konfirmasi ulang. |
| U09 | Lulus (unit & UI) | Mematikan hotspot mengakhiri sesi klien sambil mempertahankan status laptop (`ui-test` memverifikasi tombol `Hentikan perekaman` menjaga hotspot tetap ON). |
| U10–U12 | Lulus (arsitektur, unit, & E2E Named Pipe) | Tray + `heartbeat_timeout` 5 dtk + uji E2E lintas proses `sorela-network-service.exe --run-pipe` (`PIPE=SorelaNetwork-742c7cf99ff6beb7 EXIT=0`, menolak `consent_required` dan `isolation_unverified`) + SCM dispatcher (`--service`). Uji kill paksa lintas akun admin menunggu instalasi SCM. |
| U13–U14 | Lulus (unit) | `pcapng::tests` menguji panjang asli vs terpotong, IP/port/proto/encrypted, HEX dump, dan catatan batas DNS/HTTPS. |
| U15–U18 | Lulus (unit & `tshark`) | Penimpaan kuota bergulir (uji deterministik kuota kecil), batas 48 jam & 30 hari, `read_revoked`, pemulihan crash, dan ekspor PCAPNG terverifikasi. |
| U19–U23 | Lulus (unit & UI) | Matematika 480/600 MB = 80%, isolasi `[DATA_TAK_TEPERCAYA]`, penyamaran IP/MAC/domain/token, persetujuan satu kali & invalidasi, penyaringan arsip dari Ruang Disk. |
| U24 | Lulus (unit) | `revoke_read_access` langsung memblokir kueri `flows`/`domains`/paket & membatalkan `pending_disclosure` lewat `access_gen`. |
| U25 | Lulus (`ui-test` + QA visual) | Teruji pada `940×644` Dark dan `1280×720` Light. |
| U26 | Belum diuji (admin) | Skrip `scripts/network-service.ps1` sudah dibuat lengkap (`Install`/`Update`/`Rollback`/`Uninstall`), belum dieksekusi karena shell non-admin (`ADMIN=False`). |
| U27 | Lulus | `cargo test` (`77/77 PASS`) + `ui-test` (`ui-v300b`) + E2E Named Pipe + `tshark.exe` + `build-release.ps1` (`0 warning`, `0 error`) membangun `Sorela.exe` & `sorela-network-service.exe`. |

---

## 5. Cara Mengaktifkan Layanan & Uji Fisik Berikutnya

1. **Jalankan tanpa layanan admin (langsung bisa dipakai sekarang):** buka **Alat → Jaringan** untuk melihat status Mobile Hotspot Windows, koneksi TCP/UDP laptop lokal, serta seluruh alur manajemen/AI.
2. **Pasang layanan terpisah (opsional, butuh PowerShell Administrator):**
   ```powershell
   .\scripts\network-service.ps1 -Action Install
   .\scripts\network-service.ps1 -Action Status
   ```
3. **Copot layanan atau rollback kapan saja:**
   ```powershell
   .\scripts\network-service.ps1 -Action Rollback
   .\scripts\network-service.ps1 -Action Uninstall
   ```
4. **Sisa validasi perangkat keras:** lakukan uji fisik dengan **2 HP** (1 berizin, 1 tamu) pada adaptor `Wi-Fi` & `Microsoft Wi-Fi Direct Virtual Adapter #2` untuk memverifikasi isolasi sumber `PktMon` sebelum mengubah `hotspot_isolation_verified` menjadi `true`.
