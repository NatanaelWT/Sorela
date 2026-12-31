//! Standalone `sorela-network-service.exe` companion binary (K07).
//! Runs separately with admin rights (`LocalSystem` in SCM); enforces user-SID ACL named pipe IPC,
//! `PIPE_REJECT_REMOTE_CLIENTS`, heartbeat 5s watchdog, real `PktMon.exe` per-device isolated capture,
//! passive DHCP/DNS/TLS SNI extraction, and 10 GB rolling PCAPNG archive.

#[path = "../network/capture.rs"]
mod capture;
#[path = "../network/core.rs"]
mod core;
#[path = "../network/dissect.rs"]
mod dissect;
#[path = "../network/ipc.rs"]
mod ipc;
#[path = "../network/pcapng.rs"]
mod pcapng;
#[path = "../network/sessions.rs"]
mod sessions;
#[path = "../network/store.rs"]
mod store;
#[path = "../network/windows_net.rs"]
mod windows_net;

mod network {
    pub(crate) use crate::core;
    pub(crate) use crate::dissect;
    pub(crate) use crate::pcapng;
    pub(crate) use crate::store;
    pub(crate) use crate::windows_net;
}

use crate::core::{
    IpcRequest, IpcResponse, NETWORK_APP_VERSION, NETWORK_PROTO_VERSION, SessionStateKind,
    SourceKind, b64_encode, make_opaque_id, pipe_name_for_key,
};
use crate::sessions::{PendingConsent, SessionManager};
use crate::store::NetworkStore;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!(
            "{{\"service_version\":\"{}\",\"proto_version\":{}}}",
            NETWORK_APP_VERSION, NETWORK_PROTO_VERSION
        );
        return;
    }
    if args.iter().any(|a| a == "--check") {
        let caps = windows_net::probe_capabilities(false);
        println!(
            "{}",
            serde_json::to_string_pretty(&caps).unwrap_or_else(|_| "{}".into())
        );
        return;
    }
    if args.iter().any(|a| a == "--selftest") {
        let dir = std::env::temp_dir().join(core::make_opaque_id("sorela-svc-selftest"));
        let db_ready = NetworkStore::open(&dir)
            .and_then(|db| db.storage_state())
            .is_ok();
        let caps = windows_net::probe_capabilities(true);
        let cleanup = std::fs::remove_dir_all(&dir).is_ok();
        let ok = db_ready && cleanup;
        println!(
            "{}",
            serde_json::json!({
                "ok":ok,"proto_version":NETWORK_PROTO_VERSION,"pktmon":caps.pktmon_available,
                "hotspot_api":caps.winrt_tethering_available,"db_ready":db_ready,
            })
        );
        if !ok {
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--service") {
        #[cfg(target_os = "windows")]
        if let Err(e) = scm::run_as_service() {
            eprintln!("Sorela Network Service SCM error: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--run-pipe") {
        let owner_sid = std::env::args()
            .skip_while(|a| a != "--owner-sid")
            .nth(1)
            .unwrap_or_else(windows_net::current_user_sid_string);
        let data_dir = std::env::args()
            .skip_while(|a| a != "--data-dir")
            .nth(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let base = std::env::var_os("PROGRAMDATA")
                    .map(PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir);
                base.join("Sorela")
                    .join("NetworkService")
                    .join(sanitize_sid(&owner_sid))
            });
        let max_requests = std::env::args()
            .skip_while(|a| a != "--max-requests")
            .nth(1)
            .and_then(|s| s.parse::<u64>().ok());
        let _ = std::fs::create_dir_all(&data_dir);
        let pipe_name = pipe_name_for_key(&owner_sid);
        if let Err(e) = serve_pipe(&pipe_name, &owner_sid, &data_dir, max_requests) {
            eprintln!("Sorela Network Service error: {e}");
            std::process::exit(1);
        }
        return;
    }
    println!(
        "Sorela Network Service v{} (proto {})\nUsage: --version | --check | --selftest | --run-pipe [--owner-sid SID] [--data-dir PATH] [--max-requests N] | --service",
        NETWORK_APP_VERSION, NETWORK_PROTO_VERSION
    );
}

#[cfg(target_os = "windows")]
mod scm {
    use super::{pipe_name_for_key, sanitize_sid, serve_pipe};
    use std::{
        ffi::c_void,
        path::PathBuf,
        ptr::null_mut,
        sync::atomic::{AtomicUsize, Ordering},
    };

    const SERVICE_WIN32_OWN_PROCESS: u32 = 0x10;
    const SERVICE_START_PENDING: u32 = 0x2;
    const SERVICE_RUNNING: u32 = 0x4;
    const SERVICE_STOP_PENDING: u32 = 0x3;
    const SERVICE_STOPPED: u32 = 0x1;
    const SERVICE_ACCEPT_STOP: u32 = 0x1;
    const SERVICE_ACCEPT_SHUTDOWN: u32 = 0x4;
    const SERVICE_CONTROL_STOP: u32 = 0x1;
    const SERVICE_CONTROL_SHUTDOWN: u32 = 0x5;

    #[repr(C)]
    struct ServiceStatus {
        dw_service_type: u32,
        dw_current_state: u32,
        dw_controls_accepted: u32,
        dw_win32_exit_code: u32,
        dw_service_specific_exit_code: u32,
        dw_check_point: u32,
        dw_wait_hint: u32,
    }

    #[repr(C)]
    struct ServiceTableEntryW {
        lp_service_name: *const u16,
        lp_service_proc: Option<unsafe extern "system" fn(u32, *mut *mut u16)>,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn StartServiceCtrlDispatcherW(lp_service_start_table: *const ServiceTableEntryW) -> i32;
        fn RegisterServiceCtrlHandlerW(
            lp_service_name: *const u16,
            lp_handler_proc: Option<unsafe extern "system" fn(u32)>,
        ) -> usize;
        fn SetServiceStatus(
            h_service_status: usize,
            lp_service_status: *const ServiceStatus,
        ) -> i32;
    }

    static STATUS_HANDLE: AtomicUsize = AtomicUsize::new(0);
    static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    pub(super) fn stopping() -> bool {
        STOP.load(Ordering::Acquire)
    }

    fn set_state(state: u32, accepted: u32) {
        let h = STATUS_HANDLE.load(Ordering::Relaxed);
        if h == 0 {
            return;
        }
        let st = ServiceStatus {
            dw_service_type: SERVICE_WIN32_OWN_PROCESS,
            dw_current_state: state,
            dw_controls_accepted: accepted,
            dw_win32_exit_code: 0,
            dw_service_specific_exit_code: 0,
            dw_check_point: 0,
            dw_wait_hint: if state == SERVICE_STOP_PENDING {
                5000
            } else {
                0
            },
        };
        unsafe {
            let _ = SetServiceStatus(h, &st);
        }
    }

    unsafe extern "system" fn ctrl_handler(ctrl: u32) {
        if ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN {
            set_state(SERVICE_STOP_PENDING, 0);
            STOP.store(true, Ordering::Release);
        }
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
        let name: Vec<u16> = "SorelaNetworkService"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let h = unsafe { RegisterServiceCtrlHandlerW(name.as_ptr(), Some(ctrl_handler)) };
        STATUS_HANDLE.store(h, Ordering::Relaxed);
        set_state(SERVICE_START_PENDING, 0);
        let Some(owner_sid) = std::env::args()
            .skip_while(|arg| arg != "--owner-sid")
            .nth(1)
            .filter(|s| {
                (s.starts_with("S-1-5-21-") || s.starts_with("S-1-12-1-"))
                    && s[4..].split('-').all(|p| p.parse::<u32>().is_ok())
            })
        else {
            set_state(SERVICE_STOPPED, 0);
            return;
        };
        let base = std::env::var_os("PROGRAMDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let data_dir = base
            .join("Sorela")
            .join("NetworkService")
            .join(sanitize_sid(&owner_sid));
        let _ = std::fs::create_dir_all(&data_dir);
        let pipe_name = pipe_name_for_key(&owner_sid);
        set_state(
            SERVICE_RUNNING,
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN,
        );
        let _ = serve_pipe(&pipe_name, &owner_sid, &data_dir, None);
        set_state(SERVICE_STOPPED, 0);
    }

    pub fn run_as_service() -> Result<(), String> {
        let name: Vec<u16> = "SorelaNetworkService"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let table = [
            ServiceTableEntryW {
                lp_service_name: name.as_ptr(),
                lp_service_proc: Some(service_main),
            },
            ServiceTableEntryW {
                lp_service_name: null_mut(),
                lp_service_proc: None,
            },
        ];
        let _ = null_mut::<c_void>();
        if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
            return Err("Gagal mendaftarkan SorelaNetworkService ke Windows SCM.".into());
        }
        Ok(())
    }
}

fn sanitize_sid(sid: &str) -> String {
    sid.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn capture_targets_from_sessions(sm: &SessionManager) -> Vec<capture::CaptureTarget> {
    sm.active_sessions
        .values()
        .filter(|s| !s.read_revoked)
        .map(|s| capture::CaptureTarget {
            session_id: s.session_id.clone(),
            source_kind: s.source_kind,
            mac: s.mac.as_deref().and_then(pcapng::parse_mac_bytes),
            ip: s.ip.clone(),
            label: s.display_label.clone(),
        })
        .collect()
}

fn serve_pipe(
    pipe_name: &str,
    owner_sid: &str,
    data_dir: &PathBuf,
    max_requests: Option<u64>,
) -> Result<(), String> {
    let store = NetworkStore::open(data_dir).map_err(|e| e.to_string())?;
    let sm = SessionManager::new(chrono::Utc::now().timestamp());
    let caps = windows_net::probe_capabilities(true);

    #[cfg(target_os = "windows")]
    {
        let state = std::sync::Arc::new(std::sync::Mutex::new((sm, store)));
        let cap_enabled = max_requests.is_none() && caps.pktmon_available && caps.laptop_capture;
        let mut capturer = if cap_enabled {
            Some(capture::CaptureHandle::spawn(
                data_dir.to_owned(),
                state.clone(),
            ))
        } else {
            None
        };
        let cap_targets_sync = capturer.as_ref().map(|c| c.status.clone());
        let cap_err_ref = capturer.as_ref().map(|c| c.last_error.clone());
        let cap_ref = capturer.as_ref().map(|c| {
            // Cheap target sync helper via CaptureHandle
            (c.status.clone(), c.last_error.clone())
        });
        let _ = (cap_targets_sync, cap_ref);
        let export_dir = data_dir.join("exports");
        let _ = std::fs::remove_dir_all(&export_dir);
        let _ = std::fs::create_dir_all(&export_dir);
        let exports: std::sync::Arc<std::sync::Mutex<HashMap<String, (PathBuf, Instant)>>> =
            std::sync::Arc::new(std::sync::Mutex::new(HashMap::new()));

        let watch = std::sync::Arc::downgrade(&state);
        let exp_watch = exports.clone();
        // Watchdog expires abandoned sessions (>5s no heartbeat) and cleans old temp exports.
        std::thread::Builder::new()
            .name("network-watchdog".into())
            .spawn(move || {
                let mut last_cleanup = Instant::now();
                loop {
                    std::thread::sleep(Duration::from_millis(250));
                    let Some(state) = watch.upgrade() else {
                        break;
                    };
                    if let Ok(mut guard) = state.lock() {
                        let (sessions, storage) = &mut *guard;
                        let now = chrono::Utc::now().timestamp();
                        let expired = sessions.check_heartbeat_expired(now);
                        if !expired.is_empty() {
                            for s in expired {
                                let _ = storage.close_session(&s.session_id, now, &s.stop_reason);
                            }
                        }
                        if last_cleanup.elapsed().as_secs() >= 300 {
                            let _ = storage.enforce_retention_and_quota(now, 0);
                            last_cleanup = Instant::now();
                        }
                    }
                    if let Ok(mut eg) = exp_watch.lock() {
                        eg.retain(|_, (p, at)| {
                            if at.elapsed() > Duration::from_secs(120) {
                                let _ = std::fs::remove_file(p);
                                false
                            } else {
                                true
                            }
                        });
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        // Sync active sessions to CaptureHandle cleanly from watchdog/handler via shared callback.
        let mut owner_instance: Option<String> = None;
        let control = state.clone();
        let exports_h = exports.clone();
        let export_dir_h = export_dir.clone();
        // Move capturer into a Mutex shared with IPC handler and shutdown path.
        let cap_mutex = std::sync::Arc::new(std::sync::Mutex::new(capturer.take()));
        let cap_for_handler = cap_mutex.clone();
        let cap_for_watch = cap_mutex.clone();
        let state_for_cap_watch = state.clone();
        std::thread::Builder::new()
            .name("network-cap-sync".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_millis(300));
                    if scm::stopping() {
                        break;
                    }
                    let targets = state_for_cap_watch
                        .lock()
                        .map(|g| capture_targets_from_sessions(&g.0))
                        .unwrap_or_default();
                    if let Ok(cg) = cap_for_watch.lock()
                        && let Some(ref c) = *cg
                    {
                        c.sync_targets(targets);
                    } else {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        let mut handler = move |req| {
            let Ok(mut guard) = control.lock() else {
                return IpcResponse::Error {
                    code: "unavailable".into(),
                    message: "Layanan berhenti.".into(),
                    generation: 0,
                };
            };
            if scm::stopping() {
                return IpcResponse::Error {
                    code: "stopping".into(),
                    message: "Layanan sedang berhenti.".into(),
                    generation: 0,
                };
            }
            let (sm, store) = &mut *guard;
            let now = chrono::Utc::now().timestamp();
            for expired in sm.check_heartbeat_expired(now) {
                let _ = store.close_session(&expired.session_id, now, &expired.stop_reason);
            }
            if sm.active_count() == 0 {
                owner_instance = None;
            }
            let reject = |generation: u64, code: &str, message: &str| IpcResponse::Error {
                code: code.into(),
                message: message.into(),
                generation,
            };
            match &req {
                IpcRequest::StartSession {
                    proto_version,
                    instance_id,
                    generation,
                    ..
                }
                | IpcRequest::StopSession {
                    proto_version,
                    instance_id,
                    generation,
                    ..
                }
                | IpcRequest::StopAll {
                    proto_version,
                    instance_id,
                    generation,
                    ..
                } => {
                    if *proto_version != NETWORK_PROTO_VERSION {
                        return reject(sm.generation, "wrong_protocol", "Versi aplikasi dan layanan tidak cocok.");
                    }
                    if instance_id.is_empty()
                        || instance_id.len() > 128
                        || owner_instance.as_ref().is_some_and(|app| app != instance_id)
                    {
                        return reject(sm.generation, "wrong_instance", "Sesi dikendalikan oleh aplikasi lain.");
                    }
                    if *generation != sm.generation {
                        return reject(sm.generation, "stale_generation", "Status sesi telah berubah.");
                    }
                }
                IpcRequest::DeleteData {
                    proto_version,
                    instance_id,
                    ..
                } => {
                    if *proto_version != NETWORK_PROTO_VERSION {
                        return reject(sm.generation, "wrong_protocol", "Versi aplikasi dan layanan tidak cocok.");
                    }
                    if instance_id.is_empty()
                        || instance_id.len() > 128
                        || owner_instance.as_ref().is_some_and(|app| app != instance_id)
                    {
                        return reject(sm.generation, "wrong_instance", "Sesi dikendalikan oleh aplikasi lain.");
                    }
                }
                _ => {}
            }
            let sync_cap = |sm: &SessionManager| {
                if let Ok(cg) = cap_for_handler.lock()
                    && let Some(ref c) = *cg
                {
                    c.sync_targets(capture_targets_from_sessions(sm));
                }
            };
            match req {
                IpcRequest::Hello { proto_version, .. } => {
                    let compatible = proto_version == NETWORK_PROTO_VERSION;
                    IpcResponse::HelloAck {
                        proto_version: NETWORK_PROTO_VERSION,
                        service_version: NETWORK_APP_VERSION.into(),
                        compatible,
                        reason: if compatible {
                            String::new()
                        } else {
                            format!(
                                "Versi protokol tidak cocok (aplikasi={proto_version}, layanan={NETWORK_PROTO_VERSION}). Perbarui kedua komponen."
                            )
                        },
                        generation: sm.generation,
                    }
                }
                IpcRequest::GetCapabilities => IpcResponse::Capabilities {
                    caps: caps.clone(),
                    generation: sm.generation,
                },
                IpcRequest::GetStatus => {
                    let cap_state = if let Ok(cg) = cap_for_handler.lock()
                        && let Some(ref c) = *cg
                    {
                        c.status
                            .lock()
                            .map(|s| s.clone())
                            .unwrap_or_else(|_| "idle".into())
                    } else if sm.active_count() > 0 {
                        "limited".into()
                    } else {
                        "idle".into()
                    };
                    let last_gap = cap_err_ref
                        .as_ref()
                        .and_then(|e| e.lock().ok().map(|s| s.clone()))
                        .unwrap_or_default();
                    let dropped: u64 = sm.active_sessions.values().map(|s| s.pkts_dropped).sum();
                    let trunc: u64 = sm.active_sessions.values().map(|s| s.pkts_truncated).sum();
                    IpcResponse::Status {
                        sessions: sm.active_sessions.values().cloned().collect(),
                        storage: store.storage_state().unwrap_or_default(),
                        health: core::CaptureHealth {
                            state: cap_state,
                            active_sessions: sm.active_count() as u32,
                            total_dropped: dropped,
                            total_truncated: trunc,
                            last_gap_reason: last_gap,
                        },
                        generation: sm.generation,
                    }
                }
                IpcRequest::Heartbeat {
                    instance_id,
                    session_ids,
                    generation,
                } => {
                    if !owner_instance.as_ref().is_some_and(|app| app == &instance_id)
                        || generation != sm.generation
                        || session_ids.is_empty()
                        || session_ids.len() != sm.active_sessions.len()
                        || !sm.active_sessions.keys().all(|id| session_ids.contains(id))
                    {
                        return reject(
                            sm.generation,
                            "inactive_session",
                            "Sesi layanan sudah berakhir atau berbeda.",
                        );
                    }
                    sm.touch_heartbeat(now);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: session_ids.first().cloned(),
                        message: "ok".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::StartSession {
                    instance_id,
                    connection_id,
                    source_kind,
                    display_label,
                    ip,
                    mac,
                    consent_confirmed,
                    ..
                } => {
                    if !consent_confirmed {
                        return IpcResponse::Error {
                            code: "consent_required".into(),
                            message: "Persetujuan izin wajib dikonfirmasi sebelum merekam.".into(),
                            generation: sm.generation,
                        };
                    }
                    if let Err(reason) = windows_net::build_scoped_pktmon_filters(
                        caps.hotspot_isolation_verified,
                        source_kind,
                        mac.as_deref(),
                        ip.as_deref(),
                    ) {
                        return IpcResponse::Error {
                            code: "isolation_unverified".into(),
                            message: reason,
                            generation: sm.generation,
                        };
                    }
                    if connection_id.is_empty() || connection_id.len() > 128 {
                        return reject(sm.generation, "bad_connection", "ID koneksi tidak valid.");
                    }
                    let ses_state = if caps.full_packet_capture && caps.pktmon_available {
                        SessionStateKind::Recording
                    } else {
                        SessionStateKind::Limited
                    };
                    let ses = match source_kind {
                        SourceKind::Laptop => {
                            let already = sm.has_active_laptop();
                            let s = sm.start_laptop_session(
                                now,
                                ses_state,
                                if ses_state == SessionStateKind::Recording {
                                    ""
                                } else {
                                    "Pemantauan laptop terbatas"
                                },
                            );
                            if !already && store.insert_session(&s, true).is_err() {
                                sm.stop_session(&s.session_id, "storage_failed", now);
                                return reject(sm.generation, "storage_failed", "Sesi tidak dapat disimpan.");
                            }
                            s
                        }
                        SourceKind::HotspotClient => {
                            let Some(mac_str) = mac.clone().filter(|m| core::is_valid_mac(m)) else {
                                return reject(
                                    sm.generation,
                                    "missing_mac",
                                    "Alamat MAC perangkat wajib ada untuk isolasi trafik tamu.",
                                );
                            };
                            if let Some(existing) = sm
                                .active_sessions
                                .values()
                                .find(|s| s.connection_id == connection_id)
                            {
                                existing.clone()
                            } else {
                                let label = if display_label.trim().is_empty() {
                                    "Perangkat Wi-Fi Direct".to_string()
                                } else {
                                    display_label.trim().to_string()
                                };
                                let clients = vec![core::HotspotClientInfo {
                                    connection_id: connection_id.clone(),
                                    display_name: label.clone(),
                                    ip: ip.clone(),
                                    mac: Some(mac_str.clone()),
                                    connected_since: now,
                                    rx_bytes: Some(0),
                                    tx_bytes: Some(0),
                                    authorized: false,
                                    needs_reconfirm: false,
                                    active_session_id: None,
                                }];
                                let pend = PendingConsent {
                                    connection_id: connection_id.clone(),
                                    display_name: label,
                                    ip,
                                    mac: Some(mac_str),
                                    opened_at: now,
                                };
                                match sm.grant_client_consent(&pend, &clients, now, ses_state) {
                                    Ok(s) => {
                                        if store.insert_session(&s, true).is_err() {
                                            sm.stop_session(&s.session_id, "storage_failed", now);
                                            return reject(
                                                sm.generation,
                                                "storage_failed",
                                                "Sesi perangkat tidak dapat disimpan.",
                                            );
                                        }
                                        s
                                    }
                                    Err(e) => return reject(sm.generation, "consent_invalid", &e),
                                }
                            }
                        }
                    };
                    owner_instance = Some(instance_id);
                    sm.touch_heartbeat(now);
                    sync_cap(sm);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(ses.session_id),
                        message: if ses.state == SessionStateKind::Recording {
                            "Merekam paket & statistik.".into()
                        } else {
                            "Sesi terbatas.".into()
                        },
                        generation: sm.generation,
                    }
                }
                IpcRequest::StopSession {
                    session_id, reason, ..
                } => {
                    if let Some(s) = sm.stop_session(&session_id, &reason, now) {
                        let _ = store.close_session(&s.session_id, now, &reason);
                    }
                    sync_cap(sm);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(session_id),
                        message: "Sesi dihentikan.".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::StopAll { reason, .. } => {
                    for s in sm.stop_all(&reason, now) {
                        let _ = store.close_session(&s.session_id, now, &reason);
                    }
                    sync_cap(sm);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: None,
                        message: "Semua sesi dihentikan.".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::GetUsageSummary {
                    start_ts,
                    end_ts,
                    guest_count,
                } => IpcResponse::Usage {
                    summary: store
                        .usage_summary(start_ts, end_ts, guest_count)
                        .unwrap_or_default(),
                    archive: store.archive_summary().unwrap_or_default(),
                    generation: sm.generation,
                },
                IpcRequest::DeleteData {
                    session_id,
                    delete_packets,
                    delete_metadata,
                    ..
                } => {
                    if delete_metadata {
                        if let Some(ref sid) = session_id {
                            if let Some(s) = sm.stop_session(sid, "history_deleted", now) {
                                let _ = store.close_session(&s.session_id, now, "history_deleted");
                            }
                        } else {
                            for s in sm.stop_all("history_deleted", now) {
                                let _ = store.close_session(&s.session_id, now, "history_deleted");
                            }
                        }
                        sync_cap(sm);
                    }
                    match store.delete_data(session_id.as_deref(), delete_packets, delete_metadata) {
                        Ok(report) => IpcResponse::Deleted {
                            report,
                            generation: sm.generation,
                        },
                        Err(e) => reject(sm.generation, "storage_failed", &e.to_string()),
                    }
                }
                IpcRequest::ExportPrepare { session_ids } => {
                    let exp_id = make_opaque_id("exp");
                    let dest = export_dir_h.join(format!("{exp_id}.pcapng"));
                    match store.prepare_export(&session_ids, &dest, now).and_then(|p| p.publish(now)) {
                        Ok(report) => {
                            let total_bytes = std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0);
                            if let Ok(mut eg) = exports_h.lock() {
                                eg.insert(exp_id.clone(), (dest, Instant::now()));
                            }
                            IpcResponse::ExportReady {
                                export_id: exp_id,
                                total_bytes,
                                report,
                                generation: sm.generation,
                            }
                        }
                        Err(e) => reject(sm.generation, "export_failed", &e.to_string()),
                    }
                }
                IpcRequest::ExportReadChunk {
                    export_id,
                    offset,
                    max_bytes,
                } => {
                    let path_opt = exports_h
                        .lock()
                        .ok()
                        .and_then(|eg| eg.get(&export_id).map(|(p, _)| p.clone()));
                    let Some(path) = path_opt else {
                        return reject(sm.generation, "not_found", "Ekspor tidak ditemukan atau kedaluwarsa.");
                    };
                    let want = (max_bytes as usize).clamp(1, 512 * 1024);
                    let res = (|| -> std::io::Result<(Vec<u8>, bool)> {
                        let mut f = std::fs::File::open(&path)?;
                        let len = f.metadata()?.len();
                        f.seek(SeekFrom::Start(offset))?;
                        let mut buf = vec![0u8; want];
                        let n = f.read(&mut buf)?;
                        buf.truncate(n);
                        Ok((buf, offset + n as u64 >= len || n == 0))
                    })();
                    match res {
                        Ok((bytes, eof)) => IpcResponse::ExportData {
                            export_id,
                            offset,
                            data_b64: b64_encode(&bytes),
                            eof,
                            generation: sm.generation,
                        },
                        Err(e) => reject(sm.generation, "export_io", &e.to_string()),
                    }
                }
                IpcRequest::ExportClose { export_id } => {
                    if let Ok(mut eg) = exports_h.lock()
                        && let Some((p, _)) = eg.remove(&export_id)
                    {
                        let _ = std::fs::remove_file(p);
                    }
                    IpcResponse::Ack {
                        ok: true,
                        session_id: None,
                        message: "Ekspor ditutup.".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::ListFlows {
                    session_id,
                    query,
                    protos,
                    state_filter,
                    limit,
                    cursor,
                    offset,
                } => {
                    let (rows, total, next_cursor, has_more) = store
                        .list_flows_paged(
                            session_id.as_deref(),
                            query.as_deref().unwrap_or(""),
                            &protos,
                            state_filter.as_deref().unwrap_or(""),
                            limit.min(500),
                            cursor,
                            offset,
                        )
                        .unwrap_or_default();
                    IpcResponse::Flows {
                        rows,
                        total,
                        next_cursor,
                        has_more,
                        generation: sm.generation,
                    }
                }
                IpcRequest::ListDomains {
                    session_id,
                    query,
                    evidence,
                    confidence,
                    limit,
                    cursor,
                    offset,
                } => {
                    let (rows, total, next_cursor, has_more) = store
                        .list_domains_paged(
                            session_id.as_deref(),
                            query.as_deref().unwrap_or(""),
                            evidence.as_deref().unwrap_or(""),
                            confidence.as_deref().unwrap_or(""),
                            limit.min(500),
                            cursor,
                            offset,
                        )
                        .unwrap_or_default();
                    IpcResponse::Domains {
                        rows,
                        total,
                        next_cursor,
                        has_more,
                        generation: sm.generation,
                    }
                }
                IpcRequest::ListPackets {
                    session_id,
                    flow_key,
                    query,
                    protos,
                    proto,
                    limit,
                    cursor,
                    offset,
                } => {
                    let merged_protos: Vec<String> = if !protos.is_empty() {
                        protos
                    } else {
                        proto
                            .as_deref()
                            .unwrap_or("")
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect()
                    };
                    let (rows, total, next_cursor, has_more) = store
                        .list_packets_paged(
                            session_id.as_deref(),
                            flow_key.as_deref().unwrap_or(""),
                            query.as_deref().unwrap_or(""),
                            &merged_protos,
                            limit.min(500),
                            cursor,
                            offset,
                        )
                        .unwrap_or_default();
                    IpcResponse::Packets {
                        rows,
                        total,
                        next_cursor,
                        has_more,
                        generation: sm.generation,
                    }
                }
                IpcRequest::GetPacketDetail {
                    packet_id,
                    max_hex_bytes,
                } => {
                    let max_hex = max_hex_bytes.unwrap_or(4096) as usize;
                    let detail = store
                        .get_packet_detail_with_max(packet_id, now, max_hex)
                        .ok()
                        .flatten();
                    let status = detail
                        .as_ref()
                        .map(|d| d.status.clone())
                        .unwrap_or_else(|| "tidak ditemukan".into());
                    IpcResponse::Packet {
                        detail,
                        status,
                        generation: sm.generation,
                    }
                }
                IpcRequest::ReadHistory {
                    query,
                    source_filter,
                    limit,
                    offset,
                } => {
                    let (sessions, total, has_more) = store
                        .list_sessions_paged(
                            query.as_deref().unwrap_or(""),
                            source_filter.as_deref().unwrap_or(""),
                            limit.min(500),
                            offset,
                            false,
                        )
                        .unwrap_or_default();
                    IpcResponse::History {
                        sessions,
                        total,
                        has_more,
                        generation: sm.generation,
                    }
                }
                IpcRequest::RevokeReadAccess { session_id } => {
                    if sm.stop_session(&session_id, "read_revoked", now).is_some() {
                        let _ = store.close_session(&session_id, now, "read_revoked");
                    }
                    sync_cap(sm);
                    if store.revoke_read_access(&session_id, now).is_err() {
                        return reject(sm.generation, "storage_failed", "Hak baca belum berhasil dicabut.");
                    }
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(session_id),
                        message: "Hak baca dicabut.".into(),
                        generation: sm.generation,
                    }
                }
            }
        };

        let pipe = pipe_name.to_owned();
        let sid = owner_sid.to_owned();
        let server = std::thread::Builder::new()
            .name("network-ipc".into())
            .spawn(move || ipc::run_pipe_server_limited(&pipe, &sid, max_requests, &mut handler))
            .map_err(|e| e.to_string())?;
        while !server.is_finished() && !scm::stopping() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Ok(mut cg) = cap_mutex.lock()
            && let Some(mut c) = cg.take()
        {
            c.shutdown();
        }
        let _ = std::fs::remove_dir_all(&export_dir);
        {
            let mut guard = state
                .lock()
                .map_err(|_| "Kondisi layanan tidak tersedia.")?;
            let (sessions, store) = &mut *guard;
            let now = chrono::Utc::now().timestamp();
            for ended in sessions.stop_all("service_shutdown", now) {
                store
                    .close_session(&ended.session_id, now, "service_shutdown")
                    .map_err(|e| e.to_string())?;
            }
        }
        if server.is_finished() {
            server
                .join()
                .map_err(|_| "Pekerja IPC terhenti.".to_string())?
        } else {
            Ok(())
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (pipe_name, owner_sid, &store, &sm, &caps);
        Err("Windows only".into())
    }
}
