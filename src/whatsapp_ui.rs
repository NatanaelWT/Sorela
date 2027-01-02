//! Coordinates the native host with the Slint UI. All methods run on the UI thread.
use crate::{
    MainWindow, keylogger, native,
    store::{Result, Settings},
    whatsapp::Host,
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

pub struct WhatsAppUi {
    pub host: Rc<RefCell<Host>>,
    pub queue: Queue,
    attempted: bool,
    suppress: bool,
    was_selected: bool,
    last_layout: Option<(i32, i32, i32, i32, bool, bool, bool)>,
    pub pending_click: Option<u64>,
    retry_at: Option<Instant>,
    retries: u8,
    cleanup: Option<(PathBuf, Instant, u8)>,
    message: Option<String>,
    sta: StaGuard,
}

impl WhatsAppUi {
    pub fn new() -> Self {
        Self {
            host: Rc::new(RefCell::new(Host::new())),
            queue: Queue::default(),
            attempted: false,
            suppress: false,
            was_selected: false,
            last_layout: None,
            pending_click: None,
            retry_at: None,
            retries: 0,
            cleanup: None,
            message: None,
            sta: StaGuard::new(),
        }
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
            self.pending_click = Some(id);
        } else {
            self.host.borrow_mut().remove(id, false, true);
        }
        true
    }
    pub fn retry(&mut self) {
        if self.cleanup.is_some() {
            return;
        }
        self.suppress = false;
        self.message = None;
        self.retries = 0;
        self.retry_at = None;
        if self.host.borrow().ready() && !self.host.borrow().failed {
            self.clear_cards();
            self.host.borrow().reload();
        } else {
            self.clear_cards();
            *self.host.borrow_mut() = Host::new();
            self.attempted = false;
        }
    }
    pub fn forget(&mut self, prefs: &mut Settings, dir: &Path) -> Result<()> {
        self.clear_cards();
        *self.host.borrow_mut() = Host::new();
        self.attempted = false;
        self.suppress = true;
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
    pub fn set_permission(&mut self, allow: bool) {
        if !allow {
            self.clear_cards();
        }
        self.host.borrow_mut().set_notification_permission(allow);
    }
    pub fn sync(&mut self, ui: &MainWindow, prefs: &mut Settings, dir: &Path) -> Result<()> {
        let selected = ui.get_page() == PAGE;
        keylogger::set_whatsapp_visible(selected);
        if cfg!(feature = "ui-test") {
            if selected {
                ui.set_wa_status("WhatsApp simulasi".into());
            }
            return Ok(());
        }
        if !self.sta.0 {
            if selected {
                ui.set_wa_status("Thread UI tidak mendukung WebView2.".into());
            }
            return Ok(());
        }
        self.host.borrow_mut().set_theme(ui.get_dark_theme());
        if selected && !self.was_selected && self.cleanup.is_none() {
            self.suppress = false;
        }
        self.was_selected = selected;
        if selected && !self.suppress && !prefs.whatsapp.resume_requested {
            prefs.whatsapp.resume_requested = true;
            prefs.write(dir)?;
        }
        let now = Instant::now();
        if self.cleanup.as_ref().is_some_and(|(_, at, _)| now >= *at) {
            let (path, _, tries) = self.cleanup.take().unwrap();
            match remove_managed_profile(dir, &path) {
                Ok(()) => self.message = Some("Profil lokal dihapus. Pilih Coba lagi untuk menautkan ulang.".into()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound =>
                    self.message = Some("Profil lokal sudah bersih.".into()),
                Err(_) if tries < 30 => {
                    self.cleanup = Some((path, now + Duration::from_secs(1), tries + 1));
                }
                Err(_) => self.message = Some("Profil belum dapat dihapus. Tutup Sorela lalu hapus folder WhatsApp di data lokal Sorela.".into()),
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
            self.clear_cards();
            *self.host.borrow_mut() = Host::new();
            self.attempted = false;
            self.retry_at = None;
            self.last_layout = None;
        }
        if prefs.whatsapp.resume_requested
            && !self.suppress
            && !self.attempted
            && self.cleanup.is_none()
        {
            self.attempted = true;
            self.host
                .borrow_mut()
                .start(&dir.join("WhatsApp").join("WebView2"));
        }
        let delivered = self.host.borrow_mut().drain(hwnd);
        let permission_result = self.host.borrow_mut().permission_result.take();
        if let Some(ok) = permission_result {
            if ok {
                self.clear_cards();
                self.host.borrow().reload();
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
            };
            if !self.queue.push(card) {
                self.host.borrow_mut().remove(id, false, false);
            }
        }
        let host = self.host.borrow();
        let removed = self.queue.prune(now, |id| host.contains(id));
        let pending = host.permission_pending();
        let ready = host.ready();
        if ui.get_wa_can_back() != host.can_back {
            ui.set_wa_can_back(host.can_back);
        }
        if ui.get_wa_can_forward() != host.can_forward {
            ui.set_wa_can_forward(host.can_forward);
        }
        let site_permission = match host.diagnostic.as_str() {
            s if s.starts_with("permission_granted_") => "Diizinkan",
            s if s.starts_with("permission_denied_") => "Ditolak",
            s if s.starts_with("permission_default_") => "Belum dipilih",
            _ => "Belum diketahui",
        };
        let mut status = self.message.clone().unwrap_or_else(|| {
            if pending {
                "Izin notifikasi menunggu konfirmasi.".into()
            } else if ready && (site_permission == "Ditolak" || site_permission == "Belum dipilih")
            {
                "Notifikasi Island belum aktif. Buka Izin notifikasi untuk mengaturnya.".into()
            } else {
                host.status.clone()
            }
        });
        let dropped = host.dropped().saturating_add(self.queue.dropped);
        if dropped > 0 {
            status.push_str(&format!(" · {dropped} notifikasi dilewati"));
        }
        if self.queue.expired > 0 || self.queue.cancelled > 0 {
            status.push_str(&format!(
                " · {} kedaluwarsa · {} ditutup situs",
                self.queue.expired, self.queue.cancelled
            ));
        }
        drop(host);
        for id in removed {
            self.host.borrow_mut().remove(id, false, false);
        }
        let external = std::mem::take(&mut self.host.borrow_mut().external);
        for link in external {
            let _ = native::open(&link);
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
        ui.set_wa_runtime_help(self.host.borrow().status.contains("WebView2"));
        let mode = match prefs.whatsapp.preview.as_str() {
            "full" => 0,
            "sender" => 1,
            _ => 2,
        };
        if ui.get_wa_preview() != mode {
            ui.set_wa_preview(mode);
        }
        let memory = if prefs.whatsapp.memory_mode == "normal" {
            1
        } else {
            0
        };
        if ui.get_wa_memory() != memory {
            ui.set_wa_memory(memory);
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
        let low = !visible && prefs.whatsapp.memory_mode == "adaptive";
        let layout = (l, t, r, b, visible, low, ready);
        // A modal can hide the native child and close again between two ticks.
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
        *self.host.borrow_mut() = Host::new();
    }
}
