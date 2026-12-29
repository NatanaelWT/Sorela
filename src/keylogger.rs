// Global keyboard activity & WPM monitor (bounded in-memory ring buffer).
// Uses Win32 WH_KEYBOARD_LL on a dedicated message-loop thread with zero input blocking.
use chrono::Local;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_ENTRIES: usize = 120;
const TYPING_ACTIVE_MS: i64 = 2_500;
const WPM_WINDOW_MS: i64 = 12_000;
const REPEAT_DEBOUNCE_MS: i64 = 65;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeylogEntry {
    pub timestamp_ms: i64,
    pub time_label: String,
    pub vk_code: u16,
    pub scan_code: u32,
    pub label: String,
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
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_string(),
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
    entries: Mutex<VecDeque<KeylogEntry>>,
    #[cfg(not(feature = "ui-test"))]
    thread_id: std::sync::atomic::AtomicU32,
}

impl SharedState {
    fn push_entry(&self, entry: KeylogEntry) {
        if let Ok(mut guard) = self.entries.try_lock() {
            if let Some(last) = guard.back()
                && last.vk_code == entry.vk_code
                && entry.timestamp_ms.saturating_sub(last.timestamp_ms) < REPEAT_DEBOUNCE_MS
            {
                return;
            }
            if guard.len() >= MAX_ENTRIES {
                guard.pop_front();
            }
            guard.push_back(entry);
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
                    entries: Mutex::new(VecDeque::with_capacity(MAX_ENTRIES)),
                    thread_id: std::sync::atomic::AtomicU32::new(0),
                })
            })
            .clone();
        #[cfg(feature = "ui-test")]
        let shared = Arc::new(SharedState {
            enabled: AtomicBool::new(true),
            entries: Mutex::new(VecDeque::with_capacity(MAX_ENTRIES)),
        });
        Self {
            shared,
            #[cfg(not(feature = "ui-test"))]
            worker: None,
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.shared.enabled.store(enabled, Ordering::Relaxed);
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
        let now_ms = Local::now().timestamp_millis();
        let now_label = Local::now().format("%H:%M:%S").to_string();
        let n = vks.len() as i64;
        for (idx, &vk) in vks.iter().enumerate() {
            let offset_ms = (n - 1 - idx as i64) * 180;
            self.shared.push_entry(KeylogEntry {
                timestamp_ms: now_ms - offset_ms,
                time_label: now_label.clone(),
                vk_code: vk,
                scan_code: vk as u32,
                label: format_vk_label(vk),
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
        let tid = self
            .shared
            .thread_id
            .swap(0, Ordering::SeqCst);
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
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG,
            PostThreadMessageW, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
            WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
        },
    };

    unsafe extern "system" fn ll_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code == HC_ACTION as i32
            && (wparam == WM_KEYDOWN as usize || wparam == WM_SYSKEYDOWN as usize)
            && let Some(shared) = HOOK_SHARED.get()
            && shared.enabled.load(Ordering::Relaxed)
            && lparam != 0
        {
            let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            let vk = kb.vkCode as u16;
            let now = Local::now();
            shared.push_entry(KeylogEntry {
                timestamp_ms: now.timestamp_millis(),
                time_label: now.format("%H:%M:%S").to_string(),
                vk_code: vk,
                scan_code: kb.scanCode,
                label: format_vk_label(vk),
                typing_key: is_typing_vk(vk),
            });
        }
        unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
    }

    pub fn run_hook_loop(shared: Arc<SharedState>) {
        unsafe {
            shared
                .thread_id
                .store(GetCurrentThreadId(), Ordering::SeqCst);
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
    fn vk_labels_and_wpm_metrics_work() {
        assert_eq!(format_vk_label(0x41), "A");
        assert_eq!(format_vk_label(0x20), "Spasi");
        assert_eq!(format_vk_label(0x0D), "Enter");
        assert_eq!(format_vk_label(0x70), "F1");
        assert!(is_typing_vk(0x41));
        assert!(!is_typing_vk(0x11));

        let now = 1_000_000i64;
        // 15 chars typed over 3.0 seconds = 3 words / 0.05 min = 60 WPM
        let entries: Vec<KeylogEntry> = (0..15)
            .map(|i| KeylogEntry {
                timestamp_ms: now - 3_000 + i * 200,
                time_label: "10:15:00".into(),
                vk_code: 0x41 + (i as u16 % 26),
                scan_code: i as u32,
                label: format_vk_label(0x41 + (i as u16 % 26)),
                typing_key: true,
            })
            .collect();
        let snap = compute_typing_metrics(&entries, true, now);
        assert!(snap.typing_active);
        assert!(snap.wpm > 50.0 && snap.wpm < 75.0);
        assert_eq!(snap.wpm_short, format!("{} WPM", snap.wpm.round() as i32));
        assert!(snap.recent_text.contains("·"));
        assert_eq!(snap.last_time, "10:15:00");

        // After 5 seconds idle, typing_active turns false while history stays visible
        let idle = compute_typing_metrics(&entries, true, now + 5_000);
        assert!(!idle.typing_active);
        assert_eq!(idle.status_text, "Siap");
        assert!(!idle.recent_text.is_empty());

        // Paused state
        let paused = compute_typing_metrics(&entries, false, now);
        assert_eq!(paused.status_text, "Dijeda");
        assert!(!paused.typing_active);
    }
}
