// Win32 floating top-center capsule overlay helper for Sorela Island.
use crate::layout::Area;

pub fn ease_out_cubic(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    1.0 - (1.0 - x).powi(3)
}

pub fn lerp_size(from: (f32, f32), to: (f32, f32), t: f32) -> (f32, f32) {
    let e = ease_out_cubic(t);
    (from.0 + (to.0 - from.0) * e, from.1 + (to.1 - from.1) * e)
}

pub fn compute_island_rect(
    work: Area,
    logical_w: f32,
    logical_h: f32,
    dpi_scale: f32,
    top_offset_logical: i32,
) -> (i32, i32, i32, i32) {
    let scale = dpi_scale.clamp(0.75, 4.0);
    let w = (logical_w * scale).round().max(80.0) as i32;
    let h = (logical_h * scale).round().max(4.0) as i32;
    let off = (top_offset_logical.clamp(0, 48) as f32 * scale).round() as i32;
    let x = work.x + (work.w - w) / 2;
    let y = work.y + off;
    (x, y, w, h)
}

/// Expanded Island panel logical size (`Mode 2`).
pub const EXPANDED_W: f32 = 468.0;
pub const EXPANDED_H: f32 = 292.0;

/// Always returns full 28px AppBar logical height (thin 6px mode removed).
pub fn bar_height_for_mode(_bar_mode: i32) -> f32 {
    28.0
}

/// Resolved content for the right wing contextual slot when media is not active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RightSlotState {
    /// 0=idle date, 1=reminder, 2=audio router, 3=ambient, 4=pinned windows
    pub kind: i32,
    pub text: String,
}

pub fn format_id_short_date(weekday_mon0: u32, day: u32, month1: u32) -> String {
    let wd = ["Sen", "Sel", "Rab", "Kam", "Jum", "Sab", "Min"]
        .get(weekday_mon0 as usize)
        .copied()
        .unwrap_or("");
    let mo = [
        "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
    ]
    .get(month1.saturating_sub(1) as usize)
    .copied()
    .unwrap_or("");
    format!("{wd}, {day} {mo}")
}

pub fn format_id_short_date_year(weekday_mon0: u32, day: u32, month1: u32, year: i32) -> String {
    format!("{} {year}", format_id_short_date(weekday_mon0, day, month1))
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_right_slot(
    reminder_text: Option<&str>,
    audio_enabled: bool,
    audio_active_outputs: i32,
    audio_all_muted: bool,
    audio_main_vol: i32,
    ambient_mode: i32,
    pinned_count: usize,
    date_label: &str,
) -> RightSlotState {
    if let Some(rem) = reminder_text.map(str::trim).filter(|s| !s.is_empty()) {
        return RightSlotState {
            kind: 1,
            text: rem.to_string(),
        };
    }
    if audio_enabled && audio_active_outputs > 0 {
        let text = if audio_all_muted {
            "Audio bisu".to_string()
        } else {
            format!(
                "{audio_active_outputs} output · {}%",
                audio_main_vol.clamp(0, 100)
            )
        };
        return RightSlotState { kind: 2, text };
    }
    let ambient_name = match ambient_mode {
        1 => Some("Hujan"),
        2 => Some("Brown"),
        3 => Some("Angin"),
        _ => None,
    };
    if let Some(name) = ambient_name {
        return RightSlotState {
            kind: 3,
            text: name.to_string(),
        };
    }
    if pinned_count > 0 {
        return RightSlotState {
            kind: 4,
            text: format!("{pinned_count} pin"),
        };
    }
    RightSlotState {
        kind: 0,
        text: date_label.to_string(),
    }
}

/// Notification Center drawer logical size (`Mode 3`).
pub const NOTIF_CENTER_W: f32 = 460.0;
pub const NOTIF_CENTER_H: f32 = 384.0;
pub const NOTIF_GAP: f32 = 6.0;

// Keep these dimensions in sync with the fixed bar lanes in ui/island.slint.
pub fn island_telemetry_width(edge_w: f32) -> f32 {
    if edge_w >= 1500.0 { 468.0 } else if edge_w >= 1200.0 { 444.0 } else if edge_w >= 1000.0 { 370.0 } else { 300.0 }
}

pub fn notif_zone_x(edge_w: f32) -> f32 {
    // Padding, timer, divider, telemetry, assistant button and notification divider.
    199.0 + island_telemetry_width(edge_w)
}

pub fn notif_layout(edge_w: f32, context_visible: bool) -> (usize, f32) {
    // Keep these dimensions in sync with the Island layout in Slint.
    let player = if !context_visible { 0.0 } else if edge_w >= 1440.0 { 196.0 } else if edge_w >= 1200.0 { 150.0 } else { 100.0 };
    let date = if edge_w >= 1600.0 { 180.0 } else if edge_w >= 1440.0 { 176.0 } else { 172.0 };
    let room = (edge_w - notif_zone_x(edge_w) - player - date - 36.0).max(0.0);
    let count = if !context_visible && room >= 312.0 { 3 }
        else if room >= 206.0 { 2 }
        else if room >= 100.0 { 1 } else { 0 };
    let width = if count == 0 { 0.0 } else {
        ((room - NOTIF_GAP * (count - 1) as f32) / count as f32).min(240.0)
    };
    (count, width)
}

pub fn notif_slot_bounds(edge_w: f32, slot: usize, context_visible: bool) -> (f32, f32) {
    let (_, w) = notif_layout(edge_w, context_visible);
    (notif_zone_x(edge_w) + slot as f32 * (w + NOTIF_GAP), w)
}

pub fn notif_center_x(edge_w: f32) -> f32 {
    (edge_w - NOTIF_CENTER_W - 8.0).max(8.0)
}

pub fn notif_hover_width(edge_w: f32) -> f32 {
    if edge_w >= 1440.0 { 344.0 } else { 320.0 }
}

pub fn compute_notif_hover_rect(edge_w: f32, slot: usize, pop_w: f32, context_visible: bool) -> (f32, f32) {
    let (slot_x, _) = notif_slot_bounds(edge_w, slot, context_visible);
    let max_x = (edge_w - pop_w - 8.0).max(8.0);
    (slot_x.clamp(8.0, max_x), pop_w)
}

/// Estimate logical hover popover height `(height, scrollable)` from message lines.
pub fn estimate_preview_height(body: &str, pop_w: f32) -> (f32, bool) {
    // Account for proportional word-wrap slack so the last line never clips.
    let chars_per_line = ((pop_w - 32.0) / 6.3).floor().max(22.0) as usize;
    let mut lines = 0usize;
    for raw in body.split('\n') {
        let len = raw.chars().count();
        if len == 0 {
            lines += 1;
        } else {
            lines += len.div_ceil(chars_per_line);
        }
    }
    let lines = lines.max(1);
    // Actual layout chrome in ui/island.slint is 75px (16 pad + 22 hdr + 1 div + 18 ftr + 18 gaps).
    let chrome = 82.0;
    let raw_h = chrome + (lines as f32) * 17.5;
    let max_h = 240.0;
    let min_h = 104.0;
    (raw_h.clamp(min_h, max_h), raw_h > max_h)
}

/// Keep the top AppBar strip full-monitor-width solid black while the dropdown notch drops below it.
pub fn compute_notch_geometry_at(
    full: Area,
    pill_logical_w: f32,
    logical_h: f32,
    bar_h_logical: f32,
    dpi_scale: f32,
    top_offset_logical: i32,
    pill_logical_x: Option<f32>,
) -> (i32, i32, i32, i32, i32, i32, i32) {
    let scale = dpi_scale.clamp(0.75, 4.0);
    let win_w = full.w.max(80);
    let win_h = (logical_h * scale).round().max(4.0) as i32;
    let off = (top_offset_logical.clamp(0, 48) as f32 * scale).round() as i32;
    let bar_h = (bar_h_logical * scale).round().max(0.0) as i32;
    let pill_w = (pill_logical_w * scale).round().max(80.0).min(win_w as f32) as i32;
    let pill_x_rel = match pill_logical_x {
        Some(px) => (px * scale)
            .round()
            .clamp(0.0, (win_w - pill_w).max(0) as f32) as i32,
        None => (win_w - pill_w) / 2,
    };
    (
        full.x,
        full.y + off,
        win_w,
        win_h,
        pill_x_rel,
        pill_w,
        bar_h,
    )
}

/// Keep the top AppBar strip (`6px` or `28px`) full-monitor-width solid black while the centered notch drops below it.
pub fn compute_notch_geometry(
    full: Area,
    pill_logical_w: f32,
    logical_h: f32,
    bar_h_logical: f32,
    dpi_scale: f32,
    top_offset_logical: i32,
) -> (i32, i32, i32, i32, i32, i32, i32) {
    compute_notch_geometry_at(
        full,
        pill_logical_w,
        logical_h,
        bar_h_logical,
        dpi_scale,
        top_offset_logical,
        None,
    )
}

pub fn is_rect_fullscreen(fg: Area, full_monitor: Area) -> bool {
    if fg.w <= 0 || fg.h <= 0 || full_monitor.w <= 0 || full_monitor.h <= 0 {
        return false;
    }
    fg.x <= full_monitor.x
        && fg.y <= full_monitor.y
        && fg.x + fg.w >= full_monitor.x + full_monitor.w
        && fg.y + fg.h >= full_monitor.y + full_monitor.h
}

/// Distinguish true borderless/F11 fullscreen from normal maximized windows (e.g. Chrome/VS Code
/// when Windows taskbar auto-hide is enabled).
pub fn is_true_fullscreen(
    fg: Area,
    full_monitor: Area,
    same_monitor: bool,
    has_caption: bool,
    is_maximized: bool,
) -> bool {
    if !same_monitor || (is_maximized && has_caption) {
        return false;
    }
    is_rect_fullscreen(fg, full_monitor)
}

/// Trigger zone for the full-width 6px edge bar: matches compact 272px center cluster + padding.
pub fn is_cursor_in_center_edge(work: Area, px: i32, py: i32, dpi_scale: f32) -> bool {
    if work.w <= 0 || work.h <= 0 {
        return false;
    }
    let scale = dpi_scale.clamp(0.75, 4.0);
    let trigger_h = (8.0 * scale).round().max(8.0) as i32;
    let half = (150.0 * scale).round() as i32;
    let cx = work.x + work.w / 2;
    py >= work.y
        && py <= work.y + trigger_h
        && px >= (cx - half).max(work.x)
        && px <= (cx + half).min(work.x + work.w)
}

#[cfg(feature = "ui-test")]
pub fn monitor_logical_height(_monitor_index: i32) -> f32 { 720.0 }
#[cfg(feature = "ui-test")]
pub fn restore_foreground(_hwnd: usize) {}
#[cfg(feature = "ui-test")]
static TEST_MONITOR_WIDTH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1280);
#[cfg(feature = "ui-test")]
pub fn set_test_monitor_width(width: u32) {
    TEST_MONITOR_WIDTH.store(width, std::sync::atomic::Ordering::Relaxed);
}
#[cfg(feature = "ui-test")]
pub fn monitor_logical_width(_monitor_index: i32) -> f32 {
    TEST_MONITOR_WIDTH.load(std::sync::atomic::Ordering::Relaxed) as f32
}

#[cfg(feature = "ui-test")]
pub fn initial_island_pos(
    _monitor_index: i32,
    _logical_w: f32,
    _logical_h: f32,
    _bar_h_logical: f32,
    _top_offset: i32,
) -> Option<(i32, i32)> {
    None
}

#[cfg(feature = "ui-test")]
pub fn sync_island_window(
    _monitor_index: i32,
    _logical_w: f32,
    _logical_h: f32,
    _bar_h_logical: f32,
    _top_offset: i32,
    _visible: bool,
    _allow_focus: bool,
    _alert_active: bool,
    _pill_logical_x: Option<f32>,
) -> bool {
    true
}

#[cfg(feature = "ui-test")]
pub fn verify_island_window(
    _monitor_index: i32,
    _logical_w: f32,
    _logical_h: f32,
    _bar_h_logical: f32,
    _top_offset: i32,
    _allow_focus: bool,
    _alert_active: bool,
    _pill_logical_x: Option<f32>,
) -> bool {
    false
}

#[cfg(feature = "ui-test")]
pub fn is_cursor_in_logical_rect(_monitor_index: i32, _x: f32, _y: f32, _w: f32, _h: f32) -> bool {
    false
}

#[cfg(feature = "ui-test")]
pub fn focus_island_window() {}

#[cfg(feature = "ui-test")]
pub fn is_monitor_fullscreen(_monitor_index: i32) -> bool {
    false
}

/// Short hover dwell before dropping the 6px hairline into the 28px readout strip.
#[cfg(test)]
pub fn should_enter_hover(inside: bool, mode: i32, hover_ms: u128) -> bool {
    inside && mode == 0 && hover_ms >= 80
}

/// Decide whether an open Peek/Expanded notch should smoothly collapse back to Mini.
pub fn should_collapse_island(
    mode: i32,
    alert_active: bool,
    inside: bool,
    clicked_outside: bool,
    fg_changed: bool,
    animating: bool,
    leave_ms: u128,
) -> bool {
    if alert_active || mode == 0 {
        return false;
    }
    if mode == 2 && (clicked_outside || fg_changed) {
        return true;
    }
    if animating || inside {
        return false;
    }
    let delay = if mode == 2 { 550 } else { 420 };
    leave_ms >= delay
}

#[cfg(feature = "ui-test")]
pub fn sync_appbar(_monitor_index: i32, _enabled: bool, _bar_h_logical: f32) {}

#[cfg(feature = "ui-test")]
pub fn remove_appbar() {}

#[cfg(feature = "ui-test")]
pub fn reset_appbar_cache() {}

#[cfg(feature = "ui-test")]
pub fn is_cursor_inside_island(
    _monitor_index: i32,
    _mode: i32,
    _alert_active: bool,
    _bar_h_logical: f32,
) -> bool {
    false
}

#[cfg(feature = "ui-test")]
pub fn is_mouse_button_down() -> bool {
    false
}

#[cfg(feature = "ui-test")]
pub fn foreground_hwnd() -> usize {
    0
}

#[cfg(feature = "ui-test")]
pub fn is_island_foreground() -> bool {
    false
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::{
        compute_island_rect, compute_notch_geometry, compute_notch_geometry_at, is_true_fullscreen,
    };
    use crate::layout::Area;
    use std::{
        mem::{size_of, transmute},
        ptr::{null, null_mut},
        sync::atomic::{AtomicUsize, Ordering},
    };
    use windows_sys::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
            Graphics::{
                Dwm::{
                    DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
                    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
                },
                Gdi::{
                    CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject,
                    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST,
                    MONITORINFO, MonitorFromWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME,
                    RDW_INVALIDATE, RDW_UPDATENOW, RGN_OR, RedrawWindow, SetWindowRgn,
                },
            },
            UI::{
                HiDpi::{GetDpiForSystem, GetDpiForWindow},
                Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
                WindowsAndMessaging::{
                    CallWindowProcW, EnumWindows, FindWindowW, GWL_EXSTYLE, GWL_STYLE,
                    GWLP_WNDPROC, GetClassNameW, GetCursorPos, GetForegroundWindow,
                    GetWindowLongPtrW, GetWindowLongW, GetWindowRect, GetWindowTextW,
                    GetWindowThreadProcessId, HWND_TOPMOST, IsWindow, MONITORINFOF_PRIMARY,
                    SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
                    SWP_NOSIZE, SetForegroundWindow, SetWindowLongPtrW, SetWindowLongW,
                    SetWindowPos, ShowWindow, WM_NCACTIVATE, WM_NCPAINT, WNDPROC, WS_BORDER,
                    WS_CAPTION, WS_DLGFRAME, WS_EX_APPWINDOW, WS_EX_CLIENTEDGE,
                    WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                    WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_MAXIMIZE, WS_MAXIMIZEBOX,
                    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
                },
            },
        },
        core::w,
    };

    static SUBCLASSED_HWND: AtomicUsize = AtomicUsize::new(0);
    static ORIG_WNDPROC: AtomicUsize = AtomicUsize::new(0);
    static CACHED_ISLAND_HWND: AtomicUsize = AtomicUsize::new(0);
    static DWM_INIT_HWND: AtomicUsize = AtomicUsize::new(0);
    static APPBAR_HWND: AtomicUsize = AtomicUsize::new(0);
    static APPBAR_HEIGHT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    static APPBAR_RECT: std::sync::Mutex<(i32, i32, i32, i32)> =
        std::sync::Mutex::new((0, 0, 0, 0));
    static MON_CACHE: std::sync::Mutex<
        Option<(std::time::Instant, Vec<(usize, Area, Area, bool)>)>,
    > = std::sync::Mutex::new(None);
    static LAST_RGN_SIG: std::sync::Mutex<(usize, i32, i32, i32, i32, i32, i32)> =
        std::sync::Mutex::new((0, 0, 0, 0, 0, 0, 0));

    const ABM_NEW: u32 = 0;
    const ABM_REMOVE: u32 = 1;
    const ABM_QUERYPOS: u32 = 2;
    const ABM_SETPOS: u32 = 3;
    const ABE_TOP: u32 = 1;

    #[repr(C)]
    struct AppBarData {
        cb_size: u32,
        hwnd: HWND,
        u_callback_message: u32,
        u_edge: u32,
        rc: RECT,
        lparam: LPARAM,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHAppBarMessage(msg: u32, data: *mut AppBarData) -> usize;
    }

    /// Reserve a top strip (`6px` or `28px`) on Monitor 1 via Win32 AppBar so maximized apps sit below it.
    pub fn sync_appbar(monitor_index: i32, enabled: bool, bar_h_logical: f32) {
        if !enabled {
            remove_appbar();
            return;
        }
        let hwnd = island_hwnd();
        if hwnd.is_null() {
            return;
        }
        let Some((_, _, full)) = monitor_info(monitor_index) else {
            return;
        };
        let dpi = unsafe { GetDpiForWindow(hwnd).max(96) as f32 };
        let scale = (dpi / 96.0).clamp(0.75, 4.0);
        let bar_h = (bar_h_logical * scale).round().max(0.0) as i32;
        let rect_sig = (full.x, full.y, full.w, bar_h);
        let cur_hwnd = hwnd as usize;
        let same_rect = APPBAR_RECT.lock().is_ok_and(|g| *g == rect_sig);
        if APPBAR_HWND.load(Ordering::Acquire) == cur_hwnd
            && APPBAR_HEIGHT.load(Ordering::Acquire) == bar_h
            && same_rect
        {
            return;
        }
        if APPBAR_HWND.load(Ordering::Acquire) != 0
            && APPBAR_HWND.load(Ordering::Acquire) != cur_hwnd
        {
            remove_appbar();
        }
        let mut abd = AppBarData {
            cb_size: size_of::<AppBarData>() as u32,
            hwnd,
            u_callback_message: 0x8000 + 21,
            u_edge: ABE_TOP,
            rc: RECT {
                left: full.x,
                top: full.y,
                right: full.x + full.w,
                bottom: full.y + bar_h,
            },
            lparam: 0,
        };
        unsafe {
            if APPBAR_HWND.load(Ordering::Acquire) != cur_hwnd {
                if SHAppBarMessage(ABM_NEW, &mut abd) == 0 {
                    return;
                }
                APPBAR_HWND.store(cur_hwnd, Ordering::Release);
            }
            abd.rc = RECT {
                left: full.x,
                top: full.y,
                right: full.x + full.w,
                bottom: full.y + bar_h,
            };
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.top = full.y;
            abd.rc.bottom = full.y + bar_h;
            SHAppBarMessage(ABM_SETPOS, &mut abd);
        }
        if let Ok(mut g) = APPBAR_RECT.lock() {
            *g = rect_sig;
        }
        APPBAR_HEIGHT.store(bar_h, Ordering::Release);
    }

    pub fn reset_appbar_cache() {
        APPBAR_HWND.store(0, Ordering::Release);
        APPBAR_HEIGHT.store(0, Ordering::Release);
        DWM_INIT_HWND.store(0, Ordering::Release);
        CACHED_ISLAND_HWND.store(0, Ordering::Release);
        if let Ok(mut g) = APPBAR_RECT.lock() {
            *g = (0, 0, 0, 0);
        }
        if let Ok(mut m) = MON_CACHE.lock() {
            *m = None;
        }
    }

    pub fn remove_appbar() {
        let raw = APPBAR_HWND.swap(0, Ordering::AcqRel);
        APPBAR_HEIGHT.store(0, Ordering::Release);
        if let Ok(mut g) = APPBAR_RECT.lock() {
            *g = (0, 0, 0, 0);
        }
        if raw != 0 {
            let mut abd = AppBarData {
                cb_size: size_of::<AppBarData>() as u32,
                hwnd: raw as HWND,
                u_callback_message: 0,
                u_edge: ABE_TOP,
                rc: RECT::default(),
                lparam: 0,
            };
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
        }
    }

    unsafe extern "system" fn island_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // Never allow Windows to paint a classic non-client caption bar over the frameless notch.
        if msg == WM_NCPAINT {
            return 0;
        }
        if msg == WM_NCACTIVATE {
            return 1;
        }
        let orig = ORIG_WNDPROC.load(Ordering::Acquire);
        if orig != 0 {
            let proc: WNDPROC = Some(unsafe {
                transmute::<usize, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>(
                    orig,
                )
            });
            unsafe { CallWindowProcW(proc, hwnd, msg, wparam, lparam) }
        } else {
            0
        }
    }

    fn ensure_subclass(hwnd: HWND) {
        let raw = hwnd as usize;
        if raw == 0 || SUBCLASSED_HWND.load(Ordering::Acquire) == raw {
            return;
        }
        unsafe {
            let prev = GetWindowLongPtrW(hwnd, GWLP_WNDPROC) as usize;
            let ours = island_wndproc as *const () as usize;
            if prev != 0 && prev != ours {
                ORIG_WNDPROC.store(prev, Ordering::Release);
                SetWindowLongPtrW(hwnd, GWLP_WNDPROC, ours as isize);
                SUBCLASSED_HWND.store(raw, Ordering::Release);
            }
        }
    }

    fn rect_to_area(r: RECT) -> Area {
        Area::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    fn island_hwnd() -> HWND {
        unsafe {
            let cached = CACHED_ISLAND_HWND.load(Ordering::Acquire) as HWND;
            if !cached.is_null() && IsWindow(cached) != 0 {
                return cached;
            }
            let hwnd = FindWindowW(null(), w!("Sorela Island"));
            let mut pid = 0u32;
            if !hwnd.is_null()
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == std::process::id()
            {
                CACHED_ISLAND_HWND.store(hwnd as usize, Ordering::Release);
                return hwnd;
            }
            // Fallback scan in case FindWindowW missed the window right after winit::show().
            unsafe extern "system" fn cb(h: HWND, data: LPARAM) -> i32 {
                unsafe {
                    let mut pid = 0u32;
                    GetWindowThreadProcessId(h, &mut pid);
                    if pid != std::process::id() {
                        return 1;
                    }
                    let mut buf = [0u16; 64];
                    let len = GetWindowTextW(h, buf.as_mut_ptr(), 64).max(0) as usize;
                    let title = String::from_utf16_lossy(&buf[..len]);
                    if title == "Sorela Island" {
                        *(data as *mut HWND) = h;
                        return 0;
                    }
                }
                1
            }
            let mut found: HWND = null_mut();
            EnumWindows(Some(cb), (&mut found as *mut HWND) as LPARAM);
            if !found.is_null() {
                CACHED_ISLAND_HWND.store(found as usize, Ordering::Release);
            }
            found
        }
    }

    fn monitor_info(monitor_index: i32) -> Option<(HMONITOR, Area, Area)> {
        if let Ok(g) = MON_CACHE.lock()
            && let Some((ts, ref list)) = *g
            && ts.elapsed() < std::time::Duration::from_secs(5)
            && !list.is_empty()
        {
            let picked = if monitor_index > 0 {
                list.get((monitor_index - 1) as usize)
                    .or_else(|| list.first())
            } else {
                list.first()
            }?;
            return Some((picked.0 as HMONITOR, picked.1, picked.2));
        }
        unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
            unsafe {
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(m, &mut info) != 0 {
                    let list = &mut *(data as *mut Vec<(usize, Area, Area, bool)>);
                    list.push((
                        m as usize,
                        rect_to_area(info.rcWork),
                        rect_to_area(info.rcMonitor),
                        info.dwFlags & MONITORINFOF_PRIMARY != 0,
                    ));
                }
            }
            1
        }
        let mut raw: Vec<(usize, Area, Area, bool)> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(cb),
                (&mut raw as *mut Vec<(usize, Area, Area, bool)>) as LPARAM,
            );
        }
        if raw.is_empty() {
            return None;
        }
        raw.sort_by(|a, b| {
            b.3.cmp(&a.3)
                .then_with(|| (a.1.x, a.1.y).cmp(&(b.1.x, b.1.y)))
        });
        let picked = if monitor_index > 0 {
            raw.get((monitor_index - 1) as usize)
                .or_else(|| raw.first())
        } else {
            raw.first()
        }
        .copied();
        if let Ok(mut g) = MON_CACHE.lock() {
            *g = Some((std::time::Instant::now(), raw));
        }
        picked.map(|p| (p.0 as HMONITOR, p.1, p.2))
    }

    pub fn is_monitor_fullscreen(monitor_index: i32) -> bool {
        let Some((island_mon, _, full)) = monitor_info(monitor_index) else {
            return false;
        };
        unsafe {
            let fg = GetForegroundWindow();
            if fg.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, &mut pid);
            if pid == std::process::id() {
                return false;
            }
            let mut cls = [0u16; 64];
            let len = GetClassNameW(fg, cls.as_mut_ptr(), 64).max(0) as usize;
            let cname = String::from_utf16_lossy(&cls[..len]);
            if matches!(
                cname.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
            let fg_mon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
            let same_mon = fg_mon == island_mon;
            let fg_style = GetWindowLongW(fg, GWL_STYLE) as u32;
            let has_caption = fg_style & WS_CAPTION != 0;
            let is_max = fg_style & WS_MAXIMIZE != 0;
            let mut r = RECT::default();
            if GetWindowRect(fg, &mut r) == 0 {
                return false;
            }
            is_true_fullscreen(rect_to_area(r), full, same_mon, has_caption, is_max)
        }
    }

    pub fn monitor_logical_height(monitor_index: i32) -> f32 {
        let Some((_, work, full)) = monitor_info(monitor_index) else { return 540.0; };
        let hwnd = island_hwnd();
        let dpi = unsafe { if hwnd.is_null() { GetDpiForSystem() } else { GetDpiForWindow(hwnd) } };
        let scale = dpi.max(96) as f32 / 96.0;
        ((work.y + work.h - full.y) as f32 / scale - 8.0).max(28.0)
    }

    pub fn restore_foreground(hwnd: usize) {
        let hwnd = hwnd as HWND;
        if !hwnd.is_null() && hwnd != island_hwnd() {
            unsafe { SetForegroundWindow(hwnd); }
        }
    }

    pub fn monitor_logical_width(monitor_index: i32) -> f32 {
        let Some((_, _, full)) = monitor_info(monitor_index) else {
            return 1280.0;
        };
        let hwnd = island_hwnd();
        let dpi = if !hwnd.is_null() {
            unsafe { GetDpiForWindow(hwnd) }
        } else {
            unsafe { GetDpiForSystem() }
        };
        let scale = (dpi.max(96) as f32 / 96.0).clamp(0.75, 4.0);
        (full.w as f32 / scale).max(640.0)
    }

    pub fn is_cursor_inside_island(
        monitor_index: i32,
        mode: i32,
        alert_active: bool,
        bar_h_logical: f32,
    ) -> bool {
        let hwnd = island_hwnd();
        unsafe {
            let mut p = POINT::default();
            if GetCursorPos(&mut p) == 0 {
                return false;
            }
            if mode == 0 && !alert_active {
                let Some((_, _, full)) = monitor_info(monitor_index) else {
                    return false;
                };
                let dpi = if !hwnd.is_null() {
                    GetDpiForWindow(hwnd)
                } else {
                    GetDpiForSystem()
                };
                let scale = (dpi.max(96) as f32 / 96.0).clamp(0.75, 4.0);
                if bar_h_logical > 10.0 {
                    let bh = (bar_h_logical * scale).round() as i32;
                    return p.x >= full.x
                        && p.x <= full.x + full.w
                        && p.y >= full.y
                        && p.y <= full.y + bh;
                }
                return super::is_cursor_in_center_edge(full, p.x, p.y, scale);
            }
            if hwnd.is_null() {
                return false;
            }
            // Window spans full monitor width to keep the 6px top bar black, so hit-test ONLY the centered pill.
            let Some((_, _, full)) = monitor_info(monitor_index) else {
                return false;
            };
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let scale = (dpi / 96.0).clamp(0.75, 4.0);
            let (pw, ph) = match mode {
                2 => (super::EXPANDED_W, super::EXPANDED_H),
                1 if alert_active => (416.0, 44.0),
                1 => (468.0, 28.0),
                _ => (276.0, 28.0),
            };
            let (rx, ry, rw, rh) = compute_island_rect(full, pw, ph, scale, 0);
            p.x >= rx - 4 && p.x <= rx + rw + 4 && p.y >= ry - 4 && p.y <= ry + rh + 4
        }
    }

    pub fn is_cursor_in_logical_rect(monitor_index: i32, x: f32, y: f32, w: f32, h: f32) -> bool {
        let Some((_, _, full)) = monitor_info(monitor_index) else {
            return false;
        };
        let hwnd = island_hwnd();
        unsafe {
            let mut p = POINT::default();
            if GetCursorPos(&mut p) == 0 {
                return false;
            }
            let dpi = if !hwnd.is_null() {
                GetDpiForWindow(hwnd)
            } else {
                GetDpiForSystem()
            };
            let scale = (dpi.max(96) as f32 / 96.0).clamp(0.75, 4.0);
            let rx = full.x + (x * scale).round() as i32;
            let ry = full.y + (y * scale).round() as i32;
            let rw = (w * scale).round().max(0.0) as i32;
            let rh = (h * scale).round().max(0.0) as i32;
            p.x >= rx && p.x <= rx + rw && p.y >= ry && p.y <= ry + rh
        }
    }

    pub fn is_mouse_button_down() -> bool {
        unsafe {
            GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0
        }
    }

    pub fn foreground_hwnd() -> usize {
        unsafe { GetForegroundWindow() as usize }
    }

    pub fn is_island_foreground() -> bool {
        let h = island_hwnd();
        !h.is_null() && foreground_hwnd() == h as usize
    }

    const STRIP_STYLE: u32 = WS_CAPTION
        | WS_THICKFRAME
        | WS_MINIMIZEBOX
        | WS_MAXIMIZEBOX
        | WS_SYSMENU
        | WS_BORDER
        | WS_DLGFRAME;
    const STRIP_EXSTYLE: u32 =
        WS_EX_APPWINDOW | WS_EX_WINDOWEDGE | WS_EX_DLGMODALFRAME | WS_EX_CLIENTEDGE;

    pub(super) fn sanitize_island_styles(
        style: u32,
        ex_style: u32,
        allow_focus: bool,
        click_through: bool,
    ) -> (u32, u32) {
        // Strip caption/frame chrome; make the 6px edge bar click-through so tabs & close buttons work.
        let clean_style = (style & !STRIP_STYLE) | WS_POPUP;
        let mut clean_ex = (ex_style & !STRIP_EXSTYLE) | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if allow_focus {
            clean_ex &= !WS_EX_NOACTIVATE;
        } else {
            clean_ex |= WS_EX_NOACTIVATE;
        }
        if click_through {
            clean_ex |= WS_EX_TRANSPARENT;
        } else {
            clean_ex &= !WS_EX_TRANSPARENT;
        }
        (clean_style, clean_ex)
    }

    fn ensure_island_styles(hwnd: HWND, allow_focus: bool, click_through: bool) -> bool {
        unsafe {
            let cur_style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let cur_ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let (new_style, new_ex) =
                sanitize_island_styles(cur_style, cur_ex, allow_focus, click_through);
            let mut changed = false;
            if cur_style != new_style {
                SetWindowLongW(hwnd, GWL_STYLE, new_style as i32);
                changed = true;
            }
            if cur_ex != new_ex {
                SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex as i32);
                changed = true;
            }
            changed
        }
    }

    fn apply_dwm_frame(hwnd: HWND, _alert_active: bool, _logical_h: f32) {
        let raw = hwnd as usize;
        if DWM_INIT_HWND.swap(raw, Ordering::AcqRel) == raw {
            return;
        }
        unsafe {
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&dark as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            // Always keep square DWM frame + no outer border; SetWindowRgn shapes the centered notch.
            let corner: i32 = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corner as *const i32).cast(),
                size_of::<i32>() as u32,
            );
            let border: u32 = 0xFFFF_FFFE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR as u32,
                (&border as *const u32).cast(),
                size_of::<u32>() as u32,
            );
        }
    }

    /// Clip the full-width Island window to a T-shape: full-width 6px black bar + centered rounded notch.
    /// Everything outside the notch below `bar_h` passes clicks and hovers straight through to apps below.
    fn apply_notch_region(
        hwnd: HWND,
        win_w: i32,
        win_h: i32,
        bar_h: i32,
        pill_x_rel: i32,
        pill_w: i32,
        rad: i32,
        force: bool,
    ) {
        let is_notch = win_h > bar_h + 2;
        let sig = if is_notch {
            (hwnd as usize, win_w, win_h, bar_h, pill_x_rel, pill_w, rad)
        } else {
            (hwnd as usize, win_w, bar_h, 0, 0, 0, 0)
        };
        if let Ok(mut last) = LAST_RGN_SIG.lock() {
            if !force && *last == sig {
                return;
            }
            *last = sig;
        }
        unsafe {
            if !is_notch {
                SetWindowRgn(hwnd, null_mut(), 1);
                return;
            }
            let r_top = CreateRectRgn(0, 0, win_w, bar_h);
            // Start pill above y=0 so its top corners fuse square into the 6px black strip.
            let r_pill = CreateRoundRectRgn(
                pill_x_rel,
                -rad,
                pill_x_rel + pill_w,
                win_h,
                rad * 2,
                rad * 2,
            );
            let r_out = CreateRectRgn(0, 0, 0, 0);
            CombineRgn(r_out, r_top, r_pill, RGN_OR);
            DeleteObject(r_top as _);
            DeleteObject(r_pill as _);
            // OS takes ownership of r_out on success; only delete on failure.
            if SetWindowRgn(hwnd, r_out, 1) == 0 {
                DeleteObject(r_out as _);
            }
        }
    }

    pub fn initial_island_pos(
        monitor_index: i32,
        logical_w: f32,
        logical_h: f32,
        bar_h_logical: f32,
        top_offset: i32,
    ) -> Option<(i32, i32)> {
        let (_, _, full) = monitor_info(monitor_index)?;
        let scale = unsafe { GetDpiForSystem().max(96) as f32 / 96.0 };
        let (x, y, _, _, _, _, _) =
            compute_notch_geometry(full, logical_w, logical_h, bar_h_logical, scale, top_offset);
        Some((x, y))
    }

    fn force_full_redraw(hwnd: HWND) {
        unsafe {
            RedrawWindow(
                hwnd,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
            );
        }
    }

    pub fn verify_island_window(
        monitor_index: i32,
        logical_w: f32,
        logical_h: f32,
        bar_h_logical: f32,
        top_offset: i32,
        allow_focus: bool,
        alert_active: bool,
        pill_logical_x: Option<f32>,
    ) -> bool {
        let hwnd = island_hwnd();
        if hwnd.is_null() {
            return false;
        }
        unsafe {
            ensure_subclass(hwnd);
            let click_through = bar_h_logical <= 10.0 && logical_h <= 10.0 && !alert_active;
            let style_changed = ensure_island_styles(hwnd, allow_focus, click_through);
            let Some((_, _, full)) = monitor_info(monitor_index) else {
                return false;
            };
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let (x, y, w, h, pill_x_rel, pill_w, bar_h) = compute_notch_geometry_at(
                full,
                logical_w,
                logical_h,
                bar_h_logical,
                scale,
                top_offset,
                pill_logical_x,
            );
            let rad_logical = if alert_active {
                if logical_h <= 38.0 { 18.0 } else { 14.0 }
            } else {
                10.0
            };
            let rad = (rad_logical * scale).round().max(6.0) as i32;
            let mut r = RECT::default();
            let rect_drifted = GetWindowRect(hwnd, &mut r) == 0
                || (r.left - x).abs() > 1
                || (r.top - y).abs() > 1
                || ((r.right - r.left) - w).abs() > 2
                || ((r.bottom - r.top) - h).abs() > 2;
            if style_changed || rect_drifted {
                apply_dwm_frame(hwnd, alert_active, logical_h);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    w,
                    h,
                    SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
                apply_notch_region(hwnd, w, h, bar_h, pill_x_rel, pill_w, rad, true);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                force_full_redraw(hwnd);
                true
            } else {
                apply_notch_region(hwnd, w, h, bar_h, pill_x_rel, pill_w, rad, false);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                false
            }
        }
    }

    pub fn focus_island_window() {
        let hwnd = island_hwnd();
        if !hwnd.is_null() {
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    pub fn sync_island_window(
        monitor_index: i32,
        logical_w: f32,
        logical_h: f32,
        bar_h_logical: f32,
        top_offset: i32,
        visible: bool,
        allow_focus: bool,
        alert_active: bool,
        pill_logical_x: Option<f32>,
    ) -> bool {
        let hwnd = island_hwnd();
        if hwnd.is_null() {
            return false;
        }
        unsafe {
            if !visible {
                ShowWindow(hwnd, SW_HIDE);
                return true;
            }
            ensure_subclass(hwnd);
            let click_through = bar_h_logical <= 10.0 && logical_h <= 10.0 && !alert_active;
            let style_changed = ensure_island_styles(hwnd, allow_focus, click_through);
            apply_dwm_frame(hwnd, alert_active, logical_h);
            let Some((_, _, full)) = monitor_info(monitor_index) else {
                return false;
            };
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let (x, y, w, h, pill_x_rel, pill_w, bar_h) = compute_notch_geometry_at(
                full,
                logical_w,
                logical_h,
                bar_h_logical,
                scale,
                top_offset,
                pill_logical_x,
            );
            let rad_logical = if alert_active {
                if logical_h <= 38.0 { 18.0 } else { 14.0 }
            } else {
                10.0
            };
            let rad = (rad_logical * scale).round().max(6.0) as i32;
            let mut flags = SWP_NOACTIVATE;
            if style_changed {
                flags |= SWP_FRAMECHANGED;
            }
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
            apply_notch_region(hwnd, w, h, bar_h, pill_x_rel, pill_w, rad, style_changed);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if style_changed {
                force_full_redraw(hwnd);
            }
            true
        }
    }
}

#[cfg(not(feature = "ui-test"))]
pub use win::{
    focus_island_window, foreground_hwnd, initial_island_pos, is_cursor_in_logical_rect,
    is_cursor_inside_island, is_island_foreground, is_monitor_fullscreen, is_mouse_button_down,
    monitor_logical_height, monitor_logical_width, remove_appbar, restore_foreground, reset_appbar_cache, sync_appbar, sync_island_window,
    verify_island_window,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_rect_centers_on_negative_and_hidpi_monitor() {
        let mon = Area::new(-1920, 0, 1920, 1040);
        let _ = compute_notch_geometry;
        let (x, y, w, h) = compute_island_rect(mon, 160.0, 28.0, 1.25, 6);
        assert_eq!(w, 200);
        assert_eq!(h, 35);
        assert_eq!(x, -1920 + (1920 - 200) / 2);
        assert_eq!(y, 8);
        // Full-width top strip stays 1920px wide while centered 468px notch drops down to 28px/242px.
        let (nx, ny, nw, nh, px, pw, bh) = compute_notch_geometry(mon, 468.0, 28.0, 6.0, 1.25, 0);
        assert_eq!((nx, ny, nw, nh, bh), (-1920, 0, 1920, 35, 8));
        assert_eq!(pw, 585);
        assert_eq!(px, (1920 - 585) / 2);
        // Full 28px status bar reserves 35px @ 125% DPI while dropping expanded 242px panel cleanly below it.
        let (_, _, nw2, nh2, _, pw2, bh2) =
            compute_notch_geometry(mon, 468.0, 242.0, bar_height_for_mode(1), 1.25, 0);
        assert_eq!((nw2, nh2, pw2, bh2), (1920, 303, 585, 35));
    }

    #[test]
    fn fullscreen_detection_handles_exact_and_windowed() {
        let mon = Area::new(0, 0, 1920, 1080);
        assert!(is_rect_fullscreen(Area::new(0, 0, 1920, 1080), mon));
        assert!(is_rect_fullscreen(Area::new(-8, -8, 1936, 1096), mon));
        assert!(!is_rect_fullscreen(Area::new(0, 0, 1920, 1040), mon));
        assert!(!is_rect_fullscreen(Area::new(100, 100, 1280, 720), mon));
        // Maximized normal window with caption must NOT hide notch (auto-hide taskbar safe).
        assert!(!is_true_fullscreen(
            Area::new(-8, -8, 1936, 1096),
            mon,
            true,
            true,
            true
        ));
        // True F11/game fullscreen without caption on same monitor DOES hide notch.
        assert!(is_true_fullscreen(
            Area::new(0, 0, 1920, 1080),
            mon,
            true,
            false,
            false
        ));
        // Fullscreen on another monitor must NOT hide Monitor 1 notch.
        assert!(!is_true_fullscreen(
            Area::new(0, 0, 1920, 1080),
            mon,
            false,
            false,
            false
        ));
    }

    #[test]
    fn morph_easing_endpoints_and_monotonic() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        let mid = ease_out_cubic(0.5);
        assert!(mid > 0.8 && mid < 0.95);
        assert_eq!(lerp_size((396.0, 28.0), (396.0, 242.0), 0.0), (396.0, 28.0));
        assert_eq!(
            lerp_size((396.0, 28.0), (396.0, 242.0), 1.0),
            (396.0, 242.0)
        );
    }

    #[test]
    fn full_edge_and_center_trigger_geometry() {
        let mon = Area::new(0, 0, 1920, 1080);
        assert!(is_cursor_in_center_edge(mon, 960, 2, 1.0));
        assert!(!is_cursor_in_center_edge(mon, 600, 2, 1.0)); // Empty calm zone
        assert!(!is_cursor_in_center_edge(mon, 200, 2, 1.0)); // Chrome left tabs
        assert!(!is_cursor_in_center_edge(mon, 1900, 2, 1.0)); // Chrome close button
        assert!(!is_cursor_in_center_edge(mon, 960, 24, 1.0)); // Below edge bar
        let neg = Area::new(-1920, 0, 1920, 1080);
        assert!(is_cursor_in_center_edge(neg, -960, 3, 1.0));
        assert!(!is_cursor_in_center_edge(neg, -100, 3, 1.0));
    }

    #[test]
    fn hairline_rect_and_hover_delay() {
        let mon = Area::new(0, 0, 1920, 1080);
        let (x, y, w, h) = compute_island_rect(mon, 300.0, 6.0, 1.0, 0);
        assert_eq!((x, y, w, h), (810, 0, 300, 6));
        assert!(!should_enter_hover(false, 0, 200));
        assert!(!should_enter_hover(true, 1, 200));
        assert!(!should_enter_hover(true, 0, 79));
        assert!(should_enter_hover(true, 0, 80));
    }

    #[test]
    fn collapse_rules_cover_click_focus_and_hover() {
        assert!(!should_collapse_island(
            0, false, false, true, true, false, 999
        ));
        assert!(!should_collapse_island(
            2, true, false, true, true, false, 999
        ));
        assert!(should_collapse_island(
            2, false, false, true, false, true, 0
        ));
        assert!(should_collapse_island(2, false, true, false, true, true, 0));
        assert!(!should_collapse_island(
            2, false, false, false, false, false, 300
        ));
        assert!(should_collapse_island(
            2, false, false, false, false, false, 550
        ));
        assert!(!should_collapse_island(
            1, false, false, false, false, false, 300
        ));
        assert!(should_collapse_island(
            1, false, false, false, false, false, 420
        ));
        // Quick AI chat pinned open (inside_or_pinned = true) never collapses on hover-leave alone.
        assert!(!should_collapse_island(
            2, false, true, false, false, false, 99999
        ));
        // Clicking outside or switching focus away still closes Quick AI chat cleanly.
        assert!(should_collapse_island(
            2, false, true, true, false, false, 0
        ));
        assert!(should_collapse_island(
            2, false, true, false, true, false, 0
        ));
    }

    #[test]
    fn right_slot_priority_and_date_formatting() {
        assert_eq!(format_id_short_date(1, 29, 12), "Sel, 29 Des");
        assert_eq!(format_id_short_date(6, 1, 5), "Min, 1 Mei");
        assert_eq!(format_id_short_date_year(5, 2, 1, 2027), "Sab, 2 Jan 2027");

        // 1. Reminder takes highest priority over audio, ambient, pinned, date
        assert_eq!(
            resolve_right_slot(
                Some("10:30 Standup"),
                true,
                2,
                false,
                65,
                1,
                3,
                "Sel, 29 Des"
            ),
            RightSlotState {
                kind: 1,
                text: "10:30 Standup".into(),
            }
        );
        // 2. Audio router (active & muted)
        assert_eq!(
            resolve_right_slot(None, true, 2, false, 65, 1, 3, "Sel, 29 Des"),
            RightSlotState {
                kind: 2,
                text: "2 output · 65%".into(),
            }
        );
        assert_eq!(
            resolve_right_slot(Some("  "), true, 1, true, 40, 2, 1, "Sel, 29 Des"),
            RightSlotState {
                kind: 2,
                text: "Audio bisu".into(),
            }
        );
        // 3. Ambient when audio disabled or zero active outputs
        assert_eq!(
            resolve_right_slot(None, true, 0, false, 100, 1, 2, "Sel, 29 Des"),
            RightSlotState {
                kind: 3,
                text: "Hujan".into(),
            }
        );
        assert_eq!(
            resolve_right_slot(None, false, 2, false, 100, 3, 2, "Sel, 29 Des"),
            RightSlotState {
                kind: 3,
                text: "Angin".into(),
            }
        );
        // 4. Pinned windows
        assert_eq!(
            resolve_right_slot(None, false, 0, false, 100, 0, 2, "Sel, 29 Des"),
            RightSlotState {
                kind: 4,
                text: "2 pin".into(),
            }
        );
        // 5. Idle short Indonesian date
        assert_eq!(
            resolve_right_slot(None, false, 0, false, 100, 0, 0, "Sel, 29 Des"),
            RightSlotState {
                kind: 0,
                text: "Sel, 29 Des".into(),
            }
        );
    }

    #[test]
    fn bar_lanes_fit_common_display_widths() {
        for width in [800.0_f32, 1024.0, 1200.0, 1280.0, 1366.0, 1400.0, 1440.0, 1500.0, 1600.0, 1920.0, 2560.0] {
            for context in [false, width >= 1000.0] {
                let player = if !context { 0.0 } else if width >= 1440.0 { 196.0 } else if width >= 1200.0 { 150.0 } else { 100.0 };
                let date = if width >= 1600.0 { 180.0 } else if width >= 1440.0 { 176.0 } else { 172.0 };
                let (count, slot_w) = notif_layout(width, context);
                let gap = NOTIF_GAP * count.saturating_sub(1) as f32;
                let occupied = notif_zone_x(width) + slot_w * count as f32 + gap + player + date + 36.0;
                assert!(occupied <= width, "width={width}, occupied={occupied}");
            }
            let x = notif_center_x(width);
            assert!(x >= 8.0 && x + NOTIF_CENTER_W <= width - 8.0);
        }
    }

    #[test]
    fn notif_hover_rect_aligns_and_clamps() {
        let mon = Area::new(0, 0, 1440, 900);
        let (x0, w0) = notif_slot_bounds(1440.0, 0, true);
        let (x1, w1) = notif_slot_bounds(1440.0, 1, true);
        assert_eq!((x0, w0), (643.0, 191.5));
        assert_eq!((x1, w1), (840.5, 191.5));
        assert_eq!(notif_layout(1280.0, false), (3, 139.0));
        assert_eq!(notif_layout(1600.0, false), (3, 235.0));
        assert_eq!(notif_center_x(1440.0), 972.0);
        let (px0, pw0) = compute_notif_hover_rect(1440.0, 0, 344.0, true);
        let (px1, pw1) = compute_notif_hover_rect(1440.0, 1, 344.0, true);
        assert_eq!((px0, pw0), (643.0, 344.0));
        assert_eq!((px1, pw1), (840.5, 344.0));
        let (_, _, _, _, rel_x, rel_w, _) =
            compute_notch_geometry_at(mon, pw1, 140.0, 28.0, 1.0, 0, Some(px1));
        assert_eq!((rel_x, rel_w), (841, 344));
        let (h_short, scroll_short) = estimate_preview_height("Halo", 344.0);
        assert!(!scroll_short && h_short >= 104.0);
        let (h_two, scroll_two) = estimate_preview_height(
            "Pesan uji yang cukup panjang untuk memeriksa pemotongan satu baris di samping GPU.",
            320.0,
        );
        assert!(!scroll_two && h_two >= 112.0);
        let (h_long, scroll_long) = estimate_preview_height(&"baris\n".repeat(25), 344.0);
        assert!(scroll_long && h_long == 240.0);
    }

    #[cfg(not(feature = "ui-test"))]
    #[test]
    fn strip_caption_styles_keeps_visible() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_POPUP, WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE,
        };
        let (st, ex) = win::sanitize_island_styles(
            WS_VISIBLE | WS_CAPTION | WS_THICKFRAME | WS_SYSMENU,
            WS_EX_APPWINDOW | WS_EX_WINDOWEDGE,
            false,
            false,
        );
        assert_ne!(st & WS_VISIBLE, 0);
        assert_ne!(st & WS_POPUP, 0);
        assert_eq!(st & (WS_CAPTION | WS_THICKFRAME | WS_SYSMENU), 0);
        assert_ne!(ex & WS_EX_TOOLWINDOW, 0);
        assert_ne!(ex & WS_EX_TOPMOST, 0);
        assert_ne!(ex & WS_EX_NOACTIVATE, 0);
        assert_eq!(ex & WS_EX_TRANSPARENT, 0);
        assert_eq!(ex & (WS_EX_APPWINDOW | WS_EX_WINDOWEDGE), 0);
        let (_, ex_focus) = win::sanitize_island_styles(st, ex, true, false);
        assert_eq!(ex_focus & WS_EX_NOACTIVATE, 0);
        let (_, ex_pass) = win::sanitize_island_styles(st, ex, false, true);
        assert_ne!(ex_pass & WS_EX_TRANSPARENT, 0);
    }
}
