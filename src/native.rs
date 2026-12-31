use crate::store::Result;
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
};
#[cfg(not(feature = "ui-test"))]
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{
            DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Threading::*,
        },
        UI::{
            Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow, Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const TRAY: u32 = WM_APP + 1;
const REOPEN: u32 = WM_APP + 2;
pub const SHOW: u32 = 1;
pub const EXIT: u32 = 2;
pub const RESTORE: u32 = 8;
pub const AI_CHAT: u32 = 16;
pub const OPEN_NETWORK: u32 = 32;
pub const STOP_NET: u32 = 64;
const AI_HOTKEY_ID: i32 = 87;
static NET_ACTIVE_SESSIONS: AtomicU32 = AtomicU32::new(0);
#[cfg(not(feature = "ui-test"))]
const CLASS: *const u16 = w!("SorelaNativeWindow.1");
#[cfg(feature = "ui-test")]
const CLASS: *const u16 = w!("SorelaNativeWindow.Test");
static EVENTS: AtomicU32 = AtomicU32::new(0);
static TASKBAR: AtomicU32 = AtomicU32::new(0);
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn fill(dst: &mut [u16], s: &str) {
    let n = dst.len() - 1;
    for (d, c) in dst.iter_mut().take(n).zip(s.encode_utf16()) {
        *d = c
    }
}
fn signal(ev: u32) {
    EVENTS.fetch_or(ev, Ordering::Relaxed);
}
pub fn events() -> u32 {
    EVENTS.swap(0, Ordering::Relaxed)
}

// The invisible Win32 window shares Slint's UI thread. Its procedure only queues
// actions, so the native message loop never borrows the application state.
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            REOPEN => signal(SHOW),
            WM_HOTKEY if wp as i32 == AI_HOTKEY_ID => signal(AI_CHAT),
            WM_HOTKEY if (81..=86).contains(&wp) => crate::windows::hotkey(wp as i32),
            WM_TIMER if wp == crate::windows::DRAG_TIMER => crate::windows::on_timer(),
            TRAY => match lp as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => signal(SHOW),
                WM_RBUTTONUP => {
                    let menu = CreatePopupMenu();
                    if !menu.is_null() {
                        let active = NET_ACTIVE_SESSIONS.load(Ordering::Relaxed);
                        AppendMenuW(menu, MF_STRING, 1, w!("Buka Sorela"));
                        AppendMenuW(menu, MF_STRING, 3, w!("Buka Jaringan"));
                        if active > 0 {
                            let lbl = wide(&format!("Hentikan perekaman ({active} sesi)"));
                            AppendMenuW(menu, MF_STRING, 4, lbl.as_ptr());
                        } else {
                            AppendMenuW(menu, MF_STRING | MF_GRAYED, 4, w!("Hentikan perekaman"));
                        }
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                        AppendMenuW(menu, MF_STRING, 2, w!("Keluar"));
                        let mut p = POINT::default();
                        GetCursorPos(&mut p);
                        SetForegroundWindow(hwnd);
                        let id = TrackPopupMenu(
                            menu,
                            TPM_RETURNCMD | TPM_RIGHTBUTTON,
                            p.x,
                            p.y,
                            0,
                            hwnd,
                            null(),
                        );
                        PostMessageW(hwnd, WM_NULL, 0, 0);
                        DestroyMenu(menu);
                        match id {
                            1 => signal(SHOW),
                            2 => signal(EXIT),
                            3 => signal(OPEN_NETWORK),
                            4 => signal(STOP_NET),
                            _ => {}
                        }
                    }
                }
                _ => {}
            },
            x if x != 0 && x == TASKBAR.load(Ordering::Relaxed) => signal(RESTORE),
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    0
}

pub struct Native {
    pub hwnd: HWND,
    mutex: HANDLE,
    pub tray_ok: bool,
}
impl Native {
    pub fn new() -> Result<Option<Self>> {
        unsafe {
            let name = if cfg!(feature = "ui-test") {
                w!("Local\\Sorela.Test")
            } else {
                w!("Local\\Sorela.1")
            };
            let mutex = CreateMutexW(null(), 0, name);
            if mutex.is_null() {
                return Err(std::io::Error::last_os_error().into());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let other = FindWindowW(CLASS, null());
                if !other.is_null() {
                    PostMessageW(other, REOPEN, 0, 0);
                }
                CloseHandle(mutex);
                return Ok(None);
            }
            let module = GetModuleHandleW(null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: module,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("Sorela Messages"),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                module,
                null(),
            );
            if hwnd.is_null() {
                CloseHandle(mutex);
                return Err("Gagal menyiapkan integrasi Windows.".into());
            }
            TASKBAR.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            let mut s = Self {
                hwnd,
                mutex,
                tray_ok: false,
            };
            #[cfg(not(feature = "ui-test"))]
            let _ = windows_sys::Win32::UI::Input::KeyboardAndMouse::RegisterHotKey(
                hwnd,
                AI_HOTKEY_ID,
                windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_ALT
                    | windows_sys::Win32::UI::Input::KeyboardAndMouse::MOD_NOREPEAT,
                b'Q' as u32,
            );
            s.add_icon();
            Ok(Some(s))
        }
    }
    fn nid(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }
    pub fn add_icon(&mut self) {
        unsafe {
            let mut d = self.nid();
            d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            d.uCallbackMessage = TRAY;
            d.hIcon = LoadIconW(GetModuleHandleW(null()), 1usize as _);
            if d.hIcon.is_null() {
                d.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
            }
            fill(&mut d.szTip, "Sorela • Klik untuk membuka");
            self.tray_ok = Shell_NotifyIconW(NIM_ADD, &d) != 0;
            NET_ACTIVE_SESSIONS.store(0, Ordering::Relaxed);
        }
    }
    pub fn set_network_indicator(&self, active_sessions: u32) {
        let previous=NET_ACTIVE_SESSIONS.swap(active_sessions,Ordering::Relaxed);
        if previous==active_sessions || !self.tray_ok {
            return;
        }
        let mut d = self.nid();
        d.uFlags = NIF_TIP;
        let tip = if active_sessions > 0 {
            format!("Sorela • {active_sessions} sesi jaringan aktif")
        } else {
            "Sorela • Klik untuk membuka".to_string()
        };
        fill(&mut d.szTip, &tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &d);
        }
    }
    pub fn notify(&self, title: &str, text: &str) -> bool {
        let mut d = self.nid();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO;
        fill(&mut d.szInfoTitle, title);
        fill(&mut d.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) != 0 }
    }
    pub fn copy(&self, text: &str) -> Result<()> {
        let data = wide(text);
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return Err("Clipboard sedang digunakan.".into());
            }
            let _guard = CloseClip;
            let h = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
            if h.is_null() {
                return Err("Memori clipboard tidak tersedia.".into());
            }
            let dest = GlobalLock(h) as *mut u16;
            if dest.is_null() {
                GlobalFree(h);
                return Err("Clipboard tidak tersedia.".into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), dest, data.len());
            GlobalUnlock(h);
            if EmptyClipboard() == 0 || SetClipboardData(13, h).is_null() {
                GlobalFree(h);
                return Err("Gagal menyalin teks.".into());
            }
        }
        Ok(())
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        crate::island::remove_appbar();
        crate::windows::shutdown();
        unsafe {
            let _ = windows_sys::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey(
                self.hwnd,
                AI_HOTKEY_ID,
            );
            Shell_NotifyIconW(NIM_DELETE, &self.nid());
            DestroyWindow(self.hwnd);
            CloseHandle(self.mutex);
        }
    }
}
struct CloseClip;
impl Drop for CloseClip {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

pub fn open(target: &str) -> Result<()> {
    crate::store::validate_link(target)?;
    let dest = wide(target);
    let code = unsafe {
        ShellExecuteW(
            null_mut(),
            w!("open"),
            dest.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if code <= 32 {
        return Err("Windows tidak dapat membuka tujuan ini.".into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChromeProfile {
    pub dir: String,
    pub label: String,
}

pub fn is_chrome_target(target: &str) -> bool {
    let lower = target.trim().to_ascii_lowercase();
    let name = lower.rsplit(['\\', '/']).next().unwrap_or(&lower);
    name == "chrome.exe"
        || name == "google chrome.lnk"
        || name == "chrome.lnk"
        || lower.contains("\\google\\chrome\\application\\chrome.exe")
}

pub fn exe_name_hint(target: &str) -> String {
    let lower = target.trim().to_ascii_lowercase();
    if is_chrome_target(&lower) {
        return "chrome.exe".into();
    }
    let name = lower.rsplit(['\\', '/']).next().unwrap_or("");
    if name.ends_with(".exe") {
        name.to_string()
    } else {
        String::new()
    }
}

pub fn find_chrome_exe() -> Option<String> {
    for (var, sub) in [
        ("PROGRAMFILES", r"Google\Chrome\Application\chrome.exe"),
        ("PROGRAMFILES(X86)", r"Google\Chrome\Application\chrome.exe"),
        ("LOCALAPPDATA", r"Google\Chrome\Application\chrome.exe"),
    ] {
        if let Some(root) = std::env::var_os(var) {
            let p = std::path::PathBuf::from(root).join(sub);
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    None
}

pub fn open_link(target: &str, chrome_profile: &str) -> Result<()> {
    crate::store::validate_link(target)?;
    let profile = chrome_profile.trim();
    if !crate::store::valid_chrome_profile(profile) {
        return Err("Nama profil Chrome tidak valid.".into());
    }
    #[cfg(feature = "ui-test")]
    {
        let _ = profile;
        return Ok(());
    }
    #[cfg(not(feature = "ui-test"))]
    {
        if !profile.is_empty() && is_chrome_target(target) {
            let exe = if target.to_ascii_lowercase().ends_with(".exe") {
                target.to_string()
            } else {
                find_chrome_exe().ok_or("File chrome.exe tidak ditemukan.")?
            };
            std::process::Command::new(exe)
                .arg(format!("--profile-directory={profile}"))
                .spawn()
                .map_err(|_| "Gagal membuka Google Chrome dengan profil ini.")?;
            return Ok(());
        }
        open(target)
    }
}

// Minimal recursive-descent JSON reader for Chrome `Local State` (`profile.info_cache`).
fn json_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && matches!(b[*i], b' ' | b'\t' | b'\r' | b'\n') {
        *i += 1;
    }
}
fn json_str(b: &[u8], i: &mut usize) -> Option<String> {
    json_ws(b, i);
    if *b.get(*i)? != b'"' {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while *i < b.len() {
        let ch = b[*i];
        *i += 1;
        if ch == b'"' {
            return Some(out);
        }
        if ch == b'\\' {
            let esc = *b.get(*i)?;
            *i += 1;
            match esc {
                b'"' => out.push('"'),
                b'\\' => out.push('\\'),
                b'/' => out.push('/'),
                b'b' => out.push('\u{0008}'),
                b'f' => out.push('\u{000C}'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                b'u' if *i + 4 <= b.len() => {
                    let hex = std::str::from_utf8(&b[*i..*i + 4]).ok()?;
                    *i += 4;
                    let code = u32::from_str_radix(hex, 16).ok()?;
                    if let Some(c) = char::from_u32(code) {
                        out.push(c);
                    }
                }
                _ => out.push(esc as char),
            }
        } else {
            let start = *i - 1;
            if ch < 0x80 {
                out.push(ch as char);
            } else {
                let s = std::str::from_utf8(&b[start..]).ok()?;
                let c = s.chars().next()?;
                *i = start + c.len_utf8();
                out.push(c);
            }
        }
    }
    None
}
fn json_skip(b: &[u8], i: &mut usize) -> Option<()> {
    json_ws(b, i);
    match *b.get(*i)? {
        b'"' => {
            json_str(b, i)?;
        }
        b'{' => {
            *i += 1;
            json_ws(b, i);
            if *b.get(*i)? == b'}' {
                *i += 1;
                return Some(());
            }
            loop {
                json_str(b, i)?;
                json_ws(b, i);
                if *b.get(*i)? != b':' {
                    return None;
                }
                *i += 1;
                json_skip(b, i)?;
                json_ws(b, i);
                match *b.get(*i)? {
                    b',' => *i += 1,
                    b'}' => {
                        *i += 1;
                        return Some(());
                    }
                    _ => return None,
                }
            }
        }
        b'[' => {
            *i += 1;
            json_ws(b, i);
            if *b.get(*i)? == b']' {
                *i += 1;
                return Some(());
            }
            loop {
                json_skip(b, i)?;
                json_ws(b, i);
                match *b.get(*i)? {
                    b',' => *i += 1,
                    b']' => {
                        *i += 1;
                        return Some(());
                    }
                    _ => return None,
                }
            }
        }
        _ => {
            while *i < b.len() && !matches!(b[*i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
            {
                *i += 1;
            }
        }
    }
    Some(())
}
fn json_obj_range<'a>(b: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let mut i = 0;
    json_ws(b, &mut i);
    if *b.get(i)? != b'{' {
        return None;
    }
    i += 1;
    loop {
        json_ws(b, &mut i);
        if *b.get(i)? == b'}' {
            return None;
        }
        let k = json_str(b, &mut i)?;
        json_ws(b, &mut i);
        if *b.get(i)? != b':' {
            return None;
        }
        i += 1;
        json_ws(b, &mut i);
        let val_start = i;
        json_skip(b, &mut i)?;
        if k == key {
            return Some(&b[val_start..i]);
        }
        json_ws(b, &mut i);
        match *b.get(i)? {
            b',' => i += 1,
            _ => return None,
        }
    }
}
fn json_obj_string(b: &[u8], key: &str) -> Option<String> {
    let raw = json_obj_range(b, key)?;
    let mut i = 0;
    json_str(raw, &mut i)
}

pub fn parse_chrome_profiles_json(raw: &str) -> Vec<ChromeProfile> {
    let Some(profile_obj) = json_obj_range(raw.as_bytes(), "profile") else {
        return Vec::new();
    };
    let Some(cache) = json_obj_range(profile_obj, "info_cache") else {
        return Vec::new();
    };
    let mut i = 0;
    json_ws(cache, &mut i);
    if cache.get(i) != Some(&b'{') {
        return Vec::new();
    }
    i += 1;
    let mut out = Vec::new();
    loop {
        json_ws(cache, &mut i);
        if cache.get(i) == Some(&b'}') || i >= cache.len() {
            break;
        }
        let Some(dir) = json_str(cache, &mut i) else {
            break;
        };
        json_ws(cache, &mut i);
        if cache.get(i) != Some(&b':') {
            break;
        }
        i += 1;
        json_ws(cache, &mut i);
        let val_start = i;
        if json_skip(cache, &mut i).is_none() {
            break;
        }
        let val = &cache[val_start..i];
        if crate::store::valid_chrome_profile(&dir) && !dir.is_empty() {
            let name = json_obj_string(val, "shortcut_name")
                .filter(|s| !s.trim().is_empty())
                .or_else(|| json_obj_string(val, "name").filter(|s| !s.trim().is_empty()))
                .or_else(|| json_obj_string(val, "gaia_given_name").filter(|s| !s.trim().is_empty()))
                .unwrap_or_else(|| dir.clone());
            let label = if name.eq_ignore_ascii_case(&dir) {
                dir.clone()
            } else {
                format!("{name} ({dir})")
            };
            out.push(ChromeProfile { dir, label });
        }
        json_ws(cache, &mut i);
        if cache.get(i) == Some(&b',') {
            i += 1;
        } else {
            break;
        }
    }
    out.sort_by(|a, b| {
        let ad = a.dir.eq_ignore_ascii_case("Default");
        let bd = b.dir.eq_ignore_ascii_case("Default");
        bd.cmp(&ad)
            .then_with(|| a.dir.to_lowercase().cmp(&b.dir.to_lowercase()))
    });
    out
}

#[cfg(feature = "ui-test")]
pub fn chrome_profiles() -> Vec<ChromeProfile> {
    vec![
        ChromeProfile {
            dir: "Default".into(),
            label: "Personal (Default)".into(),
        },
        ChromeProfile {
            dir: "Profile 1".into(),
            label: "Kerja (Profile 1)".into(),
        },
        ChromeProfile {
            dir: "Profile 2".into(),
            label: "Kampus (Profile 2)".into(),
        },
    ]
}

#[cfg(not(feature = "ui-test"))]
pub fn chrome_profiles() -> Vec<ChromeProfile> {
    use std::sync::{Mutex, OnceLock};
    use std::time::SystemTime;
    static CACHE: OnceLock<Mutex<(Option<SystemTime>, Vec<ChromeProfile>)>> = OnceLock::new();

    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let path = std::path::PathBuf::from(local)
        .join("Google")
        .join("Chrome")
        .join("User Data")
        .join("Local State");
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let cache = CACHE.get_or_init(|| Mutex::new((None, Vec::new())));
    if let Ok(g) = cache.lock()
        && g.0.is_some()
        && g.0 == mtime
    {
        return g.1.clone();
    }
    let parsed = std::fs::read_to_string(&path)
        .map(|raw| parse_chrome_profiles_json(&raw))
        .unwrap_or_default();
    if let Ok(mut g) = cache.lock() {
        *g = (mtime, parsed.clone());
    }
    parsed
}
pub fn browse() -> Option<String> {
    let mut path = [0u16; 4096];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: w!("Aplikasi Windows (*.exe)\0*.exe\0"),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(
        &path[..path.iter().position(|&c| c == 0)?],
    ))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    pub name: String,
    pub target: String,
}

#[cfg(feature = "ui-test")]
pub fn installed_apps() -> Vec<InstalledApp> {
    vec![
        InstalledApp {
            name: "Visual Studio Code".into(),
            target: "C:\\Program Files\\Microsoft VS Code\\Code.exe".into(),
        },
        InstalledApp {
            name: "Google Chrome".into(),
            target: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".into(),
        },
        InstalledApp {
            name: "Discord".into(),
            target: "C:\\Users\\Demo\\AppData\\Local\\Discord\\Update.exe".into(),
        },
        InstalledApp {
            name: "Spotify".into(),
            target: "C:\\Users\\Demo\\AppData\\Roaming\\Spotify\\Spotify.exe".into(),
        },
        InstalledApp {
            name: "Terminal".into(),
            target: "C:\\Windows\\System32\\wt.exe".into(),
        },
    ]
}

#[cfg(not(feature = "ui-test"))]
pub fn installed_apps() -> Vec<InstalledApp> {
    use std::{
        collections::HashSet,
        path::{Path, PathBuf},
    };
    fn is_junk(name: &str) -> bool {
        let l = name.to_ascii_lowercase();
        [
            "uninstall",
            "remove ",
            "readme",
            "read me",
            "license",
            "release notes",
            "documentation",
            "manual",
            "website",
            "visit ",
            "check for update",
            "help",
            "faq",
            "troubleshooting",
            "about ",
            "changelog",
        ]
        .iter()
        .any(|k| l.contains(k))
    }
    fn walk(dir: &Path, depth: u8, out: &mut Vec<InstalledApp>, seen: &mut HashSet<String>) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_dir() {
                walk(&path, depth + 1, out, seen);
            } else if ft.is_file()
                && path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
            {
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let name = stem.trim();
                if name.is_empty() || is_junk(name) {
                    continue;
                }
                let key = name.to_lowercase();
                if seen.insert(key) {
                    out.push(InstalledApp {
                        name: name.to_string(),
                        target: path.to_string_lossy().to_string(),
                    });
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for var in ["APPDATA", "PROGRAMDATA"] {
        if let Some(root) = std::env::var_os(var) {
            let menu = PathBuf::from(root)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs");
            walk(&menu, 0, &mut out, &mut seen);
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

pub fn pick_folder() -> Option<String> {
    #[cfg(feature = "ui-test")]
    {
        None
    }
    #[cfg(not(feature = "ui-test"))]
    {
        use std::{ffi::c_void, ptr::null_mut};
        #[repr(C)]
        struct Guid {
            data1: u32,
            data2: u16,
            data3: u16,
            data4: [u8; 8],
        }
        #[repr(C)]
        struct IFileOpenDialogVtbl {
            query_interface: usize,
            add_ref: usize,
            release: unsafe extern "system" fn(*mut c_void) -> u32,
            show: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
            set_file_types: usize,
            set_file_type_index: usize,
            get_file_type_index: usize,
            advise: usize,
            unadvise: usize,
            set_options: unsafe extern "system" fn(*mut c_void, u32) -> i32,
            get_options: usize,
            set_default_folder: usize,
            set_folder: usize,
            get_folder: usize,
            get_current_selection: usize,
            set_file_name: usize,
            get_file_name: usize,
            set_title: unsafe extern "system" fn(*mut c_void, *const u16) -> i32,
            set_ok_button_label: usize,
            set_file_name_label: usize,
            get_result: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
        }
        #[repr(C)]
        struct IShellItemVtbl {
            query_interface: usize,
            add_ref: usize,
            release: unsafe extern "system" fn(*mut c_void) -> u32,
            bind_to_handler: usize,
            get_parent: usize,
            get_display_name: unsafe extern "system" fn(*mut c_void, u32, *mut *mut u16) -> i32,
        }
        #[link(name = "ole32")]
        unsafe extern "system" {
            fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
            fn CoUninitialize();
            fn CoCreateInstance(
                rclsid: *const Guid,
                outer: *mut c_void,
                ctx: u32,
                riid: *const Guid,
                out: *mut *mut c_void,
            ) -> i32;
            fn CoTaskMemFree(ptr: *mut c_void);
        }
        const CLSID_FILE_OPEN_DIALOG: Guid = Guid {
            data1: 0xDC1C_5A9C,
            data2: 0xE88A,
            data3: 0x4DDE,
            data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
        };
        const IID_IFILE_OPEN_DIALOG: Guid = Guid {
            data1: 0xD57C_7288,
            data2: 0xD4AD,
            data3: 0x4768,
            data4: [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
        };
        const COINIT_APARTMENTTHREADED: u32 = 0x2;
        const CLSCTX_INPROC_SERVER: u32 = 0x1;
        const FOS_NOCHANGEDIR: u32 = 0x8;
        const FOS_PICKFOLDERS: u32 = 0x20;
        const FOS_FORCEFILESYSTEM: u32 = 0x40;
        const SIGDN_FILESYSPATH: u32 = 0x8005_8000;

        unsafe {
            let co_rc = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
            let need_uninit = co_rc >= 0;
            let mut dialog: *mut c_void = null_mut();
            let hr = CoCreateInstance(
                &CLSID_FILE_OPEN_DIALOG,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IFILE_OPEN_DIALOG,
                &mut dialog,
            );
            if hr < 0 || dialog.is_null() {
                if need_uninit {
                    CoUninitialize();
                }
                return None;
            }
            let dvt = &*(*(dialog as *const *const IFileOpenDialogVtbl));
            let _ = (dvt.set_options)(
                dialog,
                FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_NOCHANGEDIR,
            );
            let title = wide("Pilih folder untuk dipindai");
            let _ = (dvt.set_title)(dialog, title.as_ptr());
            let show_hr = (dvt.show)(dialog, GetActiveWindow() as *mut c_void);
            let mut out_path = None;
            if show_hr >= 0 {
                let mut item: *mut c_void = null_mut();
                if (dvt.get_result)(dialog, &mut item) >= 0 && !item.is_null() {
                    let ivt = &*(*(item as *const *const IShellItemVtbl));
                    let mut raw_name: *mut u16 = null_mut();
                    if (ivt.get_display_name)(item, SIGDN_FILESYSPATH, &mut raw_name) >= 0
                        && !raw_name.is_null()
                    {
                        let mut len = 0usize;
                        while *raw_name.add(len) != 0 && len < 32_768 {
                            len += 1;
                        }
                        let slice = std::slice::from_raw_parts(raw_name, len);
                        out_path = Some(String::from_utf16_lossy(slice));
                        CoTaskMemFree(raw_name as *mut c_void);
                    }
                    (ivt.release)(item);
                }
            }
            (dvt.release)(dialog);
            if need_uninit {
                CoUninitialize();
            }
            out_path
        }
    }
}

pub fn pick_csv_save_path(default_name: &str) -> Result<Option<String>> {
    let mut path = [0u16; 4096];
    fill(&mut path, default_name);
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: w!("CSV (*.csv)\0*.csv\0Semua file (*.*)\0*.*\0"),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrDefExt: w!("csv"),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return Ok(None);
    }
    let Some(end) = path.iter().position(|&c| c == 0) else {
        return Ok(None);
    };
    Ok(Some(String::from_utf16_lossy(&path[..end])))
}

pub fn pick_file_save_ext(default_name: &str, filter: *const u16, def_ext: *const u16) -> Result<Option<String>> {
    let mut path = [0u16; 4096];
    fill(&mut path, default_name);
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: filter,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrDefExt: def_ext,
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return Ok(None);
    }
    let Some(end) = path.iter().position(|&c| c == 0) else {
        return Ok(None);
    };
    Ok(Some(String::from_utf16_lossy(&path[..end])))
}

pub fn pick_file_open_ext(filter: *const u16) -> Result<Option<String>> {
    let mut path = [0u16; 4096];
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: filter,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
        return Ok(None);
    }
    let Some(end) = path.iter().position(|&c| c == 0) else {
        return Ok(None);
    };
    Ok(Some(String::from_utf16_lossy(&path[..end])))
}

pub fn pick_csv_open_path() -> Result<Option<String>> {
    pick_file_open_ext(w!("CSV (*.csv)\0*.csv\0Semua file (*.*)\0*.*\0"))
}

pub fn pick_png_save_path(default_name: &str) -> Result<Option<String>> {
    pick_file_save_ext(default_name, w!("PNG (*.png)\0*.png\0Semua file (*.*)\0*.*\0"), w!("png"))
}

pub fn pick_mft_open_path() -> Result<Option<String>> {
    pick_file_open_ext(w!("MFT Dump (*.mft;*.bin)\0*.mft;*.bin\0Semua file (*.*)\0*.*\0"))
}

pub fn pick_mft_save_path(default_name: &str) -> Result<Option<String>> {
    pick_file_save_ext(default_name, w!("MFT Dump (*.mft)\0*.mft\0Semua file (*.*)\0*.*\0"), w!("mft"))
}

pub fn pick_image_open_path() -> Result<Option<String>> {
    pick_file_open_ext(w!("Gambar (*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp)\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp\0Semua file (*.*)\0*.*\0"))
}

pub fn pick_any_file_open_path() -> Result<Option<String>> {
    pick_file_open_ext(w!("Semua file (*.*)\0*.*\0Dokumen (*.pdf;*.pptx;*.docx;*.xlsx;*.txt;*.md)\0*.pdf;*.pptx;*.docx;*.xlsx;*.txt;*.md\0"))
}

pub fn pick_any_file_save_path(default_name: &str, ext: &str) -> Result<Option<String>> {
    let ext_w: Vec<u16> = ext.encode_utf16().chain(std::iter::once(0)).collect();
    let def_ptr = if ext.is_empty() { std::ptr::null() } else { ext_w.as_ptr() };
    pick_file_save_ext(default_name, w!("Semua file (*.*)\0*.*\0"), def_ptr)
}

pub fn save_note_file(title: &str, content: &str) -> Result<Option<String>> {
    let sanitized: String = title
        .chars()
        .map(|c| {
            if c.is_control() || "\\/:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let default_name = format!(
        "{}.md",
        if sanitized.trim().is_empty() {
            "catatan"
        } else {
            sanitized.trim()
        }
    );
    let mut path = [0u16; 4096];
    fill(&mut path, &default_name);
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: unsafe { GetActiveWindow() },
        lpstrFilter: w!("Markdown (*.md)\0*.md\0Teks (*.txt)\0*.txt\0"),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrDefExt: w!("md"),
        Flags: OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_EXPLORER,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut ofn) } == 0 {
        return Ok(None);
    }
    let Some(end) = path.iter().position(|&c| c == 0) else {
        return Ok(None);
    };
    let dest = String::from_utf16_lossy(&path[..end]);
    std::fs::write(&dest, content)?;
    Ok(Some(dest))
}
pub fn set_awake(on: bool) {
    #[cfg(not(feature = "ui-test"))]
    unsafe {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
        };
        let flags = if on {
            ES_CONTINUOUS | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        };
        SetThreadExecutionState(flags);
    }
    #[cfg(feature = "ui-test")]
    let _ = on;
}
pub fn is_autostart() -> bool {
    #[cfg(feature = "ui-test")]
    {
        false
    }
    #[cfg(not(feature = "ui-test"))]
    unsafe {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
        };
        let mut key: HKEY = null_mut();
        let sub = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run");
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub, 0, KEY_READ, &mut key) != 0 {
            return false;
        }
        let mut size = 0u32;
        let ok = RegQueryValueExW(key, w!("Sorela"), null(), null_mut(), null_mut(), &mut size) == 0
            && size > 0;
        RegCloseKey(key);
        ok
    }
}
pub fn set_autostart(enable: bool) -> Result<()> {
    #[cfg(feature = "ui-test")]
    {
        let _ = enable;
        Ok(())
    }
    #[cfg(not(feature = "ui-test"))]
    unsafe {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
            RegOpenKeyExW, RegSetValueExW,
        };
        let mut key: HKEY = null_mut();
        let sub = w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run");
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub, 0, KEY_SET_VALUE, &mut key) != 0 {
            return Err("Tidak dapat mengakses pengaturan startup Windows.".into());
        }
        if enable {
            let exe = std::env::current_exe()?;
            let val = wide(&format!("\"{}\"", exe.to_string_lossy()));
            let res = RegSetValueExW(
                key,
                w!("Sorela"),
                0,
                REG_SZ,
                val.as_ptr() as *const u8,
                (val.len() * 2) as u32,
            );
            RegCloseKey(key);
            if res != 0 {
                return Err("Gagal menyimpan startup Windows.".into());
            }
        } else {
            let _ = RegDeleteValueW(key, w!("Sorela"));
            RegCloseKey(key);
        }
        Ok(())
    }
}
pub fn is_quiet_hours(hour: u32, start: i32, end: i32) -> bool {
    let h = hour as i32;
    let s = start.clamp(0, 23);
    let e = end.clamp(0, 23);
    if s == e {
        false
    } else if s < e {
        h >= s && h < e
    } else {
        h >= s || h < e
    }
}
pub fn is_sore_time(hour: u32, minute: u32) -> bool {
    let mins = hour * 60 + minute;
    mins >= 17 * 60 + 30 || mins < 5 * 60 + 30
}
pub fn play_chime() {
    #[cfg(not(feature = "ui-test"))]
    {
        use std::sync::OnceLock;
        use windows_sys::Win32::Media::Audio::{
            PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT,
        };
        static WAV: OnceLock<Vec<u8>> = OnceLock::new();
        let bytes = WAV.get_or_init(|| {
            let sr = 22_050u32;
            let dur_s = 0.65f32;
            let samples = (sr as f32 * dur_s) as usize;
            let data_len = (samples * 2) as u32;
            let mut wav = Vec::with_capacity(44 + data_len as usize);
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&(36 + data_len).to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&16u32.to_le_bytes());
            wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
            wav.extend_from_slice(&1u16.to_le_bytes()); // mono
            wav.extend_from_slice(&sr.to_le_bytes());
            wav.extend_from_slice(&(sr * 2).to_le_bytes());
            wav.extend_from_slice(&2u16.to_le_bytes());
            wav.extend_from_slice(&16u16.to_le_bytes());
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&data_len.to_le_bytes());
            let tau = std::f32::consts::TAU;
            for i in 0..samples {
                let t = i as f32 / sr as f32;
                // Warm two-note chime: C5 (523.25 Hz) -> G5 (783.99 Hz)
                let n1 = (t * tau * 523.25).sin() * (-t * 6.5).exp();
                let t2 = (t - 0.14).max(0.0);
                let n2 = if t >= 0.14 {
                    (t2 * tau * 783.99).sin() * (-t2 * 5.8).exp()
                } else {
                    0.0
                };
                let attack = (t / 0.015).min(1.0);
                let val = ((n1 * 0.45 + n2 * 0.42) * attack * 0.42).clamp(-1.0, 1.0);
                wav.extend_from_slice(&((val * 32767.0) as i16).to_le_bytes());
            }
            wav
        });
        unsafe {
            PlaySoundW(
                bytes.as_ptr() as *const u16,
                null_mut(),
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }
}
pub fn maximize_main_window() {
    #[cfg(not(feature = "ui-test"))]
    unsafe {
        let hwnd = FindWindowW(null(), w!("Sorela"));
        let mut pid = 0;
        if !hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == std::process::id()
        {
            ShowWindow(hwnd, SW_MAXIMIZE);
        }
    }
}
pub fn front() {
    unsafe {
        let hwnd = FindWindowW(null(), w!("Sorela"));
        let mut pid = 0;
        if !hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == std::process::id()
        {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}
#[cfg(not(feature = "ui-test"))]
pub fn tint_titlebar(dark: bool) {
    use std::sync::atomic::AtomicI32;
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmSetWindowAttribute,
    };
    static LAST: AtomicI32 = AtomicI32::new(-1);
    let mode = if dark { 1 } else { 0 };
    if LAST.load(Ordering::Relaxed) == mode {
        return;
    }
    unsafe {
        let hwnd = FindWindowW(null(), w!("Sorela"));
        let mut pid = 0;
        if hwnd.is_null()
            || GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid != std::process::id()
        {
            return;
        }
        LAST.store(mode, Ordering::Relaxed);
        let dark_val: i32 = mode;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&dark_val as *const i32).cast(),
            size_of::<i32>() as u32,
        );
        // COLORREF uses 0x00BBGGRR byte order matching C.sidebar (#EDE8DF light / #0E1110 dark).
        let caption: u32 = if dark { 0x0010_110E } else { 0x00DF_E8ED };
        let text: u32 = if dark { 0x00E3_EAED } else { 0x0021_231E };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            (&caption as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR as u32,
            (&text as *const u32).cast(),
            size_of::<u32>() as u32,
        );
    }
}
#[cfg(feature = "ui-test")]
pub fn tint_titlebar(_dark: bool) {}

#[cfg(not(feature = "ui-test"))]
pub fn alert(message: &str) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            w!("Sorela"),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Batch-extract RGBA icons on a background worker using a single COM STA apartment init.
#[cfg(not(feature = "ui-test"))]
pub fn extract_icons_batch(paths: &[String]) -> Vec<(String, Option<(u32, u32, Vec<u8>)>)> {
    struct StaGuard(bool);
    impl Drop for StaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { windows::Win32::System::Com::CoUninitialize() };
            }
        }
    }
    let _sta = StaGuard(unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .is_ok()
    });
    paths
        .iter()
        .map(|p| (p.trim().to_lowercase(), extract_icon_rgba_inner(p)))
        .collect()
}

#[cfg(feature = "ui-test")]
pub fn extract_icons_batch(paths: &[String]) -> Vec<(String, Option<(u32, u32, Vec<u8>)>)> {
    paths
        .iter()
        .map(|p| (p.trim().to_lowercase(), extract_icon_rgba(p)))
        .collect()
}

/// Extract a 32-bit RGBA icon for `.exe`, `.lnk`, `.ico`, or folder paths via Windows Shell.
/// Returns `None` for URLs or missing/unreadable targets; all GDI/icon handles are freed safely.
#[cfg(not(feature = "ui-test"))]
pub fn extract_icon_rgba(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    struct StaGuard(bool);
    impl Drop for StaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { windows::Win32::System::Com::CoUninitialize() };
            }
        }
    }
    let _sta = StaGuard(unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .is_ok()
    });
    extract_icon_rgba_inner(path)
}

#[cfg(not(feature = "ui-test"))]
fn extract_icon_rgba_inner(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let trimmed = path.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || !std::path::Path::new(trimmed).exists()
    {
        return None;
    }
    struct IconGuard(HICON);
    impl Drop for IconGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { DestroyIcon(self.0) };
            }
        }
    }
    struct ObjGuard(HGDIOBJ);
    impl Drop for ObjGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { DeleteObject(self.0) };
            }
        }
    }
    unsafe {
        let mut shfi: SHFILEINFOW = std::mem::zeroed();
        let rc = SHGetFileInfoW(
            wide(trimmed).as_ptr(),
            0,
            &mut shfi,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if rc == 0 || shfi.hIcon.is_null() {
            return None;
        }
        let _icon = IconGuard(shfi.hIcon);
        let mut info: ICONINFO = std::mem::zeroed();
        if GetIconInfo(shfi.hIcon, &mut info) == 0 {
            return None;
        }
        let _color = ObjGuard(info.hbmColor as HGDIOBJ);
        let _mask = ObjGuard(info.hbmMask as HGDIOBJ);
        if info.hbmColor.is_null() {
            return None;
        }
        let mut bm: BITMAP = std::mem::zeroed();
        if GetObjectW(
            info.hbmColor as HGDIOBJ,
            size_of::<BITMAP>() as i32,
            (&mut bm as *mut BITMAP).cast(),
        ) == 0
        {
            return None;
        }
        let w = bm.bmWidth;
        let h = bm.bmHeight;
        if !(1..=256).contains(&w) || !(1..=256).contains(&h) {
            return None;
        }
        #[repr(C)]
        struct Bmi32 {
            header: BITMAPINFOHEADER,
            colors: [RGBQUAD; 3],
        }
        let mut bmi = Bmi32 {
            header: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            colors: [std::mem::zeroed(); 3],
        };
        let bmi_ptr = (&mut bmi as *mut Bmi32).cast::<BITMAPINFO>();
        let hdc = GetDC(null_mut());
        if hdc.is_null() {
            return None;
        }
        struct DcGuard(HDC);
        impl Drop for DcGuard {
            fn drop(&mut self) {
                unsafe { ReleaseDC(null_mut(), self.0) };
            }
        }
        let _dc = DcGuard(hdc);
        let byte_len = (w as usize) * (h as usize) * 4;
        let mut pixels = vec![0u8; byte_len];
        let got = GetDIBits(
            hdc,
            info.hbmColor,
            0,
            h as u32,
            pixels.as_mut_ptr().cast(),
            bmi_ptr,
            DIB_RGB_COLORS,
        );
        if got == 0 {
            return None;
        }
        // Check whether the icon supplies an alpha channel; if all A == 0, derive alpha from hbmMask.
        let has_alpha = pixels.chunks_exact(4).any(|p| p[3] != 0);
        if !has_alpha && !info.hbmMask.is_null() {
            let mut mask = vec![0u8; byte_len];
            let got_mask = GetDIBits(
                hdc,
                info.hbmMask,
                0,
                h as u32,
                mask.as_mut_ptr().cast(),
                bmi_ptr,
                DIB_RGB_COLORS,
            );
            if got_mask != 0 {
                for (px, mp) in pixels.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                    px[3] = if mp[0] == 0 { 255 } else { 0 };
                }
            } else {
                for px in pixels.chunks_exact_mut(4) {
                    px[3] = 255;
                }
            }
        }
        // BGRA -> RGBA
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
        Some((w as u32, h as u32, pixels))
    }
}

#[cfg(feature = "ui-test")]
pub fn extract_icon_rgba(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let lower = path.to_ascii_lowercase();
    let (r, g, b) = if lower.contains("code.exe") {
        (0u8, 122u8, 204u8)
    } else if lower.contains("chrome.exe") {
        (66, 133, 244)
    } else if lower.contains("discord") {
        (88, 101, 242)
    } else if lower.contains("spotify") {
        (29, 185, 84)
    } else if lower.contains("wt.exe") {
        (45, 52, 54)
    } else {
        return None;
    };
    // Crisp 32x32 rounded-square mock icon with subtle inner mark to verify RGBA channel order.
    let size = 32usize;
    let mut out = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let cx = if x < 7 {
                7.0 - x as f32
            } else if x > 24 {
                x as f32 - 24.0
            } else {
                0.0
            };
            let cy = if y < 7 {
                7.0 - y as f32
            } else if y > 24 {
                y as f32 - 24.0
            } else {
                0.0
            };
            let dist = (cx * cx + cy * cy).sqrt();
            let i = (y * size + x) * 4;
            if dist <= 7.0 {
                let inner_ring = (x >= 10 && x <= 21 && y >= 10 && y <= 21)
                    && (x <= 12 || x >= 19 || y <= 12 || y >= 19);
                if inner_ring {
                    out[i] = 255;
                    out[i + 1] = 255;
                    out[i + 2] = 255;
                    out[i + 3] = 240;
                } else {
                    out[i] = r;
                    out[i + 1] = g;
                    out[i + 2] = b;
                    out[i + 3] = 255;
                }
            }
        }
    }
    Some((size as u32, size as u32, out))
}

#[cfg(all(test, not(feature = "ui-test")))]
mod tests {
    use super::*;

    #[test]
    fn extract_windows_exe_icon_rgba() {
        assert!(extract_icon_rgba("https://example.com").is_none());
        let path = r"C:\Windows\System32\notepad.exe";
        if std::path::Path::new(path).exists() {
            let (w, h, rgba) = extract_icon_rgba(path).expect("notepad icon");
            assert!(w >= 16 && h >= 16);
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            assert!(rgba.chunks_exact(4).any(|p| p[3] > 0));
        }
    }

    #[test]
    fn chrome_profile_json_and_detection() {
        assert!(is_chrome_target(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert!(is_chrome_target(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Google Chrome.lnk"));
        assert!(!is_chrome_target(r"C:\Windows\System32\notepad.exe"));
        assert_eq!(exe_name_hint(r"C:\ProgramData\Google Chrome.lnk"), "chrome.exe");

        let sample = r#"{
            "other": {"nested": [1, 2, {"a": "b"}]},
            "profile": {
                "info_cache": {
                    "Profile 2": {"name": "Kampus"},
                    "Default": {"name": "Utama", "shortcut_name": "Personal"},
                    "bad\"dir": {"name": "Evil"},
                    "Profile 1": {"name": "Kerja \"Tim\""}
                }
            }
        }"#;
        let list = parse_chrome_profiles_json(sample);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].dir, "Default");
        assert_eq!(list[0].label, "Personal (Default)");
        assert_eq!(list[1].dir, "Profile 1");
        assert_eq!(list[1].label, "Kerja \"Tim\" (Profile 1)");
        assert_eq!(list[2].dir, "Profile 2");
    }
}
