// Win32 floating top-center capsule overlay helper for Sorela Island.
use crate::layout::Area;

pub fn compute_island_rect(
    work: Area,
    logical_w: f32,
    logical_h: f32,
    dpi_scale: f32,
    top_offset_logical: i32,
) -> (i32, i32, i32, i32) {
    let scale = dpi_scale.clamp(0.75, 4.0);
    let w = (logical_w * scale).round().max(80.0) as i32;
    let h = (logical_h * scale).round().max(20.0) as i32;
    let off = (top_offset_logical.clamp(0, 48) as f32 * scale).round() as i32;
    let x = work.x + (work.w - w) / 2;
    let y = work.y + off;
    (x, y, w, h)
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

#[cfg(feature = "ui-test")]
pub fn sync_island_window(
    _monitor_index: i32,
    _logical_w: f32,
    _logical_h: f32,
    _radius_logical: f32,
    _top_offset: i32,
    _visible: bool,
    _allow_focus: bool,
) {
}

#[cfg(feature = "ui-test")]
pub fn is_monitor_fullscreen(_monitor_index: i32) -> bool {
    false
}

#[cfg(feature = "ui-test")]
pub fn focus_island_window() {}

#[cfg(feature = "ui-test")]
pub fn is_cursor_inside_island() -> bool {
    false
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::{compute_island_rect, is_rect_fullscreen};
    use crate::layout::Area;
    use std::{
        mem::size_of,
        ptr::{null, null_mut},
    };
    use windows_sys::{
        Win32::{
            Foundation::{HWND, LPARAM, POINT, RECT},
            Graphics::Gdi::{
                CreateRoundRectRgn, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
                MONITORINFO, SetWindowRgn,
            },
            UI::{
                HiDpi::GetDpiForWindow,
                WindowsAndMessaging::{
                    FindWindowW, GWL_EXSTYLE, GetClassNameW, GetCursorPos, GetForegroundWindow,
                    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST,
                    MONITORINFOF_PRIMARY, SW_HIDE,
                    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                    SetForegroundWindow, SetWindowLongW, SetWindowPos, ShowWindow, WS_EX_NOACTIVATE,
                    WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                },
            },
        },
        core::w,
    };

    fn rect_to_area(r: RECT) -> Area {
        Area::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }

    fn island_hwnd() -> HWND {
        unsafe {
            let hwnd = FindWindowW(null(), w!("Sorela Island"));
            let mut pid = 0u32;
            if !hwnd.is_null()
                && GetWindowThreadProcessId(hwnd, &mut pid) != 0
                && pid == std::process::id()
            {
                hwnd
            } else {
                null_mut()
            }
        }
    }

    fn monitor_areas(monitor_index: i32) -> Option<(Area, Area)> {
        unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
            unsafe {
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(m, &mut info) != 0 {
                    let list = &mut *(data as *mut Vec<(Area, Area, bool)>);
                    list.push((
                        rect_to_area(info.rcWork),
                        rect_to_area(info.rcMonitor),
                        info.dwFlags & MONITORINFOF_PRIMARY != 0,
                    ));
                }
            }
            1
        }
        let mut raw: Vec<(Area, Area, bool)> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(cb),
                (&mut raw as *mut Vec<(Area, Area, bool)>) as LPARAM,
            );
        }
        if raw.is_empty() {
            return None;
        }
        raw.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| (a.0.x, a.0.y).cmp(&(b.0.x, b.0.y))));
        let picked = if monitor_index > 0 {
            raw.get((monitor_index - 1) as usize).or_else(|| raw.first())
        } else {
            raw.first()
        }?;
        Some((picked.0, picked.1))
    }

    pub fn is_monitor_fullscreen(monitor_index: i32) -> bool {
        let Some((_, full)) = monitor_areas(monitor_index) else {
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
            let mut r = RECT::default();
            if GetWindowRect(fg, &mut r) == 0 {
                return false;
            }
            is_rect_fullscreen(rect_to_area(r), full)
        }
    }

    pub fn is_cursor_inside_island() -> bool {
        let hwnd = island_hwnd();
        if hwnd.is_null() {
            return false;
        }
        unsafe {
            let mut p = POINT::default();
            let mut r = RECT::default();
            if GetCursorPos(&mut p) == 0 || GetWindowRect(hwnd, &mut r) == 0 {
                return false;
            }
            p.x >= r.left - 4 && p.x <= r.right + 4 && p.y >= r.top - 4 && p.y <= r.bottom + 4
        }
    }

    pub fn focus_island_window() {
        let hwnd = island_hwnd();
        if hwnd.is_null() {
            return;
        }
        unsafe {
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if ex & WS_EX_NOACTIVATE != 0 {
                SetWindowLongW(hwnd, GWL_EXSTYLE, (ex & !WS_EX_NOACTIVATE) as i32);
                SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            }
            SetForegroundWindow(hwnd);
        }
    }

    pub fn sync_island_window(
        monitor_index: i32,
        logical_w: f32,
        logical_h: f32,
        radius_logical: f32,
        top_offset: i32,
        visible: bool,
        allow_focus: bool,
    ) {
        let hwnd = island_hwnd();
        if hwnd.is_null() {
            return;
        }
        unsafe {
            if !visible {
                ShowWindow(hwnd, SW_HIDE);
                return;
            }
            let mut desired = (GetWindowLongW(hwnd, GWL_EXSTYLE) as u32) | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            if allow_focus {
                desired &= !WS_EX_NOACTIVATE;
            } else {
                desired |= WS_EX_NOACTIVATE;
            }
            let current = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let style_changed = current != desired;
            if style_changed {
                SetWindowLongW(hwnd, GWL_EXSTYLE, desired as i32);
            }
            let Some((work, _)) = monitor_areas(monitor_index) else {
                return;
            };
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            let scale = dpi / 96.0;
            let (x, y, w, h) = compute_island_rect(work, logical_w, logical_h, scale, top_offset);
            let mut flags = SWP_NOACTIVATE;
            if style_changed {
                flags |= SWP_FRAMECHANGED;
            }
            SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, flags);
            let diam = (radius_logical * 2.0 * scale).round().clamp(4.0, h as f32) as i32;
            let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, diam, diam);
            if !rgn.is_null() {
                SetWindowRgn(hwnd, rgn, 1);
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
}

#[cfg(not(feature = "ui-test"))]
pub use win::{focus_island_window, is_cursor_inside_island, is_monitor_fullscreen, sync_island_window};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn island_rect_centers_on_negative_and_hidpi_monitor() {
        let mon = Area::new(-1920, 0, 1920, 1040);
        let (x, y, w, h) = compute_island_rect(mon, 160.0, 28.0, 1.25, 6);
        assert_eq!(w, 200);
        assert_eq!(h, 35);
        assert_eq!(x, -1920 + (1920 - 200) / 2);
        assert_eq!(y, 8);
    }

    #[test]
    fn fullscreen_detection_handles_exact_and_windowed() {
        let mon = Area::new(0, 0, 1920, 1080);
        assert!(is_rect_fullscreen(Area::new(0, 0, 1920, 1080), mon));
        assert!(is_rect_fullscreen(Area::new(-8, -8, 1936, 1096), mon));
        assert!(!is_rect_fullscreen(Area::new(0, 0, 1920, 1040), mon));
        assert!(!is_rect_fullscreen(Area::new(100, 100, 1280, 720), mon));
    }
}
