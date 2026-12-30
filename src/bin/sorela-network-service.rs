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
        let dir = std::env::temp_dir().join(format!("sorela-svc-selftest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = NetworkStore::open(&dir).expect("open network store");
        let caps = windows_net::probe_capabilities(true);
        let _ = std::fs::remove_dir_all(&dir);
        println!(
            "{{\"ok\":true,\"proto_version\":{},\"pktmon\":{},\"hotspot_api\":{},\"db_ready\":{}}}",
            NETWORK_PROTO_VERSION,
            caps.pktmon_available,
            caps.winrt_tethering_available,
            st.storage_state().is_ok()
        );
        return;
    }
    if args.iter().any(|a| a == "--run-pipe" || a == "--service") {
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
                base.join("Sorela").join("NetworkService").join(sanitize_sid(&owner_sid))
            });
        let _ = std::fs::create_dir_all(&data_dir);
        let pipe_name = pipe_name_for_key(&owner_sid);
        if let Err(e) = serve_pipe(&pipe_name, &owner_sid, &data_dir) {
            eprintln!("Sorela Network Service error: {e}");
            std::process::exit(1);
        }
        return;
    }
    println!(
        "Sorela Network Service v{} (proto {})\nUsage: --version | --check | --selftest | --run-pipe [--owner-sid SID] [--data-dir PATH]",
        NETWORK_APP_VERSION, NETWORK_PROTO_VERSION
    );
}

fn sanitize_sid(sid: &str) -> String {
    sid.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect()
}

fn serve_pipe(pipe_name: &str, owner_sid: &str, data_dir: &PathBuf) -> Result<(), String> {
    let mut store = NetworkStore::open(data_dir).map_err(|e| e.to_string())?;
    let mut sm = SessionManager::new(chrono::Utc::now().timestamp());
    let caps = windows_net::probe_capabilities(true);

    #[cfg(target_os = "windows")]
    {
        ipc::run_pipe_server(pipe_name, owner_sid, |req| {
            let now = chrono::Utc::now().timestamp();
            // Always stop orphaned sessions if desktop heartbeat lapsed > 5 seconds!
            for expired in sm.check_heartbeat_expired(now) {
                let _ = store.close_session(&expired.session_id, now, &expired.stop_reason);
            }
            let _ = store.enforce_retention_and_quota(now, 0);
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
                        state: if sm.active_count() > 0 { "active" } else { "idle" }.into(),
                        active_sessions: sm.active_count() as u32,
                        total_dropped: 0,
                        total_truncated: 0,
                        last_gap_reason: String::new(),
                    },
                    generation: sm.generation,
                },
                IpcRequest::Heartbeat { .. } => {
                    sm.touch_heartbeat(now);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: None,
                        message: "ok".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::StartSession {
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
                    let ses = match source_kind {
                        SourceKind::Laptop => sm.start_laptop_session(now, SessionStateKind::Limited, &format!("Layanan siap ({display_label})")),
                        SourceKind::HotspotClient => {
                            return IpcResponse::Error {
                                code: "isolation_unverified".into(),
                                message: "Pemisahan tamu hotspot memerlukan uji perangkat fisik tahap 1.".into(),
                                generation: sm.generation,
                            };
                        }
                    };
                    let _ = store.insert_session(&ses, true);
                    sm.touch_heartbeat(now);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(ses.session_id),
                        message: "Sesi dimulai.".into(),
                        generation: sm.generation,
                    }
                }
                IpcRequest::StopSession { session_id, reason, .. } => {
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
                IpcRequest::ListFlows { session_id, query, limit, offset } => {
                    let (rows, total) = store
                        .list_flows(session_id.as_deref(), query.as_deref().unwrap_or(""), now, limit.min(200), offset)
                        .unwrap_or_default();
                    IpcResponse::Flows { rows, total, generation: sm.generation }
                }
                IpcRequest::ListDomains { session_id, query, limit, offset } => {
                    let (rows, total) = store
                        .list_domains(session_id.as_deref(), query.as_deref().unwrap_or(""), now, limit.min(200), offset)
                        .unwrap_or_default();
                    IpcResponse::Domains { rows, total, generation: sm.generation }
                }
                IpcRequest::ListPackets { session_id, query, proto, limit, offset } => {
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
                    IpcResponse::Packets { rows, total, generation: sm.generation }
                }
                IpcRequest::GetPacketDetail { packet_id } => {
                    let detail = store.get_packet_detail(packet_id, now).ok().flatten();
                    let status = detail.as_ref().map(|d| d.status.clone()).unwrap_or_else(|| "tidak ditemukan".into());
                    IpcResponse::Packet { detail, status, generation: sm.generation }
                }
                IpcRequest::ReadHistory { limit, offset } => {
                    let (sessions, total) = store.list_sessions(limit.min(200), offset, false).unwrap_or_default();
                    IpcResponse::History { sessions, total, generation: sm.generation }
                }
                IpcRequest::RevokeReadAccess { session_id } => {
                    let _ = store.revoke_read_access(&session_id, now);
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(session_id),
                        message: "Hak baca dicabut.".into(),
                        generation: sm.generation,
                    }
                }
            }
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (pipe_name, owner_sid, &mut store, &mut sm, &caps);
        Err("Windows only".into())
    }
}
