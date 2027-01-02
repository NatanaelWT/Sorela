//! One UI-thread WebView2 controller. No page scraping or message persistence.
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    path::Path,
    rc::Rc,
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    ExecuteScriptCompletedHandler, HistoryChangedEventHandler, Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, NotificationCloseRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, SetPermissionStateCompletedHandler,
    take_pwstr,
};
use windows::{
    Win32::Foundation::{HWND, RECT},
    core::{BOOL, Interface, PCWSTR, PWSTR},
};

const MAX_NOTIFICATIONS: usize = 65;

// Lab builds record event types and timing only, never notification contents.
#[cfg(feature = "whatsapp-lab")]
pub(crate) fn trace(event: &str, id: u64) {
    use std::{io::Write, sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::PathBuf::from(local)
        .join("SorelaBuild")
        .join("WhatsAppAppLab");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.csv"))
    {
        let micros = START.get_or_init(Instant::now).elapsed().as_micros();
        let _ = writeln!(file, "{},{micros},{event},{id}", std::process::id());
    }
}
#[cfg(not(feature = "whatsapp-lab"))]
pub(crate) fn trace(_: &str, _: u64) {}

pub fn is_origin(s: &str) -> bool {
    let s = s.trim_end_matches('/');
    s.eq_ignore_ascii_case("https://web.whatsapp.com")
        || s.eq_ignore_ascii_case("https://web.whatsapp.com:443")
}

fn allowed_navigation(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    is_origin(&format!("https://{authority}"))
}
fn external_url(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://"))
        && s.len() <= 4096
        && !s.chars().any(|c| c.is_control() || c.is_whitespace())
        && !s.split('/').nth(2).unwrap_or("").contains('@')
        && !allowed_navigation(s)
}

unsafe fn string_from<F>(f: F) -> String
where
    F: FnOnce(*mut PWSTR) -> windows::core::Result<()>,
{
    let mut p = PWSTR::null();
    if f(&mut p).is_ok() {
        take_pwstr(p)
    } else {
        String::new()
    }
}

pub enum Event {
    Environment(windows::core::Result<ICoreWebView2Environment>),
    Controller(windows::core::Result<ICoreWebView2Controller>),
    Navigation(bool),
    HistoryChanged,
    Failed,
    Notification {
        id: u64,
        title: String,
        body: String,
        silent: bool,
        object: ICoreWebView2Notification,
        token: i64,
    },
    Closed(u64),
    Permission(
        ICoreWebView2PermissionRequestedEventArgs,
        ICoreWebView2Deferral,
    ),
    Diagnostic(String),
    PermissionSet(bool),
    DocumentChanged,
    External(String),
}

struct Notice {
    object: ICoreWebView2Notification,
    token: i64,
    shown: bool,
}

// The crate's NotificationReceived helper is a one-shot completed callback.
// WebView2 raises this event repeatedly, so retain a reusable COM handler.
#[windows::core::implement(ICoreWebView2NotificationReceivedEventHandler)]
struct NotificationHandler {
    events: Rc<RefCell<VecDeque<Event>>>,
    ids: Rc<Cell<u64>>,
    dropped: Rc<Cell<u64>>,
}

#[allow(non_snake_case)]
impl ICoreWebView2NotificationReceivedEventHandler_Impl for NotificationHandler_Impl {
    fn Invoke(
        &self,
        _: windows::core::Ref<ICoreWebView2>,
        args: windows::core::Ref<ICoreWebView2NotificationReceivedEventArgs>,
    ) -> windows::core::Result<()> {
        unsafe {
            let Some(args) = args.cloned() else {
                return Ok(());
            };
            let origin = string_from(|p| args.SenderOrigin(p));
            if !is_origin(&origin) {
                args.SetHandled(true)?;
                return Ok(());
            }
            if self
                .events
                .borrow()
                .iter()
                .filter(|e| matches!(e, Event::Notification { .. }))
                .count()
                >= MAX_NOTIFICATIONS
            {
                args.SetHandled(true)?;
                self.dropped.set(self.dropped.get().saturating_add(1));
                trace("dropped", 0);
                return Ok(());
            }
            let object = args.Notification()?;
            let title: String = string_from(|p| object.Title(p)).chars().take(256).collect();
            let body: String = string_from(|p| object.Body(p)).chars().take(1024).collect();
            let mut silent = BOOL::default();
            let _ = object.IsSilent(&mut silent);
            let id = self.ids.get();
            self.ids.set(id.saturating_add(1));
            trace(
                if body.is_empty() {
                    "body_empty"
                } else {
                    "body_present"
                },
                id,
            );
            trace(
                if title.is_empty() {
                    "title_empty"
                } else {
                    "title_present"
                },
                id,
            );
            let q = self.events.clone();
            let mut token = 0;
            object.add_CloseRequested(
                &NotificationCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    q.borrow_mut().push_back(Event::Closed(id));
                    Ok(())
                })),
                &mut token,
            )?;
            args.SetHandled(true)?;
            trace("received", id);
            self.events.borrow_mut().push_back(Event::Notification {
                id,
                title,
                body,
                silent: silent.as_bool(),
                object,
                token,
            });
        }
        Ok(())
    }
}

pub struct Host {
    events: Rc<RefCell<VecDeque<Event>>>,
    next_id: Rc<Cell<u64>>,
    dropped: Rc<Cell<u64>>,
    controller: Option<ICoreWebView2Controller>,
    web: Option<ICoreWebView2>,
    notices: HashMap<u64, Notice>,
    started: bool,
    pub status: String,
    pub memory_low: bool,
    visible: bool,
    theme: Option<bool>,
    pub can_back: bool,
    pub can_forward: bool,
    permission: Option<(
        ICoreWebView2PermissionRequestedEventArgs,
        ICoreWebView2Deferral,
    )>,
    pub diagnostic: String,
    pub permission_result: Option<bool>,
    pub failed: bool,
    pub external: Vec<String>,
}

impl Host {
    pub fn new() -> Self {
        Self {
            events: Default::default(),
            next_id: Rc::new(Cell::new(1)),
            dropped: Rc::new(Cell::new(0)),
            controller: None,
            web: None,
            notices: HashMap::new(),
            started: false,
            status: "Belum terhubung".into(),
            memory_low: false,
            visible: false,
            theme: None,
            can_back: false,
            can_forward: false,
            permission: None,
            diagnostic: String::new(),
            permission_result: None,
            failed: false,
            external: Vec::new(),
        }
    }

    pub fn start(&mut self, profile: &Path) {
        if self.started {
            return;
        }
        self.started = true;
        self.status = "Memuat WhatsApp…".into();
        if std::fs::create_dir_all(profile).is_err() {
            self.fail("Folder profil tidak dapat dibuat");
            return;
        }
        let wide: Vec<u16> = profile.as_os_str().encode_wide().chain(Some(0)).collect();
        let events = self.events.clone();
        let cb = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
            let result = hr.and_then(|_| {
                env.ok_or_else(|| {
                    windows::core::Error::from_hresult(windows::core::HRESULT(0x80004003u32 as i32))
                })
            });
            events.borrow_mut().push_back(Event::Environment(result));
            Ok(())
        }));
        let result = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(wide.as_ptr()),
                None,
                &cb,
            )
        };
        if result.is_err() {
            self.fail("WebView2 tidak tersedia atau profil tidak dapat dibuka");
        }
    }

    fn fail(&mut self, reason: &str) {
        self.status = reason.into();
        self.started = false;
    }

    pub fn drain(&mut self, hwnd: HWND) -> Vec<(u64, String, String, bool)> {
        let mut delivered = Vec::new();
        loop {
            let event = self.events.borrow_mut().pop_front();
            let Some(event) = event else { break };
            match event {
                Event::Environment(Ok(env)) => {
                    let events = self.events.clone();
                    let cb = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |hr, controller| {
                            let result = hr.and_then(|_| {
                                controller.ok_or_else(|| {
                                    windows::core::Error::from_hresult(windows::core::HRESULT(
                                        0x80004003u32 as i32,
                                    ))
                                })
                            });
                            events.borrow_mut().push_back(Event::Controller(result));
                            Ok(())
                        },
                    ));
                    if unsafe { env.CreateCoreWebView2Controller(hwnd, &cb) }.is_err() {
                        self.fail("Kontrol WebView2 gagal dibuat");
                    }
                }
                Event::Environment(Err(_)) | Event::Controller(Err(_)) => {
                    self.fail("WebView2 gagal dimulai")
                }
                Event::Controller(Ok(controller)) => {
                    match unsafe { controller.CoreWebView2() }.and_then(|web| {
                        self.configure(&web)?;
                        unsafe {
                            controller.SetIsVisible(false)?;
                            web.Navigate(windows::core::w!("https://web.whatsapp.com/"))?;
                        }
                        Ok(web)
                    }) {
                        Ok(web) => {
                            if let Some(dark) = self.theme {
                                Self::apply_theme(&controller, &web, dark);
                            }
                            self.visible = false;
                            self.memory_low = false;
                            self.web = Some(web);
                            self.controller = Some(controller);
                        }
                        Err(_) => {
                            unsafe {
                                let _ = controller.Close();
                            }
                            self.fail("Konfigurasi WebView2 gagal");
                        }
                    }
                }
                Event::Navigation(ok) => {
                    self.status = if ok {
                        "WhatsApp siap dibuka; status login ditentukan oleh situs".into()
                    } else {
                        "Halaman gagal dimuat. Periksa koneksi dan coba lagi.".into()
                    };
                    if ok {
                        self.diagnose();
                    }
                    self.update_history();
                }
                Event::HistoryChanged => self.update_history(),
                Event::Failed => {
                    self.failed = true;
                    self.status = "Proses WhatsApp berhenti. Memulihkan sesi…".into();
                }
                Event::DocumentChanged => {
                    let ids: Vec<_> = self.notices.keys().copied().collect();
                    for id in ids {
                        self.remove(id, false, false);
                    }
                }
                Event::External(url) => {
                    if self.external.len() < 8 {
                        self.external.push(url);
                    }
                }
                Event::Notification {
                    id,
                    title,
                    body,
                    silent,
                    object,
                    token,
                } => {
                    if self.notices.len() >= MAX_NOTIFICATIONS {
                        unsafe {
                            let _ = object.remove_CloseRequested(token);
                        }
                        self.dropped.set(self.dropped.get().saturating_add(1));
                    } else {
                        self.notices.insert(
                            id,
                            Notice {
                                object,
                                token,
                                shown: false,
                            },
                        );
                        delivered.push((id, title, body, silent));
                    }
                }
                Event::Closed(id) => {
                    self.remove(id, false, false);
                }
                Event::Permission(args, deferral) => {
                    if self.permission.is_some() {
                        unsafe {
                            let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                            let _ = deferral.Complete();
                        }
                    } else {
                        self.permission = Some((args, deferral));
                    }
                }
                Event::Diagnostic(value) => self.diagnostic = value,
                Event::PermissionSet(ok) => self.permission_result = Some(ok),
            }
        }
        delivered
    }

    fn configure(&self, web: &ICoreWebView2) -> windows::core::Result<()> {
        unsafe {
            let mut token = 0;
            let events = self.events.clone();
            web.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let uri = string_from(|p| args.Uri(p));
                        if !allowed_navigation(&uri) && uri != "about:blank" {
                            let mut user = BOOL::default();
                            let _ = args.IsUserInitiated(&mut user);
                            args.SetCancel(true)?;
                            if user.as_bool() && external_url(&uri) {
                                events.borrow_mut().push_back(Event::External(uri));
                            }
                        } else if uri != "about:blank" {
                            events.borrow_mut().push_back(Event::DocumentChanged);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let events = self.events.clone();
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut ok = BOOL::default();
                        let _ = args.IsSuccess(&mut ok);
                        events
                            .borrow_mut()
                            .push_back(Event::Navigation(ok.as_bool()));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let events = self.events.clone();
            web.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |_, _| {
                    events.borrow_mut().push_back(Event::HistoryChanged);
                    Ok(())
                })),
                &mut token,
            )?;
            let events = self.events.clone();
            web.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let uri = string_from(|p| args.Uri(p));
                        let mut user = BOOL::default();
                        let _ = args.IsUserInitiated(&mut user);
                        args.SetHandled(true)?;
                        if user.as_bool() && external_url(&uri) {
                            events.borrow_mut().push_back(Event::External(uri));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let events = self.events.clone();
            web.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let uri = string_from(|p| args.Uri(p));
                        if !allowed_navigation(&uri) {
                            args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                        } else {
                            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                            args.PermissionKind(&mut kind)?;
                            if kind == COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS {
                                let deferral = args.GetDeferral()?;
                                events
                                    .borrow_mut()
                                    .push_back(Event::Permission(args, deferral));
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let events = self.events.clone();
            web.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                    events.borrow_mut().push_back(Event::Failed);
                    Ok(())
                })),
                &mut token,
            )?;
            let web24: ICoreWebView2_24 = web.cast()?;
            let handler: ICoreWebView2NotificationReceivedEventHandler = NotificationHandler {
                events: self.events.clone(),
                ids: self.next_id.clone(),
                dropped: self.dropped.clone(),
            }
            .into();
            web24.add_NotificationReceived(&handler, &mut token)?;
        }
        Ok(())
    }

    pub fn layout(&mut self, rect: RECT, visible: bool, low: bool) {
        if let Some(c) = &self.controller {
            unsafe {
                let _ = c.SetBounds(rect);
                if self.visible != visible {
                    let _ = c.SetIsVisible(visible);
                }
            }
        }
        if self.memory_low != low {
            if let Some(web) = &self.web {
                if let Ok(w) = web.cast::<ICoreWebView2_19>() {
                    unsafe {
                        let _ = w.SetMemoryUsageTargetLevel(if low {
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                        } else {
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                        });
                    }
                }
            }
            self.memory_low = low;
        }
        self.visible = visible;
    }

    fn apply_theme(controller: &ICoreWebView2Controller, web: &ICoreWebView2, dark: bool) {
        unsafe {
            if let Ok(c) = controller.cast::<ICoreWebView2Controller2>() {
                let color = if dark {
                    COREWEBVIEW2_COLOR {
                        A: 255,
                        R: 11,
                        G: 13,
                        B: 16,
                    }
                } else {
                    COREWEBVIEW2_COLOR {
                        A: 255,
                        R: 243,
                        G: 244,
                        B: 246,
                    }
                };
                let _ = c.SetDefaultBackgroundColor(color);
            }
            if let Ok(profile) = web.cast::<ICoreWebView2_13>().and_then(|w| w.Profile()) {
                let _ = profile.SetPreferredColorScheme(if dark {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK
                } else {
                    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT
                });
            }
        }
    }

    pub fn set_theme(&mut self, dark: bool) {
        if self.theme == Some(dark) {
            return;
        }
        self.theme = Some(dark);
        if let (Some(controller), Some(web)) = (&self.controller, &self.web) {
            Self::apply_theme(controller, web, dark);
        }
    }

    fn update_history(&mut self) {
        let mut back = BOOL::default();
        let mut forward = BOOL::default();
        if let Some(web) = &self.web {
            unsafe {
                let _ = web.CanGoBack(&mut back);
                let _ = web.CanGoForward(&mut forward);
            }
        }
        self.can_back = back.as_bool();
        self.can_forward = forward.as_bool();
    }

    pub fn go_history(&self, forward: bool) {
        if let Some(web) = &self.web {
            unsafe {
                if forward && self.can_forward {
                    let _ = web.GoForward();
                }
                if !forward && self.can_back {
                    let _ = web.GoBack();
                }
            }
        }
    }
    pub fn hide(&mut self) {
        if self.visible {
            if let Some(c) = &self.controller {
                unsafe {
                    let _ = c.SetIsVisible(false);
                }
            }
            self.visible = false;
        }
    }
    pub fn ready(&self) -> bool {
        self.controller.is_some()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn shown(&mut self, id: u64) {
        if let Some(n) = self.notices.get_mut(&id)
            && !n.shown
        {
            n.shown = unsafe { n.object.ReportShown().is_ok() };
            if n.shown {
                trace("shown", id);
            }
        }
    }
    pub fn contains(&self, id: u64) -> bool {
        self.notices.contains_key(&id)
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.get()
    }
    pub fn permission_pending(&self) -> bool {
        self.permission.is_some()
    }

    // Inspect browser capabilities and permission only, never page content.
    pub fn diagnose(&self) {
        if let Some(web) = &self.web {
            let events = self.events.clone();
            let cb = ExecuteScriptCompletedHandler::create(Box::new(move |hr, result| {
                let value = if hr.is_ok() {
                    serde_json::from_str::<serde_json::Value>(&result).ok()
                } else {
                    None
                };
                let permission = value
                    .as_ref()
                    .and_then(|v| v["permission"].as_str())
                    .filter(|s| matches!(*s, "granted" | "denied" | "default" | "unavailable"))
                    .unwrap_or("unknown");
                let sw = value
                    .as_ref()
                    .and_then(|v| v["serviceWorker"].as_bool())
                    .unwrap_or(false);
                events.borrow_mut().push_back(Event::Diagnostic(format!(
                    "permission_{permission}_sw_{sw}"
                )));
                Ok(())
            }));
            unsafe {
                let _ = web.ExecuteScript(windows::core::w!(
                    "location.origin === 'https://web.whatsapp.com' ? ({permission: typeof Notification === 'undefined' ? 'unavailable' : Notification.permission, serviceWorker: 'serviceWorker' in navigator}) : null"
                ), &cb);
            }
        }
    }
    pub fn set_notification_permission(&mut self, allow: bool) {
        self.permission_result = None;
        let result = (|| -> windows::core::Result<()> {
            let web = self.web.as_ref().ok_or_else(|| {
                windows::core::Error::from_hresult(windows::core::HRESULT(0x80004003u32 as i32))
            })?;
            let profile = unsafe {
                web.cast::<ICoreWebView2_13>()?
                    .Profile()?
                    .cast::<ICoreWebView2Profile4>()?
            };
            let events = self.events.clone();
            let cb = SetPermissionStateCompletedHandler::create(Box::new(move |hr| {
                events
                    .borrow_mut()
                    .push_back(Event::PermissionSet(hr.is_ok()));
                Ok(())
            }));
            unsafe {
                profile.SetPermissionState(
                    COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS,
                    windows::core::w!("https://web.whatsapp.com"),
                    if allow {
                        COREWEBVIEW2_PERMISSION_STATE_ALLOW
                    } else {
                        COREWEBVIEW2_PERMISSION_STATE_DENY
                    },
                    &cb,
                )
            }
        })();
        if result.is_err() {
            self.permission_result = Some(false);
        }
    }
    pub fn answer_permission(&mut self, allow: bool) {
        if let Some((args, deferral)) = self.permission.take() {
            unsafe {
                if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                    let _ = a.SetSavesInProfile(true);
                }
                let _ = args.SetState(if allow {
                    COREWEBVIEW2_PERMISSION_STATE_ALLOW
                } else {
                    COREWEBVIEW2_PERMISSION_STATE_DENY
                });
                let _ = deferral.Complete();
            }
            self.diagnose();
        }
    }
    pub fn remove(&mut self, id: u64, click: bool, report: bool) -> bool {
        let Some(n) = self.notices.remove(&id) else {
            if click {
                trace("click_unavailable", id);
            }
            return false;
        };
        unsafe {
            let _ = n.object.remove_CloseRequested(n.token);
            if click && n.shown {
                let ok = n.object.ReportClicked().is_ok();
                trace(if ok { "clicked" } else { "click_failed" }, id);
                ok
            } else {
                trace(
                    if click {
                        "click_unavailable"
                    } else if report {
                        "dismissed"
                    } else {
                        "removed"
                    },
                    id,
                );
                if report && n.shown {
                    let _ = n.object.ReportClosed();
                }
                false
            }
        }
    }
    pub fn reload(&self) {
        if let Some(w) = &self.web {
            unsafe {
                let _ = w.Reload();
            }
        }
    }
    pub fn focus(&self) {
        if let Some(c) = &self.controller {
            unsafe {
                let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.answer_permission(false);
        for (_, n) in self.notices.drain() {
            unsafe {
                let _ = n.object.remove_CloseRequested(n.token);
            }
        }
        if let Some(c) = self.controller.take() {
            unsafe {
                let _ = c.Close();
            }
        }
    }
}

use std::os::windows::ffi::OsStrExt;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_official_origin() {
        assert!(is_origin("https://web.whatsapp.com/"));
        assert!(allowed_navigation("https://web.whatsapp.com/#/chat"));
        for s in [
            "https://web.whatsapp.com.evil.test/",
            "http://web.whatsapp.com/",
            "https://web.whatsapp.com@evil.test/",
            "https://evil.test/?web.whatsapp.com",
        ] {
            assert!(!allowed_navigation(s));
        }
    }
    #[test]
    fn external_links_require_a_safe_http_url() {
        assert!(external_url("https://example.org/help"));
        for url in [
            "javascript:alert(1)",
            "file:///C:/x",
            "https://user@example.org/",
            "https://web.whatsapp.com/",
            "https://example.org/\nother",
        ] {
            assert!(!external_url(url));
        }
    }
    #[test]
    fn unusable_profile_does_not_start_a_controller() {
        let path = std::env::temp_dir().join(format!(
            "sorela-wa-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, b"test").unwrap();
        let mut host = Host::new();
        host.start(&path);
        assert!(!host.ready());
        assert!(host.status.contains("Folder profil"));
        std::fs::remove_file(path).unwrap();
    }
}
