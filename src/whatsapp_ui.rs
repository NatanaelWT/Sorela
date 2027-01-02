//! Coordinates the chromeless low-RAM WebView2 host with the Slint UI. All methods run on the UI thread.
use crate::{
    MainWindow, keylogger, native,
    store::{Result, Settings},
    whatsapp::{CaptureKind, Host},
    whatsapp_queue::{Card, Queue},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{HWND, RECT};

pub const PAGE: i32 = 16;

const LAZY_START_DELAY: Duration = Duration::from_secs(6);
const TRIM_AFTER_HIDDEN: Duration = Duration::from_secs(15);
const RETRIM_INTERVAL: Duration = Duration::from_secs(120);
const SLEEP_AFTER_HIDDEN: Duration = Duration::from_secs(900);
const RAM_POLL_INTERVAL: Duration = Duration::from_secs(5);

struct StaGuard(bool);
impl StaGuard {
    fn new() -> Self {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() })
    }
}
impl Drop for StaGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

fn main_hwnd(ui: &MainWindow) -> Option<HWND> {
    let handle = ui.window().window_handle();
    let raw = handle.window_handle().ok()?.as_raw();
    match raw {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

pub fn interactive_desktop() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::*;
    unsafe {
        let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return false;
        }
        let mut name = [0u16; 64];
        let mut needed = 0;
        let ok = GetUserObjectInformationW(
            desktop as _,
            UOI_NAME,
            name.as_mut_ptr() as _,
            std::mem::size_of_val(&name) as u32,
            &mut needed,
        );
        CloseDesktop(desktop);
        let end = name.iter().position(|x| *x == 0).unwrap_or(name.len());
        ok != 0 && String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("Default")
    }
}

fn has_existing_profile(dir: &Path) -> bool {
    dir.join("WhatsApp")
        .join("WebView2")
        .join("EBWebView")
        .join("Default")
        .is_dir()
}

fn remove_managed_profile(dir: &Path, path: &Path) -> std::io::Result<()> {
    let base = dir.canonicalize()?;
    let expected = base.join("WhatsApp").join("WebView2");
    let actual = path.canonicalize()?;
    if !actual
        .to_string_lossy()
        .eq_ignore_ascii_case(&expected.to_string_lossy())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Lokasi profil tidak sesuai",
        ));
    }
    std::fs::remove_dir_all(actual)
}

fn memory_mode_index(mode: &str) -> i32 {
    match mode {
        "sleep" => 1,
        "full" => 2,
        _ => 0,
    }
}

fn memory_mode_gpu(mode: &str) -> bool {
    mode == "full"
}

fn format_ram_label(
    mode: &str,
    ready: bool,
    sleeping: bool,
    trimmed: bool,
    mb: Option<u32>,
) -> String {
    if sleeping {
        return "0 MB · Tidur".into();
    }
    if !ready {
        return match mode {
            "sleep" => "Tidur Otomatis".into(),
            "full" => "Performa".into(),
            _ => "Siaga Hemat".into(),
        };
    }
    let tag = if trimmed {
        "Siaga"
    } else {
        match mode {
            "sleep" => "Tidur",
            "full" => "Penuh",
            _ => "Hemat",
        }
    };
    match mb {
        Some(v) => format!("{v} MB · {tag}"),
        None => tag.into(),
    }
}

pub struct WhatsAppUi {
    pub host: Rc<RefCell<Host>>,
    pub queue: Queue,
    attempted: bool,
    suppress: bool,
    was_selected: bool,
    sleeping: bool,
    startup_at: Instant,
    hidden_since: Option<Instant>,
    trimmed_at: Option<Instant>,
    ram_checked_at: Instant,
    last_ram_mb: Option<u32>,
    unread: i32,
    pending_captures: Vec<(CaptureKind, String)>,
    last_layout: Option<(i32, i32, i32, i32, bool, bool, bool)>,
    pub pending_click: Option<u64>,
    retry_at: Option<Instant>,
    awaiting_exit_pid: Option<(u32, Instant)>,
    retries: u8,
    cleanup: Option<(PathBuf, Instant, u8)>,
    message: Option<String>,
    sta: StaGuard,
}

impl WhatsAppUi {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            host: Rc::new(RefCell::new(Host::new(false, true))),
            queue: Queue::default(),
            attempted: false,
            suppress: false,
            was_selected: false,
            sleeping: false,
            startup_at: now,
            hidden_since: None,
            trimmed_at: None,
            ram_checked_at: now - RAM_POLL_INTERVAL,
            last_ram_mb: None,
            unread: 0,
            pending_captures: Vec::new(),
            last_layout: None,
            pending_click: None,
            retry_at: None,
            awaiting_exit_pid: None,
            retries: 0,
            cleanup: None,
            message: None,
            sta: StaGuard::new(),
        }
    }

    pub fn unread(&self) -> i32 {
        self.unread
    }

    #[cfg(feature = "ui-test")]
    pub fn set_simulated_unread(&mut self, n: i32) {
        self.unread = n;
    }

    pub fn take_captures(&mut self) -> Vec<(CaptureKind, String)> {
        std::mem::take(&mut self.pending_captures)
    }

    pub fn request_capture(&mut self, kind: CaptureKind) {
        if cfg!(feature = "ui-test") {
            self.pending_captures.push((kind, String::new()));
            return;
        }
        self.host.borrow().request_selection(kind);
    }

    pub fn clear_cards(&mut self) {
        let mut host = self.host.borrow_mut();
        for id in self.queue.clear() {
            host.remove(id, false, true);
        }
        if let Some(id) = self.pending_click.take() {
            host.remove(id, false, true);
        }
    }

    pub fn finish(&mut self, id: u64, click: bool) -> bool {
        if self.queue.finish(id).is_none() {
            return false;
        }
        if click {
            if let Some(prev) = self.pending_click.replace(id) {
                self.host.borrow_mut().remove(prev, false, true);
            }
        } else {
            self.host.borrow_mut().remove(id, false, true);
        }
        true
    }

    fn reset_host(&mut self, prefs: &Settings) {
        self.clear_cards();
        let old_pid = self.host.borrow().browser_pid();
        *self.host.borrow_mut() = Host::new(
            memory_mode_gpu(&prefs.whatsapp.memory_mode),
            prefs.whatsapp.notifications_allowed,
        );
        if old_pid != 0 {
            self.awaiting_exit_pid = Some((old_pid, Instant::now() + Duration::from_secs(5)));
        }
        self.attempted = false;
        self.sleeping = false;
        self.trimmed_at = None;
        self.last_ram_mb = None;
        self.last_layout = None;
    }

    pub fn retry(&mut self, prefs: &Settings) {
        if self.cleanup.is_some() {
            return;
        }
        self.suppress = false;
        self.message = None;
        self.retries = 0;
        self.retry_at = None;
        self.sleeping = false;
        let ready = self.host.borrow().ready() && !self.host.borrow().failed;
        if ready && self.host.borrow().gpu_enabled == memory_mode_gpu(&prefs.whatsapp.memory_mode) {
            self.clear_cards();
            self.host.borrow().reload();
        } else {
            self.reset_host(prefs);
        }
    }

    pub fn forget(&mut self, prefs: &mut Settings, dir: &Path) -> Result<()> {
        self.clear_cards();
        let old_pid = self.host.borrow().browser_pid();
        *self.host.borrow_mut() = Host::new(
            memory_mode_gpu(&prefs.whatsapp.memory_mode),
            prefs.whatsapp.notifications_allowed,
        );
        if old_pid != 0 {
            self.awaiting_exit_pid = Some((old_pid, Instant::now() + Duration::from_secs(5)));
        }
        self.attempted = false;
        self.sleeping = false;
        self.suppress = true;
        self.unread = 0;
        self.trimmed_at = None;
        self.last_ram_mb = None;
        self.retry_at = None;
        self.last_layout = None;
        prefs.whatsapp.resume_requested = false;
        prefs.write(dir)?;
        self.cleanup = Some((dir.join("WhatsApp").join("WebView2"), Instant::now(), 0));
        self.message = Some("Menghapus profil lokal…".into());
        Ok(())
    }

    pub fn answer_permission(&mut self, allow: bool) {
        self.host.borrow_mut().answer_permission(allow);
    }

    pub fn set_permission(&mut self, allow: bool, prefs: &mut Settings, dir: &Path) -> Result<()> {
        prefs.whatsapp.notifications_allowed = allow;
        prefs.write(dir)?;
        if !allow {
            self.clear_cards();
        }
        let mut host = self.host.borrow_mut();
        host.set_auto_allow_notifications(allow);
        if host.ready() {
            host.set_notification_permission(allow);
        }
        Ok(())
    }

    pub fn sync(&mut self, ui: &MainWindow, prefs: &mut Settings, dir: &Path) -> Result<()> {
        let selected = ui.get_page() == PAGE;
        keylogger::set_whatsapp_visible(selected);

        let mode_idx = memory_mode_index(&prefs.whatsapp.memory_mode);
        if ui.get_wa_memory() != mode_idx {
            ui.set_wa_memory(mode_idx);
        }
        let preview_idx = match prefs.whatsapp.preview.as_str() {
            "full" => 0,
            "sender" => 1,
            _ => 2,
        };
        if ui.get_wa_preview() != preview_idx {
            ui.set_wa_preview(preview_idx);
        }
        if ui.get_wa_focus_mute() != prefs.whatsapp.mute_during_focus {
            ui.set_wa_focus_mute(prefs.whatsapp.mute_during_focus);
        }

        if cfg!(feature = "ui-test") {
            let simulated_ram = match prefs.whatsapp.memory_mode.as_str() {
                "sleep" => "0 MB · Tidur",
                "full" => "284 MB · Penuh",
                _ => "128 MB · Hemat",
            };
            if ui.get_wa_ram_label().as_str() != simulated_ram {
                ui.set_wa_ram_label(simulated_ram.into());
            }
            if ui.get_wa_unread() != self.unread {
                ui.set_wa_unread(self.unread);
            }
            if selected {
                if ui.get_wa_status().as_str() != "WhatsApp terhubung (simulasi)" {
                    ui.set_wa_status("WhatsApp terhubung (simulasi)".into());
                }
                if ui.get_wa_status_level() != 1 {
                    ui.set_wa_status_level(1);
                }
            }
            return Ok(());
        }

        if !self.sta.0 {
            if selected {
                ui.set_wa_status("Thread UI tidak mendukung WebView2.".into());
                ui.set_wa_status_level(3);
            }
            return Ok(());
        }

        let want_gpu = memory_mode_gpu(&prefs.whatsapp.memory_mode);
        if self.host.borrow().is_started() && self.host.borrow().gpu_enabled != want_gpu {
            self.reset_host(prefs);
        }

        self.host.borrow_mut().set_theme(ui.get_dark_theme());
        self.host
            .borrow()
            .set_auto_allow_notifications(prefs.whatsapp.notifications_allowed);

        if selected && !self.was_selected && self.cleanup.is_none() {
            self.suppress = false;
            self.sleeping = false;
        }
        self.was_selected = selected;

        if !self.suppress
            && !prefs.whatsapp.resume_requested
            && (selected || has_existing_profile(dir))
        {
            prefs.whatsapp.resume_requested = true;
            prefs.write(dir)?;
        }

        let now = Instant::now();
        if self.cleanup.as_ref().is_some_and(|(_, at, _)| now >= *at) {
            let (path, _, tries) = self.cleanup.take().unwrap();
            match remove_managed_profile(dir, &path) {
                Ok(()) => {
                    self.message =
                        Some("Profil lokal dihapus. Buka WhatsApp untuk menautkan ulang.".into())
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.message = Some("Profil lokal sudah bersih.".into())
                }
                Err(_) if tries < 30 => {
                    self.cleanup = Some((path, now + Duration::from_secs(1), tries + 1));
                }
                Err(_) => {
                    self.message = Some(
                        "Profil belum dapat dihapus. Tutup Sorela lalu hapus folder WhatsApp di data lokal Sorela.".into(),
                    )
                }
            }
        }

        let Some(hwnd) = main_hwnd(ui) else {
            return Ok(());
        };

        if self.host.borrow().failed && self.retry_at.is_none() && self.retries < 3 {
            let delay = [2, 5, 15][self.retries as usize];
            self.retry_at = Some(now + Duration::from_secs(delay));
            self.retries += 1;
        }
        if self.retry_at.is_some_and(|t| now >= t) {
            self.reset_host(prefs);
            self.retry_at = None;
        }

        if let Some((pid, deadline)) = self.awaiting_exit_pid {
            if now < deadline && Host::is_browser_running(pid) {
                if selected {
                    ui.set_wa_status("Menutup sesi sebelumnya dengan aman…".into());
                    ui.set_wa_status_level(0);
                }
                return Ok(());
            }
            self.awaiting_exit_pid = None;
        }

        // Lazy startup: start immediately when user opens WhatsApp, or after 6s idle if previously linked.
        let lazy_ready = selected || now.duration_since(self.startup_at) >= LAZY_START_DELAY;
        if prefs.whatsapp.resume_requested
            && !self.suppress
            && !self.sleeping
            && !self.attempted
            && self.cleanup.is_none()
            && lazy_ready
        {
            self.attempted = true;
            *self.host.borrow_mut() = Host::new(want_gpu, prefs.whatsapp.notifications_allowed);
            self.host.borrow_mut().set_theme(ui.get_dark_theme());
            self.host
                .borrow_mut()
                .start(&dir.join("WhatsApp").join("WebView2"));
        }

        let delivered = self.host.borrow_mut().drain(hwnd);
        let permission_result = self.host.borrow_mut().permission_result.take();
        if let Some(ok) = permission_result {
            if ok {
                self.message = None;
            } else {
                self.message = Some("Izin notifikasi gagal diubah. Coba lagi.".into());
            }
        }
        for (id, title, body, _) in delivered {
            let card = Card {
                id,
                title: title.chars().take(256).collect(),
                body: body.chars().take(1024).collect(),
                received: now,
                received_label: chrono::Local::now().format("%H:%M").to_string(),
            };
            if !self.queue.push(card) {
                self.host.borrow_mut().remove(id, false, false);
            }
        }

        let captures = std::mem::take(&mut self.host.borrow_mut().captures);
        self.pending_captures.extend(captures);

        let host = self.host.borrow();
        let removed = self.queue.prune(now, |id| host.contains(id));
        let pending = host.permission_pending();
        let ready = host.ready();
        if ready && host.status_level == 1 {
            self.retries = 0;
        }
        let unread = if self.sleeping { 0 } else { host.unread };
        let site_permission = if !prefs.whatsapp.notifications_allowed {
            "Ditolak"
        } else {
            match host.diagnostic.as_str() {
                s if s.starts_with("permission_granted_") => "Diizinkan",
                s if s.starts_with("permission_denied_") => "Ditolak",
                s if s.starts_with("permission_default_") => "Belum dipilih",
                _ => "Diizinkan otomatis",
            }
        };
        let status_level = if self.message.is_some() {
            if self.cleanup.is_some() { 2 } else { 0 }
        } else if pending {
            2
        } else {
            host.status_level
        };
        let mut status = self.message.clone().unwrap_or_else(|| {
            if self.sleeping {
                "Mode Tidur aktif (0 MB RAM). Buka menu ini untuk menyalakan ulang.".into()
            } else if pending {
                "Izin situs menunggu konfirmasi.".into()
            } else {
                host.status.clone()
            }
        });
        let dropped = host.dropped().saturating_add(self.queue.dropped);
        if dropped > 0 && status_level != 1 {
            status.push_str(&format!(" · {dropped} notifikasi dilewati"));
        }
        let runtime_help = host.status.contains("WebView2");
        drop(host);

        for id in removed {
            self.host.borrow_mut().remove(id, false, false);
        }
        let external = std::mem::take(&mut self.host.borrow_mut().external);
        for link in external {
            let _ = native::open(&link);
        }

        if self.unread != unread {
            self.unread = unread;
        }
        if ui.get_wa_unread() != unread {
            ui.set_wa_unread(unread);
        }
        if ui.get_wa_permission_pending() != pending {
            ui.set_wa_permission_pending(pending);
        }
        if ui.get_wa_site_permission().as_str() != site_permission {
            ui.set_wa_site_permission(site_permission.into());
        }
        if ui.get_wa_status().as_str() != status {
            ui.set_wa_status(status.into());
        }
        if ui.get_wa_status_level() != status_level {
            ui.set_wa_status_level(status_level);
        }
        if ui.get_wa_runtime_help() != runtime_help {
            ui.set_wa_runtime_help(runtime_help);
        }

        let scale = ui.window().scale_factor();
        let left = (ui.get_wa_left() * scale).round() as i32;
        let top = (ui.get_wa_top() * scale).round() as i32;
        let right = ((ui.get_wa_left() + ui.get_wa_width()) * scale).round() as i32;
        let bottom = ((ui.get_wa_top() + ui.get_wa_height()) * scale).round() as i32;
        let mut client = windows_sys::Win32::Foundation::RECT::default();
        unsafe {
            let _ = windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd.0, &mut client);
        }
        let l = left.clamp(0, client.right.max(0));
        let t = top.clamp(0, client.bottom.max(0));
        let r = right.clamp(l, client.right.max(l));
        let b = bottom.clamp(t, client.bottom.max(t));
        let visible = selected
            && ui.window().is_visible()
            && !ui.window().is_minimized()
            && !ui.get_wa_blocked()
            && r > l
            && b > t
            && ready;
        let is_full = prefs.whatsapp.memory_mode == "full";
        let low = !visible && !is_full;
        let layout = (l, t, r, b, visible, low, ready);
        if self.last_layout != Some(layout) || self.host.borrow().is_visible() != visible {
            self.host.borrow_mut().layout(
                RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                visible,
                low,
            );
            self.last_layout = Some(layout);
        }

        // Hidden-state EcoQoS + working-set trim & optional auto-unload sleep mode.
        if visible {
            self.hidden_since = None;
            if self.trimmed_at.take().is_some() {
                self.host.borrow().restore_perf_mode();
            }
        } else if ready && !is_full {
            let hidden_at = *self.hidden_since.get_or_insert(now);
            let hidden_for = now.saturating_duration_since(hidden_at);
            if prefs.whatsapp.memory_mode == "sleep" && hidden_for >= SLEEP_AFTER_HIDDEN {
                self.reset_host(prefs);
                self.sleeping = true;
                self.hidden_since = None;
                self.unread = 0;
                ui.set_wa_unread(0);
            } else if hidden_for >= TRIM_AFTER_HIDDEN {
                let need_trim = match self.trimmed_at {
                    None => true,
                    Some(prev) => {
                        now.saturating_duration_since(prev) >= RETRIM_INTERVAL
                            && self.last_ram_mb.unwrap_or(0) > 140
                    }
                };
                if need_trim {
                    self.host.borrow().trim_working_set();
                    self.trimmed_at = Some(now);
                    self.ram_checked_at = now - RAM_POLL_INTERVAL;
                }
            }
        } else {
            self.hidden_since = None;
            self.trimmed_at = None;
        }

        // Poll combined WebView2 working set MB every 5s.
        if now.saturating_duration_since(self.ram_checked_at) >= RAM_POLL_INTERVAL {
            self.ram_checked_at = now;
            self.last_ram_mb = if ready {
                self.host.borrow().memory_mb()
            } else {
                None
            };
        }
        let ram_label = format_ram_label(
            &prefs.whatsapp.memory_mode,
            ready,
            self.sleeping,
            self.trimmed_at.is_some(),
            self.last_ram_mb,
        );
        if ui.get_wa_ram_label().as_str() != ram_label {
            ui.set_wa_ram_label(ram_label.into());
        }

        if let Some(id) = self.pending_click {
            if visible {
                self.pending_click = None;
                self.host.borrow_mut().remove(id, true, false);
                self.host.borrow().focus();
            } else if !selected {
                self.pending_click = None;
                self.host.borrow_mut().remove(id, false, true);
            }
        }
        Ok(())
    }

    pub fn shutdown(&mut self) {
        self.clear_cards();
        self.host.borrow_mut().close_and_wait(3000);
        *self.host.borrow_mut() = Host::new(false, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_existing_webview2_profile_for_auto_resume() {
        let dir = std::env::temp_dir().join(format!(
            "sorela-wa-profile-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(!has_existing_profile(&dir));
        let default_dir = dir
            .join("WhatsApp")
            .join("WebView2")
            .join("EBWebView")
            .join("Default");
        std::fs::create_dir_all(&default_dir).unwrap();
        assert!(has_existing_profile(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
