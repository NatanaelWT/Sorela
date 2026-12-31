//! Standalone `sorela-network-service.exe` companion binary (K07).
//! Runs separately with admin rights when installed; enforces user-SID ACL named pipe IPC,
//! `PIPE_REJECT_REMOTE_CLIENTS`, heartbeat 5s watchdog, session/consent policy, and 10 GB rolling archive.
//! Never runs capture without an active authorized session and never bypasses guest isolation checks.

#[path = "../network/core.rs"]
mod core;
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

// Re-export module root expected by `crate::network::...` paths inside shared modules.
mod network {
    pub(crate) use crate::core;
    pub(crate) use crate::pcapng;
    #[cfg(test)]
    pub(crate) use crate::windows_net;
}

use crate::core::{
    IpcRequest, IpcResponse, NETWORK_APP_VERSION, NETWORK_PROTO_VERSION, SessionStateKind,
    SourceKind, pipe_name_for_key,
};
use crate::sessions::SessionManager;
use crate::store::NetworkStore;
use std::path::PathBuf;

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
        // SCM normally runs as LocalSystem. The pipe must belong to the
        // specific desktop account selected by the administrator at install.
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
            return Err("Gagal mendaftarkan SorelaNetworkService ke Windows SCM (jalankan melalui SCM atau gunakan --run-pipe).".into());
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
        let watch = std::sync::Arc::downgrade(&state);
        // ConnectNamedPipe can block forever after the desktop exits. Expire
        // abandoned sessions independently of the next incoming request.
        std::thread::Builder::new()
            .name("network-watchdog".into())
            .spawn(move || {
                let mut last_cleanup = std::time::Instant::now();
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    let Some(state) = watch.upgrade() else {
                        break;
                    };
                    let Ok(mut guard) = state.lock() else {
                        break;
                    };
                    let (sessions, storage) = &mut *guard;
                    let now = chrono::Utc::now().timestamp();
                    for s in sessions.check_heartbeat_expired(now) {
                        let _ = storage.close_session(&s.session_id, now, &s.stop_reason);
                    }
                    if last_cleanup.elapsed().as_secs() >= 300 {
                        let _ = storage.enforce_retention_and_quota(now, 0);
                        last_cleanup = std::time::Instant::now();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        // The pipe ACL selects the Windows account. Bind each granted session
        // to an instance and a specific opt-in cycle of that account.
        let mut owner: Option<(String, String)> = None;
        let control = state.clone();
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
            // Always stop orphaned sessions if desktop heartbeat lapsed > 5 seconds!
            for expired in sm.check_heartbeat_expired(now) {
                let _ = store.close_session(&expired.session_id, now, &expired.stop_reason);
            }
            if sm.active_count() == 0 {
                owner = None;
            }
            let reject = |code: &str, message: &str| IpcResponse::Error {
                code: code.into(),
                message: message.into(),
                generation: sm.generation,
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
                        return reject("wrong_protocol", "Versi aplikasi dan layanan tidak cocok.");
                    }
                    if instance_id.is_empty()
                        || instance_id.len() > 128
                        || owner.as_ref().is_some_and(|(app, _)| app != instance_id)
                    {
                        return reject("wrong_instance", "Sesi dikendalikan oleh aplikasi lain.");
                    }
                    if *generation != sm.generation {
                        return reject("stale_generation", "Status sesi telah berubah.");
                    }
                }
                _ => {}
            }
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
                IpcRequest::GetStatus => IpcResponse::Status {
                    sessions: sm.active_sessions.values().cloned().collect(),
                    storage: store.storage_state().unwrap_or_default(),
                    health: core::CaptureHealth {
                        state: if sm.active_count() > 0 {
                            "active"
                        } else {
                            "idle"
                        }
                        .into(),
                        active_sessions: sm.active_count() as u32,
                        total_dropped: 0,
                        total_truncated: 0,
                        last_gap_reason: String::new(),
                    },
                    generation: sm.generation,
                },
                IpcRequest::Heartbeat {
                    instance_id,
                    session_id,
                    generation,
                } => {
                    if !owner.as_ref().is_some_and(|(app, _)| app == &instance_id)
                        || generation != sm.generation
                        || !sm.active_sessions.contains_key(&session_id)
                    {
                        return reject(
                            "inactive_session",
                            "Sesi layanan sudah berakhir atau berbeda.",
                        );
                    }
                    sm.touch_heartbeat(now);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(session_id),
                        message: "ok".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::StartSession {
                    instance_id,
                    connection_id,
                    source_kind,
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
                    if connection_id.is_empty()
                        || connection_id.len() > 128
                        || owner.as_ref().is_some_and(|(_, key)| key != &connection_id)
                    {
                        return reject(
                            "wrong_connection",
                            "Selesaikan sesi lama sebelum memulai sesi baru.",
                        );
                    }
                    let already_active = sm.has_active_laptop();
                    let ses = match source_kind {
                        SourceKind::Laptop => sm.start_laptop_session(
                            now,
                            SessionStateKind::Limited,
                            "Pemantauan laptop terbatas",
                        ),
                        SourceKind::HotspotClient => {
                            return IpcResponse::Error {
                                code: "isolation_unverified".into(),
                                message:
                                    "Pemisahan tamu hotspot memerlukan uji perangkat fisik tahap 1."
                                        .into(),
                                generation: sm.generation,
                            };
                        }
                    };
                    if !already_active && store.insert_session(&ses, true).is_err() {
                        sm.stop_session(&ses.session_id, "storage_failed", now);
                        return IpcResponse::Error {
                            code: "storage_failed".into(),
                            message: "Sesi tidak dapat disimpan.".into(),
                            generation: sm.generation,
                        };
                    }
                    owner = Some((instance_id, connection_id));
                    sm.touch_heartbeat(now);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(ses.session_id),
                        message: "Sesi terbatas. Paket tidak direkam.".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::StopSession {
                    session_id, reason, ..
                } => {
                    if let Some(s) = sm.stop_session(&session_id, &reason, now) {
                        let _ = store.close_session(&s.session_id, now, &reason);
                    }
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
                    IpcResponse::Ack {
                        ok: true,
                        session_id: None,
                        message: "Semua sesi dihentikan.".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::ListFlows {
                    session_id,
                    query,
                    limit,
                    offset,
                } => {
                    let (rows, total) = store
                        .list_flows(
                            session_id.as_deref(),
                            query.as_deref().unwrap_or(""),
                            now,
                            limit.min(200),
                            offset,
                        )
                        .unwrap_or_default();
                    IpcResponse::Flows {
                        rows,
                        total,
                        generation: sm.generation,
                    }
                }
                IpcRequest::ListDomains {
                    session_id,
                    query,
                    limit,
                    offset,
                } => {
                    let (rows, total) = store
                        .list_domains(
                            session_id.as_deref(),
                            query.as_deref().unwrap_or(""),
                            now,
                            limit.min(200),
                            offset,
                        )
                        .unwrap_or_default();
                    IpcResponse::Domains {
                        rows,
                        total,
                        generation: sm.generation,
                    }
                }
                IpcRequest::ListPackets {
                    session_id,
                    query,
                    proto,
                    limit,
                    offset,
                } => {
                    let (rows, total) = store
                        .list_packets(
                            session_id.as_deref(),
                            query.as_deref().unwrap_or(""),
                            proto.as_deref().unwrap_or(""),
                            now,
                            limit.min(200),
                            offset,
                        )
                        .unwrap_or_default();
                    IpcResponse::Packets {
                        rows,
                        total,
                        generation: sm.generation,
                    }
                }
                IpcRequest::GetPacketDetail { packet_id } => {
                    let detail = store.get_packet_detail(packet_id, now).ok().flatten();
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
                IpcRequest::ReadHistory { limit, offset } => {
                    let (sessions, total) = store
                        .list_sessions(limit.min(200), offset, false)
                        .unwrap_or_default();
                    IpcResponse::History {
                        sessions,
                        total,
                        generation: sm.generation,
                    }
                }
                IpcRequest::RevokeReadAccess { session_id } => {
                    if sm.stop_session(&session_id, "read_revoked", now).is_some() {
                        let _ = store.close_session(&session_id, now, "read_revoked");
                    }
                    if store.revoke_read_access(&session_id, now).is_err() {
                        return IpcResponse::Error {
                            code: "storage_failed".into(),
                            message: "Hak baca belum berhasil dicabut.".into(),
                            generation: sm.generation,
                        };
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
        // A blocked pipe read must not keep SCM from stopping the process.
        // The control thread closes active records before reporting STOPPED.
        let pipe = pipe_name.to_owned();
        let sid = owner_sid.to_owned();
        let server = std::thread::Builder::new()
            .name("network-ipc".into())
            .spawn(move || ipc::run_pipe_server_limited(&pipe, &sid, max_requests, &mut handler))
            .map_err(|e| e.to_string())?;
        while !server.is_finished() && !scm::stopping() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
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
