//! Sorela Network & Hotspot coordinator for the desktop app.
//! Combines `network.sqlite3`, rolling 10 GB archive, real Windows probes (`GetExtendedTcpTable` +
//! WinRT `NetworkOperatorTetheringManager`), named-pipe client for `sorela-network-service`,
//! consent/session state machine, and deterministic synthetic simulation for `ui-test`.

#![allow(dead_code)]

pub mod core;
pub mod disclosure;
pub mod ipc;
pub mod pcapng;
pub mod sessions;
pub mod store;
pub mod windows_net;

use self::core::{
    Capabilities, DeleteReport, DomainView, ExportReport, FlowView, HotspotClientInfo,
    HotspotState, HotspotStatusView, IpcRequest, IpcResponse, NETWORK_APP_VERSION,
    NETWORK_PROTO_VERSION, PacketDetail, PacketView, RatePoint, SessionStateKind, SessionView,
    SourceKind, StorageState, UsageSummary, make_opaque_id, pipe_name_for_key,
};
use self::disclosure::{AliasBook, PendingDisclosure};
use self::sessions::{PendingConsent, SessionManager};
use self::store::NetworkStore;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub struct NetworkManager {
    pub store: Option<NetworkStore>,
    pub caps: Capabilities,
    pub hotspot: HotspotStatusView,
    pub sessions: SessionManager,
    pub live_flows: Vec<FlowView>,
    pub rates: VecDeque<RatePoint>,
    pub clients: Vec<HotspotClientInfo>,
    pub pending_consent: Option<PendingConsent>,
    pub pending_disclosure: Option<PendingDisclosure>,
    pub aliases: AliasBook,
    pub access_gen: u64,
    pub pipe_name: String,
    pub instance_id: String,
    pub last_status_msg: String,
    pub service_error: String,
    pub simulated: bool,
    pub last_search_query: String,
    base_dir: PathBuf,
}

impl NetworkManager {
    pub fn new(base_dir: &Path, simulated: bool) -> Self {
        let now = chrono::Utc::now().timestamp();
        let store = NetworkStore::open(base_dir).ok();
        let sid = if simulated {
            "S-1-5-21-SIMULATED".to_string()
        } else {
            windows_net::current_user_sid_string()
        };
        let pipe_name = pipe_name_for_key(&sid);
        let mut mgr = Self {
            store,
            caps: Capabilities::default(),
            hotspot: HotspotStatusView {
                state: Some(HotspotState::Unknown),
                state_raw: "Unknown".into(),
                control_supported: false,
                reason: "Menunggu pemeriksaan Windows…".into(),
                ..Default::default()
            },
            sessions: SessionManager::new(now),
            live_flows: Vec::new(),
            rates: VecDeque::with_capacity(40),
            clients: Vec::new(),
            pending_consent: None,
            pending_disclosure: None,
            aliases: AliasBook::default(),
            access_gen: 1,
            pipe_name,
            instance_id: make_opaque_id("ui"),
            last_status_msg: "Siap (pemantauan laptop mati).".into(),
            service_error: String::new(),
            simulated,
            last_search_query: String::new(),
            base_dir: base_dir.to_path_buf(),
        };
        if simulated {
            mgr.seed_simulation(now);
        } else {
            mgr.caps = windows_net::probe_capabilities(false);
            mgr.refresh_service_handshake();
        }
        mgr
    }

    pub fn refresh_service_handshake(&mut self) {
        if self.simulated {
            return;
        }
        let req = IpcRequest::Hello {
            proto_version: NETWORK_PROTO_VERSION,
            app_version: NETWORK_APP_VERSION.into(),
            instance_id: self.instance_id.clone(),
        };
        match ipc::send_request(&self.pipe_name, &req) {
            Ok(IpcResponse::HelloAck { compatible, reason, service_version, .. }) => {
                self.caps.service_connected = compatible;
                self.caps.service_version = service_version;
                self.service_error = if compatible { String::new() } else { reason };
                if compatible {
                    self.caps.laptop_capture = self.caps.pktmon_available;
                    self.caps.full_packet_capture = self.caps.pktmon_available;
                }
            }
            Ok(_) => {
                self.caps.service_connected = false;
                self.service_error = "Respons layanan tidak dikenali.".into();
            }
            Err(e) => {
                self.caps.service_connected = false;
                self.service_error = e;
            }
        }
    }

    pub fn refresh_live(&mut self, laptop_enabled: bool, rx_mbps: f64, tx_mbps: f64) {
        let now = chrono::Utc::now().timestamp();
        self.rates.push_back(RatePoint { ts: now, rx_mbps, tx_mbps });
        while self.rates.len() > 36 {
            self.rates.pop_front();
        }
        if self.simulated {
            return;
        }
        self.caps = windows_net::probe_capabilities(self.caps.service_connected);
        let hs = windows_net::query_hotspot_status();
        let obs: Vec<(String, Option<String>, Option<String>)> = hs
            .clients
            .iter()
            .map(|c| (c.display_name.clone(), c.ip.clone(), c.mac.clone()))
            .collect();
        let hs_on = hs.state == Some(HotspotState::On);
        let (reconciled, ended) = self.sessions.reconcile_hotspot_clients(hs_on, &obs, now);
        self.clients = reconciled;
        self.hotspot = hs;
        self.hotspot.clients = self.clients.clone();
        if let Some(ref st) = self.store {
            for s in ended {
                let _ = st.close_session(&s.session_id, now, &s.stop_reason);
            }
        }
        if laptop_enabled {
            let state = if self.caps.service_connected && self.caps.laptop_capture {
                SessionStateKind::Recording
            } else {
                SessionStateKind::Limited
            };
            if let Some(ses) = self.sessions.maybe_auto_start_laptop(true, now, state) {
                if let Some(ref st) = self.store {
                    let _ = st.insert_session(&ses, true);
                }
            }
        }
        // Always refresh real TCP/UDP socket table (non-admin safe read-only!)
        self.live_flows = windows_net::list_laptop_connections(120);
        if self.caps.service_connected && self.sessions.active_count() > 0 {
            let _ = ipc::send_request(
                &self.pipe_name,
                &IpcRequest::Heartbeat {
                    instance_id: self.instance_id.clone(),
                    generation: self.sessions.generation,
                },
            );
        }
    }

    pub fn set_laptop_monitor(&mut self, enabled: bool) {
        let now = chrono::Utc::now().timestamp();
        if enabled {
            let state = if self.caps.service_connected && self.caps.laptop_capture {
                SessionStateKind::Recording
            } else {
                SessionStateKind::Limited
            };
            let reason = if self.caps.service_connected {
                ""
            } else {
                "Paket tidak direkam: layanan Sorela Network Service belum terpasang. Menampilkan tabel koneksi lokal."
            };
            let ses = self.sessions.start_laptop_session(now, state, reason);
            if let Some(ref st) = self.store {
                let _ = st.insert_session(&ses, true);
            }
            self.last_status_msg = if state == SessionStateKind::Recording {
                "Pemantauan laptop aktif (merekam).".into()
            } else {
                "Pemantauan laptop terbatas (tabel koneksi aktif; paket menunggu layanan admin).".into()
            };
        } else {
            let laptop_ids: Vec<String> = self
                .sessions
                .active_sessions
                .iter()
                .filter(|(_, s)| s.source_kind == SourceKind::Laptop)
                .map(|(k, _)| k.clone())
                .collect();
            for id in laptop_ids {
                if let Some(s) = self.sessions.stop_session(&id, "user_disabled", now) {
                    if let Some(ref st) = self.store {
                        let _ = st.close_session(&s.session_id, now, "user_disabled");
                    }
                }
            }
            self.last_status_msg = "Pemantauan laptop dimatikan.".into();
        }
    }

    pub fn toggle_hotspot(&mut self, enable: bool) -> Result<(), String> {
        let now = chrono::Utc::now().timestamp();
        if self.simulated {
            self.hotspot.state = Some(if enable { HotspotState::On } else { HotspotState::Off });
            self.hotspot.state_raw = if enable { "On" } else { "Off" }.into();
            if !enable {
                let (_, ended) = self.sessions.reconcile_hotspot_clients(false, &[], now);
                if let Some(ref st) = self.store {
                    for s in ended {
                        let _ = st.close_session(&s.session_id, now, "hotspot_off");
                    }
                }
                for c in &mut self.clients {
                    c.authorized = false;
                    c.active_session_id = None;
                }
            } else {
                self.hotspot.clients = self.clients.clone();
            }
            self.last_status_msg = if enable {
                "Hotspot dinyalakan. Klien baru mulai pada status Dasar."
            } else {
                "Hotspot dimatikan. Semua sesi klien berakhir; sesi laptop tetap sesuai pengaturannya."
            }
            .into();
            return Ok(());
        }
        let next = windows_net::set_hotspot_enabled(enable)?;
        self.hotspot = next;
        if !enable {
            let (_, ended) = self.sessions.reconcile_hotspot_clients(false, &[], now);
            if let Some(ref st) = self.store {
                for s in ended {
                    let _ = st.close_session(&s.session_id, now, "hotspot_off");
                }
            }
        }
        Ok(())
    }

    pub fn open_consent_for_client(&mut self, connection_id: &str) -> Result<PendingConsent, String> {
        let c = self
            .clients
            .iter()
            .find(|x| x.connection_id == connection_id)
            .ok_or_else(|| "Perangkat tidak lagi terhubung.".to_string())?;
        let pend = PendingConsent {
            connection_id: c.connection_id.clone(),
            display_name: c.display_name.clone(),
            ip: c.ip.clone(),
            mac: c.mac.clone(),
            opened_at: chrono::Utc::now().timestamp(),
        };
        self.pending_consent = Some(pend.clone());
        Ok(pend)
    }

    pub fn confirm_pending_consent(&mut self) -> Result<SessionView, String> {
        let pend = self
            .pending_consent
            .take()
            .ok_or_else(|| "Tidak ada dialog izin aktif.".to_string())?;
        let now = chrono::Utc::now().timestamp();
        let state = if self.caps.hotspot_isolation_verified && self.caps.service_connected {
            SessionStateKind::Recording
        } else {
            SessionStateKind::Limited
        };
        let ses = self.sessions.grant_client_consent(&pend, &self.clients, now, state)?;
        if let Some(ref st) = self.store {
            let _ = st.insert_session(&ses, true);
        }
        for c in &mut self.clients {
            if c.connection_id == ses.connection_id {
                c.authorized = true;
                c.active_session_id = Some(ses.session_id.clone());
            }
        }
        self.hotspot.clients = self.clients.clone();
        self.last_status_msg = format!(
            "Izin {} dicatat ({}).",
            ses.display_label,
            state.label_id()
        );
        Ok(ses)
    }

    pub fn revoke_client_consent(&mut self, connection_id: &str) {
        let now = chrono::Utc::now().timestamp();
        let sid = self
            .sessions
            .active_sessions
            .values()
            .find(|s| s.connection_id == connection_id)
            .map(|s| s.session_id.clone());
        if let Some(id) = sid {
            if let Some(s) = self.sessions.stop_session(&id, "consent_revoked", now) {
                if let Some(ref st) = self.store {
                    let _ = st.close_session(&s.session_id, now, "consent_revoked");
                }
            }
        }
        for c in &mut self.clients {
            if c.connection_id == connection_id {
                c.authorized = false;
                c.active_session_id = None;
            }
        }
        self.hotspot.clients = self.clients.clone();
        self.last_status_msg = "Izin dicabut. Perangkat kembali ke status Dasar (Wi-Fi tetap tersambung).".into();
    }

    /// K06: Stops recording sessions cleanly; NEVER turns off hotspot or internet!
    pub fn stop_all_recording(&mut self, reason: &str) -> usize {
        let now = chrono::Utc::now().timestamp();
        let stopped = self.sessions.stop_all(reason, now);
        if let Some(ref st) = self.store {
            for s in &stopped {
                let _ = st.close_session(&s.session_id, now, reason);
            }
        }
        for c in &mut self.clients {
            c.authorized = false;
            c.active_session_id = None;
        }
        self.hotspot.clients = self.clients.clone();
        if self.caps.service_connected {
            let _ = ipc::send_request(
                &self.pipe_name,
                &IpcRequest::StopAll {
                    request_id: make_opaque_id("stop"),
                    reason: reason.into(),
                    generation: self.sessions.generation,
                },
            );
        }
        self.last_status_msg = "Perekaman dihentikan. Internet dan hotspot tetap aktif.".into();
        stopped.len()
    }

    pub fn revoke_session_read_access(&mut self, session_id: &str) {
        self.access_gen = self.access_gen.wrapping_add(1);
        self.pending_disclosure = None;
        if let Some(ref st) = self.store {
            let _ = st.revoke_read_access(session_id, chrono::Utc::now().timestamp());
        }
        self.last_status_msg = "Hak baca riwayat dicabut.".into();
    }

    pub fn known_device_aliases(&mut self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        for c in &self.clients {
            let alias = self.aliases.alias_for(&c.display_name, false);
            pairs.push((c.display_name.clone(), alias));
        }
        if let Some(ref st) = self.store {
            if let Ok((sessions, _)) = st.list_sessions(50, 0, true) {
                for s in sessions {
                    if s.source_kind == SourceKind::HotspotClient {
                        let alias = self.aliases.alias_for(&s.display_label, false);
                        pairs.push((s.display_label, alias));
                    }
                }
            }
        }
        pairs
    }

    pub fn storage_state(&self) -> StorageState {
        self.store
            .as_ref()
            .and_then(|s| s.storage_state().ok())
            .unwrap_or_else(|| StorageState {
                quota_bytes: core::PACKET_QUOTA_BYTES,
                ..Default::default()
            })
    }

    pub fn list_flows_combined(&self, session_id: Option<&str>, query: &str) -> Vec<FlowView> {
        let now = chrono::Utc::now().timestamp();
        let mut rows = self
            .store
            .as_ref()
            .and_then(|s| s.list_flows(session_id, query, now, 120, 0).ok())
            .map(|(v, _)| v)
            .unwrap_or_default();
        if session_id.is_none() && !self.live_flows.is_empty() {
            let q_low = query.trim().to_ascii_lowercase();
            for f in &self.live_flows {
                if q_low.is_empty()
                    || f.remote_ip.to_ascii_lowercase().contains(&q_low)
                    || f.proto.to_ascii_lowercase().contains(&q_low)
                    || f.app_name.as_deref().unwrap_or("").to_ascii_lowercase().contains(&q_low)
                {
                    rows.push(f.clone());
                }
            }
        }
        rows
    }

    pub fn list_domains(&self, session_id: Option<&str>, query: &str) -> Vec<DomainView> {
        let now = chrono::Utc::now().timestamp();
        self.store
            .as_ref()
            .and_then(|s| s.list_domains(session_id, query, now, 120, 0).ok())
            .map(|(v, _)| v)
            .unwrap_or_default()
    }

    pub fn list_packets(&self, session_id: Option<&str>, query: &str, proto: &str) -> Vec<PacketView> {
        let now = chrono::Utc::now().timestamp();
        self.store
            .as_ref()
            .and_then(|s| s.list_packets(session_id, query, proto, now, 150, 0).ok())
            .map(|(v, _)| v)
            .unwrap_or_default()
    }

    pub fn packet_detail(&self, packet_id: i64) -> Option<PacketDetail> {
        let now = chrono::Utc::now().timestamp();
        self.store
            .as_ref()
            .and_then(|s| s.get_packet_detail(packet_id, now).ok().flatten())
    }

    pub fn list_history(&self) -> Vec<SessionView> {
        self.store
            .as_ref()
            .and_then(|s| s.list_sessions(100, 0, false).ok())
            .map(|(v, _)| v)
            .unwrap_or_default()
    }

    pub fn guest_count(&self) -> u32 {
        self.clients.iter().filter(|c| !c.authorized).count() as u32
    }

    pub fn usage_summary(&self, start_ts: i64, end_ts: i64) -> UsageSummary {
        self.store
            .as_ref()
            .and_then(|s| s.usage_summary(start_ts, end_ts, self.guest_count()).ok())
            .unwrap_or_default()
    }

    pub fn export_pcapng(&self, session_ids: &[String], dest: &Path) -> Result<ExportReport, String> {
        let st = self.store.as_ref().ok_or_else(|| "Database jaringan tidak tersedia.".to_string())?;
        st.export_pcapng(session_ids, dest, chrono::Utc::now().timestamp())
            .map_err(|e| e.to_string())
    }

    pub fn delete_data(&mut self, session_id: Option<&str>, packets: bool, metadata: bool) -> Result<DeleteReport, String> {
        self.access_gen = self.access_gen.wrapping_add(1);
        self.pending_disclosure = None;
        let st = self.store.as_mut().ok_or_else(|| "Database jaringan tidak tersedia.".to_string())?;
        st.delete_data(session_id, packets, metadata).map_err(|e| e.to_string())
    }

    /// Seed realistic synthetic data matching Ch. 10 examples (Laptop 120 MB, HP A 480 MB, HP B guest).
    fn seed_simulation(&mut self, now: i64) {
        self.caps = windows_net::probe_capabilities(true);
        let rates = [18.0, 22.0, 25.0, 20.0, 31.0, 48.2, 42.0, 36.5, 29.0, 24.0, 38.0, 44.0];
        for (i, &rx) in rates.iter().enumerate() {
            self.rates.push_back(RatePoint {
                ts: now - ((rates.len() - i) as i64 * 10),
                rx_mbps: rx,
                tx_mbps: (rx * 0.13).max(0.8),
            });
        }
        let s_lap = SessionView {
            session_id: "S-0007".into(),
            source_kind: SourceKind::Laptop,
            connection_id: "conn-laptop-sim".into(),
            display_label: "Laptop".into(),
            ip: None,
            mac: None,
            started_at: now - 7200,
            ended_at: None,
            state: SessionStateKind::Recording,
            stop_reason: String::new(),
            quality: "ok".into(),
            read_revoked: false,
            rx_bytes: Some(120_000_000),
            tx_bytes: Some(14_000_000),
            pkts_captured: 3,
            pkts_dropped: 0,
            pkts_truncated: 1,
            packet_status: "tersedia".into(),
            retention_until: None,
        };
        let s_hpa = SessionView {
            session_id: "S-0008".into(),
            source_kind: SourceKind::HotspotClient,
            connection_id: "conn-hpa-sim".into(),
            display_label: "HP A".into(),
            ip: Some("192.168.137.12".into()),
            mac: Some("AA:BB:CC:00:00:0A".into()),
            started_at: now - 720,
            ended_at: None,
            state: SessionStateKind::Recording,
            stop_reason: String::new(),
            quality: "ok".into(),
            read_revoked: false,
            rx_bytes: Some(480_000_000),
            tx_bytes: Some(36_000_000),
            pkts_captured: 3,
            pkts_dropped: 0,
            pkts_truncated: 2,
            packet_status: "tersedia".into(),
            retention_until: None,
        };
        self.sessions.active_sessions.insert(s_lap.session_id.clone(), s_lap.clone());
        self.sessions.active_sessions.insert(s_hpa.session_id.clone(), s_hpa.clone());
        self.sessions.laptop_auto_started_this_run = true;
        self.clients = vec![
            HotspotClientInfo {
                connection_id: "conn-hpa-sim".into(),
                display_name: "HP A".into(),
                ip: Some("192.168.137.12".into()),
                mac: Some("AA:BB:CC:00:00:0A".into()),
                connected_since: now - 720,
                rx_bytes: Some(480_000_000),
                tx_bytes: Some(36_000_000),
                authorized: true,
                needs_reconfirm: false,
                active_session_id: Some("S-0008".into()),
            },
            HotspotClientInfo {
                connection_id: "conn-hpb-sim".into(),
                display_name: "HP B".into(),
                ip: Some("192.168.137.15".into()),
                mac: Some("AA:BB:CC:00:00:0B".into()),
                connected_since: now - 540,
                rx_bytes: None,
                tx_bytes: None,
                authorized: false,
                needs_reconfirm: false,
                active_session_id: None,
            },
        ];
        self.hotspot = HotspotStatusView {
            state: Some(HotspotState::On),
            state_raw: "On".into(),
            client_count: Some(2),
            max_clients: Some(8),
            control_supported: true,
            reason: String::new(),
            clients: self.clients.clone(),
        };
        if let Some(ref mut st) = self.store {
            let _ = st.insert_session(&s_lap, true);
            let _ = st.insert_session(&s_hpa, true);
            let _ = st.add_flow(&FlowView {
                flow_id: "F-L1".into(),
                session_id: "S-0007".into(),
                source_label: "Laptop".into(),
                source_kind: "laptop".into(),
                started_at: now - 600,
                ended_at: now - 60,
                local_ip: "192.168.1.10".into(),
                local_port: 51200,
                remote_ip: "203.0.113.20".into(),
                remote_port: 443,
                proto: "TCP".into(),
                app_name: Some("browser.exe".into()),
                rx_bytes: Some(74_000_000),
                tx_bytes: Some(8_000_000),
                quality: "ok".into(),
            });
            let _ = st.add_flow(&FlowView {
                flow_id: "F-L2".into(),
                session_id: "S-0007".into(),
                source_label: "Laptop".into(),
                source_kind: "laptop".into(),
                started_at: now - 500,
                ended_at: now - 40,
                local_ip: "192.168.1.10".into(),
                local_port: 51208,
                remote_ip: "203.0.113.44".into(),
                remote_port: 443,
                proto: "TCP".into(),
                app_name: Some("sync.exe".into()),
                rx_bytes: Some(31_000_000),
                tx_bytes: Some(6_000_000),
                quality: "ok".into(),
            });
            let _ = st.add_flow(&FlowView {
                flow_id: "F-A1".into(),
                session_id: "S-0008".into(),
                source_label: "HP A".into(),
                source_kind: "hotspot_client".into(),
                started_at: now - 600,
                ended_at: now - 10,
                local_ip: "192.168.137.12".into(),
                local_port: 49902,
                remote_ip: "203.0.113.20".into(),
                remote_port: 443,
                proto: "UDP".into(),
                app_name: None,
                rx_bytes: Some(480_000_000),
                tx_bytes: Some(36_000_000),
                quality: "ok".into(),
            });
            let _ = st.add_domain("S-0007", Some("F-L1"), now - 200, "api.example", "dns", "perkiraan");
            let _ = st.add_domain("S-0008", Some("F-A1"), now - 180, "media.example", "sni", "terlihat");
            let _ = st.add_domain("S-0008", None, now - 120, "203.0.113.77", "ip_only", "tidak terlihat");
            let pkt1 = pcapng::build_synthetic_ipv4_udp(
                std::net::Ipv4Addr::new(192, 168, 137, 12),
                std::net::Ipv4Addr::new(203, 0, 113, 20),
                49902,
                443,
                b"QUIC-SYNTHETIC-ENCRYPTED-STREAM-001",
            );
            let pkt2 = pcapng::build_synthetic_ipv4_udp(
                std::net::Ipv4Addr::new(203, 0, 113, 20),
                std::net::Ipv4Addr::new(192, 168, 137, 12),
                443,
                49902,
                b"ACK",
            );
            let _ = st.write_packet_segment(
                "S-0008",
                now,
                &[
                    ((now - 180) * 1_000_000, 1250, pkt1.clone()),
                    ((now - 179) * 1_000_000, 1250, pkt1),
                    ((now - 178) * 1_000_000, pkt2.len() as u32, pkt2),
                ],
            );
        }
        self.last_status_msg = "Simulasi aktif: Laptop & HP A merekam, HP B tamu (Dasar).".into();
    }
}
