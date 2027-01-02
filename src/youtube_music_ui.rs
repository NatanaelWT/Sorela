//! Lazy UI-thread coordinator for the isolated YouTube Music WebView2.
use crate::{
    MainWindow, keylogger, native,
    store::{Result, Settings},
    youtube_music::Host,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::ComponentHandle;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows::Win32::Foundation::{HWND, RECT};

pub const PAGE: i32 = 17;
const HIDDEN_BEFORE_LOW_MEMORY: Duration = Duration::from_secs(300);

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

fn managed_profile(dir: &Path) -> PathBuf {
    dir.join("YouTubeMusic").join("WebView2")
}

fn remove_managed_profile(dir: &Path, profile: &Path) -> std::io::Result<()> {
    let expected = dir.join("YouTubeMusic").join("WebView2");
    let base = dir.canonicalize()?;
    let expected = expected.canonicalize()?;
    let actual = profile.canonicalize()?;
    if !actual.starts_with(&base)
        || !actual
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Lokasi profil YouTube Music tidak sesuai",
        ));
    }
    std::fs::remove_dir_all(actual)
}

pub struct YouTubeMusicUi {
    pub host: Host,
    attempted: bool,
    suppressed: bool,
    was_selected: bool,
    hidden_since: Option<Instant>,
    memory_low: bool,
    cleanup: Option<(PathBuf, Instant, u8)>,
    pub sta_ready: bool,
    profile_forgotten: bool,
    _sta: StaGuard,
    _ui_thread_marker: Cell<()>,
}

impl YouTubeMusicUi {
    pub fn new() -> Self {
        let sta = StaGuard::new();
        Self {
            host: Host::new(),
            attempted: false,
            suppressed: false,
            was_selected: false,
            hidden_since: None,
            memory_low: false,
            cleanup: None,
            sta_ready: sta.0,
            profile_forgotten: false,
            _sta: sta,
            _ui_thread_marker: Cell::new(()),
        }
    }

    pub fn is_audio_playing(&self) -> bool {
        self.host.audio_playing
    }

    pub fn hide(&mut self) {
        self.host.hide();
        self.hidden_since.get_or_insert_with(Instant::now);
    }

    pub fn command(&mut self, action: &str, dir: &Path) -> Result<()> {
        match action {
            "back" | "forward" | "reload" => self.host.navigate(action),
            "mute" => self.host.toggle_muted(),
            "browser" => native::open("https://music.youtube.com/")?,
            "open" => {
                self.suppressed = false;
                self.attempted = false;
                self.hidden_since = None;
                self.profile_forgotten = false;
            }
            "retry" => {
                self.host.close();
                self.suppressed = false;
                self.attempted = false;
                self.hidden_since = None;
                self.profile_forgotten = false;
            }
            "close" => {
                self.host.close();
                self.suppressed = true;
                self.attempted = true;
                self.memory_low = false;
                self.hidden_since = None;
            }
            "forget" => {
                self.host.close();
                self.suppressed = true;
                self.attempted = true;
                self.profile_forgotten = true;
                self.hidden_since = None;
                self.cleanup = Some((managed_profile(dir), Instant::now(), 0));
            }
            _ => {}
        }
        Ok(())
    }

    pub fn sync(&mut self, ui: &MainWindow, prefs: &mut Settings, dir: &Path) -> Result<()> {
        let selected = ui.get_page() == PAGE;
        keylogger::set_youtube_music_visible(selected);

        if cfg!(feature = "ui-test") {
            ui.set_ytm_status("Tampilan pemutar (simulasi)".into());
            ui.set_ytm_status_level(if selected { 1 } else { 0 });
            ui.set_ytm_audio_playing(false);
            ui.set_ytm_muted(false);
            ui.set_ytm_can_back(false);
            ui.set_ytm_can_forward(false);
            ui.set_ytm_closed(false);
            ui.set_ytm_profile_forgotten(false);
            ui.set_ytm_ready(false);
            ui.set_ytm_hide_title(prefs.youtube_music.hide_title_in_island);
            return Ok(());
        }

        if selected && !self.was_selected {
            self.suppressed = false;
        }
        self.was_selected = selected;
        if !self.sta_ready {
            if selected {
                ui.set_ytm_status("Thread UI tidak mendukung WebView2.".into());
                ui.set_ytm_status_level(3);
            }
            return Ok(());
        }
        let Some(hwnd) = main_hwnd(ui) else {
            return Ok(());
        };
        if selected && !self.suppressed && !self.attempted && self.cleanup.is_none() {
            self.attempted = true;
            self.host.start(&managed_profile(dir));
        }
        self.host.drain(hwnd);
        self.host.set_theme(ui.get_dark_theme());

        let scale = ui.window().scale_factor();
        let left = (ui.get_ytm_left() * scale).round() as i32;
        let top = (ui.get_ytm_top() * scale).round() as i32;
        let right = ((ui.get_ytm_left() + ui.get_ytm_width()) * scale).round() as i32;
        let bottom = ((ui.get_ytm_top() + ui.get_ytm_height()) * scale).round() as i32;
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
            && !ui.get_ytm_blocked()
            && r > l
            && b > t;
        self.host.set_bounds(
            RECT {
                left: l,
                top: t,
                right: r,
                bottom: b,
            },
            visible,
        );

        let now = Instant::now();
        if visible {
            self.hidden_since = None;
            if self.memory_low {
                self.memory_low = false;
                self.host.set_memory_low(false);
            }
        } else {
            let since = *self.hidden_since.get_or_insert(now);
            if !self.memory_low
                && now.duration_since(since) >= HIDDEN_BEFORE_LOW_MEMORY
                && !self.host.audio_playing
                && self.host.ready()
            {
                self.memory_low = true;
                self.host.set_memory_low(true);
            }
        }

        if let Some((profile, at, tries)) = self.cleanup.take() {
            if now >= at {
                match remove_managed_profile(dir, &profile) {
                    Ok(()) => {
                        self.host.status =
                            "Profil dihapus. Buka YouTube Music untuk memulai lagi.".into();
                        self.host.status_level = 0;
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        self.host.status = "Profil lokal sudah bersih.".into();
                        self.host.status_level = 0;
                    }
                    Err(_) if tries < 30 => {
                        self.cleanup = Some((profile, now + Duration::from_secs(1), tries + 1))
                    }
                    Err(_) => {
                        self.profile_forgotten = false;
                        self.host.status = "Profil belum dapat dihapus. Tutup Sorela lalu hapus folder YouTubeMusic di data lokal Sorela.".into();
                        self.host.status_level = 2;
                    }
                }
            } else {
                self.cleanup = Some((profile, at, tries));
            }
        }

        for link in std::mem::take(&mut self.host.external) {
            let _ = native::open(&link);
        }
        ui.set_ytm_status(self.host.status.clone().into());
        ui.set_ytm_status_level(self.host.status_level);
        ui.set_ytm_audio_playing(self.host.audio_playing);
        ui.set_ytm_muted(self.host.muted);
        ui.set_ytm_can_back(self.host.can_back);
        ui.set_ytm_can_forward(self.host.can_forward);
        ui.set_ytm_closed(self.suppressed);
        ui.set_ytm_profile_forgotten(self.profile_forgotten);
        ui.set_ytm_ready(self.host.ready());
        ui.set_ytm_hide_title(prefs.youtube_music.hide_title_in_island);
        Ok(())
    }
}
