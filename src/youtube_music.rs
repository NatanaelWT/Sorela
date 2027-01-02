//! Isolated WebView2 host for the official YouTube Music website.
//! It does not inspect page contents, capture credentials, or persist song history.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    os::windows::ffi::OsStrExt,
    path::Path,
    rc::Rc,
};
use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, IsDocumentPlayingAudioChangedEventHandler,
    Microsoft::Web::WebView2::Win32::*, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler,
};
use windows::{
    Win32::Foundation::{HWND, RECT},
    core::{BOOL, Interface, PCWSTR},
};

const MUSIC_URL: &str = "https://music.youtube.com/";

enum Event {
    Environment(windows::core::Result<ICoreWebView2Environment>),
    Controller(windows::core::Result<ICoreWebView2Controller>),
    Navigation(bool),
    Audio(bool),
    ProcessFailed,
    External(String),
    GoogleSignIn,
}

pub struct Host {
    events: Rc<RefCell<VecDeque<Event>>>,
    generation: Rc<Cell<u64>>,
    controller: Option<ICoreWebView2Controller>,
    web: Option<ICoreWebView2>,
    started: bool,
    visible: bool,
    dark: Option<bool>,
    pub status: String,
    pub status_level: i32,
    pub audio_playing: bool,
    pub muted: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub external: Vec<String>,
}

impl Default for Host {
    fn default() -> Self {
        Self::new()
    }
}

impl Host {
    pub fn new() -> Self {
        Self {
            events: Default::default(),
            generation: Rc::new(Cell::new(0)),
            controller: None,
            web: None,
            started: false,
            visible: false,
            dark: None,
            status: "Belum dibuka".into(),
            status_level: 0,
            audio_playing: false,
            muted: false,
            can_back: false,
            can_forward: false,
            external: Vec::new(),
        }
    }

    pub fn ready(&self) -> bool {
        self.web.is_some()
    }

    pub fn start(&mut self, profile: &Path) {
        if self.started {
            return;
        }
        self.started = true;
        self.status = "Memuat YouTube Music…".into();
        self.status_level = 0;
        if std::fs::create_dir_all(profile).is_err() {
            self.fail("Folder profil musik tidak dapat dibuat");
            return;
        }
        let wide: Vec<u16> = profile.as_os_str().encode_wide().chain(Some(0)).collect();
        let options: ICoreWebView2EnvironmentOptions =
            CoreWebView2EnvironmentOptions::default().into();
        let events = self.events.clone();
        let generation = self.generation.clone();
        let epoch = generation.get();
        let callback =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                let result = hr.and_then(|_| {
                    env.ok_or_else(|| {
                        windows::core::Error::from_hresult(windows::core::HRESULT(
                            0x80004003u32 as i32,
                        ))
                    })
                });
                if generation.get() == epoch {
                    events.borrow_mut().push_back(Event::Environment(result));
                }
                Ok(())
            }));
        let result = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(wide.as_ptr()),
                &options,
                &callback,
            )
        };
        if result.is_err() {
            self.fail("WebView2 tidak tersedia atau profil tidak dapat dibuka");
        }
    }

    pub fn drain(&mut self, hwnd: HWND) {
        loop {
            let event = self.events.borrow_mut().pop_front();
            let Some(event) = event else { break };
            match event {
                Event::Environment(Ok(env)) => {
                    let events = self.events.clone();
                    let generation = self.generation.clone();
                    let epoch = generation.get();
                    let callback = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |hr, controller| {
                            let result = hr.and_then(|_| {
                                controller.ok_or_else(|| {
                                    windows::core::Error::from_hresult(windows::core::HRESULT(
                                        0x80004003u32 as i32,
                                    ))
                                })
                            });
                            if generation.get() == epoch {
                                events.borrow_mut().push_back(Event::Controller(result));
                            }
                            Ok(())
                        },
                    ));
                    if unsafe { env.CreateCoreWebView2Controller(hwnd, &callback) }.is_err() {
                        self.fail("Jendela pemutar gagal dibuat");
                    }
                }
                Event::Environment(Err(_)) | Event::Controller(Err(_)) => {
                    self.fail("WebView2 gagal dimulai")
                }
                Event::Controller(Ok(controller)) => {
                    match unsafe { controller.CoreWebView2() }.and_then(|web| {
                        self.configure(&web, self.generation.clone(), self.generation.get())?;
                        unsafe {
                            controller.SetIsVisible(false)?;
                            web.Navigate(PCWSTR(wide_url(MUSIC_URL).as_ptr()))?;
                        }
                        Ok(web)
                    }) {
                        Ok(web) => {
                            self.web = Some(web);
                            self.controller = Some(controller);
                            self.status = "Menghubungkan ke YouTube Music…".into();
                            self.status_level = 0;
                        }
                        Err(_) => self.fail("Halaman YouTube Music gagal dimuat"),
                    }
                }
                Event::Navigation(ok) => {
                    if ok {
                        self.status = "YouTube Music siap".into();
                        self.status_level = 1;
                    } else {
                        self.status =
                            "Halaman tidak dapat dimuat. Periksa koneksi lalu segarkan.".into();
                        self.status_level = 2;
                    }
                }
                Event::Audio(on) => self.audio_playing = on,
                Event::ProcessFailed => self.fail("Pemutar berhenti. Segarkan untuk mencoba lagi."),
                Event::External(uri) => self.external.push(uri),
                Event::GoogleSignIn => {
                    self.status = "Login Google dibuka di browser. Selesaikan login di sana. Sesinya tidak masuk ke pemutar Sorela.".into();
                    self.status_level = 2;
                }
            }
        }
        self.refresh_audio_state();
    }

    fn configure(
        &self,
        web: &ICoreWebView2,
        generation: Rc<Cell<u64>>,
        epoch: u64,
    ) -> windows::core::Result<()> {
        unsafe {
            if let Ok(settings) = web.Settings() {
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                    let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                }
                if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
                    let _ = s4.SetIsGeneralAutofillEnabled(false);
                    let _ = s4.SetIsPasswordAutosaveEnabled(false);
                }
            }
            let events = self.events.clone();
            let generation_for_navigation = generation.clone();
            web.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let uri = take_string(|p| args.Uri(p));
                        if let Some(external_uri) = google_sign_in_external_uri(&uri) {
                            args.SetCancel(true)?;
                            if generation_for_navigation.get() == epoch {
                                events.borrow_mut().push_back(Event::GoogleSignIn);
                                events
                                    .borrow_mut()
                                    .push_back(Event::External(external_uri.to_string()));
                            }
                        } else if !allowed_music_navigation(&uri) {
                            let mut user = BOOL::default();
                            let _ = args.IsUserInitiated(&mut user);
                            args.SetCancel(true)?;
                            if user.as_bool()
                                && is_safe_external(&uri)
                                && generation_for_navigation.get() == epoch
                            {
                                events.borrow_mut().push_back(Event::External(uri));
                            }
                        }
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
            let events = self.events.clone();
            let generation_for_navigation = generation.clone();
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut ok = BOOL::default();
                        let _ = args.IsSuccess(&mut ok);
                        if generation_for_navigation.get() == epoch {
                            events
                                .borrow_mut()
                                .push_back(Event::Navigation(ok.as_bool()));
                        }
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
            let events = self.events.clone();
            let generation_for_window = generation.clone();
            web.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let uri = take_string(|p| args.Uri(p));
                        let mut user = BOOL::default();
                        let _ = args.IsUserInitiated(&mut user);
                        args.SetHandled(true)?;
                        if user.as_bool()
                            && is_safe_external(&uri)
                            && generation_for_window.get() == epoch
                        {
                            events.borrow_mut().push_back(Event::External(uri));
                        }
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
            let events = self.events.clone();
            let generation_for_failure = generation.clone();
            web.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                    if generation_for_failure.get() == epoch {
                        events.borrow_mut().push_back(Event::ProcessFailed);
                    }
                    Ok(())
                })),
                &mut 0,
            )?;
            if let Ok(web8) = web.cast::<ICoreWebView2_8>() {
                let events = self.events.clone();
                let generation_for_audio = generation;
                web8.add_IsDocumentPlayingAudioChanged(
                    &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(
                        move |sender, _| {
                            if let Some(sender) = sender {
                                if let Ok(w8) = sender.cast::<ICoreWebView2_8>() {
                                    let mut on = BOOL::default();
                                    if w8.IsDocumentPlayingAudio(&mut on).is_ok()
                                        && generation_for_audio.get() == epoch
                                    {
                                        events.borrow_mut().push_back(Event::Audio(on.as_bool()));
                                    }
                                }
                            }
                            Ok(())
                        },
                    )),
                    &mut 0,
                )?;
            }
        }
        Ok(())
    }

    pub fn set_bounds(&mut self, rect: RECT, visible: bool) {
        if let Some(controller) = &self.controller {
            unsafe {
                let _ = controller.SetBounds(rect);
                let _ = controller.SetIsVisible(visible);
            }
            self.visible = visible;
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            if let Some(controller) = &self.controller {
                unsafe {
                    let _ = controller.SetIsVisible(false);
                }
            }
            self.visible = false;
        }
    }

    pub fn set_theme(&mut self, dark: bool) {
        if self.dark == Some(dark) {
            return;
        }
        self.dark = Some(dark);
        if let (Some(controller), Some(web)) = (&self.controller, &self.web) {
            unsafe {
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
                if let Ok(controller3) = controller.cast::<ICoreWebView2Controller3>() {
                    let _ = controller3.SetDefaultBackgroundColor(color);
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
    }

    pub fn set_muted(&mut self, muted: bool) {
        if let Some(web) = &self.web {
            if let Ok(web8) = web.cast::<ICoreWebView2_8>() {
                if unsafe { web8.SetIsMuted(muted) }.is_ok() {
                    self.muted = muted;
                }
            }
        }
    }

    pub fn toggle_muted(&mut self) {
        self.set_muted(!self.muted);
    }

    pub fn navigate(&mut self, action: &str) {
        let Some(web) = &self.web else { return };
        unsafe {
            match action {
                "back" => {
                    let mut can = BOOL::default();
                    if web.CanGoBack(&mut can).is_ok() && can.as_bool() {
                        let _ = web.GoBack();
                    }
                }
                "forward" => {
                    let mut can = BOOL::default();
                    if web.CanGoForward(&mut can).is_ok() && can.as_bool() {
                        let _ = web.GoForward();
                    }
                }
                _ => {
                    let _ = web.Reload();
                }
            }
        }
    }

    pub fn refresh_audio_state(&mut self) {
        if let Some(web) = &self.web {
            if let Ok(web8) = web.cast::<ICoreWebView2_8>() {
                let mut playing = BOOL::default();
                if unsafe { web8.IsDocumentPlayingAudio(&mut playing) }.is_ok() {
                    self.audio_playing = playing.as_bool();
                }
                let mut muted = BOOL::default();
                if unsafe { web8.IsMuted(&mut muted) }.is_ok() {
                    self.muted = muted.as_bool();
                }
            }
            let mut can_back = BOOL::default();
            let mut can_forward = BOOL::default();
            self.can_back = unsafe { web.CanGoBack(&mut can_back) }.is_ok() && can_back.as_bool();
            self.can_forward =
                unsafe { web.CanGoForward(&mut can_forward) }.is_ok() && can_forward.as_bool();
        }
    }

    pub fn set_memory_low(&mut self, low: bool) {
        if let Some(web) = &self.web {
            if let Ok(web19) = web.cast::<ICoreWebView2_19>() {
                unsafe {
                    let _ = web19.SetMemoryUsageTargetLevel(if low {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                    } else {
                        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                    });
                }
            }
        }
    }

    pub fn close(&mut self) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.events.borrow_mut().clear();
        if let Some(controller) = self.controller.take() {
            unsafe {
                let _ = controller.SetIsVisible(false);
                let _ = controller.Close();
            }
        }
        self.web = None;
        self.started = false;
        self.visible = false;
        self.audio_playing = false;
        self.can_back = false;
        self.can_forward = false;
        self.status = "Pemutar ditutup".into();
        self.status_level = 0;
    }

    fn fail(&mut self, message: &str) {
        self.status = message.into();
        self.status_level = 3;
        self.audio_playing = false;
    }
}

fn wide_url(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn take_string(f: impl FnOnce(*mut windows::core::PWSTR) -> windows::core::Result<()>) -> String {
    let mut out = windows::core::PWSTR::null();
    if f(&mut out).is_err() || out.is_null() {
        return String::new();
    }
    let value = unsafe { out.to_string() }.unwrap_or_default();
    unsafe {
        windows::Win32::System::Com::CoTaskMemFree(Some(out.0 as _));
    }
    value
}

fn host(uri: &str) -> Option<&str> {
    let rest = uri.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') || authority.contains(':') {
        return None;
    }
    Some(authority)
}

fn allowed_music_navigation(uri: &str) -> bool {
    let Some(host) = host(uri).map(str::to_ascii_lowercase) else {
        return false;
    };
    host == "music.youtube.com" || host == "youtube.com" || host.ends_with(".youtube.com")
}

fn is_google_sign_in(uri: &str) -> bool {
    host(uri).is_some_and(|h| {
        h.eq_ignore_ascii_case("accounts.google.com")
            || h.eq_ignore_ascii_case("myaccount.google.com")
    })
}

fn google_sign_in_external_uri(uri: &str) -> Option<&str> {
    is_google_sign_in(uri).then_some(uri)
}

fn is_safe_external(uri: &str) -> bool {
    uri.starts_with("https://") && host(uri).is_some_and(|h| !h.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_https_youtube_pages_stay_embedded() {
        assert!(allowed_music_navigation("https://music.youtube.com/"));
        assert!(allowed_music_navigation("https://consent.youtube.com/"));
        assert!(!allowed_music_navigation("http://music.youtube.com/"));
        assert!(!allowed_music_navigation(
            "https://youtube.com.attacker.invalid/"
        ));
        assert!(!allowed_music_navigation(
            "https://music.youtube.com@attacker.invalid/"
        ));
    }
    #[test]
    fn google_auth_is_external() {
        let sign_in = "https://accounts.google.com/signin/v2/";
        assert_eq!(google_sign_in_external_uri(sign_in), Some(sign_in));
        assert_eq!(
            google_sign_in_external_uri("https://music.youtube.com/"),
            None
        );
    }
}
