// Global keyboard activity, WPM monitor, and buffered SQLite capture queue.
// Uses Win32 WH_KEYBOARD_LL on a dedicated message-loop thread with zero input blocking.
use chrono::Local;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_RAM_ENTRIES: usize = 120;
const MAX_PENDING_DB: usize = 2000;
const TYPING_ACTIVE_MS: i64 = 5_000;
const WPM_WINDOW_MS: i64 = 12_000;
const REPEAT_DEBOUNCE_MS: i64 = 65;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeylogEntry {
    pub timestamp_ms: i64,
    pub day: String,
    pub time_label: String,
    pub app: String,
    pub window_title: String,
    pub vk_code: u16,
    pub scan_code: u32,
    pub label: String,
    pub ch: String,
    pub typing_key: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeylogSnapshot {
    pub enabled: bool,
    pub typing_active: bool,
    pub wpm: f64,
    pub wpm_short: String,
    pub status_text: String,
    pub recent_text: String,
    pub last_time: String,
}

pub fn is_typing_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x08 | 0x09 | 0x0D | 0x20 | 0x30..=0x39 | 0x41..=0x5A | 0x60..=0x6F | 0xBA..=0xDF | 0xE2
    )
}

pub fn format_vk_label(vk: u16) -> String {
    match vk {
        0x08 => "Back".into(),
        0x09 => "Tab".into(),
        0x0D => "Enter".into(),
        0x10 | 0xA0 | 0xA1 => "Shift".into(),
        0x11 | 0xA2 | 0xA3 => "Ctrl".into(),
        0x12 | 0xA4 | 0xA5 => "Alt".into(),
        0x14 => "Caps".into(),
        0x1B => "Esc".into(),
        0x20 => "Spasi".into(),
        0x21 => "PgUp".into(),
        0x22 => "PgDn".into(),
        0x23 => "End".into(),
        0x24 => "Home".into(),
        0x25 => "Kiri".into(),
        0x26 => "Atas".into(),
        0x27 => "Kanan".into(),
        0x28 => "Bawah".into(),
        0x2D => "Ins".into(),
        0x2E => "Del".into(),
        0x5B | 0x5C => "Win".into(),
        0x30..=0x39 | 0x41..=0x5A => ((vk as u8) as char).to_string(),
        0x60..=0x69 => format!("Num{}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0xBA => ";".into(),
        0xBB => "=".into(),
        0xBC => ",".into(),
        0xBD => "-".into(),
        0xBE => ".".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        0xDB => "[".into(),
        0xDC => "\\".into(),
        0xDD => "]".into(),
        0xDE => "'".into(),
        _ => format!("K{vk:02X}"),
    }
}

/// Convert virtual key + modifier flags to readable character text without mutating dead-key state.
pub fn resolve_key_char(vk: u16, shift: bool, caps: bool, ctrl: bool, alt: bool) -> String {
    if ctrl || alt {
        return String::new();
    }
    match vk {
        0x08 => "\x08".into(),
        0x09 => "\t".into(),
        0x0D => "\n".into(),
        0x20 => " ".into(),
        0x41..=0x5A => {
            let upper = shift ^ caps;
            let b = if upper { vk as u8 } else { (vk as u8) + 32 };
            (b as char).to_string()
        }
        0x30..=0x39 => {
            let shifted = [")", "!", "@", "#", "$", "%", "^", "&", "*", "("];
            if shift {
                shifted[(vk - 0x30) as usize].into()
            } else {
                ((vk as u8) as char).to_string()
            }
        }
        0x60..=0x69 => format!("{}", vk - 0x60),
        0xBA => (if shift { ":" } else { ";" }).into(),
        0xBB => (if shift { "+" } else { "=" }).into(),
        0xBC => (if shift { "<" } else { "," }).into(),
        0xBD => (if shift { "_" } else { "-" }).into(),
        0xBE => (if shift { ">" } else { "." }).into(),
        0xBF => (if shift { "?" } else { "/" }).into(),
        0xC0 => (if shift { "~" } else { "`" }).into(),
        0xDB => (if shift { "{" } else { "[" }).into(),
        0xDC => (if shift { "|" } else { "\\" }).into(),
        0xDD => (if shift { "}" } else { "]" }).into(),
        0xDE => (if shift { "\"" } else { "'" }).into(),
        _ => String::new(),
    }
}

pub fn compute_typing_metrics(
    entries: &[KeylogEntry],
    enabled: bool,
    now_ms: i64,
) -> KeylogSnapshot {
    if !enabled {
        let last_time = entries.last().map(|e| e.time_label.clone()).unwrap_or_default();
        return KeylogSnapshot {
            enabled: false,
            typing_active: false,
            wpm: 0.0,
            wpm_short: String::new(),
            status_text: "Dijeda".into(),
            recent_text: format_recent_keys(entries),
            last_time,
        };
    }

    let recent_window: Vec<&KeylogEntry> = entries
        .iter()
        .filter(|e| e.typing_key && now_ms.saturating_sub(e.timestamp_ms) <= WPM_WINDOW_MS)
        .collect();

    let typing_active = entries
        .last()
        .is_some_and(|e| e.typing_key && now_ms.saturating_sub(e.timestamp_ms) <= TYPING_ACTIVE_MS);

    let wpm = if typing_active && recent_window.len() >= 2 {
        let first_ts = recent_window.first().map(|e| e.timestamp_ms).unwrap_or(now_ms);
        let last_ts = recent_window.last().map(|e| e.timestamp_ms).unwrap_or(now_ms);
        let span_s = ((last_ts - first_ts) as f64 / 1000.0).max(2.0);
        let words = recent_window.len() as f64 / 5.0;
        ((words / span_s) * 60.0).clamp(0.0, 240.0)
    } else {
        0.0
    };

    let rounded = wpm.round() as i32;
    let wpm_short = if typing_active && rounded > 0 {
        format!("{rounded} WPM")
    } else {
        String::new()
    };
    let status_text = if typing_active {
        if rounded > 0 {
            format!("Ketik · {rounded} WPM")
        } else {
            "Mengetik".into()
        }
    } else {
        "Siap".into()
    };

    KeylogSnapshot {
        enabled: true,
        typing_active,
        wpm,
        wpm_short,
        status_text,
        recent_text: format_recent_keys(entries),
        last_time: entries.last().map(|e| e.time_label.clone()).unwrap_or_default(),
    }
}

fn format_recent_keys(entries: &[KeylogEntry]) -> String {
    if entries.is_empty() {
        return "Belum ada ketikan".into();
    }
    let slice_start = entries.len().saturating_sub(8);
    entries[slice_start..]
        .iter()
        .map(|e| e.label.as_str())
        .collect::<Vec<_>>()
        .join(" · ")
}

struct SharedState {
    enabled: AtomicBool,
    generation: std::sync::atomic::AtomicU64,
    entries: Mutex<VecDeque<KeylogEntry>>,
    pending_db: Mutex<Vec<KeylogEntry>>,
    #[cfg(not(feature = "ui-test"))]
    last_window: Mutex<(usize, String)>,
    #[cfg(not(feature = "ui-test"))]
    thread_id: std::sync::atomic::AtomicU32,
    #[cfg(not(feature = "ui-test"))]
    stop_requested: AtomicBool,
}

// WebView2 receives keyboard input outside Slint. Never collect it while a
// private embedded service page is selected, including during navigation and login.
static WHATSAPP_VISIBLE: AtomicBool = AtomicBool::new(false);
static YOUTUBE_MUSIC_VISIBLE: AtomicBool = AtomicBool::new(false);

pub fn set_whatsapp_visible(visible: bool) {
    WHATSAPP_VISIBLE.store(visible, Ordering::SeqCst);
}

pub fn set_youtube_music_visible(visible: bool) {
    YOUTUBE_MUSIC_VISIBLE.store(visible, Ordering::SeqCst);
}

impl SharedState {
    fn push_entry(&self, entry: KeylogEntry) {
        let mut pushed = false;
        if let Ok(mut guard) = self.entries.try_lock() {
            if let Some(last) = guard.back()
                && last.vk_code == entry.vk_code
                && entry.timestamp_ms.saturating_sub(last.timestamp_ms) < REPEAT_DEBOUNCE_MS
            {
                return;
            }
            if guard.len() >= MAX_RAM_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry.clone());
            pushed = true;
        }
        if let Ok(mut dbq) = self.pending_db.try_lock()
            && dbq.len() < MAX_PENDING_DB
        {
            dbq.push(entry);
            pushed = true;
        }
        if pushed {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(not(feature = "ui-test"))]
static HOOK_SHARED: std::sync::OnceLock<Arc<SharedState>> = std::sync::OnceLock::new();

pub struct Keylogger {
    shared: Arc<SharedState>,
    #[cfg(not(feature = "ui-test"))]
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Default for Keylogger {
    fn default() -> Self {
        Self::new()
    }
}

impl Keylogger {
    pub fn new() -> Self {
        #[cfg(not(feature = "ui-test"))]
        let shared = HOOK_SHARED
            .get_or_init(|| {
                Arc::new(SharedState {
                    enabled: AtomicBool::new(true),
                    generation: std::sync::atomic::AtomicU64::new(0),
                    entries: Mutex::new(VecDeque::with_capacity(MAX_RAM_ENTRIES)),
                    pending_db: Mutex::new(Vec::new()),
                    last_window: Mutex::new((0, String::new())),
                    thread_id: std::sync::atomic::AtomicU32::new(0),
                    stop_requested: AtomicBool::new(false),
                })
            })
            .clone();
        #[cfg(feature = "ui-test")]
        let shared = Arc::new(SharedState {
            enabled: AtomicBool::new(true),
            generation: std::sync::atomic::AtomicU64::new(0),
            entries: Mutex::new(VecDeque::with_capacity(MAX_RAM_ENTRIES)),
            pending_db: Mutex::new(Vec::new()),
        });
        Self {
            shared,
            #[cfg(not(feature = "ui-test"))]
            worker: None,
        }
    }

    pub fn generation(&self) -> u64 {
        self.shared.generation.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        if self.shared.enabled.swap(enabled, Ordering::Relaxed) != enabled {
            self.shared.generation.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.shared.enabled.load(Ordering::Relaxed)
    }

    pub fn toggle_enabled(&self) -> bool {
        let next = !self.is_enabled();
        self.set_enabled(next);
        next
    }

    pub fn clear_entries(&self) {
        if let Ok(mut guard) = self.shared.entries.lock() {
            guard.clear();
        }
        if let Ok(mut dbq) = self.shared.pending_db.lock() {
            dbq.clear();
        }
        self.shared.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn clear_ram_display(&self) {
        if let Ok(mut guard) = self.shared.entries.lock() {
            guard.clear();
        }
        self.shared.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn drain_pending(&self) -> Vec<KeylogEntry> {
        self.shared
            .pending_db
            .lock()
            .map(|mut g| std::mem::take(&mut *g))
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> KeylogSnapshot {
        let enabled = self.is_enabled();
        let now_ms = Local::now().timestamp_millis();
        let entries: Vec<KeylogEntry> = self
            .shared
            .entries
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default();
        compute_typing_metrics(&entries, enabled, now_ms)
    }

    #[cfg(feature = "ui-test")]
    pub fn push_sample(&self, vks: &[u16]) {
        self.push_sample_in_app(vks, "Code", "Sorela - main.rs");
    }

    #[cfg(feature = "ui-test")]
    pub fn push_sample_in_app(&self, vks: &[u16], app: &str, title: &str) {
        let now = Local::now();
        let now_ms = now.timestamp_millis();
        let day = now.format("%Y-%m-%d").to_string();
        let now_label = now.format("%H:%M:%S").to_string();
        let n = vks.len() as i64;
        for (idx, &vk) in vks.iter().enumerate() {
            let offset_ms = (n - 1 - idx as i64) * 180;
            self.shared.push_entry(KeylogEntry {
                timestamp_ms: now_ms - offset_ms,
                day: day.clone(),
                time_label: now_label.clone(),
                app: app.into(),
                window_title: title.into(),
                vk_code: vk,
                scan_code: vk as u32,
                label: format_vk_label(vk),
                ch: resolve_key_char(vk, false, false, false, false),
                typing_key: is_typing_vk(vk),
            });
        }
    }

    #[cfg(feature = "ui-test")]
    pub fn install(&mut self) {}

    #[cfg(feature = "ui-test")]
    pub fn stop(&mut self) {}

    #[cfg(not(feature = "ui-test"))]
    pub fn install(&mut self) {
        if self.worker.is_some() {
            return;
        }
        self.shared.stop_requested.store(false, Ordering::SeqCst);
        let shared = Arc::clone(&self.shared);
        if let Ok(handle) = std::thread::Builder::new()
            .name("sorela-keylog".into())
            .spawn(move || win::run_hook_loop(shared))
        {
            self.worker = Some(handle);
        }
    }

    #[cfg(not(feature = "ui-test"))]
    pub fn stop(&mut self) {
        self.shared.stop_requested.store(true, Ordering::SeqCst);
        let tid = self.shared.thread_id.swap(0, Ordering::SeqCst);
        if tid != 0 {
            win::post_quit(tid);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Keylogger {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{
                GetCurrentThreadId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetKeyState, VK_CAPITAL, VK_CONTROL, VK_MENU, VK_SHIFT,
            },
            WindowsAndMessaging::{
                CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW,
                GetWindowTextW, GetWindowThreadProcessId, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
                PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
                WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
            },
        },
    };

    fn resolve_foreground(shared: &SharedState) -> (String, String) {
        unsafe {
            let hwnd: HWND = GetForegroundWindow();
            let raw = hwnd as usize;
            if raw == 0 {
                return (String::new(), String::new());
            }
            let mut tbuf = [0u16; 160];
            let tlen = GetWindowTextW(hwnd, tbuf.as_mut_ptr(), 160).max(0) as usize;
            let title = String::from_utf16_lossy(&tbuf[..tlen]).trim().to_string();

            if let Ok(cache) = shared.last_window.try_lock()
                && cache.0 == raw
            {
                return (cache.1.clone(), title);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let mut app = String::new();
            if pid != 0 {
                let proc_h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if !proc_h.is_null() {
                    let mut pbuf = [0u16; 260];
                    let mut plen = 260u32;
                    if QueryFullProcessImageNameW(proc_h, 0, pbuf.as_mut_ptr(), &mut plen) != 0 {
                        let path = String::from_utf16_lossy(&pbuf[..plen as usize]);
                        app = std::path::Path::new(&path)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(crate::store::friendly_app_name)
                            .unwrap_or_default();
                    }
                    let _ = CloseHandle(proc_h);
                }
            }
            if let Ok(mut cache) = shared.last_window.try_lock() {
                *cache = (raw, app.clone());
            }
            (app, title)
        }
    }

    unsafe extern "system" fn ll_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code == HC_ACTION as i32
            && (wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize)
            && let Some(shared) = HOOK_SHARED.get()
            && shared.enabled.load(Ordering::Relaxed)
            && !private_webview_foreground()
            && lparam != 0
        {
            let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            let vk = kb.vkCode as u16;
            let (app, window_title) = resolve_foreground(shared);
            let shift = unsafe { (GetAsyncKeyState(VK_SHIFT as i32) & (0x8000u16 as i16)) != 0 };
            let caps = unsafe { (GetKeyState(VK_CAPITAL as i32) & 1) != 0 };
            let ctrl = unsafe { (GetAsyncKeyState(VK_CONTROL as i32) & (0x8000u16 as i16)) != 0 };
            let alt = unsafe { (GetAsyncKeyState(VK_MENU as i32) & (0x8000u16 as i16)) != 0 };
            let now = Local::now();
            shared.push_entry(KeylogEntry {
                timestamp_ms: now.timestamp_millis(),
                day: now.format("%Y-%m-%d").to_string(),
                time_label: now.format("%H:%M:%S").to_string(),
                app,
                window_title,
                vk_code: vk,
                scan_code: kb.scanCode,
                label: format_vk_label(vk),
                ch: resolve_key_char(vk, shift, caps, ctrl, alt),
                typing_key: is_typing_vk(vk),
            });
        }
        unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
    }

    fn private_webview_foreground() -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow};
        use windows_sys::Win32::{System::Threading::GetCurrentProcessId,
            UI::WindowsAndMessaging::GetWindowThreadProcessId};
        let mut name = [0u16; 64];
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() { return WHATSAPP_VISIBLE.load(Ordering::SeqCst) || YOUTUBE_MUSIC_VISIBLE.load(Ordering::SeqCst); }
            let len = GetClassNameW(hwnd, name.as_mut_ptr(), name.len() as i32);
            if len > 0 && String::from_utf16_lossy(&name[..len as usize]) == "SorelaWhatsAppProbe" {
                return true;
            }
            if WHATSAPP_VISIBLE.load(Ordering::SeqCst) || YOUTUBE_MUSIC_VISIBLE.load(Ordering::SeqCst) {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == GetCurrentProcessId() { return true; }
                // Exclude WebView2 popups and unidentified processes while
                // WhatsApp is selected. Cache only the window classification.
                thread_local! {
                    static PRIVATE_CACHE: std::cell::Cell<(usize, u32, bool)> =
                        const { std::cell::Cell::new((0, 0, true)) };
                }
                return PRIVATE_CACHE.with(|cache| {
                    let (old_hwnd, old_pid, private) = cache.get();
                    if old_hwnd == hwnd as usize && old_pid == pid { return private; }
                    let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                    let mut private = true;
                    if !process.is_null() {
                        let mut path = [0u16; 1024];
                        let mut size = path.len() as u32;
                        if QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) != 0 {
                            let path = String::from_utf16_lossy(&path[..size as usize]);
                            private = std::path::Path::new(&path).file_name()
                                .and_then(|s| s.to_str())
                                .is_none_or(|s| s.eq_ignore_ascii_case("msedgewebview2.exe"));
                        }
                        let _ = CloseHandle(process);
                    }
                    cache.set((hwnd as usize, pid, private));
                    private
                });
            }
            false
        }
    }

    pub fn run_hook_loop(shared: Arc<SharedState>) {
        unsafe {
            shared
                .thread_id
                .store(GetCurrentThreadId(), Ordering::SeqCst);
            if shared.stop_requested.load(Ordering::SeqCst) {
                shared.thread_id.store(0, Ordering::SeqCst);
                return;
            }
            let hmod = GetModuleHandleW(null());
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0);
            if hook.is_null() {
                shared.thread_id.store(0, Ordering::SeqCst);
                return;
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(hook);
            shared.thread_id.store(0, Ordering::SeqCst);
        }
    }

    pub fn post_quit(thread_id: u32) {
        unsafe {
            let _ = PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_labels_chars_and_wpm_metrics_work() {
        assert_eq!(format_vk_label(0x41), "A");
        assert_eq!(format_vk_label(0x20), "Spasi");
        assert_eq!(format_vk_label(0x0D), "Enter");
        assert_eq!(format_vk_label(0x70), "F1");
        assert_eq!(resolve_key_char(0x41, false, false, false, false), "a");
        assert_eq!(resolve_key_char(0x41, true, false, false, false), "A");
        assert_eq!(resolve_key_char(0x41, true, true, false, false), "a");
        assert_eq!(resolve_key_char(0x31, true, false, false, false), "!");
        assert_eq!(resolve_key_char(0x43, false, false, true, false), "");
        assert!(is_typing_vk(0x41));
        assert!(!is_typing_vk(0x11));

        let now = 1_000_000i64;
        let entries: Vec<KeylogEntry> = (0..15)
            .map(|i| KeylogEntry {
                timestamp_ms: now - 3_000 + i * 200,
                day: "2026-12-29".into(),
                time_label: "10:15:00".into(),
                app: "Code".into(),
                window_title: "main.rs".into(),
                vk_code: 0x41 + (i as u16 % 26),
                scan_code: i as u32,
                label: format_vk_label(0x41 + (i as u16 % 26)),
                ch: "a".into(),
                typing_key: true,
            })
            .collect();
        let snap = compute_typing_metrics(&entries, true, now);
        assert!(snap.typing_active);
        assert!(snap.wpm > 50.0 && snap.wpm < 75.0);
        assert_eq!(snap.wpm_short, format!("{} WPM", snap.wpm.round() as i32));
        assert!(snap.recent_text.contains("·"));
        assert_eq!(snap.last_time, "10:15:00");

        let still_active = compute_typing_metrics(&entries, true, now + 4_500);
        assert!(still_active.typing_active);
        assert!(!still_active.wpm_short.is_empty());

        let idle = compute_typing_metrics(&entries, true, now + 5_000);
        assert!(!idle.typing_active);
        assert!(idle.wpm_short.is_empty());
        assert_eq!(idle.status_text, "Siap");
        assert!(!idle.recent_text.is_empty());

        let paused = compute_typing_metrics(&entries, false, now);
        assert_eq!(paused.status_text, "Dijeda");
        assert!(!paused.typing_active);

        let kl = Keylogger::new();
        kl.shared.push_entry(entries[0].clone());
        let drained = kl.drain_pending();
        assert_eq!(drained.len(), 1);
        assert!(kl.drain_pending().is_empty());
    }
}
