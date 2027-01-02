#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Isolated, manual WebView2 feasibility probe. The log contains no message text.
#[path = "../whatsapp.rs"]
mod whatsapp;

use std::{
    collections::VecDeque,
    ffi::OsStr,
    io::Write,
    os::windows::ffi::OsStrExt,
    path::PathBuf,
    ptr::{null, null_mut},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::WindowsAndMessaging::*,
};

thread_local! {
    static COMMANDS: std::cell::RefCell<VecDeque<usize>> = Default::default();
}

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}
fn log(dir: &PathBuf, event: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.log"))
    {
        let t = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let _ = writeln!(f, "{t} {event}");
    }
}
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_COMMAND {
        COMMANDS.with(|q| q.borrow_mut().push_back(w & 0xffff));
        return 0;
    }
    if msg == WM_DESTROY && unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } == 1 {
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE as LRESULT;
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
fn main() {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let smoke = std::env::args_os().any(|arg| arg == "--smoke");
    let dir = PathBuf::from(local).join("SorelaBuild").join(if smoke {
        "WhatsAppSmoke"
    } else {
        "WhatsAppProbe"
    });
    let dir = if smoke {
        dir.join(std::process::id().to_string())
    } else {
        dir
    };
    if std::fs::create_dir_all(&dir).is_err() {
        if smoke {
            std::process::exit(1);
        }
        return;
    }
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_err() {
            if smoke {
                std::process::exit(1);
            }
            return;
        }
        let ok = run(&dir, smoke);
        CoUninitialize();
        if smoke && !ok {
            std::process::exit(1);
        }
    }
}
unsafe fn run(dir: &PathBuf, smoke: bool) -> bool {
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = wide("SorelaWhatsAppProbe");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: 6usize as _,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return false;
        }
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("Sorela WhatsApp Probe").as_ptr(),
            WS_OVERLAPPEDWINDOW | if smoke { 0 } else { WS_VISIBLE },
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1000,
            760,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return false;
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
        let popup = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            wide("WhatsApp").as_ptr(),
            WS_POPUP | WS_BORDER,
            0,
            0,
            320,
            56,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        let card = CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide("WhatsApp: buka chat").as_ptr(),
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
            0,
            0,
            318,
            54,
            popup,
            1usize as _,
            instance,
            null(),
        );
        let mode = CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide("Target: normal").as_ptr(),
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
            600,
            0,
            170,
            36,
            hwnd,
            2usize as _,
            instance,
            null(),
        );
        let mut host = whatsapp::Host::new(false, true);
        let check = CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide("Cek izin").as_ptr(),
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
            0,
            0,
            110,
            36,
            hwnd,
            3usize as _,
            instance,
            null(),
        );
        let grant = CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide("Izinkan notifikasi").as_ptr(),
            WS_CHILD | WS_VISIBLE | BS_PUSHBUTTON as u32,
            0,
            0,
            155,
            36,
            hwnd,
            4usize as _,
            instance,
            null(),
        );
        let mut queue = VecDeque::<u64>::new();
        let mut shown = None;
        let mut until = Instant::now();
        let mut low = std::env::args_os().any(|arg| arg == "--low");
        let mut last_hidden = false;
        let mut last_status = String::new();
        let mut last_diag = String::new();
        let smoke_start = Instant::now();
        let mut smoke_stage = 0;
        let mut smoke_ok = false;
        if smoke {
            host.set_theme(true);
        }
        host.start(&dir.join("WebView2"));
        log(dir, "probe_started");
        if low {
            SetWindowTextW(mode, wide("Target: rendah").as_ptr());
        }
        if std::env::args_os().any(|arg| arg == "--hidden") {
            ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
        }
        SetTimer(hwnd, 1, 100, None);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_TIMER {
                while let Some(command) = COMMANDS.with(|q| q.borrow_mut().pop_front()) {
                    match command {
                        1 => {
                            if let Some(id) = shown.take() {
                                ShowWindow(hwnd, SW_RESTORE);
                                SetForegroundWindow(hwnd);
                                let ok = host.remove(id, true, false);
                                log(
                                    dir,
                                    if ok {
                                        "notification_clicked"
                                    } else {
                                        "click_unavailable"
                                    },
                                );
                                ShowWindow(popup, SW_HIDE);
                            }
                        }
                        2 => {
                            low = !low;
                            SetWindowTextW(
                                mode,
                                wide(if low {
                                    "Target: rendah"
                                } else {
                                    "Target: normal"
                                })
                                .as_ptr(),
                            );
                            log(dir, if low { "target_low" } else { "target_normal" });
                        }
                        3 => {
                            host.diagnose();
                        }
                        4 => {
                            let answer = MessageBoxW(hwnd,
                            wide("Izinkan notifikasi untuk https://web.whatsapp.com pada profil uji dan muat ulang halaman?").as_ptr(),
                            wide("Izin notifikasi").as_ptr(), MB_YESNO | MB_ICONQUESTION);
                            if answer == IDYES {
                                host.set_notification_permission(true);
                            }
                        }
                        _ => {}
                    }
                }
            }
            if msg.message == WM_TIMER {
                for (id, _, _, _) in host.drain(windows::Win32::Foundation::HWND(hwnd)) {
                    log(dir, "notification_received");
                    queue.push_back(id);
                }
                if smoke {
                    if host.permission_pending() {
                        host.answer_permission(false);
                    }
                    if smoke_stage == 0 && host.ready() && host.status.starts_with("WhatsApp siap")
                    {
                        host.set_theme(false);
                        smoke_stage = 1;
                        log(dir, "smoke_navigation_dark_then_light");
                    } else if smoke_stage == 1 && smoke_start.elapsed() > Duration::from_secs(5) {
                        host.set_theme(true);
                        smoke_stage = 2;
                        log(dir, "smoke_theme_dark");
                    } else if smoke_stage == 2 && smoke_start.elapsed() > Duration::from_secs(7) {
                        smoke_ok = host.ready() && !host.failed;
                        log(dir, if smoke_ok { "smoke_ok" } else { "smoke_failed" });
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    } else if smoke_start.elapsed() > Duration::from_secs(40) {
                        log(dir, "smoke_timeout");
                        PostMessageW(hwnd, WM_CLOSE, 0, 0);
                    }
                }
                if host.status != last_status {
                    let status = if host.status.starts_with("WhatsApp siap") {
                        "navigation_completed"
                    } else if host.status.starts_with("Halaman gagal") {
                        "navigation_failed"
                    } else if host.status.starts_with("Memuat") {
                        "initializing"
                    } else {
                        "host_status_error"
                    };
                    log(dir, status);
                    last_status = host.status.clone();
                    if host.status.starts_with("WhatsApp siap") {
                        host.diagnose();
                    }
                }
                if !host.diagnostic.is_empty() && host.diagnostic != last_diag {
                    log(dir, &host.diagnostic);
                    SetWindowTextW(
                        hwnd,
                        wide(&format!("Sorela WhatsApp Probe - {}", host.diagnostic)).as_ptr(),
                    );
                    last_diag = host.diagnostic.clone();
                }
                if let Some(ok) = host.permission_result.take() {
                    log(
                        dir,
                        if ok {
                            "permission_set_allowed"
                        } else {
                            "permission_set_failed"
                        },
                    );
                    if ok {
                        host.reload();
                    }
                }
                if !smoke && host.permission_pending() && IsIconic(hwnd) == 0 {
                    let answer = MessageBoxW(hwnd,
                        wide("Izinkan web.whatsapp.com mengirim notifikasi ke kartu uji Sorela? Pilihan disimpan di profil uji.").as_ptr(),
                        wide("Izin notifikasi WhatsApp").as_ptr(), MB_YESNO | MB_ICONQUESTION);
                    host.answer_permission(answer == IDYES);
                    log(
                        dir,
                        if answer == IDYES {
                            "permission_allowed"
                        } else {
                            "permission_denied"
                        },
                    );
                }
                if shown.is_some() && Instant::now() >= until {
                    host.remove(shown.take().unwrap(), false, true);
                    ShowWindow(popup, SW_HIDE);
                }
                if shown.is_some_and(|id| !host.contains(id)) {
                    shown = None;
                    ShowWindow(popup, SW_HIDE);
                }
                queue.retain(|id| host.contains(*id));
                if shown.is_none() {
                    if let Some(id) = queue.pop_front() {
                        let mut work = RECT::default();
                        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut work as *mut _ as _, 0);
                        SetWindowPos(
                            popup,
                            HWND_TOPMOST,
                            work.right - 340,
                            work.bottom - 76,
                            320,
                            56,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        host.shown(id);
                        shown = Some(id);
                        until = Instant::now() + Duration::from_secs(6);
                        log(dir, "card_shown");
                    }
                }
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let width = (r.right - r.left).max(1);
                let height = (r.bottom - r.top).max(40);
                let _ = card;
                MoveWindow(mode, (width - 170).max(1), height - 36, 170, 36, 1);
                MoveWindow(check, (width - 435).max(1), height - 36, 110, 36, 1);
                MoveWindow(grant, (width - 325).max(1), height - 36, 155, 36, 1);
                let hidden = IsIconic(hwnd) != 0;
                host.layout(
                    windows::Win32::Foundation::RECT {
                        left: 0,
                        top: 0,
                        right: width,
                        bottom: height - 36,
                    },
                    !hidden,
                    hidden && low,
                );
                if hidden != last_hidden {
                    log(dir, if hidden { "minimized" } else { "restored" });
                    last_hidden = hidden;
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        KillTimer(hwnd, 1);
        log(dir, "probe_exited");
        smoke_ok
    }
}
