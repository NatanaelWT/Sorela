//! Sorela Network & Hotspot coordinator for the desktop app.
//! Combines `network.sqlite3`, rolling 10 GB archive, real Windows probes (`GetExtendedTcpTable` +
//! WinRT `NetworkOperatorTetheringManager`), named-pipe client for `sorela-network-service`,
//! consent/session state machine, and deterministic synthetic simulation for `ui-test`.

#![allow(dead_code)]

pub mod core;
pub mod disclosure;
pub mod dissect;
pub mod ipc;
pub mod pcapng;
mod service_link;
pub mod sessions;
pub mod store;
pub mod windows_net;
pub mod worker;
use std::time::{Duration, Instant};

use self::core::{
    Capabilities, DeleteReport, DomainView, ExportReport, FlowView, HotspotClientInfo,
    HotspotState, HotspotStatusView, PacketDetail, PacketView, RatePoint, SessionStateKind,
    SessionView, SourceKind, StorageState, UsageSummary, make_opaque_id, pipe_name_for_key,
};
use self::disclosure::{AliasBook, PendingDisclosure};
use self::sessions::{PendingConsent, SessionManager};
use self::store::NetworkStore;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct HotspotMeter {
    previous: Option<(core::HotspotCounters, i64)>,
    pub since: i64,
    pub totals: Option<(u64, u64)>,
}

impl HotspotMeter {
    /// Return true if the private link changed or its counters went backwards.
    /// An initial sample is only a baseline, never a measured zero.
    fn observe(&mut self, reading: Option<core::HotspotCounters>, now: i64) -> bool {
        let old = self.previous.take();
        self.previous = reading.map(|sample| (sample, now));
        if let (Some((before, at)), Some(after)) = (old, reading)
            && before.luid == after.luid
            && (0..=6).contains(&now.saturating_sub(at))
            && let Some(from_clients) = after.incoming.checked_sub(before.incoming)
            && let Some(to_clients) = after.outgoing.checked_sub(before.outgoing)
        {
            let (rx, tx) = self.totals.unwrap_or_default();
            self.totals = Some((
                rx.saturating_add(from_clients),
                tx.saturating_add(to_clients),
            ));
            return false;
        }
        self.since = now;
        self.totals = None;
        old.is_some()
    }
}

pub struct NetworkManager {
    pub store: Option<NetworkStore>,
    pub caps: Capabilities,
    pub hotspot: HotspotStatusView,
    pub hotspot_meter: HotspotMeter,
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
    sampler: worker::Worker<worker::Probe, worker::Sample>,
    service: service_link::ServiceLink,
    pub service_session_active: bool,
    pub service_checked: bool,
    pub capture_health: core::CaptureHealth,
    confirmed_sessions: std::collections::HashSet<String>,
    reader: worker::Worker<worker::Selection, Result<worker::Panel, String>>,
    next_panel: Option<worker::Selection>,
    export: Option<std::sync::mpsc::Receiver<(u64, Result<(PathBuf, PathBuf, ExportReport), String>)>>,
    last_check: Option<Instant>,
    last_sample: Option<i64>,
    queued_toggle: Option<bool>,
    pub toggling: bool,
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
        let pipe_name = if sid.is_empty() {
            String::new()
        } else {
            pipe_name_for_key(&sid)
        };
        let instance_id = make_opaque_id("ui");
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
            hotspot_meter: HotspotMeter::default(),
            sessions: SessionManager::new(now),
            live_flows: Vec::new(),
            rates: VecDeque::with_capacity(40),
            clients: Vec::new(),
            pending_consent: None,
            pending_disclosure: None,
            aliases: AliasBook::default(),
            access_gen: 1,
            sampler: worker::samplers(base_dir.to_owned()),
            confirmed_sessions: Default::default(),
            service: service_link::ServiceLink::new(pipe_name.clone(), instance_id.clone()),
            service_session_active: false,
            service_checked: simulated,
            capture_health: core::CaptureHealth::default(),
            reader: worker::reader(base_dir.to_owned()),
            next_panel: None,
            export: None,
            last_check: None,
            last_sample: None,
            queued_toggle: None,
            toggling: false,
            pipe_name,
            instance_id,
            last_status_msg: "Siap (pemantauan laptop mati).".into(),
            service_error: String::new(),
            simulated,
            last_search_query: String::new(),
            base_dir: base_dir.to_path_buf(),
        };
        if simulated {
            mgr.seed_simulation(now);
        } else {
            mgr.caps.laptop_connections = true;
            mgr.caps.pcapng_export = true;
            mgr.caps.limitations=vec!["Laju adaptor mencakup trafik bersama. Perekaman paket belum aktif. Konten HTTPS tetap terenkripsi.".into()];
        }
        mgr
    }

    pub fn request_live(&mut self, rx_bps: u64, tx_bps: u64) {
        if self.simulated {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        self.rates.push_back(RatePoint {
            ts: now,
            rx_mbps: rx_bps as f64 * 8.0 / 1_000_000.0,
            tx_mbps: tx_bps as f64 * 8.0 / 1_000_000.0,
        });
        while self.rates.len() > 36 {
            self.rates.pop_front();
        }
        self.submit_probe();
        let active = self.sessions.active_count() > 0;
        let check_interval = Duration::from_secs(if self.caps.service_connected { 12 } else { 2 });
        if active
            || self
                .last_check
                .is_none_or(|t| t.elapsed() >= check_interval)
        {
            self.sync_service("refresh");
        }
    }

    pub fn sync_service(&mut self, reason: &str) {
        if self.simulated {
            return;
        }
        let desired: Vec<service_link::DesiredSession> = self
            .sessions
            .active_sessions
            .values()
            .filter(|s| !s.read_revoked)
            .map(|s| service_link::DesiredSession {
                local_id: s.session_id.clone(),
                source_kind: s.source_kind,
                connection_id: s.connection_id.clone(),
                display_label: s.display_label.clone(),
                ip: s.ip.clone(),
                mac: s.mac.clone(),
            })
            .collect();
        if desired.is_empty() {
            self.service_session_active = false;
        }
        self.service.request(desired, reason);
        self.last_check = Some(Instant::now());
    }

    fn submit_probe(&mut self) {
        let laptop = self
            .sessions
            .active_sessions
            .values()
            .find(|s| s.source_kind == SourceKind::Laptop && !s.read_revoked)
            .map(|s| s.session_id.clone());
        if self.sampler.submit(worker::Probe {
            check_guest_loss: self.pending_consent.is_none()
                && !self.clients.is_empty()
                && self
                    .clients
                    .iter()
                    .all(|c| c.needs_reconfirm && !c.authorized),
            target: self.queued_toggle,
            laptop,
            generation: self.sessions.generation,
        }) {
            self.queued_toggle = None;
        }
    }

    pub fn request_panel(&mut self, selection: worker::Selection) -> Option<worker::Panel> {
        if self.simulated {
            return worker::Panel::read(self.store.as_ref()?, selection, true).ok();
        }
        if matches!(selection.tab, 2 | 3) {
            self.next_panel = None;
            return None;
        }
        if !self.reader.submit(selection.clone()) {
            self.next_panel = Some(selection);
        }
        None
    }

    pub fn take_panel(&mut self) -> Option<worker::Panel> {
        let result = self.reader.take()?;
        if let Some(q) = self.next_panel.take() {
            self.reader.submit(q);
        }
        match result {
            Ok(panel) => Some(panel),
            Err(_) => {
                self.last_status_msg = "Riwayat jaringan belum dapat dibaca.".into();
                None
            }
        }
    }

    pub fn drain_live(&mut self) -> bool {
        if self.simulated {
            return false;
        }
        let mut changed = false;
        if let Some(result) = self.service.take() {
            self.service_checked = true;
            match result {
                Ok(snap) => {
                    let was_connected = self.caps.service_connected;
                    self.caps = snap.caps;
                    self.caps.service_connected = true;
                    self.caps.service_version = snap.version;
                    self.service_error.clear();
                    self.capture_health = snap.health;
                    self.service_session_active = !snap.sessions.is_empty();
                    self.confirmed_sessions = snap.sessions.iter().map(|(id,_)|id.clone()).collect();
                    // Promote active sessions to Recording and sync live captured byte counts + DHCP hostnames.
                    for (local_id, remote) in snap.sessions {
                        if let Some(ses) = self.sessions.active_sessions.get_mut(&local_id) {
                            ses.state = remote.state;
                            ses.stop_reason = remote.stop_reason;
                            ses.quality = remote.quality;
                            if remote.rx_bytes.is_some() {
                                ses.rx_bytes = remote.rx_bytes;
                            }
                            if remote.tx_bytes.is_some() {
                                ses.tx_bytes = remote.tx_bytes;
                            }
                            ses.pkts_captured = remote.pkts_captured;
                            ses.pkts_dropped = remote.pkts_dropped;
                            ses.pkts_truncated = remote.pkts_truncated;
                            if !remote.display_label.is_empty()
                                && remote.source_kind == SourceKind::HotspotClient
                                && ses.display_label == "Perangkat Wi-Fi Direct"
                            {
                                ses.display_label = remote.display_label.clone();
                            }
                            if let Some(c) = self
                                .clients
                                .iter_mut()
                                .find(|cl| cl.connection_id == ses.connection_id)
                            {
                                c.rx_bytes = ses.rx_bytes;
                                c.tx_bytes = ses.tx_bytes;
                                if ses.display_label != "Perangkat Wi-Fi Direct" {
                                    c.display_name = ses.display_label.clone();
                                }
                            }
                        }
                    }
                    self.hotspot.clients = self.clients.clone();
                    if self.sessions.active_count()>0 {
                        self.last_status_msg = match self.capture_health.state.as_str() {
                            "laptop_paused_hs" => "Paket laptop dijeda selama hotspot aktif. Untuk merekam HP, konfirmasi izin di Perangkat.".into(),
                            "error" if self.capture_health.last_gap_reason.contains("konfirmasi sambungan") => "Menunggu sambungan HP terverifikasi. Coba gunakan internet dari HP.".into(),
                            "error" if self.capture_health.last_gap_reason.contains("Npcap") => "Perekaman dijeda karena Npcap belum bisa membaca adaptor hotspot.".into(),
                            "error" if self.capture_health.last_gap_reason.contains("Filter Packet Monitor lain") => "Perekaman dijeda karena sudah ada filter di Packet Monitor Windows.".into(),
                            "error" => "Perekaman dijeda. Periksa status adaptor dan Packet Monitor Windows.".into(),
                            "active" if !self.capture_health.last_gap_reason.is_empty() => "Perekaman mengalami kendala saat menyimpan paket. Periksa riwayat.".into(),
                            "active" if self.recording_count()>0 => format!("Perekaman paket aktif untuk {} sumber berizin.",self.recording_count()),
                            _ => "Izin tercatat. Menunggu konfirmasi perekaman dari layanan.".into()
                        };
                    } else if !was_connected {
                        self.last_status_msg = "Layanan terhubung. Belum ada sesi perekaman.".into();
                    }
                }
                Err(e) => {
                    self.caps.service_connected = false;
                    self.caps.service_version.clear();
                    self.caps.laptop_capture = false;
                    self.caps.full_packet_capture = false;
                    self.caps.hotspot_isolation_verified = false;
                    self.service_session_active = false;
                    self.confirmed_sessions.clear();
                    self.capture_health=Default::default();
                    self.last_status_msg=if e.to_ascii_lowercase().contains("protokol") {
                        format!("Versi layanan tidak cocok. Perbarui Sorela Network Service ke protokol {}.",core::NETWORK_PROTO_VERSION)
                    } else { "Layanan belum tersambung. Paket belum direkam.".into() };
                    self.service_error = e;
                }
            }
            changed = true;
        }
        let now = chrono::Utc::now().timestamp();
        if self
            .last_sample
            .is_some_and(|t| !(0..=6).contains(&now.saturating_sub(t)))
        {
            self.last_sample = None;
            self.pending_consent = None;
            self.apply_hotspot(
                HotspotStatusView {
                    state: Some(HotspotState::Unknown),
                    reason: "Menunggu data hotspot terbaru.".into(),
                    ..Default::default()
                },
                now,
            );
            self.live_flows.clear();
            changed = true;
        }
        let Some(sample) = self.sampler.take() else {
            return changed;
        };
        if self.queued_toggle.is_some() {
            self.submit_probe();
            return changed;
        }
        if sample.request.target.is_some() {
            self.toggling = false;
        }
        if sample.started.elapsed().as_secs() > 5 && sample.request.target.is_none() {
            self.submit_probe();
            return changed;
        }
        self.last_sample = Some(now);
        if sample.request.generation == self.sessions.generation
            && self.sessions.has_active_laptop()
        {
            self.live_flows = sample.flows;
        } else {
            self.live_flows.clear();
        }
        if sample.observed_empty {
            // Consent may have opened or been confirmed while the worker was
            // checking the transient zero. No grant survives that gap.
            self.pending_consent = None;
            let ended = self
                .sessions
                .handle_network_uncertainty("connection_gap", now);
            self.close_ended(ended, now);
        }
        self.apply_hotspot(sample.hs, now);
        if let Some(error) = sample.error {
            self.last_status_msg = error;
        } else if let Some(target) = sample.request.target {
            self.last_status_msg = match (target, self.hotspot.state) {
                (true, Some(HotspotState::On)) => {
                    "Hotspot aktif. Perangkat baru belum memiliki izin rekam."
                }
                (false, Some(HotspotState::Off)) => "Hotspot mati. Sesi perangkat telah diakhiri.",
                _ => "Menunggu konfirmasi status hotspot Windows.",
            }
            .into();
        }
        true
    }

    pub fn is_recording(&self,sid:&str)->bool {
        if self.simulated {return self.sessions.active_sessions.contains_key(sid);}
        if !self.caps.service_connected || !self.confirmed_sessions.contains(sid)
            || self.capture_health.state!="active" || !self.capture_health.last_gap_reason.is_empty(){return false;}
        self.sessions.active_sessions.get(sid).is_some_and(|s| {
            !s.read_revoked && s.state==SessionStateKind::Recording && match s.source_kind {
                SourceKind::Laptop => self.hotspot.state==Some(HotspotState::Off),
                SourceKind::HotspotClient => self.hotspot.state==Some(HotspotState::On) && self.clients.iter()
                    .any(|c|c.active_session_id.as_deref()==Some(sid) && !c.needs_reconfirm)
            }
        })
    }

    pub fn recording_count(&self)->usize {
        self.sessions.active_sessions.keys().filter(|id|self.is_recording(id)).count()
    }

    fn apply_hotspot(&mut self, mut hs: HotspotStatusView, now: i64) {
        let observations = hs
            .clients
            .iter()
            .map(|c| (c.display_name.clone(), c.ip.clone(), c.mac.clone()))
            .collect::<Vec<_>>();
        let on = hs.state == Some(HotspotState::On);
        // Cache freshness is not device identity. An unchanged MAC/IP pair on
        // the same adapter may transition between Reachable and Stale. The
        // service separately enforces live evidence before each capture.
        let reset = self.hotspot_meter.observe(if on {hs.counters} else {None},now);
        let mut changed_sessions=Vec::new();
        if reset && on {
            self.pending_consent=None;
            changed_sessions=self.sessions.handle_network_uncertainty("adapter_changed",now);
        } else if on {
            for old in &self.clients {
                let Some(next)=hs.clients.iter().find(|n|old.mac.is_some() && old.mac==n.mac) else {continue;};
                if old.ip!=next.ip || next.connected_since>old.connected_since
                    || (next.needs_reconfirm && next.ip.is_none()) {
                    if let Some(ended)=self.sessions.forget_connection(&old.connection_id,now) {
                        changed_sessions.push(ended);
                    }
                }
            }
        }
        let identity_ended=!changed_sessions.is_empty();
        self.close_ended(changed_sessions,now);
        let (mut clients, ended) = self
            .sessions
            .reconcile_hotspot_clients(on, &observations, now);
        for (c, original) in clients.iter_mut().zip(&hs.clients) {
            c.needs_reconfirm = original.needs_reconfirm;
            if original.connected_since>0 && original.connected_since<=now {
                c.connected_since=original.connected_since;
            }
            // Preserve live captured bytes & discovered DHCP name from active service session.
            if let Some(ref sid) = c.active_session_id
                && let Some(ses) = self.sessions.active_sessions.get(sid)
            {
                c.rx_bytes = ses.rx_bytes;
                c.tx_bytes = ses.tx_bytes;
                if ses.display_label != "Perangkat Wi-Fi Direct" {
                    c.display_name = ses.display_label.clone();
                }
            }
        }
        let had_ended = !ended.is_empty();
        self.close_ended(ended, now);
        if had_ended || identity_ended {
            self.sync_service(if identity_ended {"identity_changed"} else {"disconnected"});
        }
        if self
            .pending_consent
            .as_ref()
            .is_some_and(|p| !clients.iter().any(|c| c.connection_id == p.connection_id))
        {
            self.pending_consent = None;
        }
        self.clients = clients;
        hs.clients = self.clients.clone();
        self.hotspot = hs;
    }

    fn close_ended(&self, ended: Vec<SessionView>, now: i64) {
        if let Some(st) = &self.store {
            for s in ended {
                let _ = st.close_session(&s.session_id, now, &s.stop_reason);
            }
        }
    }

    pub fn set_laptop_monitor(&mut self, enabled: bool) {
        let now = chrono::Utc::now().timestamp();
        if enabled {
            if self.sessions.has_active_laptop() {
                return;
            }
            let state = if self.caps.service_connected && self.caps.laptop_capture {
                SessionStateKind::Recording
            } else {
                SessionStateKind::Limited
            };
            let reason = if self.caps.service_connected {
                ""
            } else if !self.service_checked {
                "Menghubungkan ke Sorela Network Service…"
            } else {
                "Paket tidak direkam: layanan Sorela Network Service belum terhubung. Menampilkan tabel koneksi lokal."
            };
            let ses = self.sessions.start_laptop_session(now, state, reason);
            if !self
                .store
                .as_ref()
                .is_some_and(|st| st.insert_session(&ses, true).is_ok())
            {
                self.sessions
                    .stop_session(&ses.session_id, "storage_failed", now);
                self.last_status_msg =
                    "Pemantauan gagal. Penyimpanan jaringan tidak tersedia.".into();
                return;
            }
            self.last_status_msg = if state == SessionStateKind::Recording {
                "Pemantauan laptop aktif (merekam).".into()
            } else if !self.service_checked {
                "Pemantauan laptop aktif. Menghubungkan ke layanan perekam…".into()
            } else {
                "Pemantauan terbatas. Layanan perekam belum terhubung; tabel koneksi lokal tetap ditampilkan.".into()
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
            self.live_flows.clear();
            self.last_status_msg = "Pemantauan laptop dimatikan.".into();
        }
        self.sync_service(if enabled { "opt_in" } else { "user_disabled" });
    }

    pub fn toggle_hotspot(&mut self, enable: bool) -> Result<(), String> {
        let now = chrono::Utc::now().timestamp();
        if self.simulated {
            self.hotspot.state = Some(if enable {
                HotspotState::On
            } else {
                HotspotState::Off
            });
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
            self.hotspot.client_count = Some(if enable { self.clients.len() as u32 } else { 0 });
            if !enable {
                self.hotspot_meter = HotspotMeter::default();
                self.clients.clear();
                self.hotspot.clients.clear();
            }
            self.last_status_msg = if enable {
                "Hotspot dinyalakan. Klien baru mulai pada status Dasar."
            } else {
                "Hotspot dimatikan. Semua sesi klien berakhir; sesi laptop tetap sesuai pengaturannya."
            }
            .into();
            return Ok(());
        }
        if self.toggling || !self.hotspot.control_supported {
            return Err("Tunggu sampai status hotspot tersedia.".into());
        }
        self.queued_toggle = Some(enable);
        self.toggling = true;
        self.pending_consent = None;
        self.live_flows.clear();
        self.last_status_msg = "Menunggu Windows mengubah hotspot…".into();
        self.submit_probe();
        Ok(())
    }

    pub fn open_consent_for_client(
        &mut self,
        connection_id: &str,
    ) -> Result<PendingConsent, String> {
        if self.toggling || self.hotspot.state != Some(HotspotState::On) {
            return Err("Status hotspot berubah. Periksa kembali perangkat.".into());
        }
        let c = self
            .clients
            .iter()
            .find(|x| x.connection_id == connection_id)
            .ok_or_else(|| "Perangkat tidak lagi terhubung.".to_string())?;
        if c.needs_reconfirm && c.ip.is_none() {
            return Err("Perangkat belum terkonfirmasi. Gunakan internet di HP lalu coba lagi.".into());
        }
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
        if !self.simulated
            && (self.toggling
                || self
                    .last_sample
                    .is_none_or(|ts| !(0..=4).contains(&now.saturating_sub(ts))))
        {
            return Err("Status sambungan belum dikonfirmasi. Periksa perangkat kembali.".into());
        }
        if !self.simulated && self.clients.iter().any(|c|c.connection_id==pend.connection_id && c.needs_reconfirm && c.ip.is_none()){
            return Err("Sambungan belum terkonfirmasi. Periksa kembali HP.".into());
        }
        let state = if self.simulated && self.caps.hotspot_isolation_verified && self.caps.service_connected {
            SessionStateKind::Recording
        } else {
            SessionStateKind::Limited
        };
        let ses = self
            .sessions
            .grant_client_consent(&pend, &self.clients, now, state)?;
        if !self
            .store
            .as_ref()
            .is_some_and(|st| st.insert_session(&ses, true).is_ok())
        {
            self.sessions
                .stop_session(&ses.session_id, "storage_failed", now);
            return Err("Izin gagal disimpan. Sesi dibatalkan.".into());
        }
        for c in &mut self.clients {
            if c.connection_id == ses.connection_id {
                c.authorized = true;
                c.active_session_id = Some(ses.session_id.clone());
            }
        }
        self.hotspot.clients = self.clients.clone();
        self.last_status_msg = if state == SessionStateKind::Limited {
            if !self.caps.service_connected {
                format!(
                    "Izin {} tercatat. Hubungkan/perbarui Sorela Network Service (Admin) untuk mulai merekam paket.",
                    ses.display_label
                )
            } else {
                format!(
                    "Izin {} tercatat. Menunggu konfirmasi perekaman dari layanan.",
                    ses.display_label
                )
            }
        } else {
            format!(
                "Izin {} aktif — merekam trafik terisolasi per perangkat.",
                ses.display_label
            )
        };
        if !self.simulated {
            self.sync_service("consent_granted");
        }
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
                c.rx_bytes = None;
                c.tx_bytes = None;
            }
        }
        self.hotspot.clients = self.clients.clone();
        if !self.simulated {
            self.sync_service("consent_revoked");
        }
        self.last_status_msg =
            "Izin dicabut. Perangkat kembali ke status Dasar (Wi-Fi tetap tersambung).".into();
    }

    /// K06: Stops recording sessions cleanly; NEVER turns off hotspot or internet!
    pub fn stop_all_recording(&mut self, reason: &str) -> usize {
        let now = chrono::Utc::now().timestamp();
        self.live_flows.clear();
        self.pending_consent = None;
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
        if !self.simulated && (!stopped.is_empty() || self.service.had_monitor()) {
            self.sync_service(reason);
            if reason == "app_exit" {
                // The Slint event loop has exited. Give the ordered stop a bounded
                // chance to finish before Windows terminates background threads.
                self.service.finish_shutdown();
            }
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
        if !self.simulated && self.caps.service_connected && !self.pipe_name.is_empty() {
            let _ = ipc::send_request(
                &self.pipe_name,
                &core::IpcRequest::RevokeReadAccess {
                    session_id: session_id.to_string(),
                },
            );
        }
        if let Some(s) = self.sessions.active_sessions.get_mut(session_id) {
            s.read_revoked = true;
            self.sync_service("read_revoked");
        }
        self.live_flows.retain(|f| f.session_id != session_id);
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
                    || f.app_name
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&q_low)
                {
                    if !rows.iter().any(|row| row.flow_id == f.flow_id) {
                        rows.push(f.clone());
                    }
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

    pub fn list_packets(
        &self,
        session_id: Option<&str>,
        query: &str,
        proto: &str,
    ) -> Vec<PacketView> {
        let now = chrono::Utc::now().timestamp();
        self.store
            .as_ref()
            .and_then(|s| s.list_packets(session_id, query, proto, now, 150, 0).ok())
            .map(|(v, _)| v)
            .unwrap_or_default()
    }

    pub fn packet_detail(&self, packet_id: i64) -> Option<PacketDetail> {
        self.packet_detail_with_max(packet_id, 4096)
    }

    pub fn packet_detail_with_max(
        &self,
        packet_id: i64,
        max_hex_bytes: usize,
    ) -> Option<PacketDetail> {
        let cap = max_hex_bytes.clamp(256, 65_536) as u32;
        if !self.simulated && self.caps.service_connected && !self.pipe_name.is_empty() {
            if let Ok(core::IpcResponse::Packet { detail: Some(d), .. }) = ipc::send_request(
                &self.pipe_name,
                &core::IpcRequest::GetPacketDetail {
                    packet_id,
                    max_hex_bytes: Some(cap),
                },
            ) {
                return Some(d);
            }
        }
        let now = chrono::Utc::now().timestamp();
        self.store
            .as_ref()
            .and_then(|s| s.get_packet_detail_with_max(packet_id, now, cap as usize).ok().flatten())
    }

    pub fn archive_summary(&self) -> core::ArchiveSummary {
        self.store
            .as_ref()
            .and_then(|s| s.archive_summary().ok())
            .unwrap_or_default()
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

    pub fn start_export(&mut self, dest: PathBuf) -> Result<(), String> {
        self.start_export_sessions(Vec::new(), dest)
    }

    pub fn start_export_sessions(
        &mut self,
        session_ids: Vec<String>,
        dest: PathBuf,
    ) -> Result<(), String> {
        if self.export.is_some() {
            return Err("Ekspor paket masih berjalan.".into());
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let dir = self.base_dir.clone();
        let generation = self.access_gen;
        let use_pipe = (!self.simulated && self.caps.service_connected && !self.pipe_name.is_empty())
            .then(|| self.pipe_name.clone());
        std::thread::Builder::new()
            .name("sorela-network-export".into())
            .spawn(move || {
                let result = if let Some(pipe) = use_pipe {
                    export_via_service(&pipe, &session_ids, &dest)
                } else {
                    let partial = dest.with_file_name(format!(".{}.partial.pcapng", make_opaque_id("sorela-export")));
                    NetworkStore::worker_connection(&dir, false)
                        .and_then(|db| {
                            db.prepare_export(&session_ids, &partial, chrono::Utc::now().timestamp())
                                .and_then(|p| p.publish(chrono::Utc::now().timestamp()))
                        })
                        .map(|mut rep| {
                            rep.path = dest.to_string_lossy().to_string();
                            (partial, dest, rep)
                        })
                        .map_err(|e| e.to_string())
                };
                let _ = tx.send((generation, result));
            })
            .map_err(|e| e.to_string())?;
        self.export = Some(rx);
        Ok(())
    }

    pub fn finish_export(&mut self) -> Option<Result<ExportReport, String>> {
        let result = self.export.as_ref()?.try_recv();
        if matches!(result, Err(std::sync::mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.export = None;
        Some(match result {
            Ok((generation, Ok((partial, _, _)))) if generation != self.access_gen => {
                let _ = std::fs::remove_file(&partial);
                Err("Hak akses berubah. Ekspor dibatalkan.".into())
            }
            Ok((generation, _)) if generation != self.access_gen => {
                Err("Hak akses berubah. Ekspor dibatalkan.".into())
            }
            Ok((_, Ok((partial, dest, mut report)))) => {
                if let Err(e) = std::fs::rename(&partial, &dest) {
                    let _ = std::fs::remove_file(&partial);
                    Err(e.to_string())
                } else {
                    report.path = dest.to_string_lossy().to_string();
                    Ok(report)
                }
            }
            Ok((_, Err(e))) => Err(e),
            Err(_) => Err("Proses ekspor terhenti.".into()),
        })
    }

    pub fn delete_data(
        &mut self,
        session_id: Option<&str>,
        packets: bool,
        metadata: bool,
    ) -> Result<DeleteReport, String> {
        self.access_gen = self.access_gen.wrapping_add(1);
        self.pending_disclosure = None;
        if metadata {
            self.stop_all_recording("history_deleted");
        }
        let mut rep = DeleteReport::default();
        if !self.simulated && self.caps.service_connected && !self.pipe_name.is_empty() {
            if let Ok(core::IpcResponse::Deleted { report, .. }) = ipc::send_request(
                &self.pipe_name,
                &core::IpcRequest::DeleteData {
                    instance_id: self.instance_id.clone(),
                    proto_version: core::NETWORK_PROTO_VERSION,
                    session_id: session_id.map(str::to_string),
                    delete_packets: packets,
                    delete_metadata: metadata,
                },
            ) {
                rep.sessions_affected = report.sessions_affected;
                rep.packets_removed = report.packets_removed;
                rep.metadata_removed = report.metadata_removed;
                rep.files_removed = report.files_removed;
            }
        }
        if let Some(st) = self.store.as_mut() {
            if let Ok(loc) = st.delete_data(session_id, packets, metadata) {
                rep.sessions_affected = rep.sessions_affected.saturating_add(loc.sessions_affected);
                rep.packets_removed = rep.packets_removed.saturating_add(loc.packets_removed);
                rep.metadata_removed = rep.metadata_removed.saturating_add(loc.metadata_removed);
                rep.files_removed = rep.files_removed.saturating_add(loc.files_removed);
            }
        }
        Ok(rep)
    }

    /// Seed realistic synthetic data matching Ch. 10 examples (Laptop 120 MB, HP A 480 MB, HP B guest).
    fn seed_simulation(&mut self, now: i64) {
        self.caps = windows_net::probe_capabilities(true);
        let rates = [
            18.0, 22.0, 25.0, 20.0, 31.0, 48.2, 42.0, 36.5, 29.0, 24.0, 38.0, 44.0,
        ];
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
        self.sessions
            .active_sessions
            .insert(s_lap.session_id.clone(), s_lap.clone());
        self.sessions
            .active_sessions
            .insert(s_hpa.session_id.clone(), s_hpa.clone());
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
        self.hotspot_meter.since = now - 720;
        self.hotspot_meter.totals = Some((36_000_000, 480_000_000));
        self.hotspot = HotspotStatusView {
            counters: None,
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
                app_proto: "HTTPS".into(),
                domain_hint: "api.example".into(),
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
                remote_port: 80,
                proto: "TCP".into(),
                app_proto: "HTTP".into(),
                domain_hint: "cdn.example".into(),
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
                app_proto: "QUIC".into(),
                domain_hint: "media.example".into(),
                app_name: None,
                rx_bytes: Some(480_000_000),
                tx_bytes: Some(36_000_000),
                quality: "ok".into(),
            });
            // Extra historical sessions & flows so infinite-scroll pagination works cleanly in ui-test.
            for idx in 1..=10i64 {
                let sid = format!("S-00{:02}", 20 + idx);
                let is_lap = idx % 2 == 0;
                let s_old = SessionView {
                    session_id: sid.clone(),
                    source_kind: if is_lap { SourceKind::Laptop } else { SourceKind::HotspotClient },
                    connection_id: format!("conn-hist-{idx}"),
                    display_label: if is_lap { "Laptop".into() } else { "HP A".into() },
                    ip: (!is_lap).then(|| "192.168.137.12".into()),
                    mac: (!is_lap).then(|| "AA:BB:CC:00:00:0A".into()),
                    started_at: now - (idx * 86_400) - 3600,
                    ended_at: Some(now - (idx * 86_400)),
                    state: SessionStateKind::Stopped,
                    stop_reason: "session_end".into(),
                    quality: "ok".into(),
                    read_revoked: false,
                    rx_bytes: Some((15 + idx * 7) as u64 * 1_000_000),
                    tx_bytes: Some((2 + idx) as u64 * 1_000_000),
                    pkts_captured: 4,
                    pkts_dropped: 0,
                    pkts_truncated: 0,
                    packet_status: "tersedia".into(),
                    retention_until: None,
                };
                let _ = st.insert_session(&s_old, false);
                let (lp, rp, l4, ap, hint) = match idx % 5 {
                    0 => (51300 + idx as u16, 443, "TCP", "HTTPS", "docs.example"),
                    1 => (51300 + idx as u16, 80, "TCP", "HTTP", "status.example"),
                    2 => (51300 + idx as u16, 853, "TCP", "TLS", "dns.quad9.net"),
                    3 => (51300 + idx as u16, 53, "UDP", "DNS", "api.example"),
                    _ => (51300 + idx as u16, 22, "TCP", "SSH", ""),
                };
                let _ = st.add_flow(&FlowView {
                    flow_id: format!("F-H{idx}"),
                    session_id: sid.clone(),
                    source_label: s_old.display_label.clone(),
                    source_kind: s_old.source_kind.as_str().into(),
                    started_at: now - (idx * 3600) - 300,
                    ended_at: now - (idx * 3600),
                    local_ip: if is_lap { "192.168.1.10".into() } else { "192.168.137.12".into() },
                    local_port: lp,
                    remote_ip: format!("203.0.113.{}", 50 + idx),
                    remote_port: rp,
                    proto: l4.into(),
                    app_proto: ap.into(),
                    domain_hint: hint.into(),
                    app_name: is_lap.then(|| "chrome.exe".into()),
                    rx_bytes: Some((3 + idx * 2) as u64 * 1_000_000),
                    tx_bytes: Some((1 + idx) as u64 * 500_000),
                    quality: "ok".into(),
                });
            }
            let _ = st.add_domain("S-0007", Some("F-L1"), now - 200, "api.example", "dns", "perkiraan");
            let _ = st.add_domain("S-0008", Some("F-A1"), now - 180, "media.example", "sni", "terlihat");
            let _ = st.add_domain("S-0007", Some("F-L2"), now - 150, "cdn.example", "http_host", "terlihat");
            let _ = st.add_domain("S-0008", None, now - 120, "203.0.113.77", "ip_only", "tidak terlihat");
            for idx in 1..=18i64 {
                let (dom, ev, conf) = match idx % 4 {
                    0 => (format!("app{idx}.example"), "sni", "terlihat"),
                    1 => (format!("search{idx}.example"), "dns", "perkiraan"),
                    2 => (format!("static{idx}.example"), "http_host", "terlihat"),
                    _ => (format!("203.0.113.{}", 100 + idx), "ip_only", "tidak terlihat"),
                };
                let _ = st.add_domain("S-0007", None, now - 300 - idx * 35, &dom, ev, conf);
            }

            // Build diverse synthetic L2-L7 packets (140+ total for infinite-scroll QA).
            let wrap_eth = |src_mac: [u8; 6], dst_mac: [u8; 6], ethertype: u16, payload: &[u8]| {
                let mut f = Vec::with_capacity(14 + payload.len());
                f.extend_from_slice(&dst_mac);
                f.extend_from_slice(&src_mac);
                f.extend_from_slice(&ethertype.to_be_bytes());
                f.extend_from_slice(payload);
                f
            };
            let build_tcp_ipv4 = |src: [u8; 4], dst: [u8; 4], sp: u16, dp: u16, flags: u8, payload: &[u8]| {
                let tcp_len = 20 + payload.len();
                let ip_len = (20 + tcp_len) as u16;
                let mut p = Vec::with_capacity(ip_len as usize);
                p.extend_from_slice(&[0x45, 0x00, (ip_len >> 8) as u8, ip_len as u8, 0x33, 0x44, 0x40, 0x00, 64, 6, 0, 0]);
                p.extend_from_slice(&src);
                p.extend_from_slice(&dst);
                p.extend_from_slice(&sp.to_be_bytes());
                p.extend_from_slice(&dp.to_be_bytes());
                p.extend_from_slice(&0x0011_2233u32.to_be_bytes());
                p.extend_from_slice(&0x0044_5566u32.to_be_bytes());
                p.extend_from_slice(&[0x50, flags, 0xFA, 0xF0, 0, 0, 0, 0]);
                p.extend_from_slice(payload);
                p
            };
            let http_req = b"GET /api/v1/status HTTP/1.1\r\nHost: cdn.example\r\nUser-Agent: Sorela/0.32\r\nCookie: sid=rahasia123\r\nAuthorization: Bearer secret999\r\n\r\n";
            let http_ip = build_tcp_ipv4([192, 168, 1, 10], [203, 0, 113, 44], 51208, 80, 0x18, http_req);
            let https_sni = {
                let sni = b"media.example";
                let mut ext = vec![0x00, 0x00];
                let ext_len = (5 + sni.len()) as u16;
                ext.extend_from_slice(&ext_len.to_be_bytes());
                ext.extend_from_slice(&((3 + sni.len()) as u16).to_be_bytes());
                ext.push(0x00);
                ext.extend_from_slice(&(sni.len() as u16).to_be_bytes());
                ext.extend_from_slice(sni);
                let mut hs = vec![0x03, 0x03];
                hs.extend_from_slice(&[0xAB; 32]);
                hs.push(0x00);
                hs.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]);
                hs.extend_from_slice(&[0x01, 0x00]);
                hs.extend_from_slice(&(ext.len() as u16).to_be_bytes());
                hs.extend_from_slice(&ext);
                let mut rec = vec![0x16, 0x03, 0x01];
                rec.extend_from_slice(&((4 + hs.len()) as u16).to_be_bytes());
                rec.push(0x01);
                let hl = hs.len();
                rec.extend_from_slice(&[((hl >> 16) & 0xFF) as u8, ((hl >> 8) & 0xFF) as u8, (hl & 0xFF) as u8]);
                rec.extend_from_slice(&hs);
                build_tcp_ipv4([192, 168, 137, 12], [203, 0, 113, 20], 50120, 443, 0x18, &rec)
            };
            let tls_alt_ip = build_tcp_ipv4([192, 168, 1, 10], [9, 9, 9, 9], 51290, 853, 0x18, &https_sni[40..]);
            let dns_q = pcapng::build_synthetic_ipv4_udp(
                std::net::Ipv4Addr::new(192, 168, 1, 10),
                std::net::Ipv4Addr::new(8, 8, 8, 8),
                54321,
                53,
                b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x03api\x07example\x00\x00\x01\x00\x01",
            );
            let quic_pkt = pcapng::build_synthetic_ipv4_udp(
                std::net::Ipv4Addr::new(192, 168, 137, 12),
                std::net::Ipv4Addr::new(203, 0, 113, 20),
                49902,
                443,
                b"\xC3\x00\x00\x00\x01QUIC-SYNTHETIC-ENCRYPTED-STREAM-001",
            );
            let icmp_pkt = {
                let mut p = vec![0x45, 0x00, 0x00, 0x20, 0x10, 0x01, 0x40, 0x00, 64, 1, 0, 0];
                p.extend_from_slice(&[192, 168, 1, 10, 1, 1, 1, 1]);
                p.extend_from_slice(&[8, 0, 0, 0, 0x00, 0x01, 0x00, 0x07, b'p', b'i', b'n', b'g']);
                p
            };
            let arp_payload = {
                let mut a = vec![0x00, 0x01, 0x08, 0x00, 6, 4, 0x00, 0x01];
                a.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x0A]);
                a.extend_from_slice(&[192, 168, 137, 12]);
                a.extend_from_slice(&[0; 6]);
                a.extend_from_slice(&[192, 168, 137, 1]);
                a
            };
            let mut eth_batch = Vec::new();
            eth_batch.push(((now - 10) * 1_000_000, (14 + https_sni.len()) as u32, wrap_eth([0xAA,0xBB,0xCC,0x00,0x00,0x0A], [0x00,0x11,0x22,0x33,0x44,0x55], 0x0800, &https_sni)));
            eth_batch.push(((now - 11) * 1_000_000, (14 + http_ip.len()) as u32, wrap_eth([0x10,0x20,0x30,0x40,0x50,0x60], [0x00,0x11,0x22,0x33,0x44,0x55], 0x0800, &http_ip)));
            eth_batch.push(((now - 12) * 1_000_000, (14 + arp_payload.len()) as u32, wrap_eth([0xAA,0xBB,0xCC,0x00,0x00,0x0A], [0xFF; 6], 0x0806, &arp_payload)));
            eth_batch.push(((now - 13) * 1_000_000, (14 + dns_q.len()) as u32, wrap_eth([0x10,0x20,0x30,0x40,0x50,0x60], [0x00,0x11,0x22,0x33,0x44,0x55], 0x0800, &dns_q)));
            eth_batch.push(((now - 14) * 1_000_000, (14 + tls_alt_ip.len()) as u32, wrap_eth([0x10,0x20,0x30,0x40,0x50,0x60], [0x00,0x11,0x22,0x33,0x44,0x55], 0x0800, &tls_alt_ip)));
            let _ = st.write_packet_segment_with_link("S-0008", now, &eth_batch, pcapng::LINKTYPE_ETHERNET);

            let mut raw_batch = Vec::new();
            for i in 0..135i64 {
                let ts_us = (now - 20 - i) * 1_000_000 + (i * 17_321) % 900_000;
                let (orig_len, raw) = match i % 7 {
                    0 => (1250, quic_pkt.clone()),
                    1 => (http_ip.len() as u32, http_ip.clone()),
                    2 => (https_sni.len() as u32, https_sni.clone()),
                    3 => (dns_q.len() as u32, dns_q.clone()),
                    4 => (icmp_pkt.len() as u32, icmp_pkt.clone()),
                    5 => (128, build_tcp_ipv4([192, 168, 1, 10], [198, 51, 100, 12], 52000 + i as u16, 22, 0x10, b"SSH-2.0-OpenSSH_9.6\r\n")),
                    _ => (64, build_tcp_ipv4([203, 0, 113, 20], [192, 168, 137, 12], 443, 50120, 0x10, b"")),
                };
                raw_batch.push((ts_us, orig_len, raw));
            }
            let _ = st.write_packet_segment("S-0008", now - 20, &raw_batch);
        }
        self.last_status_msg = "Simulasi aktif: Laptop & HP A merekam, HP B tamu (Dasar).".into();
    }
}

fn export_via_service(
    pipe: &str,
    session_ids: &[String],
    dest: &Path,
) -> Result<(PathBuf, PathBuf, ExportReport), String> {
    use std::io::Write;
    let (export_id, report) = match ipc::send_request(
        pipe,
        &core::IpcRequest::ExportPrepare {
            session_ids: session_ids.to_vec(),
        },
    )? {
        core::IpcResponse::ExportReady {
            export_id, report, ..
        } => (export_id, report),
        core::IpcResponse::Error { message, .. } => return Err(message),
        _ => return Err("Layanan gagal menyiapkan ekspor PCAPNG.".into()),
    };
    let partial = dest.with_file_name(format!(".{}.partial", make_opaque_id("sorela-export")));
    let mut out = match std::fs::File::create_new(&partial) {
        Ok(f) => f,
        Err(e) => {
            let _ = ipc::send_request(pipe, &core::IpcRequest::ExportClose { export_id });
            return Err(e.to_string());
        }
    };
    let mut offset = 0u64;
    let copy_res = (|| -> Result<(), String> {
        loop {
            match ipc::send_request(
                pipe,
                &core::IpcRequest::ExportReadChunk {
                    export_id: export_id.clone(),
                    offset,
                    max_bytes: 256 * 1024,
                },
            )? {
                core::IpcResponse::ExportData { data_b64, eof, .. } => {
                    let bytes = core::b64_decode(&data_b64)?;
                    offset = offset.saturating_add(bytes.len() as u64);
                    out.write_all(&bytes).map_err(|e| e.to_string())?;
                    if eof {
                        break;
                    }
                }
                core::IpcResponse::Error { message, .. } => return Err(message),
                _ => return Err("Aliran ekspor layanan terputus.".into()),
            }
        }
        out.flush().map_err(|e| e.to_string())
    })();
    drop(out);
    let _ = ipc::send_request(pipe, &core::IpcRequest::ExportClose { export_id });
    if let Err(e) = copy_res {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    Ok((partial, dest.to_owned(), report))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_transitions_preserve_identical_binding_but_reconnect_only_resets_affected_phone() {
        let dir=std::env::temp_dir().join(make_opaque_id("sorela-binding"));
        let mut m=NetworkManager::new(&dir,false);
        // Isolated fixture. No Windows IPC, no network data or packet reading.
        m.simulated=true;
        let peer=|i:u8|HotspotClientInfo {
            mac:Some(format!("02:00:00:00:00:{i:02X}")),ip:Some(format!("192.0.2.{i}")),
            display_name:format!("Sample {i}"),connected_since:100,..Default::default()
        };
        let mut status=HotspotStatusView{
            state:Some(HotspotState::On),clients:vec![peer(3),peer(4)],
            counters:Some(core::HotspotCounters{luid:10,incoming:12,outgoing:14}),..Default::default()
        };
        m.apply_hotspot(status.clone(),100);
        for i in 0..2 {
            let id=m.clients[i].connection_id.clone();
            m.open_consent_for_client(&id).unwrap();
            m.confirm_pending_consent().unwrap();
        }
        let old=m.clients[0].connection_id.clone();
        status.clients[0].needs_reconfirm=true;
        m.apply_hotspot(status.clone(),101);
        assert_eq!(m.clients[0].connection_id,old);
        assert_eq!(m.sessions.active_count(),2);
        status.clients[0].needs_reconfirm=false;
        m.apply_hotspot(status.clone(),102);
        assert!(m.clients.iter().all(|c|c.authorized));
        status.clients[0].connected_since=103;
        m.apply_hotspot(status.clone(),103);
        assert_ne!(m.clients[0].connection_id,old);
        assert!(!m.clients[0].authorized && m.clients[1].authorized);
        status.clients[1].ip=Some("192.0.2.99".into());
        m.apply_hotspot(status,104);
        assert_eq!(m.sessions.active_count(),0);
        drop(m);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn background_export_checks_access_before_replacing_a_file() {
        fn wait(mgr: &mut NetworkManager) -> Result<ExportReport, String> {
            let start = Instant::now();
            loop {
                if let Some(result) = mgr.finish_export() {
                    return result;
                }
                assert!(start.elapsed().as_secs() < 10);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        let dir = std::env::temp_dir().join(make_opaque_id("sorela-export-test"));
        let path = dir.join("example.pcapng");
        {
            let mut mgr = NetworkManager::new(&dir, true);
            std::fs::write(&path, b"previous").unwrap();
            mgr.start_export(path.clone()).unwrap();
            assert!(mgr.start_export(path.clone()).is_err());
            mgr.access_gen += 1;
            assert!(wait(&mut mgr).unwrap_err().contains("dibatalkan"));
            assert_eq!(std::fs::read(&path).unwrap(), b"previous");
            mgr.start_export(path.clone()).unwrap();
            let report = wait(&mut mgr).unwrap();
            assert_eq!(report.packet_count, 140);
            assert_eq!(
                std::fs::metadata(&path).unwrap().len(),
                report.bytes_written
            );
            assert!(
                !std::fs::read_dir(&dir)
                    .unwrap()
                    .flatten()
                    .any(|f| { f.path().extension().is_some_and(|ext| ext == "partial") })
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn hotspot_totals_are_directional_and_never_cross_an_adapter_reset_or_gap() {
        let mut meter = HotspotMeter::default();
        let sample = |luid, incoming, outgoing| {
            Some(core::HotspotCounters {
                luid,
                incoming,
                outgoing,
            })
        };
        assert!(!meter.observe(sample(7, 900, 700), 101));
        assert!(meter.totals.is_none());
        assert!(!meter.observe(sample(7, 950, 770), 103));
        assert_eq!(meter.totals, Some((50, 70)));
        assert!(!meter.observe(sample(7, 970, 790), 105));
        assert_eq!(meter.totals, Some((70, 90)));
        assert!(meter.observe(sample(7, 2, 799), 106));
        assert!(meter.totals.is_none());
        assert!(meter.observe(sample(8, 999, 999), 107));
        assert!(meter.observe(sample(8, 1024, 1234), 120));
        assert!(meter.observe(None, 121));
        assert!(meter.totals.is_none());
    }

    #[test]
    fn second_connection_preserves_session_and_rejects_late_or_revoked_samples() {
        let dir = std::env::temp_dir().join(make_opaque_id("sorela-test"));
        let now = chrono::Utc::now().timestamp();
        {
            let st = NetworkStore::open(&dir).unwrap();
            let mut sessions = SessionManager::new(now);
            let session = sessions.start_laptop_session(now, SessionStateKind::Limited, "");
            st.insert_session(&session, true).unwrap();
            let mut writer = NetworkStore::worker_connection(&dir, true).unwrap();
            let reader = NetworkStore::worker_connection(&dir, false).unwrap();
            let sid = &session.session_id;
            let mut flow = FlowView {
                flow_id: "test-1".into(),
                session_id: sid.clone(),
                source_kind: "laptop".into(),
                started_at: now,
                ended_at: now,
                remote_ip: "192.0.2.5".into(),
                proto: "TCP".into(),
                ..Default::default()
            };
            writer
                .record_connections(sid, &[flow.clone()], None)
                .unwrap();
            flow.ended_at = now + 1;
            writer
                .record_connections(sid, &[flow.clone()], None)
                .unwrap();
            let rows = reader.list_flows(None, "", now + 2, 100, 0).unwrap();
            assert_eq!(rows.1, 1);
            assert_eq!(rows.0[0].ended_at, now + 1);
            let usage = reader.usage_summary(now - 1, now + 1, 0).unwrap();
            assert_eq!(usage.items[0].rx_bytes, None);
            assert_eq!(usage.unmeasured_sources, 1);
            for _ in 0..2 {
                writer
                    .record_connections(sid, &[], Some((now + 1, 1, 300, 40)))
                    .unwrap();
            }
            st.close_session(sid, now + 2, "stop").unwrap();
            flow.flow_id = "late".into();
            writer
                .record_connections(sid, &[flow], Some((now + 3, 1, 999, 999)))
                .unwrap();
            assert_eq!(reader.list_flows(None, "", now + 3, 100, 0).unwrap().1, 1);
            let totals = reader.usage_summary(now, now + 3, 0).unwrap();
            assert_eq!(
                (totals.measured_rx_total, totals.measured_tx_total),
                (300, 40)
            );
            st.revoke_read_access(sid, now + 4).unwrap();
            assert_eq!(reader.list_flows(None, "", now + 5, 100, 0).unwrap().1, 0);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(not(feature = "ui-test"))]
    #[test]
    #[ignore = "Read-only Windows status, no socket inspection or packet capture"]
    fn live_worker_latency_and_counts() {
        use std::time::Duration;
        let dir = std::env::temp_dir().join(make_opaque_id("sorela-poll-test"));
        let mut mgr = NetworkManager::new(&dir, false);
        assert!(!mgr.simulated);
        let mut calls = Vec::new();
        for sample in 0..12 {
            let start = Instant::now();
            mgr.request_live(125_000, 250_000);
            let dispatch = start.elapsed();
            while mgr.sampler.busy {
                let t = Instant::now();
                mgr.drain_live();
                calls.push(t.elapsed().as_micros());
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(mgr.live_flows.is_empty());
            assert_eq!(mgr.sessions.active_count(), 0);
            assert!(mgr.clients.iter().all(|c| !c.authorized));
            assert_eq!(mgr.rates.back().unwrap().rx_mbps, 1.);
            assert_eq!(mgr.rates.back().unwrap().tx_mbps, 2.);
            println!(
                "sample={sample} submit={dispatch:?} elapsed={:?} state={:?} count={:?} max={:?} rows={}",
                start.elapsed(),
                mgr.hotspot.state,
                mgr.hotspot.client_count,
                mgr.hotspot.max_clients,
                mgr.clients.len()
            );
            std::thread::sleep(Duration::from_millis(250));
        }
        println!(
            "hotspot_totals_measured={}",
            mgr.hotspot_meter.totals.is_some()
        );
        calls.sort_unstable();
        println!(
            "poll_drain_us p95={} max={}",
            calls[calls.len() * 95 / 100],
            calls.last().unwrap()
        );
        drop(mgr);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
