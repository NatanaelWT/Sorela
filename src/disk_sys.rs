// WizTree 4.27 Stage 3 system features:
// 1) Permanent Delete (double-confirmed at UI layer, refuses drive roots)
// 2) Windows Explorer HKCU context menu ("Pindai dengan Sorela", zero UAC)
// 3) Real-time ReadDirectoryChangesW filesystem watcher with CancelIoEx shutdown
// 4) Pure-Rust NTFS .mft dump parser/loader & raw $MFT dumper (graceful admin check)
use crate::{
    disk::{self, ATTR_ARCHIVE, ATTR_COMP, ATTR_HIDDEN, ATTR_RO, ATTR_SPARSE, ATTR_SYS, ScanArena, ScanResult},
    store::Result,
};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};

// ─── 1. Permanent Delete ───

pub fn delete_permanently(path: &str) -> Result<()> {
    let clean = path.trim().trim_end_matches('\\');
    let bare = clean.strip_prefix(r"\\?\").unwrap_or(clean);
    let is_unc_root = bare.starts_with(r"\\")
        && bare[2..].split('\\').filter(|s| !s.is_empty()).count() <= 2;
    if bare.len() <= 2 || is_unc_root || (bare.len() == 2 && bare.ends_with(':')) {
        return Err("Tidak dapat menghapus drive root secara permanen.".into());
    }
    let p = Path::new(clean);
    if !p.exists() {
        return Err("File atau folder tidak ditemukan.".into());
    }
    if p.is_dir() {
        fs::remove_dir_all(p).map_err(|e| format!("Gagal menghapus folder: {e}"))?;
    } else {
        fs::remove_file(p).map_err(|e| format!("Gagal menghapus file: {e}"))?;
    }
    Ok(())
}

// ─── 2. Windows Explorer Context Menu (HKCU — zero UAC needed!) ───

#[cfg(not(feature = "ui-test"))]
mod explorer_reg {
    use super::*;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const KEYS: [&str; 3] = [
        r"HKCU\Software\Classes\Directory\shell\SorelaScan",
        r"HKCU\Software\Classes\Directory\Background\shell\SorelaScan",
        r"HKCU\Software\Classes\Drive\shell\SorelaScan",
    ];

    pub fn is_explorer_context_installed() -> bool {
        Command::new("reg.exe")
            .args(["query", KEYS[0]])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    pub fn set_explorer_context_menu(enable: bool) -> Result<()> {
        if enable {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let exe_s = exe.to_string_lossy();
            let cmds = [
                (KEYS[0], format!("\"{exe_s}\" --scan \"%1\"")),
                (KEYS[1], format!("\"{exe_s}\" --scan \"%V\"")),
                (KEYS[2], format!("\"{exe_s}\" --scan \"%1\"")),
            ];
            for (key, cmd) in cmds {
                let s1 = Command::new("reg.exe")
                    .args(["add", key, "/ve", "/d", "Pindai dengan Sorela", "/f"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .status()
                    .map_err(|e| e.to_string())?;
                if !s1.success() {
                    return Err("Gagal mendaftarkan menu Explorer.".into());
                }
                let _ = Command::new("reg.exe")
                    .args(["add", key, "/v", "Icon", "/d", &exe_s, "/f"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .status();
                let cmd_key = format!("{key}\\command");
                let s2 = Command::new("reg.exe")
                    .args(["add", &cmd_key, "/ve", "/d", &cmd, "/f"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .status()
                    .map_err(|e| e.to_string())?;
                if !s2.success() {
                    return Err("Gagal mendaftarkan perintah menu Explorer.".into());
                }
            }
        } else {
            for key in KEYS {
                let _ = Command::new("reg.exe")
                    .args(["delete", key, "/f"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .status();
            }
        }
        Ok(())
    }
}

#[cfg(feature = "ui-test")]
mod explorer_reg {
    use super::*;
    pub fn is_explorer_context_installed() -> bool {
        false
    }
    pub fn set_explorer_context_menu(_enable: bool) -> Result<()> {
        Ok(())
    }
}

pub use explorer_reg::{is_explorer_context_installed, set_explorer_context_menu};

// ─── 3. Real-Time Filesystem Watcher (ReadDirectoryChangesW + CancelIoEx) ───

#[derive(Default)]
struct WatchHandle {
    raw: u64,
    stopped: bool,
}

pub struct FsWatcher {
    stop: Arc<AtomicBool>,
    handle: Arc<Mutex<WatchHandle>>,
    changed_count: Arc<AtomicU64>,
    last_name: Arc<Mutex<String>>,
    enabled: bool,
    root: String,
}
impl FsWatcher {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            handle: Arc::new(Mutex::new(WatchHandle::default())),
            changed_count: Arc::new(AtomicU64::new(0)),
            last_name: Arc::new(Mutex::new(String::new())),
            enabled: false,
            root: String::new(),
        }
    }
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        #[cfg(not(feature = "ui-test"))]
        if let Ok(mut g) = self.handle.lock() {
            g.stopped = true;
            if g.raw != 0 {
                cancel_dir_handle(g.raw);
            }
        }
    }
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.stop();
        } else if !self.root.is_empty() {
            let r = self.root.clone();
            self.watch(&r);
        }
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn watch(&mut self, root_path: &str) {
        self.stop();
        self.root = root_path.to_string();
        self.changed_count.store(0, Ordering::Relaxed);
        if let Ok(mut g) = self.last_name.lock() {
            g.clear();
        }
        if !self.enabled || root_path.starts_with("Multi") || !Path::new(root_path).is_dir() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let hv = Arc::new(Mutex::new(WatchHandle::default()));
        let cnt = Arc::new(AtomicU64::new(0));
        let last = Arc::new(Mutex::new(String::new()));
        self.stop = Arc::clone(&stop);
        self.handle = Arc::clone(&hv);
        self.changed_count = Arc::clone(&cnt);
        self.last_name = Arc::clone(&last);
        #[cfg(not(feature = "ui-test"))]
        {
            let r = root_path.to_string();
            thread::spawn(move || watch_loop(&r, stop, hv, cnt, last));
        }
    }
    pub fn snapshot(&self) -> (u64, String) {
        let c = self.changed_count.load(Ordering::Relaxed);
        let n = self.last_name.lock().map(|g| g.clone()).unwrap_or_default();
        (c, n)
    }
    pub fn reset_changes(&self) {
        self.changed_count.store(0, Ordering::Relaxed);
    }
}
impl Drop for FsWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(feature = "ui-test"))]
mod win_watch {
    use super::*;
    use std::{ffi::c_void, ptr::null_mut};

    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
    const FILE_LIST_DIRECTORY: u32 = 0x0001;
    const FILE_SHARE_RW_DEL: u32 = 0x0001 | 0x0002 | 0x0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const NOTIFY_MASK: u32 = 0x0001 | 0x0002 | 0x0008 | 0x0010; // FILE_NAME|DIR_NAME|SIZE|LAST_WRITE

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            sec: *mut c_void,
            disp: u32,
            flags: u32,
            tpl: *mut c_void,
        ) -> *mut c_void;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn ReadDirectoryChangesW(
            dir: *mut c_void,
            buf: *mut u8,
            buf_len: u32,
            watch_subtree: i32,
            filter: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
            completion: *mut c_void,
        ) -> i32;
        fn CancelIoEx(h: *mut c_void, overlapped: *mut c_void) -> i32;
    }

    pub fn cancel_dir_handle(raw: u64) {
        unsafe {
            let h = raw as *mut c_void;
            let _ = CancelIoEx(h, null_mut());
        }
    }

    pub fn watch_loop(
        root: &str,
        stop: Arc<AtomicBool>,
        handle: Arc<Mutex<WatchHandle>>,
        cnt: Arc<AtomicU64>,
        last: Arc<Mutex<String>>,
    ) {
        let wpath: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let h = unsafe {
            CreateFileW(
                wpath.as_ptr(),
                FILE_LIST_DIRECTORY,
                FILE_SHARE_RW_DEL,
                null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE || h.is_null() {
            return;
        }
        {
            let Ok(mut g) = handle.lock() else {
                unsafe { CloseHandle(h) };
                return;
            };
            if g.stopped || stop.load(Ordering::Acquire) {
                unsafe { CloseHandle(h) };
                return;
            }
            g.raw = h as u64;
        }
        let mut buf = vec![0u8; 64 * 1024];
        while !stop.load(Ordering::Acquire) {
            let mut returned = 0u32;
            let ok = unsafe {
                ReadDirectoryChangesW(
                    h,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    1,
                    NOTIFY_MASK,
                    &mut returned,
                    null_mut(),
                    null_mut(),
                )
            };
            if ok == 0 || returned == 0 || stop.load(Ordering::Acquire) {
                break;
            }
            let mut off = 0usize;
            let mut batch = 0u64;
            let mut sample = String::new();
            while off + 12 <= returned as usize {
                let next_off = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
                let fname_bytes = u32::from_le_bytes([buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11]]) as usize;
                let s = off + 12;
                let e = s.saturating_add(fname_bytes).min(returned as usize);
                if e > s && sample.is_empty() {
                    let u16s: Vec<u16> = buf[s..e]
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    sample = String::from_utf16_lossy(&u16s);
                }
                batch += 1;
                if next_off == 0 {
                    break;
                }
                off = off.saturating_add(next_off);
            }
            if batch > 0 {
                cnt.fetch_add(batch, Ordering::Relaxed);
                if !sample.is_empty()
                    && let Ok(mut g) = last.lock()
                {
                    *g = sample;
                }
            }
        }
        // Hold handle lock while clearing and closing so stop() cannot CancelIoEx a recycled handle.
        if let Ok(mut g) = handle.lock() {
            g.raw = 0;
            g.stopped = true;
            unsafe { CloseHandle(h) };
        } else {
            unsafe { CloseHandle(h) };
        }
    }
}

#[cfg(not(feature = "ui-test"))]
use win_watch::{cancel_dir_handle, watch_loop};

// ─── 4. Pure-Rust NTFS .mft Dump Parser & Dumper ───

struct MftParsedEntry {
    rec_no: u64,
    parent_rec: u64,
    name: String,
    size: u64,
    alloc: u64,
    created: i64,
    modified: i64,
    accessed: i64,
    attrs: u8,
    is_dir: bool,
}

#[inline]
fn le_u16(b: &[u8], off: usize) -> u16 {
    b.get(off..off + 2).map(|s| u16::from_le_bytes([s[0], s[1]])).unwrap_or(0)
}
#[inline]
fn le_u32(b: &[u8], off: usize) -> u32 {
    b.get(off..off + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
        .unwrap_or(0)
}
#[inline]
fn le_u64(b: &[u8], off: usize) -> u64 {
    b.get(off..off + 8)
        .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
        .unwrap_or(0)
}
#[inline]
fn ntfs_filetime_to_unix(ticks: u64) -> i64 {
    if ticks < 116_444_736_000_000_000 {
        0
    } else {
        ((ticks - 116_444_736_000_000_000) / 10_000_000) as i64
    }
}

fn parse_mft_record(raw: &mut [u8], rec_no: u64) -> Option<MftParsedEntry> {
    if raw.len() < 48 || &raw[0..4] != b"FILE" {
        return None;
    }
    let flags = le_u16(raw, 22);
    if flags & 0x01 == 0 {
        return None; // unused record
    }
    let is_dir = flags & 0x02 != 0;
    // Apply Update Sequence Array (USA) fixups safely
    let usa_off = le_u16(raw, 4) as usize;
    let usa_cnt = le_u16(raw, 6) as usize;
    if usa_cnt > 1 && usa_off + usa_cnt * 2 <= raw.len() {
        let usn = [raw[usa_off], raw[usa_off + 1]];
        for i in 1..usa_cnt {
            let sec_end = i * 512;
            if sec_end <= raw.len() && raw[sec_end - 2] == usn[0] && raw[sec_end - 1] == usn[1] {
                let fo = usa_off + i * 2;
                raw[sec_end - 2] = raw[fo];
                raw[sec_end - 1] = raw[fo + 1];
            }
        }
    }
    let mut off = le_u16(raw, 20) as usize;
    let mut parent_rec = 5u64;
    let mut name = String::new();
    let mut best_ns = 0u8; // prefer Win32(1) or Win32+DOS(3) over DOS(2)
    let mut size = 0u64;
    let mut alloc = 0u64;
    let mut created = 0i64;
    let mut modified = 0i64;
    let mut accessed = 0i64;
    let mut attrs = 0u8;

    while off + 16 <= raw.len() {
        let atype = le_u32(raw, off);
        if atype == 0xFFFF_FFFF || atype == 0 {
            break;
        }
        let alen = le_u32(raw, off + 4) as usize;
        if alen < 16 || off + alen > raw.len() {
            break;
        }
        let non_res = raw[off + 8] != 0;
        let name_len = raw[off + 9] as usize;
        match atype {
            0x10 if !non_res => {
                // $STANDARD_INFORMATION
                let coff = off + le_u16(raw, off + 20) as usize;
                if coff + 36 <= off + alen {
                    created = ntfs_filetime_to_unix(le_u64(raw, coff));
                    modified = ntfs_filetime_to_unix(le_u64(raw, coff + 8));
                    accessed = ntfs_filetime_to_unix(le_u64(raw, coff + 24));
                    let f = le_u32(raw, coff + 32);
                    if f & 0x1 != 0 { attrs |= ATTR_RO; }
                    if f & 0x2 != 0 { attrs |= ATTR_HIDDEN; }
                    if f & 0x4 != 0 { attrs |= ATTR_SYS; }
                    if f & 0x20 != 0 { attrs |= ATTR_ARCHIVE; }
                    if f & 0x200 != 0 { attrs |= ATTR_SPARSE; }
                    if f & 0x800 != 0 { attrs |= ATTR_COMP; }
                }
            }
            0x30 if !non_res => {
                // $FILE_NAME
                let coff = off + le_u16(raw, off + 20) as usize;
                if coff + 66 <= off + alen {
                    let nlen = raw[coff + 64] as usize;
                    let ns = raw[coff + 65];
                    let rank = match ns {
                        1 | 3 => 3,
                        0 => 2,
                        _ => 1,
                    };
                    if rank >= best_ns && coff + 66 + nlen * 2 <= off + alen {
                        best_ns = rank;
                        parent_rec = le_u64(raw, coff) & 0x0000_FFFF_FFFF_FFFF;
                        let u16s: Vec<u16> = (0..nlen)
                            .map(|k| le_u16(raw, coff + 66 + k * 2))
                            .collect();
                        name = String::from_utf16_lossy(&u16s);
                        if !is_dir && size == 0 {
                            alloc = le_u64(raw, coff + 40);
                            size = le_u64(raw, coff + 48);
                        }
                    }
                }
            }
            0x80 if name_len == 0 && !is_dir => {
                // Unnamed $DATA stream
                if non_res && off + 56 <= raw.len() {
                    alloc = le_u64(raw, off + 40);
                    size = le_u64(raw, off + 48);
                } else if !non_res {
                    let vlen = le_u32(raw, off + 16) as u64;
                    size = vlen;
                    alloc = disk::round_up_cluster(vlen, 4096);
                }
            }
            _ => {}
        }
        off += alen;
    }
    if name.is_empty() && rec_no != 5 {
        return None;
    }
    Some(MftParsedEntry {
        rec_no,
        parent_rec,
        name,
        size: if is_dir { 0 } else { size },
        alloc: if is_dir { 0 } else { alloc.max(if size > 0 { disk::round_up_cluster(size, 4096) } else { 0 }) },
        created,
        modified,
        accessed,
        attrs,
        is_dir,
    })
}

pub fn load_mft_dump(path: &Path) -> Result<ScanResult> {
    let t0 = std::time::Instant::now();
    let mut f = File::open(path).map_err(|e| format!("Gagal membuka file MFT: {e}"))?;
    let mut first = [0u8; 8192];
    let n0 = f.read(&mut first).map_err(|e| e.to_string())?;
    let sig_pos = (0..n0.saturating_sub(32))
        .step_by(1024)
        .find(|&o| &first[o..o + 4] == b"FILE")
        .ok_or("File bukan dump MFT NTFS yang valid (header 'FILE' tidak ditemukan).")?;
    let rec_size = match le_u32(&first, sig_pos + 28) {
        1024 => 1024usize,
        4096 => 4096usize,
        _ => 1024usize,
    };

    let mut entries: HashMap<u64, MftParsedEntry> = HashMap::new();
    let mut rec_no = (sig_pos / rec_size) as u64;
    let mut parse_chunk = |chunk: &mut [u8], rec_sz: usize| {
        for rec in chunk.chunks_exact_mut(rec_sz) {
            if let Some(e) = parse_mft_record(rec, rec_no) {
                entries.insert(e.rec_no, e);
            }
            rec_no += 1;
        }
    };

    let start = sig_pos.min(n0);
    let avail = n0 - start;
    let full_first = (avail / rec_size) * rec_size;
    if full_first > 0 {
        parse_chunk(&mut first[start..start + full_first], rec_size);
    }
    let mut carry = first[start + full_first..n0].to_vec();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let nr = f.read(&mut buf).map_err(|e| e.to_string())?;
        if nr == 0 {
            break;
        }
        if carry.is_empty() {
            let cut = (nr / rec_size) * rec_size;
            parse_chunk(&mut buf[..cut], rec_size);
            carry.extend_from_slice(&buf[cut..nr]);
        } else {
            carry.extend_from_slice(&buf[..nr]);
            let cut = (carry.len() / rec_size) * rec_size;
            parse_chunk(&mut carry[..cut], rec_size);
            carry.drain(..cut);
        }
    }

    let root_label = format!("MFT: {}", path.file_name().and_then(|s| s.to_str()).unwrap_or("dump.mft"));
    let mut arena = ScanArena::new(&root_label);
    let mut node_map: HashMap<u64, usize> = HashMap::new();
    node_map.insert(5, 0);

    // Build tree top-down using memoized parent insertion so cycles or orphans never panic.
    let keys: Vec<u64> = entries.keys().copied().collect();
    fn ensure_node(
        rec: u64,
        entries: &HashMap<u64, MftParsedEntry>,
        arena: &mut ScanArena,
        node_map: &mut HashMap<u64, usize>,
        depth: u8,
    ) -> usize {
        if let Some(&id) = node_map.get(&rec) {
            return id;
        }
        if depth > 64 {
            return 0;
        }
        let Some(e) = entries.get(&rec) else {
            return 0;
        };
        if e.rec_no == 5 || e.name.is_empty() {
            return 0;
        }
        let pid = if e.parent_rec == e.rec_no {
            0
        } else {
            ensure_node(e.parent_rec, entries, arena, node_map, depth + 1)
        };
        let id = arena.push_node_full(
            Some(pid),
            &e.name,
            e.size,
            e.alloc,
            e.modified,
            e.created,
            e.accessed,
            e.attrs,
            e.is_dir,
            e.rec_no,
        );
        node_map.insert(rec, id);
        id
    }
    for k in keys {
        let _ = ensure_node(k, &entries, &mut arena, &mut node_map, 0);
    }
    drop(node_map);
    drop(entries);
    Ok(disk::finalize_scan(root_label, arena, t0.elapsed().as_millis() as u64, false))
}

#[cfg(not(feature = "ui-test"))]
pub fn dump_mft_file(drive: &str, dest: &Path) -> Result<u64> {
    use std::{ffi::c_void, mem::size_of, ptr::null_mut};
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_RW: u32 = 0x0001 | 0x0002;
    const OPEN_EXISTING: u32 = 3;
    const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;

    #[repr(C)]
    #[derive(Default)]
    struct NtfsVolumeData {
        serial: i64,
        num_sectors: i64,
        total_clusters: i64,
        free_clusters: i64,
        total_reserved: i64,
        bytes_per_sector: u32,
        bytes_per_cluster: u32,
        bytes_per_file_record: u32,
        clusters_per_file_record: u32,
        mft_valid_data_len: i64,
        mft_start_lcn: i64,
        mft2_start_lcn: i64,
        mft_zone_start: i64,
        mft_zone_end: i64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(n: *const u16, a: u32, s: u32, sec: *mut c_void, d: u32, f: u32, t: *mut c_void) -> *mut c_void;
        fn DeviceIoControl(
            h: *mut c_void,
            code: u32,
            in_b: *const c_void,
            in_n: u32,
            out_b: *mut c_void,
            out_n: u32,
            ret: *mut u32,
            ov: *mut c_void,
        ) -> i32;
        fn SetFilePointerEx(h: *mut c_void, dist: i64, new_p: *mut i64, method: u32) -> i32;
        fn ReadFile(h: *mut c_void, buf: *mut u8, to_read: u32, read: *mut u32, ov: *mut c_void) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    let letter = drive.trim().chars().next().ok_or("Pilih drive NTFS terlebih dahulu.")?;
    let vol = format!("\\\\.\\{}:", letter.to_ascii_uppercase());
    let wvol: Vec<u16> = vol.encode_utf16().chain(std::iter::once(0)).collect();
    let h = unsafe { CreateFileW(wvol.as_ptr(), GENERIC_READ, FILE_SHARE_RW, null_mut(), OPEN_EXISTING, 0, null_mut()) };
    if h == INVALID_HANDLE_VALUE || h.is_null() {
        let err = unsafe { GetLastError() };
        if err == 5 {
            return Err("Jalankan Sorela sebagai Administrator untuk melakukan Dump MFT.".into());
        }
        return Err(format!("Gagal membuka volume {vol} (kode Win32 {err}).").into());
    }
    let mut vd = NtfsVolumeData::default();
    let mut ret = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            h,
            FSCTL_GET_NTFS_VOLUME_DATA,
            std::ptr::null(),
            0,
            (&mut vd as *mut NtfsVolumeData).cast(),
            size_of::<NtfsVolumeData>() as u32,
            &mut ret,
            null_mut(),
        )
    };
    if ok == 0 || vd.bytes_per_cluster == 0 || vd.mft_valid_data_len <= 0 {
        unsafe { CloseHandle(h) };
        return Err("Drive yang dipilih bukan volume NTFS yang dapat dibaca.".into());
    }
    let start_off = vd.mft_start_lcn.saturating_mul(vd.bytes_per_cluster as i64);
    let mut new_pos = 0i64;
    if unsafe { SetFilePointerEx(h, start_off, &mut new_pos, 0) } == 0 {
        unsafe { CloseHandle(h) };
        return Err("Gagal membaca offset awal MFT.".into());
    }
    let mut out = match File::create(dest) {
        Ok(f) => f,
        Err(e) => {
            unsafe { CloseHandle(h) };
            return Err(e.into());
        }
    };
    let max_bytes = (vd.mft_valid_data_len as u64).min(512 * 1024 * 1024);
    let mut written = 0u64;
    let mut buf = vec![0u8; 1024 * 1024];
    while written < max_bytes {
        let want = (max_bytes - written).min(buf.len() as u64) as u32;
        let mut got = 0u32;
        if unsafe { ReadFile(h, buf.as_mut_ptr(), want, &mut got, null_mut()) } == 0 || got == 0 {
            break;
        }
        if let Err(e) = out.write_all(&buf[..got as usize]) {
            unsafe { CloseHandle(h) };
            return Err(e.into());
        }
        written += got as u64;
    }
    unsafe { CloseHandle(h) };
    Ok(written)
}

#[cfg(feature = "ui-test")]
pub fn dump_mft_file(_drive: &str, _dest: &Path) -> Result<u64> {
    Err("Jalankan Sorela sebagai Administrator untuk melakukan Dump MFT.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_fake_mft_record(rec_no: u64, parent_rec: u64, name: &str, is_dir: bool, file_size: u64) -> Vec<u8> {
        let mut r = vec![0u8; 1024];
        r[0..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&42u16.to_le_bytes()); // USA off
        r[6..8].copy_from_slice(&3u16.to_le_bytes());  // USA cnt (2 sectors + seq)
        r[20..22].copy_from_slice(&56u16.to_le_bytes()); // first attr off
        let flags: u16 = if is_dir { 3 } else { 1 };
        r[22..24].copy_from_slice(&flags.to_le_bytes());
        r[28..32].copy_from_slice(&1024u32.to_le_bytes());

        // Write $FILE_NAME attribute at offset 56
        let u16s: Vec<u16> = name.encode_utf16().collect();
        let body_len = 66 + u16s.len() * 2;
        let attr_len = ((24 + body_len + 7) / 8) * 8;
        let mut o = 56;
        r[o..o + 4].copy_from_slice(&0x30u32.to_le_bytes());
        r[o + 4..o + 8].copy_from_slice(&(attr_len as u32).to_le_bytes());
        r[o + 8] = 0; // resident
        r[o + 20..o + 22].copy_from_slice(&24u16.to_le_bytes());
        let co = o + 24;
        r[co..co + 8].copy_from_slice(&parent_rec.to_le_bytes());
        r[co + 40..co + 48].copy_from_slice(&file_size.to_le_bytes());
        r[co + 48..co + 56].copy_from_slice(&file_size.to_le_bytes());
        r[co + 64] = u16s.len() as u8;
        r[co + 65] = 1; // Win32 namespace
        for (i, ch) in u16s.iter().enumerate() {
            r[co + 66 + i * 2..co + 68 + i * 2].copy_from_slice(&ch.to_le_bytes());
        }
        o += attr_len;

        if !is_dir {
            // Write non-resident $DATA attribute
            r[o..o + 4].copy_from_slice(&0x80u32.to_le_bytes());
            r[o + 4..o + 8].copy_from_slice(&64u32.to_le_bytes());
            r[o + 8] = 1; // non-resident
            r[o + 9] = 0; // unnamed
            r[o + 40..o + 48].copy_from_slice(&((file_size + 4095) / 4096 * 4096).to_le_bytes());
            r[o + 48..o + 56].copy_from_slice(&file_size.to_le_bytes());
            o += 64;
        }
        r[o..o + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let _ = rec_no;
        r
    }

    #[test]
    fn mft_dump_parser_reconstructs_tree() {
        let mut raw = Vec::new();
        // Records 0..4 padding, 5 root, 6 dir "Docs", 7 file "report.pdf" inside Docs
        for _ in 0..5 {
            raw.extend(vec![0u8; 1024]);
        }
        raw.extend(build_fake_mft_record(5, 5, ".", true, 0));
        raw.extend(build_fake_mft_record(6, 5, "Docs", true, 0));
        raw.extend(build_fake_mft_record(7, 6, "report.pdf", false, 5000));
        let tmp = std::env::temp_dir().join("sorela_mft_unit_test.mft");
        fs::write(&tmp, raw).unwrap();
        let res = load_mft_dump(&tmp).unwrap();
        assert_eq!(res.total_files, 1);
        assert_eq!(res.total_folders, 1);
        assert_eq!(res.root_size, 5000);
        assert_eq!(res.root_allocated, 8192);
        assert!(res.mft_ref.contains(&7));
        let _ = fs::remove_file(&tmp);
    }
}
