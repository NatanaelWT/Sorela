//! One UI-thread chromeless, low-RAM WebView2 controller for official https://web.whatsapp.com.
//! Zero background chat scraping or message persistence.
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    os::windows::ffi::OsStrExt,
    path::Path,
    rc::Rc,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler,
    Microsoft::Web::WebView2::Win32::*,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, NotificationCloseRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, SetPermissionStateCompletedHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::{
    Win32::Foundation::{HWND, RECT},
    core::{BOOL, Interface, PCWSTR, PWSTR},
};

const MAX_NOTIFICATIONS: usize = 65;
const MAX_SELECTION_CHARS: usize = 4000;

/// Zero-DOM-read visual skinning + hidden-state media/animation pause + Ctrl+Shift+T trigger.
const SKIN_SCRIPT: &str = r#"(() => {
  if (window.__sorelaWaInstalled) return;
  window.__sorelaWaInstalled = true;

  const CSS = `
    html, body, #app, #app > div {
      width: 100vw !important;
      height: 100vh !important;
      max-width: none !important;
      margin: 0 !important;
      top: 0 !important;
      left: 0 !important;
      border-radius: 0 !important;
      box-shadow: none !important;
    }
    .app-wrapper-web ._aiwn,
    [data-testid="download-app-banner"],
    a[href*="whatsapp.com/download"] {
      display: none !important;
    }
    :root[data-sorela-theme="dark"] {
      --background-default: #0b0d10 !important;
      --background-default-hover: #171c22 !important;
      --background-default-active: #1c222a !important;
      --background-lighter: #12161b !important;
      --panel-header-background: #12161b !important;
      --panel-background-colored: #12161b !important;
      --panel-background-deeper: #0b0d10 !important;
      --drawer-background: #0f1318 !important;
      --drawer-background-deep: #0b0d10 !important;
      --modal-background: #12161b !important;
      --menu-context-background: #151a21 !important;
      --conversation-panel-background: #0b0d10 !important;
      --incoming-background: #151a21 !important;
      --incoming-background-deeper: #11161c !important;
      --outgoing-background: #12332d !important;
      --outgoing-background-deeper: #0f2924 !important;
      --teal: #2dd4b4 !important;
      --teal-hover: #42e0c2 !important;
      --primary-strong: #f1f5f9 !important;
      --border-default: #222933 !important;
      --border-strong: #2b3440 !important;
      --border-list: #1c222a !important;
      --icon-ack: #2dd4b4 !important;
      --search-input-background: #171c22 !important;
      --compose-input-background: #171c22 !important;
      --rich-text-panel-background: #12161b !important;
      --chatlist-icon: #8b95a5 !important;
      --unread-marker-background: #2dd4b4 !important;
      --unread-marker-text: #041310 !important;
    }
    :root[data-sorela-theme="light"] {
      --background-default: #f3f4f6 !important;
      --background-default-hover: #e9edf2 !important;
      --background-default-active: #e2e8f0 !important;
      --panel-header-background: #ffffff !important;
      --panel-background-colored: #ffffff !important;
      --panel-background-deeper: #f3f4f6 !important;
      --drawer-background: #f9fafb !important;
      --modal-background: #ffffff !important;
      --conversation-panel-background: #eef1f5 !important;
      --incoming-background: #ffffff !important;
      --outgoing-background: #d9f3ed !important;
      --teal: #0c7562 !important;
      --border-default: #e2e8f0 !important;
      --border-list: #e5e7eb !important;
      --search-input-background: #f1f5f9 !important;
      --compose-input-background: #f8fafc !important;
      --rich-text-panel-background: #ffffff !important;
      --unread-marker-background: #0c7562 !important;
      --unread-marker-text: #ffffff !important;
    }
    * { scrollbar-width: thin !important; scrollbar-color: rgba(148,163,184,0.28) transparent !important; }
    *::-webkit-scrollbar { width: 6px !important; height: 6px !important; }
    *::-webkit-scrollbar-thumb { background: rgba(148,163,184,0.28) !important; border-radius: 3px !important; }
    *::-webkit-scrollbar-track { background: transparent !important; }
    html.sorela-wa-hidden *, html.sorela-wa-hidden *::before, html.sorela-wa-hidden *::after {
      animation-play-state: paused !important;
      transition-duration: 0ms !important;
    }
  `;

  function mountStyle() {
    if (document.getElementById('sorela-wa-style')) return;
    const target = document.head || document.documentElement;
    if (!target) return;
    const st = document.createElement('style');
    st.id = 'sorela-wa-style';
    st.textContent = CSS;
    target.appendChild(st);
  }

  window.__sorelaSetTheme = function(isDark) {
    document.documentElement.dataset.sorelaTheme = isDark ? 'dark' : 'light';
    if (document.body) {
      document.body.classList.toggle('dark', !!isDark);
    }
    mountStyle();
  };

  window.__sorelaSetHidden = function(hidden) {
    document.documentElement.classList.toggle('sorela-wa-hidden', !!hidden);
    if (hidden) {
      document.querySelectorAll('video, audio').forEach((el) => {
        try { if (!el.paused) el.pause(); } catch (_) {}
      });
    }
  };

  window.addEventListener('keydown', (e) => {
    if (e.ctrlKey && e.shiftKey && !e.altKey && (e.key === 'T' || e.key === 't')) {
      e.preventDefault();
      try {
        window.chrome?.webview?.postMessage('sorela-capture-task');
      } catch (_) {}
    }
  }, true);

  mountStyle();
  document.addEventListener('DOMContentLoaded', mountStyle, { once: true });
})();"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Task,
    Note,
    Reminder,
}

/// Pure Win32 memory readout & EcoQoS/working-set trimming strictly scoped to our WebView2 PID tree.
mod proc_mem {
    use std::ffi::c_void;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION,
                PROCESS_SET_QUOTA,
            },
        },
    };

    const PROCESS_MEMORY_PRIORITY: u32 = 0;
    const PROCESS_POWER_THROTTLING: u32 = 4;
    const MEMORY_PRIORITY_LOW: u32 = 2;
    const MEMORY_PRIORITY_NORMAL: u32 = 5;
    const POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;

    #[repr(C)]
    struct MemoryPriorityInfo {
        memory_priority: u32,
    }

    #[repr(C)]
    struct PowerThrottlingState {
        version: u32,
        control_mask: u32,
        state_mask: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
        private_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32EmptyWorkingSet(h_process: *mut c_void) -> i32;
        fn K32GetProcessMemoryInfo(
            h_process: *mut c_void,
            counters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
        fn SetProcessInformation(
            h_process: *mut c_void,
            process_information_class: u32,
            process_information: *const c_void,
            process_information_size: u32,
        ) -> i32;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
    }

    const SYNCHRONIZE: u32 = 0x0010_0000;
    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;

    pub fn is_process_running(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        unsafe {
            let h = OpenProcess(SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return false;
            }
            let running = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
            CloseHandle(h);
            running
        }
    }

    pub fn wait_for_exit(pid: u32, timeout_ms: u32) -> bool {
        if pid == 0 {
            return true;
        }
        unsafe {
            let h = OpenProcess(SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return true;
            }
            let exited = WaitForSingleObject(h, timeout_ms) == WAIT_OBJECT_0;
            CloseHandle(h);
            exited
        }
    }

    fn collect_tree_pids(root_pid: u32) -> Vec<u32> {
        if root_pid == 0 {
            return Vec::new();
        }
        let mut pairs = Vec::with_capacity(32);
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE {
                return vec![root_pid];
            }
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        let mut pids = vec![root_pid];
        let mut idx = 0;
        while idx < pids.len() {
            let cur = pids[idx];
            idx += 1;
            for &(pid, parent) in &pairs {
                if parent == cur && !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        pids
    }

    pub fn measure_working_set_mb(root_pid: u32) -> Option<u32> {
        let pids = collect_tree_pids(root_pid);
        if pids.is_empty() {
            return None;
        }
        let mut total_bytes: u64 = 0;
        let mut any = false;
        unsafe {
            for pid in pids {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if h.is_null() {
                    continue;
                }
                let mut pmc = ProcessMemoryCountersEx {
                    cb: std::mem::size_of::<ProcessMemoryCountersEx>() as u32,
                    ..Default::default()
                };
                if K32GetProcessMemoryInfo(h, &mut pmc, pmc.cb) != 0 {
                    total_bytes = total_bytes.saturating_add(pmc.working_set_size as u64);
                    any = true;
                }
                CloseHandle(h);
            }
        }
        any.then(|| (total_bytes / (1024 * 1024)) as u32)
    }

    pub fn set_low_priority_and_trim(root_pid: u32) {
        let pids = collect_tree_pids(root_pid);
        let mem = MemoryPriorityInfo {
            memory_priority: MEMORY_PRIORITY_LOW,
        };
        let eco = PowerThrottlingState {
            version: POWER_THROTTLING_CURRENT_VERSION,
            control_mask: POWER_THROTTLING_EXECUTION_SPEED,
            state_mask: POWER_THROTTLING_EXECUTION_SPEED,
        };
        unsafe {
            for pid in pids {
                let h = OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION
                        | PROCESS_SET_QUOTA
                        | PROCESS_SET_INFORMATION,
                    0,
                    pid,
                );
                if h.is_null() {
                    continue;
                }
                let _ = SetProcessInformation(
                    h,
                    PROCESS_POWER_THROTTLING,
                    (&eco as *const PowerThrottlingState).cast(),
                    std::mem::size_of::<PowerThrottlingState>() as u32,
                );
                let _ = SetProcessInformation(
                    h,
                    PROCESS_MEMORY_PRIORITY,
                    (&mem as *const MemoryPriorityInfo).cast(),
                    std::mem::size_of::<MemoryPriorityInfo>() as u32,
                );
                let _ = K32EmptyWorkingSet(h);
                CloseHandle(h);
            }
        }
    }

    pub fn restore_normal_priority(root_pid: u32) {
        let pids = collect_tree_pids(root_pid);
        let mem = MemoryPriorityInfo {
            memory_priority: MEMORY_PRIORITY_NORMAL,
        };
        let eco = PowerThrottlingState {
            version: POWER_THROTTLING_CURRENT_VERSION,
            control_mask: POWER_THROTTLING_EXECUTION_SPEED,
            state_mask: 0,
        };
        unsafe {
            for pid in pids {
                let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
                if h.is_null() {
                    continue;
                }
                let _ = SetProcessInformation(
                    h,
                    PROCESS_POWER_THROTTLING,
                    (&eco as *const PowerThrottlingState).cast(),
                    std::mem::size_of::<PowerThrottlingState>() as u32,
                );
                let _ = SetProcessInformation(
                    h,
                    PROCESS_MEMORY_PRIORITY,
                    (&mem as *const MemoryPriorityInfo).cast(),
                    std::mem::size_of::<MemoryPriorityInfo>() as u32,
                );
                CloseHandle(h);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessFailureAction {
    Ignore,
    Busy,
    ReloadPage,
    RestartHost,
}

fn classify_process_failure(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> ProcessFailureAction {
    match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
            ProcessFailureAction::RestartHost
        }
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => ProcessFailureAction::ReloadPage,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => ProcessFailureAction::Busy,
        // GPU, utility, audio/network, sandbox helper, plugin, and subframe crashes auto-recover inside Chromium.
        _ => ProcessFailureAction::Ignore,
    }
}

/// Build lean Chromium flags for WebView2 without crashing WhatsApp Web's V8 heap.
pub fn build_browser_args(gpu_enabled: bool) -> String {
    let mut args = vec![
        "--process-per-site",
        "--disable-features=SpareRendererForSitePerProcess,BackForwardCache,Translate,msWebOOUI,msPdfOOUI,msSmartScreenProtection,MediaRouter,OptimizationHints",
        "--disk-cache-size=67108864",
        "--media-cache-size=33554432",
    ];
    if !gpu_enabled {
        args.push("--disable-gpu");
        args.push("--disable-gpu-compositing");
    }
    args.join(" ")
}

/// Parse leading unread count from official WhatsApp Web document title, e.g. "(3) WhatsApp" -> 3.
pub fn parse_unread_count(title: &str) -> i32 {
    let trimmed = title.trim_start();
    let Some(rest) = trimmed.strip_prefix('(') else {
        return 0;
    };
    let Some(end) = rest.find(')') else {
        return 0;
    };
    let inside = rest[..end].trim().trim_end_matches('+');
    if inside.is_empty() || !inside.chars().all(|c| c.is_ascii_digit()) {
        return 0;
    }
    inside.parse::<i32>().unwrap_or(0).clamp(0, 999)
}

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
    ProcessFailed(COREWEBVIEW2_PROCESS_FAILED_KIND),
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
    Unread(i32),
    Selection {
        kind: CaptureKind,
        text: String,
    },
    CaptureShortcut,
}

struct Notice {
    object: ICoreWebView2Notification,
    token: i64,
    shown: bool,
}

// Reusable COM handler because WebView2 raises NotificationReceived repeatedly.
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
    auto_allow_notifications: Rc<Cell<bool>>,
    controller: Option<ICoreWebView2Controller>,
    web: Option<ICoreWebView2>,
    browser_pid: u32,
    notices: HashMap<u64, Notice>,
    started: bool,
    pub gpu_enabled: bool,
    pub status: String,
    pub status_level: i32, // 0=idle/loading, 1=ready, 2=warn, 3=error
    pub unread: i32,
    pub memory_low: bool,
    visible: bool,
    theme: Option<bool>,
    permission: Option<(
        ICoreWebView2PermissionRequestedEventArgs,
        ICoreWebView2Deferral,
    )>,
    pub diagnostic: String,
    pub permission_result: Option<bool>,
    pub failed: bool,
    pub external: Vec<String>,
    pub captures: Vec<(CaptureKind, String)>,
}

impl Host {
    pub fn new(gpu_enabled: bool, auto_allow_notifications: bool) -> Self {
        Self {
            events: Default::default(),
            next_id: Rc::new(Cell::new(1)),
            dropped: Rc::new(Cell::new(0)),
            auto_allow_notifications: Rc::new(Cell::new(auto_allow_notifications)),
            controller: None,
            web: None,
            browser_pid: 0,
            notices: HashMap::new(),
            started: false,
            gpu_enabled,
            status: "Siap terhubung".into(),
            status_level: 0,
            unread: 0,
            memory_low: false,
            visible: false,
            theme: None,
            permission: None,
            diagnostic: String::new(),
            permission_result: None,
            failed: false,
            external: Vec::new(),
            captures: Vec::new(),
        }
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn browser_pid(&self) -> u32 {
        self.browser_pid
    }

    pub fn is_browser_running(pid: u32) -> bool {
        proc_mem::is_process_running(pid)
    }

    pub fn set_auto_allow_notifications(&self, allow: bool) {
        self.auto_allow_notifications.set(allow);
    }

    pub fn start(&mut self, profile: &Path) {
        if self.started {
            return;
        }
        self.started = true;
        self.status = "Memuat WhatsApp…".into();
        self.status_level = 0;
        if std::fs::create_dir_all(profile).is_err() {
            self.fail("Folder profil tidak dapat dibuat");
            return;
        }
        let wide: Vec<u16> = profile.as_os_str().encode_wide().chain(Some(0)).collect();
        let browser_args: Vec<u16> = build_browser_args(self.gpu_enabled)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let options: ICoreWebView2EnvironmentOptions =
            CoreWebView2EnvironmentOptions::default().into();
        unsafe {
            let _ = options.SetAdditionalBrowserArguments(PCWSTR(browser_args.as_ptr()));
        }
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
                &options,
                &cb,
            )
        };
        if result.is_err() {
            self.fail("WebView2 tidak tersedia atau profil tidak dapat dibuka");
        }
    }

    fn fail(&mut self, reason: &str) {
        self.status = reason.into();
        self.status_level = 3;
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
                        self.failed = true;
                        self.fail("Kontrol WebView2 gagal dibuat");
                    }
                }
                Event::Environment(Err(_)) | Event::Controller(Err(_)) => {
                    self.failed = true;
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
                            let mut pid = 0u32;
                            unsafe {
                                let _ = web.BrowserProcessId(&mut pid);
                            }
                            self.browser_pid = pid;
                            if let Some(dark) = self.theme {
                                Self::apply_theme(&controller, &web, dark);
                            }
                            self.visible = false;
                            self.memory_low = false;
                            self.web = Some(web);
                            self.controller = Some(controller);
                            if self.auto_allow_notifications.get() {
                                self.set_notification_permission(true);
                            }
                        }
                        Err(_) => {
                            unsafe {
                                let _ = controller.Close();
                            }
                            self.failed = true;
                            self.fail("Konfigurasi WebView2 gagal");
                        }
                    }
                }
                Event::Navigation(ok) => {
                    if ok {
                        self.status = "Terhubung".into();
                        self.status_level = 1;
                        if let Some(dark) = self.theme {
                            self.push_theme_script(dark);
                        }
                        self.push_hidden_script(!self.visible);
                        self.diagnose();
                    } else {
                        self.status = "Gagal memuat. Periksa koneksi internet.".into();
                        self.status_level = 3;
                    }
                }
                Event::ProcessFailed(kind) => match classify_process_failure(kind) {
                    ProcessFailureAction::RestartHost => {
                        self.failed = true;
                        self.status = "Memulihkan sesi WhatsApp…".into();
                        self.status_level = 2;
                    }
                    ProcessFailureAction::ReloadPage => {
                        if self.web.is_some() {
                            self.reload();
                            self.status = "Memuat ulang halaman…".into();
                            self.status_level = 2;
                        } else {
                            self.failed = true;
                            self.status = "Memulihkan sesi WhatsApp…".into();
                            self.status_level = 2;
                        }
                    }
                    ProcessFailureAction::Busy => {
                        self.status = "WhatsApp sedang sibuk…".into();
                        self.status_level = 2;
                    }
                    ProcessFailureAction::Ignore => {}
                },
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
                Event::Unread(n) => {
                    self.unread = n;
                }
                Event::Selection { kind, text } => {
                    if self.captures.len() < 4 {
                        self.captures.push((kind, text));
                    }
                }
                Event::CaptureShortcut => {
                    self.request_selection(CaptureKind::Task);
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
            // Lock down browser chrome while preserving WhatsApp's own custom JS context menu.
            if let Ok(settings) = web.Settings() {
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetAreDefaultContextMenusEnabled(false);
                let _ = settings.SetAreDevToolsEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(false);
                let _ = settings.SetIsWebMessageEnabled(true);
                if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                    let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
                }
                if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
                    let _ = s4.SetIsGeneralAutofillEnabled(false);
                    let _ = s4.SetIsPasswordAutosaveEnabled(false);
                }
                if let Ok(s5) = settings.cast::<ICoreWebView2Settings5>() {
                    let _ = s5.SetIsPinchZoomEnabled(false);
                }
                if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
                    let _ = s6.SetIsSwipeNavigationEnabled(false);
                }
            }

            // Inject zero-DOM-read CSS skinning + pause helper + Ctrl+Shift+T shortcut.
            let script_w: Vec<u16> = SKIN_SCRIPT.encode_utf16().chain(Some(0)).collect();
            let noop = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                |_, _| Ok(()),
            ));
            let _ = web.AddScriptToExecuteOnDocumentCreated(PCWSTR(script_w.as_ptr()), &noop);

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
            web.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(w) = sender {
                        let title = string_from(|p| w.DocumentTitle(p));
                        events
                            .borrow_mut()
                            .push_back(Event::Unread(parse_unread_count(&title)));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let events = self.events.clone();
            web.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let source = string_from(|p| args.Source(p));
                        if allowed_navigation(&source) {
                            let msg = string_from(|p| args.TryGetWebMessageAsString(p));
                            if msg == "sorela-capture-task" {
                                events.borrow_mut().push_back(Event::CaptureShortcut);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // Keep WhatsApp downloads working while suppressing WebView2's separate
            // browser-style Downloads flyout inside the Sorela window.
            let web24: ICoreWebView2_4 = web.cast()?;
            web24.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        args.SetHandled(true)?;
                    }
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
            let auto_allow = self.auto_allow_notifications.clone();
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
                                if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>()
                                {
                                    let _ = a.SetSavesInProfile(true);
                                }
                                if auto_allow.get() {
                                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_ALLOW)?;
                                } else {
                                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                                }
                            } else {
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
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED;
                    if let Some(args) = args {
                        let _ = args.ProcessFailedKind(&mut kind);
                    }
                    events.borrow_mut().push_back(Event::ProcessFailed(kind));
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
        if self.visible != visible {
            self.push_hidden_script(!visible);
            if visible && self.browser_pid != 0 {
                proc_mem::restore_normal_priority(self.browser_pid);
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

    pub fn trim_working_set(&self) {
        if self.browser_pid != 0 {
            proc_mem::set_low_priority_and_trim(self.browser_pid);
        }
    }

    pub fn restore_perf_mode(&self) {
        if self.browser_pid != 0 {
            proc_mem::restore_normal_priority(self.browser_pid);
        }
    }

    pub fn memory_mb(&self) -> Option<u32> {
        if self.browser_pid == 0 {
            None
        } else {
            proc_mem::measure_working_set_mb(self.browser_pid)
        }
    }

    /// Reads ONLY the user's current text selection on explicit user button/shortcut click.
    pub fn request_selection(&self, kind: CaptureKind) {
        let Some(web) = &self.web else {
            self.events.borrow_mut().push_back(Event::Selection {
                kind,
                text: String::new(),
            });
            return;
        };
        let events = self.events.clone();
        let cb = ExecuteScriptCompletedHandler::create(Box::new(move |hr, result| {
            let text = if hr.is_ok() {
                serde_json::from_str::<String>(&result)
                    .unwrap_or_default()
                    .chars()
                    .take(MAX_SELECTION_CHARS)
                    .collect()
            } else {
                String::new()
            };
            events
                .borrow_mut()
                .push_back(Event::Selection { kind, text });
            Ok(())
        }));
        unsafe {
            let _ = web.ExecuteScript(
                windows::core::w!(
                    "window.getSelection ? String(window.getSelection()).slice(0, 4000) : ''"
                ),
                &cb,
            );
        }
    }

    fn push_theme_script(&self, dark: bool) {
        if let Some(web) = &self.web {
            let js = format!("window.__sorelaSetTheme && window.__sorelaSetTheme({dark});");
            let js_w: Vec<u16> = js.encode_utf16().chain(Some(0)).collect();
            let noop = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
            unsafe {
                let _ = web.ExecuteScript(PCWSTR(js_w.as_ptr()), &noop);
            }
        }
    }

    fn push_hidden_script(&self, hidden: bool) {
        if let Some(web) = &self.web {
            let js = format!("window.__sorelaSetHidden && window.__sorelaSetHidden({hidden});");
            let js_w: Vec<u16> = js.encode_utf16().chain(Some(0)).collect();
            let noop = ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())));
            unsafe {
                let _ = web.ExecuteScript(PCWSTR(js_w.as_ptr()), &noop);
            }
        }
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
            self.push_theme_script(dark);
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
            self.push_hidden_script(true);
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
        self.auto_allow_notifications.set(allow);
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

    /// Gracefully closes WebView2 and waits for msedgewebview2.exe to flush IndexedDB/Cookies.
    pub fn close_and_wait(&mut self, timeout_ms: u32) {
        let pid = self.browser_pid;
        self.browser_pid = 0;
        self.answer_permission(false);
        for (_, n) in self.notices.drain() {
            unsafe {
                let _ = n.object.remove_CloseRequested(n.token);
            }
        }
        self.web = None;
        if let Some(c) = self.controller.take() {
            unsafe {
                let _ = c.Close();
            }
        }
        if pid != 0 && timeout_ms > 0 {
            let _ = proc_mem::wait_for_exit(pid, timeout_ms);
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.close_and_wait(0);
    }
}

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
    fn parses_leading_unread_count_only() {
        assert_eq!(parse_unread_count("(3) WhatsApp"), 3);
        assert_eq!(parse_unread_count("(12) WhatsApp Business"), 12);
        assert_eq!(parse_unread_count("(99+) WhatsApp"), 99);
        assert_eq!(parse_unread_count("(0) WhatsApp"), 0);
        assert_eq!(parse_unread_count("WhatsApp"), 0);
        assert_eq!(parse_unread_count("Chat (5)"), 0);
        assert_eq!(parse_unread_count("(abc) WhatsApp"), 0);
    }

    #[test]
    fn browser_args_avoid_oom_crash_cap_and_toggle_gpu() {
        let low = build_browser_args(false);
        assert!(low.contains("--process-per-site"));
        assert!(!low.contains("--max-old-space-size=192"));
        assert!(!low.contains("--renderer-process-limit=1"));
        assert!(low.contains("--disable-gpu"));
        assert!(low.contains("--disable-gpu-compositing"));
        let full = build_browser_args(true);
        assert!(full.contains("--process-per-site"));
        assert!(!full.contains("--disable-gpu"));
    }

    #[test]
    fn classifies_webview_process_failures_safely() {
        assert_eq!(
            classify_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED),
            ProcessFailureAction::RestartHost
        );
        assert_eq!(
            classify_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED),
            ProcessFailureAction::ReloadPage
        );
        assert_eq!(
            classify_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE),
            ProcessFailureAction::Busy
        );
        assert_eq!(
            classify_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED),
            ProcessFailureAction::Ignore
        );
        assert_eq!(
            classify_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED),
            ProcessFailureAction::Ignore
        );
        assert_eq!(
            classify_process_failure(COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED),
            ProcessFailureAction::Ignore
        );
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
        let mut host = Host::new(false, true);
        host.start(&path);
        assert!(!host.ready());
        assert_eq!(host.status_level, 3);
        assert!(host.status.contains("Folder profil"));
        std::fs::remove_file(path).unwrap();
    }
}
