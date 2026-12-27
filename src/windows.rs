// Win32 window controls. No DLL injection or keyboard interception.
// The out-of-context accessibility callback only observes move/resize sessions.
use crate::layout::{Area, Options};
use std::{
    cell::RefCell,
    collections::HashMap,
    mem::size_of,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Gdi::*,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{Accessibility::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

const PIN: i32 = 81;
const BACK: i32 = 82;
const FIRST: i32 = 83;
pub const DRAG_TIMER: usize = 414;
const PIN_MARK: *const u16 = w!("Sorela.Pin.2");
const SNAP_MARK: *const u16 = w!("Sorela.Snap.2");
const OVERLAY: *const u16 = w!("Sorela.Overlay.2");

thread_local! {
    static ENGINE: RefCell<Option<Engine>>=const{RefCell::new(None)};
    static NOTICE: RefCell<Option<String>>=const{RefCell::new(None)};
}
fn notice(msg: &str) {
    NOTICE.with(|s| *s.borrow_mut() = Some(msg.into()));
}
pub fn take_notice() -> Option<String> {
    NOTICE.with(|s| s.borrow_mut().take())
}

#[derive(Clone, Default)]
pub struct Status {
    pub shortcut: String,
    pub drag: bool,
    pub keys: bool,
    pub pinned: i32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinnedWindow {
    pub hwnd: String,
    pub title: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorInfo {
    pub index: i32,
    pub label: String,
    pub work: Area,
    pub primary: bool,
}
#[derive(Clone, Debug)]
pub struct LaunchSpec {
    pub target: String,
    pub chrome_profile: String,
    pub exe_hint: String,
    pub monitor: i32,
    pub zone: i32,
    pub exact_area: Option<Area>,
    pub maximize: bool,
}
#[derive(Clone, Debug)]
pub struct CapturedWindow {
    pub title: String,
    pub target: String,
    pub monitor_index: i32,
}

#[cfg(feature = "ui-test")]
pub fn capture_open_windows() -> Vec<CapturedWindow> {
    Vec::new()
}

#[cfg(not(feature = "ui-test"))]
pub fn capture_open_windows() -> Vec<CapturedWindow> {
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    let monitors = list_monitors();
    if monitors.is_empty() {
        return Vec::new();
    }
    let raw = visible_windows_snapshot();
    let mut out = Vec::new();
    for (hwnd_raw, _) in raw {
        let h = hwnd_raw as HWND;
        let Some(bounds) = frame(h) else {
            continue;
        };
        let cx = bounds.x + bounds.w / 2;
        let cy = bounds.y + bounds.h / 2;
        let mon = monitors
            .iter()
            .find(|m| m.work.contains(cx, cy))
            .unwrap_or(&monitors[0]);
        let path = unsafe {
            let mut pid = 0u32;
            if GetWindowThreadProcessId(h, &mut pid) == 0 || pid == 0 {
                continue;
            }
            let ph = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if ph.is_null() {
                continue;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(ph, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(ph);
            if ok == 0 {
                continue;
            }
            String::from_utf16_lossy(&buf[..len as usize])
        };
        if crate::store::validate_link(&path).is_err() {
            continue;
        }
        let title_raw = window_title(h);
        let short_title = if path.to_ascii_lowercase().ends_with("chrome.exe") {
            "Google Chrome".to_string()
        } else {
            let exe = path.rsplit('\\').next().unwrap_or(&path);
            let friendly = crate::store::friendly_app_name(exe);
            if friendly.eq_ignore_ascii_case(exe.trim_end_matches(".exe")) && !title_raw.is_empty() {
                friendly
            } else {
                friendly
            }
        };
        out.push(CapturedWindow {
            title: short_title,
            target: path,
            monitor_index: mon.index,
        });
    }
    out
}

#[cfg(feature = "ui-test")]
pub fn list_monitors() -> Vec<MonitorInfo> {
    vec![
        MonitorInfo {
            index: 1,
            label: "Monitor 1 (Utama)".into(),
            work: Area::new(0, 0, 1920, 1040),
            primary: true,
        },
        MonitorInfo {
            index: 2,
            label: "Monitor 2".into(),
            work: Area::new(1920, 0, 1920, 1040),
            primary: false,
        },
    ]
}

#[cfg(not(feature = "ui-test"))]
pub fn list_monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn cb(
        m: HMONITOR,
        _: HDC,
        _: *mut RECT,
        data: LPARAM,
    ) -> i32 {
        unsafe {
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(m, &mut info) != 0 {
                let list = &mut *(data as *mut Vec<(Area, bool)>);
                list.push((rect(info.rcWork), info.dwFlags & MONITORINFOF_PRIMARY != 0));
            }
        }
        1
    }
    let mut raw: Vec<(Area, bool)> = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(cb),
            (&mut raw as *mut Vec<(Area, bool)>) as LPARAM,
        );
    }
    raw.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| (a.0.x, a.0.y).cmp(&(b.0.x, b.0.y))));
    raw.into_iter()
        .enumerate()
        .map(|(i, (work, primary))| {
            let index = i as i32 + 1;
            let label = if primary {
                format!("Monitor {index} (Utama)")
            } else {
                format!("Monitor {index}")
            };
            MonitorInfo {
                index,
                label,
                work,
                primary,
            }
        })
        .collect()
}

fn process_exe_lower(h: HWND) -> String {
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    unsafe {
        let mut pid = 0u32;
        if GetWindowThreadProcessId(h, &mut pid) == 0 || pid == 0 {
            return String::new();
        }
        let ph = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if ph.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(ph, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(ph);
        if ok == 0 {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    }
}

fn visible_windows_snapshot() -> Vec<(isize, String)> {
    unsafe extern "system" fn cb(h: HWND, data: LPARAM) -> i32 {
        unsafe {
            if eligible(h) {
                let mut pid = 0u32;
                GetWindowThreadProcessId(h, &mut pid);
                if pid != std::process::id() {
                    let list = &mut *(data as *mut Vec<(isize, String)>);
                    list.push((h as isize, process_exe_lower(h)));
                }
            }
        }
        1
    }
    let mut out: Vec<(isize, String)> = Vec::new();
    unsafe {
        EnumWindows(
            Some(cb),
            (&mut out as *mut Vec<(isize, String)>) as LPARAM,
        );
    }
    out
}

pub fn place_window_by_zone(hwnd_raw: isize, monitor_index: i32, zone: i32) -> bool {
    let monitors = list_monitors();
    if monitors.is_empty() {
        return false;
    }
    let mon = monitors
        .iter()
        .find(|m| m.index == monitor_index)
        .or_else(|| monitors.iter().find(|m| m.primary))
        .unwrap_or(&monitors[0]);
    let h = hwnd_raw as HWND;
    if unsafe { IsWindow(h) } == 0 {
        return false;
    }
    if zone == 1 {
        let mid = Area::new(
            mon.work.x + mon.work.w / 8,
            mon.work.y + mon.work.h / 8,
            (mon.work.w * 3) / 4,
            (mon.work.h * 3) / 4,
        );
        let ok = position(h, mid);
        unsafe {
            ShowWindow(h, SW_MAXIMIZE);
        }
        return ok;
    }
    let target = if zone == 0 {
        Area::new(
            mon.work.x + mon.work.w / 10,
            mon.work.y + mon.work.h / 10,
            (mon.work.w * 4) / 5,
            (mon.work.h * 4) / 5,
        )
    } else {
        crate::store::launch_zone_rect(mon.work, zone)
    };
    position(h, target)
}

/// Launch one or more apps sequentially on a background thread and place each newly created window.
pub fn spawn_launch_sequence(specs: Vec<LaunchSpec>) {
    if specs.is_empty() || cfg!(feature = "ui-test") {
        return;
    }
    std::thread::spawn(move || {
        let mut seen: std::collections::HashSet<isize> = visible_windows_snapshot()
            .into_iter()
            .map(|(h, _)| h)
            .collect();
        for (idx, spec) in specs.iter().enumerate() {
            let needs_place = spec.exact_area.is_some() || spec.monitor > 0 || spec.zone > 0;
            if crate::native::open_link(&spec.target, &spec.chrome_profile).is_err() {
                continue;
            }
            if !needs_place {
                if idx + 1 < specs.len() {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                continue;
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(5500);
            let mut found = None;
            while std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(150));
                let cur = visible_windows_snapshot();
                if !spec.exe_hint.is_empty() {
                    if let Some((h, _)) = cur
                        .iter()
                        .find(|(h, exe)| !seen.contains(h) && exe == &spec.exe_hint)
                    {
                        found = Some(*h);
                        break;
                    }
                }
                if let Some((h, _)) = cur.iter().find(|(h, _)| !seen.contains(h)) {
                    // Wait briefly only if we expected a specific exe hint; otherwise take the new window.
                    if spec.exe_hint.is_empty() {
                        found = Some(*h);
                        break;
                    }
                }
            }
            if found.is_none() {
                // Fallback: any newly appeared eligible window if exe name differed (e.g. launcher stub like Update.exe).
                if let Some((h, _)) = visible_windows_snapshot()
                    .into_iter()
                    .find(|(h, _)| !seen.contains(h))
                {
                    found = Some(h);
                }
            }
            if let Some(h) = found {
                seen.insert(h);
                std::thread::sleep(std::time::Duration::from_millis(220));
                if let Some(area) = spec.exact_area {
                    let hwnd = h as HWND;
                    if spec.maximize {
                        let mid = Area::new(
                            area.x + area.w / 8,
                            area.y + area.h / 8,
                            (area.w * 3) / 4,
                            (area.h * 3) / 4,
                        );
                        position(hwnd, mid);
                        unsafe {
                            ShowWindow(hwnd, SW_MAXIMIZE);
                        }
                    } else {
                        position(hwnd, area);
                    }
                } else {
                    place_window_by_zone(h, spec.monitor, spec.zone);
                }
            }
            for (h, _) in visible_windows_snapshot() {
                seen.insert(h);
            }
        }
    });
}
struct Engine {
    host: HWND,
    options: Options,
    hook: HWINEVENTHOOK,
    status: Status,
    pinned: Vec<HWND>,
    saved: HashMap<HWND, WINDOWPLACEMENT>,
    drag: Option<Drag>,
    overlay: Vec<HWND>,
    previous: Option<(Area, Option<usize>)>,
}
struct Drag {
    window: HWND,
    initial: WINDOWPLACEMENT,
    rect: Area,
    moved: bool,
    last_button: Instant,
    last_target: Option<Area>,
}
pub fn init(host: HWND, options: Options) {
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(paint),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: OVERLAY,
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
    ENGINE.with(|cell| {
        let mut eng = Engine {
            host,
            options,
            hook: null_mut(),
            status: Status::default(),
            pinned: Vec::new(),
            saved: HashMap::new(),
            drag: None,
            overlay: Vec::new(),
            previous: None,
        };
        eng.enable();
        *cell.borrow_mut() = Some(eng);
    });
}
fn with_engine(f: impl FnOnce(&mut Engine)) {
    ENGINE.with(|c| {
        if let Ok(mut engine) = c.try_borrow_mut()
            && let Some(e) = engine.as_mut()
        {
            f(e)
        }
    })
}
pub fn configure(opts: Options) {
    with_engine(|e| {
        if (e.options.pin, e.options.zones) != (opts.pin, opts.zones) {
            e.disable();
            if !opts.pin {
                e.clear_pins();
            }
            e.options = opts;
            e.enable();
        } else {
            e.cancel();
            e.options = opts;
        }
    })
}
pub fn status() -> Status {
    let mut result = Status::default();
    with_engine(|e| {
        e.cleanup();
        result = e.status.clone();
        result.pinned = e.pinned.len() as i32;
    });
    result
}
pub fn shutdown() {
    ENGINE.with(|c| {
        if let Some(mut e) = c.borrow_mut().take() {
            e.disable();
            e.clear_pins();
            for (&h, _) in e.saved.iter() {
                unmark(h, SNAP_MARK);
            }
            for h in e.overlay.drain(..) {
                unsafe {
                    DestroyWindow(h);
                }
            }
        }
    })
}
pub fn clear() {
    with_engine(|e| e.clear_pins())
}
pub fn pinned_list() -> Vec<PinnedWindow> {
    let mut list = Vec::new();
    with_engine(|e| {
        e.cleanup();
        for &h in &e.pinned {
            list.push(PinnedWindow {
                hwnd: (h as usize).to_string(),
                title: window_title(h),
            });
        }
    });
    list
}
pub fn unpin_one(hwnd_str: &str) -> bool {
    let Ok(raw) = hwnd_str.parse::<usize>() else {
        return false;
    };
    let mut removed = false;
    with_engine(|e| {
        e.cleanup();
        if let Some(pos) = e.pinned.iter().position(|&h| h as usize == raw) {
            let h = e.pinned[pos];
            if set_pin(h, false) {
                unmark(h, PIN_MARK);
                e.pinned.remove(pos);
                removed = true;
            }
        }
    });
    removed
}
fn window_title(h: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(h, buf.as_mut_ptr(), 256).max(0) as usize;
        let title = String::from_utf16_lossy(&buf[..len]).trim().to_string();
        if !title.is_empty() {
            return title;
        }
        let mut cls = [0u16; 96];
        let clen = GetClassNameW(h, cls.as_mut_ptr(), 96).max(0) as usize;
        let cname = String::from_utf16_lossy(&cls[..clen]).trim().to_string();
        if !cname.is_empty() {
            cname
        } else {
            "Jendela tanpa judul".into()
        }
    }
}
pub fn hotkey(id: i32) {
    if cfg!(feature = "ui-test") {
        return;
    }
    let h = unsafe { GetForegroundWindow() };
    with_engine(|e| e.key(h, id));
}
pub fn on_timer() {
    with_engine(|e| e.follow())
}
unsafe extern "system" fn movement(
    _: HWINEVENTHOOK,
    event: u32,
    h: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    with_engine(|e| match event {
        EVENT_SYSTEM_MOVESIZESTART => e.begin(h),
        EVENT_SYSTEM_MOVESIZEEND => e.finish(h),
        _ => {}
    });
}
fn key_down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}
fn tagged(h: HWND, key: *const u16) -> bool {
    unsafe { GetPropW(h, key) as usize == std::process::id() as usize }
}
fn mark(h: HWND, key: *const u16) -> bool {
    unsafe { SetPropW(h, key, std::process::id() as usize as HANDLE) != 0 }
}
fn unmark(h: HWND, key: *const u16) {
    if tagged(h, key) {
        unsafe {
            RemovePropW(h, key);
        }
    }
}
fn eligible(h: HWND) -> bool {
    unsafe {
        if h.is_null()
            || h == GetShellWindow()
            || h == GetDesktopWindow()
            || IsWindowVisible(h) == 0
            || IsIconic(h) != 0
            || GetAncestor(h, GA_ROOT) != h
            || IsHungAppWindow(h) != 0
        {
            return false;
        }
        let flags = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        if flags & (WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW) != 0 {
            return false;
        }
        let mut name = [0u16; 96];
        let len = GetClassNameW(h, name.as_mut_ptr(), 96).max(0) as usize;
        !matches!(
            String::from_utf16_lossy(&name[..len]).as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "WorkerW"
                | "Progman"
                | "Windows.UI.Core.CoreWindow"
                | "XamlExplorerHostIslandWindow"
        )
    }
}
fn is_pinned(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0 }
}
fn set_pin(h: HWND, on: bool) -> bool {
    unsafe {
        SetWindowPos(
            h,
            if on { HWND_TOPMOST } else { HWND_NOTOPMOST },
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        ) != 0
    }
}
fn placement(h: HWND) -> Option<WINDOWPLACEMENT> {
    let mut p = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    (unsafe { GetWindowPlacement(h, &mut p) } != 0).then_some(p)
}
fn frame(h: HWND) -> Option<Area> {
    let mut r = RECT::default();
    (unsafe { GetWindowRect(h, &mut r) } != 0).then(|| rect(r))
}
fn rect(r: RECT) -> Area {
    Area::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}
fn work(m: HMONITOR) -> Option<Area> {
    let mut i = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    (unsafe { GetMonitorInfoW(m, &mut i) } != 0).then(|| rect(i.rcWork))
}
fn cursor() -> Option<POINT> {
    let mut p = POINT::default();
    (unsafe { GetCursorPos(&mut p) } != 0).then_some(p)
}
fn position(h: HWND, target: Area) -> bool {
    unsafe {
        if IsZoomed(h) != 0 {
            ShowWindow(h, SW_RESTORE);
        }
        let Some(bounds) = frame(h) else { return false };
        let mut visible = RECT::default();
        // DWM excludes the invisible resizing margins from the visible frame.
        let adj = if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut visible as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) == 0
        {
            let v = rect(visible);
            Area::new(
                (v.x - bounds.x).clamp(0, 48),
                (v.y - bounds.y).clamp(0, 48),
                (bounds.w - v.w).clamp(0, 96),
                (bounds.h - v.h).clamp(0, 96),
            )
        } else {
            Area::default()
        };
        SetWindowPos(
            h,
            null_mut(),
            target.x - adj.x,
            target.y - adj.y,
            target.w + adj.w,
            target.h + adj.h,
            SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE,
        ) != 0
    }
}

impl Engine {
    fn enable(&mut self) {
        self.status = Status::default();
        unsafe {
            if self.options.pin {
                if RegisterHotKey(self.host, PIN, MOD_WIN | MOD_NOREPEAT, b'T' as u32) != 0 {
                    self.status.shortcut = "Win + T".into();
                }
            }
            if self.options.zones {
                self.status.keys = true;
                for i in 0..=4 {
                    if RegisterHotKey(
                        self.host,
                        BACK + i,
                        MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                        b'0' as u32 + i as u32,
                    ) == 0
                    {
                        self.status.keys = false
                    }
                }
                self.hook = SetWinEventHook(
                    EVENT_SYSTEM_MOVESIZESTART,
                    EVENT_SYSTEM_MOVESIZEEND,
                    null_mut(),
                    Some(movement),
                    0,
                    0,
                    WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                );
                self.status.drag = !self.hook.is_null();
            }
        }
    }
    fn disable(&mut self) {
        self.cancel();
        unsafe {
            if !self.hook.is_null() {
                UnhookWinEvent(self.hook);
                self.hook = null_mut();
            }
            for id in PIN..=FIRST + 3 {
                UnregisterHotKey(self.host, id);
            }
        }
    }
    fn cleanup(&mut self) {
        self.pinned.retain(|h| {
            if !tagged(*h, PIN_MARK) {
                return false;
            }
            if !is_pinned(*h) {
                unmark(*h, PIN_MARK);
                return false;
            }
            true
        });
        self.saved.retain(|h, _| tagged(*h, SNAP_MARK));
    }
    fn clear_pins(&mut self) {
        self.cleanup();
        self.pinned.retain(|&h| {
            if set_pin(h, false) {
                unmark(h, PIN_MARK);
                false
            } else {
                true
            }
        });
    }
    fn toggle_pin(&mut self, h: HWND) {
        self.cleanup();
        if is_pinned(h) {
            if !tagged(h, PIN_MARK) {
                notice("Jendela sudah disematkan oleh aplikasi lain.");
                return;
            }
            if set_pin(h, false) {
                unmark(h, PIN_MARK);
                self.pinned.retain(|&x| x != h);
                notice("Sematan jendela dilepas.");
                return;
            }
        } else if mark(h, PIN_MARK) {
            if set_pin(h, true) {
                self.pinned.push(h);
                notice("Jendela disematkan di atas.");
                return;
            }
            unmark(h, PIN_MARK);
        }
        notice("Windows menolak perubahan sematan.")
    }
    fn snap(&mut self, h: HWND, target: Area, start: WINDOWPLACEMENT) {
        self.cleanup();
        let new = !self.saved.contains_key(&h);
        if new && !mark(h, SNAP_MARK) {
            notice("Jendela ini tidak dapat diatur.");
            return;
        }
        if position(h, target) {
            self.saved.entry(h).or_insert(start);
        } else {
            if new {
                unmark(h, SNAP_MARK);
            }
            notice("Ukuran jendela tidak dapat diubah.")
        }
    }
    fn restore(&mut self, h: HWND) {
        self.cleanup();
        if let Some(old) = self.saved.get(&h) {
            if unsafe { SetWindowPlacement(h, old) } != 0 {
                self.saved.remove(&h);
                unmark(h, SNAP_MARK);
            } else {
                notice("Windows menolak pemulihan ukuran.")
            }
        } else {
            notice("Belum ada posisi awal untuk jendela ini.")
        }
    }
    fn key(&mut self, h: HWND, id: i32) {
        if !eligible(h) {
            notice("Pilih jendela aplikasi yang aktif terlebih dahulu.");
            return;
        }
        if id == PIN && self.options.pin {
            self.toggle_pin(h);
            return;
        }
        if !self.options.zones {
            return;
        }
        if id == BACK {
            self.restore(h);
            return;
        }
        if let Some(screen) = work(unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) })
            && let Some(start) = placement(h)
        {
            if let Some(area) = self.options.areas(screen).get((id - FIRST) as usize) {
                self.snap(h, *area, start)
            } else {
                notice("Nomor zona tidak tersedia pada pola ini.")
            }
        }
    }

    fn begin(&mut self, h: HWND) {
        // Keep smoke tests isolated from actual foreground windows.
        if cfg!(feature = "ui-test") {
            return;
        }
        self.cancel();
        if !self.options.zones || !key_down(VK_LBUTTON) || !eligible(h) {
            return;
        }
        if let (Some(initial), Some(rect)) = (placement(h), frame(h)) {
            self.drag = Some(Drag {
                window: h,
                initial,
                rect,
                moved: false,
                last_button: Instant::now(),
                last_target: None,
            });
            unsafe {
                SetTimer(self.host, DRAG_TIMER, 24, None);
            }
        }
    }
    fn modifier(&self) -> bool {
        key_down(if self.options.shift {
            VK_SHIFT
        } else {
            VK_CONTROL
        })
    }
    fn follow(&mut self) {
        let pressed = self.modifier();
        let Some(d) = self.drag.as_mut() else { return };
        if !key_down(VK_LBUTTON) {
            if d.last_button.elapsed().as_millis() > 350 {
                self.cancel()
            }
            return;
        }
        d.last_button = Instant::now();
        let Some(r) = frame(d.window) else {
            self.cancel();
            return;
        };
        if !d.moved {
            // Avoid treating an ordinary edge resize as a drag.
            if (d.rect.w - r.w).abs() > 2 || (d.rect.h - r.h).abs() > 2 {
                if d.initial.showCmd != SW_SHOWMAXIMIZED as u32 {
                    self.cancel();
                    return;
                }
            }
            if (d.rect.x - r.x).abs() + (d.rect.y - r.y).abs() >= 3 {
                d.moved = true
            }
        }
        if !pressed || !d.moved || key_down(VK_ESCAPE) {
            d.last_target = None;
            self.hide();
            return;
        }
        if let Some(p) = cursor()
            && let Some(screen) = work(unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST) })
        {
            let areas = self.options.areas(screen);
            let active = areas.iter().position(|z| z.contains(p.x, p.y));
            d.last_target = active.map(|i| areas[i]);
            self.show(screen, &areas, active);
        }
    }
    fn finish(&mut self, h: HWND) {
        let Some(d) = self.drag.take() else { return };
        self.cancel();
        if h != d.window || !d.moved || key_down(VK_ESCAPE) || !self.modifier() || !eligible(h) {
            return;
        }
        if d.last_target.is_some()
            && let Some(p) = cursor()
            && let Some(screen) = work(unsafe { MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST) })
            && let Some(target) = self
                .options
                .areas(screen)
                .into_iter()
                .find(|z| z.contains(p.x, p.y))
        {
            self.snap(h, target, d.initial);
        }
    }
    fn cancel(&mut self) {
        self.drag = None;
        unsafe {
            KillTimer(self.host, DRAG_TIMER);
        }
        self.hide()
    }
    fn hide(&mut self) {
        if self.previous.take().is_some() {
            for h in &self.overlay {
                unsafe {
                    ShowWindow(*h, SW_HIDE);
                }
            }
        }
    }
    fn show(&mut self, screen: Area, areas: &[Area], active: Option<usize>) {
        if self.previous == Some((screen, active)) {
            return;
        }
        self.previous = Some((screen, active));
        unsafe {
            while self.overlay.len() < areas.len() {
                let h = CreateWindowExW(
                    WS_EX_LAYERED
                        | WS_EX_TRANSPARENT
                        | WS_EX_NOACTIVATE
                        | WS_EX_TOOLWINDOW
                        | WS_EX_TOPMOST,
                    OVERLAY,
                    w!("Sorela • Zona"),
                    WS_POPUP,
                    0,
                    0,
                    0,
                    0,
                    null_mut(),
                    null_mut(),
                    GetModuleHandleW(null()),
                    null(),
                );
                if h.is_null() {
                    return;
                }
                self.overlay.push(h);
            }
            for (i, &h) in self.overlay.iter().enumerate() {
                let Some(a) = areas.get(i) else {
                    ShowWindow(h, SW_HIDE);
                    continue;
                };
                let focus = Some(i) == active;
                SetWindowLongPtrW(
                    h,
                    GWLP_USERDATA,
                    ((i + 1) | if focus { 16 } else { 0 }) as isize,
                );
                SetLayeredWindowAttributes(h, 0, if focus { 166 } else { 91 }, LWA_ALPHA);
                SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    a.x + 2,
                    a.y + 2,
                    (a.w - 4).max(1),
                    (a.h - 4).max(1),
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                InvalidateRect(h, null(), 0);
            }
        }
    }
}
unsafe extern "system" fn paint(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCHITTEST => HTTRANSPARENT as LRESULT,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let v = GetWindowLongPtrW(h, GWLP_USERDATA);
                let mut r = RECT::default();
                GetClientRect(h, &mut r);
                let brush = CreateSolidBrush(if v & 16 != 0 { 0x006b7911 } else { 0x00383212 });
                FillRect(dc, &r, brush);
                DeleteObject(brush);
                let edge = CreateSolidBrush(if v & 16 != 0 { 0x0061b6ff } else { 0x00d2edb4 });
                for _ in 0..4 {
                    FrameRect(dc, &r, edge);
                    InflateRect(&mut r, -1, -1);
                }
                DeleteObject(edge);
                let font = CreateFontW(
                    -((r.bottom / 5).clamp(30, 108)),
                    0,
                    0,
                    0,
                    700,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    4,
                    0,
                    w!("Segoe UI"),
                );
                let old = SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0x00ffffff);
                let number = (b'0' as isize + (v & 15)) as u16;
                DrawTextW(
                    dc,
                    &number,
                    1,
                    &mut r,
                    DT_SINGLELINE | DT_CENTER | DT_VCENTER,
                );
                SelectObject(dc, old);
                DeleteObject(font);
                EndPaint(h, &ps);
                0
            }
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // A dedicated native window created by the test. Never manipulate a user's
    // real foreground window or synthesize global keyboard / mouse input.
    #[test]
    fn native_pin_snap_and_restore() {
        unsafe {
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Sorela - Uji"),
                WS_OVERLAPPEDWINDOW,
                -15000,
                -15000,
                570,
                410,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!h.is_null());
            let disabled = Options {
                pin: false,
                zones: false,
                ..Default::default()
            };
            init(h, disabled);
            with_engine(|e| {
                assert!(!is_pinned(h));
                e.toggle_pin(h);
                assert!(is_pinned(h));
                assert_eq!(e.pinned.len(), 1);
            });
            let hwnd_str = (h as usize).to_string();
            let list = pinned_list();
            assert_eq!(list.len(), 1);
            assert!(list[0].title.contains("Sorela"));
            assert!(unpin_one(&hwnd_str));
            assert!(!is_pinned(h));
            with_engine(|e| {
                assert!(e.pinned.is_empty());
                e.toggle_pin(h);
                assert!(is_pinned(h));
                e.toggle_pin(h);
                assert!(!is_pinned(h));
                assert!(set_pin(h, true));
                e.clear_pins();
                assert!(is_pinned(h));
                assert!(set_pin(h, false));
                let start = placement(h).unwrap();
                let r = Area::new(70, 80, 640, 480);
                e.snap(h, r, start);
                assert!(e.saved.contains_key(&h));
                let f = frame(h).unwrap();
                assert!(
                    (f.x - 70).abs() <= 48 && (f.y - 80).abs() <= 48 && (f.w - 640).abs() <= 96
                );
                e.restore(h);
                assert!(!e.saved.contains_key(&h));
                let a = Area::new(-16000, -16000, 900, 600);
                let areas = Options::default().areas(a);
                e.show(a, &areas, Some(1));
                assert_eq!(e.overlay.len(), 3);
                assert_eq!(GetWindowLongPtrW(e.overlay[1], GWLP_USERDATA), 18);
                assert!(e.overlay.iter().all(|&o| IsWindowVisible(o) != 0));
                e.cancel();
                assert!(e.overlay.iter().all(|&o| IsWindowVisible(o) == 0));
                e.toggle_pin(h);
            });
            shutdown();
            assert!(!is_pinned(h));
            DestroyWindow(h);
        }
    }
    #[test]
    fn list_monitors_safe() {
        let mons = list_monitors();
        assert!(!mons.is_empty());
        assert_eq!(mons[0].index, 1);
        assert!(mons[0].work.w > 0 && mons[0].work.h > 0);
    }
}
