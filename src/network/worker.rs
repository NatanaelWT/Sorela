//! Keep WinRT, WLAN Event Log, process lookup, IPC and archive queries off the Slint event loop.
//! Each worker has at most one in-flight job. Preserves idle hotspot peers across transient NUD gaps.
use super::{core::*, ipc, store::NetworkStore, windows_net};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    time::{Duration, Instant},
};

const PEER_GRACE: Duration = Duration::from_secs(90);

pub fn ai_archive_requests(
    name: &str,
    args: &serde_json::Value,
    now: i64,
    guest_count: u32,
) -> Option<Vec<IpcRequest>> {
    let packet_id = args.get("packet_id").and_then(|value| value.as_i64()).unwrap_or(0);
    let history = IpcRequest::ReadHistory {
        query: None,
        source_filter: None,
        limit: 100,
        offset: 0,
    };
    let request = match name {
        "network_overview" => IpcRequest::GetStatus,
        "network_usage" => {
            let minutes = args.get("minutes").and_then(|value| value.as_i64())
                .unwrap_or(1440).clamp(1, 43_200);
            IpcRequest::GetUsageSummary {
                start_ts: now - minutes * 60,
                end_ts: now + 60,
                guest_count,
            }
        }
        "network_search" => {
            let query = args.get("query").and_then(|value| value.as_str())
                .filter(|value| !value.is_empty()).map(str::to_owned);
            let limit = args.get("limit").and_then(|value| value.as_u64())
                .unwrap_or(20).clamp(1, 50) as u32;
            match args.get("kind").and_then(|value| value.as_str()) {
                Some("sessions") => history,
                Some("domains") => IpcRequest::ListDomains {
                    session_id: None,
                    query,
                    evidence: None,
                    confidence: None,
                    limit,
                    cursor: None,
                    offset: 0,
                },
                Some("packets") => IpcRequest::ListPackets {
                    session_id: None,
                    flow_key: None,
                    query,
                    protos: Vec::new(),
                    proto: None,
                    limit,
                    cursor: None,
                    offset: 0,
                },
                _ => IpcRequest::ListFlows {
                    session_id: None,
                    query,
                    protos: Vec::new(),
                    state_filter: None,
                    limit,
                    cursor: None,
                    offset: 0,
                },
            }
        }
        "network_packet" => IpcRequest::GetPacketDetail {
            packet_id,
            max_hex_bytes: Some(2048),
        },
        "network_evidence" => {
            let has_session = args.get("session_id").and_then(|value| value.as_str())
                .is_some_and(|value| !value.is_empty());
            let mut requests = Vec::new();
            if has_session { requests.push(history); }
            if packet_id > 0 {
                requests.push(IpcRequest::GetPacketDetail {
                    packet_id,
                    max_hex_bytes: Some(2048),
                });
            }
            return Some(requests);
        }
        _ => return None,
    };
    Some(vec![request])
}

pub fn read_ai_archive(pipe: &str, requests: &[IpcRequest]) -> Result<Vec<IpcResponse>, String> {
    requests.iter().map(|request| match ipc::send_request(pipe, request) {
        Ok(reply @ (IpcResponse::Status { .. } | IpcResponse::Usage { .. }
            | IpcResponse::History { .. } | IpcResponse::Domains { .. }
            | IpcResponse::Flows { .. } | IpcResponse::Packets { .. }
            | IpcResponse::Packet { .. })) => Ok(reply),
        _ => Err("Arsip dari layanan Jaringan belum dapat dibaca. Coba lagi.".into()),
    }).collect()
}

#[cfg(test)]
#[test]
fn ai_queries_use_the_archive_read_commands_and_never_record() {
    use serde_json::json;

    let now = 10_000;
    let packet_search = ai_archive_requests(
        "network_search",
        &json!({"kind":"packets","query":"TCP","limit":200}),
        now,
        1,
    );
    assert!(matches!(packet_search.as_deref(),
        Some([IpcRequest::ListPackets { query: Some(q), limit: 50, .. }]) if q == "TCP"));
    let evidence = ai_archive_requests(
        "network_evidence",
        &json!({"session_id":"session-local","packet_id":5}),
        now,
        1,
    );
    assert!(matches!(evidence.as_deref(),
        Some([IpcRequest::ReadHistory { .. }, IpcRequest::GetPacketDetail { packet_id: 5, .. }])));
    assert!(ai_archive_requests("network_start", &json!({}), now, 1).is_none());
}

pub struct Worker<Q, R> {
    tx: SyncSender<Q>,
    rx: Receiver<R>,
    pub busy: bool,
}
impl<Q: Send + 'static, R: Send + 'static> Worker<Q, R> {
    pub fn new(name: &str, mut run: impl FnMut(Q) -> R + Send + 'static) -> Self {
        let (tx, jobs) = mpsc::sync_channel(1);
        let (results, rx) = mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                while let Ok(q) = jobs.recv() {
                    if results.send(run(q)).is_err() {
                        break;
                    }
                }
            });
        Self {
            tx,
            rx,
            busy: false,
        }
    }
    pub fn submit(&mut self, q: Q) -> bool {
        if self.busy {
            return false;
        }
        self.busy = self.tx.try_send(q).is_ok();
        self.busy
    }
    pub fn take(&mut self) -> Option<R> {
        match self.rx.try_recv() {
            Ok(r) => {
                self.busy = false;
                Some(r)
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.busy = false;
                None
            }
            Err(_) => None,
        }
    }
}

pub struct Probe {
    pub check_guest_loss: bool,
    pub target: Option<bool>,
    pub laptop: Option<String>,
    pub generation: u64,
}
pub struct Sample {
    pub observed_empty: bool,
    pub request: Probe,
    pub hs: HotspotStatusView,
    pub error: Option<String>,
    pub flows: Vec<FlowView>,
    pub started: Instant,
}

type Counters = std::collections::BTreeMap<u32, (u64, u64)>;
struct Reading {
    session: String,
    at: i64,
    interfaces: Counters,
}
fn interval(before: Option<&Reading>, after: Option<&Reading>) -> Option<(i64, i64, u64, u64)> {
    let (a, b) = (before?, after?);
    let dt = b.at.checked_sub(a.at)?;
    if a.session != b.session
        || !(1..=5).contains(&dt)
        || b.interfaces.is_empty()
        || a.interfaces.len() != b.interfaces.len()
    {
        return None;
    }
    let (mut rx, mut tx) = (0u64, 0u64);
    for (idx, (r, t)) in &b.interfaces {
        let (r0, t0) = a.interfaces.get(idx)?;
        rx = rx.checked_add(r.checked_sub(*r0)?)?;
        tx = tx.checked_add(t.checked_sub(*t0)?)?;
    }
    Some((b.at, dt, rx, tx))
}

fn read_counters(sample: &Sample) -> Option<Reading> {
    #[cfg(not(feature = "ui-test"))]
    if sample.hs.state == Some(HotspotState::Off) && sample.request.target.is_none() {
        return Some(Reading {
            session: sample.request.laptop.clone()?,
            at: chrono::Utc::now().timestamp(),
            interfaces: windows_net::interfaces::physical_counters(),
        });
    }
    let _ = sample;
    None
}

fn stabilize_hotspot_peers(
    hs: &mut HotspotStatusView,
    grace: &mut HashMap<String, (HotspotClientInfo, u64, Instant)>,
    now: Instant,
) {
    if hs.state != Some(HotspotState::On) {
        grace.clear();
        return;
    }
    let Some(luid) = hs.counters.map(|c| c.luid) else {
        grace.clear();
        return;
    };
    grace.retain(|_, (_, prev_luid, seen)| *prev_luid == luid && now.duration_since(*seen) <= PEER_GRACE);
    for c in &hs.clients {
        if let Some(ref mac) = c.mac {
            let key = mac.replace('-', ":").to_ascii_uppercase();
            grace.insert(key, (c.clone(), luid, now));
        }
    }
    if hs.clients.is_empty() && !grace.is_empty() {
        // Keep recently verified peers on the SAME hotspot adapter alive across brief NUD/power-save gaps.
        for (saved, _, _) in grace.values() {
            let mut saved = saved.clone();
            saved.authorized = false;
            saved.active_session_id = None;
            // A display-only cache cannot confirm continuity or authorize a
            // new recording. Drop the address binding until a real sample arrives.
            saved.ip = None;
            saved.needs_reconfirm = true;
            hs.clients.push(saved);
        }
        hs.client_count = None;
        hs.reason = "Perangkat terakhir terlihat. Menunggu Windows memastikan sambungan.".into();
    }
}

pub fn samplers(dir: PathBuf) -> Worker<Probe, Sample> {
    let mut db: Option<NetworkStore> = None;
    let mut previous = HashMap::<_, (String, i64)>::new();
    let mut grace = HashMap::<String, (HotspotClientInfo, u64, Instant)>::new();
    let mut cleaned = Instant::now();
    let mut baseline = None;
    Worker::new("sorela-network-probe", move |req| {
        let mut sample = probe(req);
        stabilize_hotspot_peers(&mut sample.hs, &mut grace, Instant::now());
        let mut active = HashMap::new();
        let reading = read_counters(&sample);
        let delta = interval(baseline.as_ref(), reading.as_ref());
        baseline = reading;
        if let Some(sid) = sample.request.laptop.as_deref() {
            for f in &mut sample.flows {
                let key = (
                    sid.to_owned(),
                    f.local_ip.clone(),
                    f.local_port,
                    f.remote_ip.clone(),
                    f.remote_port,
                    f.proto.clone(),
                    f.app_name.clone(),
                );
                let (id, start) = previous
                    .remove(&key)
                    .unwrap_or_else(|| (make_opaque_id("flow"), f.started_at));
                f.flow_id = id.clone();
                f.started_at = start;
                f.session_id = sid.into();
                active.insert(key, (id, start));
            }
            if db.is_none() {
                db = NetworkStore::worker_connection(&dir, true).ok();
            }
            if let Some(st) = db.as_mut() {
                if (!sample.flows.is_empty() || delta.is_some())
                    && st.record_connections(sid, &sample.flows, delta).is_err()
                {
                    sample.error = Some("Riwayat koneksi gagal disimpan.".into());
                }
                if cleaned.elapsed().as_secs() >= 300 {
                    let _ = st.enforce_retention_and_quota(chrono::Utc::now().timestamp(), 0);
                    cleaned = Instant::now();
                }
            }
        }
        previous = active;
        sample
    })
}

fn verify_guest_loss(
    hs: &mut HotspotStatusView,
    mut read_after: impl FnMut(u64) -> HotspotStatusView,
) -> bool {
    let mut retried = false;
    for delay_ms in [150, 350, 600, 850] {
        if hs.state != Some(HotspotState::On)
            || hs.counters.is_none()
            || hs.client_count.unwrap_or(0) != 0
            || !hs.clients.is_empty()
        {
            break;
        }
        retried = true;
        *hs = read_after(delay_ms);
    }
    retried
}

fn probe(req: Probe) -> Sample {
    let started = Instant::now();
    let (mut hs, error) = match req.target {
        Some(target) => match windows_net::set_hotspot_enabled(target) {
            Ok(hs) => (hs, None),
            Err(e) => (windows_net::query_hotspot_status(), Some(e)),
        },
        None => (windows_net::query_hotspot_status(), None),
    };
    let observed_empty = req.check_guest_loss
        && req.target.is_none()
        && verify_guest_loss(&mut hs, |ms| {
            std::thread::sleep(Duration::from_millis(ms));
            windows_net::query_hotspot_status()
        });
    let flows = if req.laptop.is_some() && hs.state == Some(HotspotState::Off) {
        windows_net::list_laptop_connections(512)
    } else if req.laptop.is_some() {
        // Still list local laptop PID sockets even when hotspot is ON (ICS NAT doesn't appear as local PID TCP sockets).
        windows_net::list_laptop_connections(256)
    } else {
        Vec::new()
    };
    Sample {
        observed_empty,
        request: req,
        hs,
        error,
        flows,
        started,
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Selection {
    pub tab: i32,
    pub query: String,
    pub proto: String,
    pub protos: Vec<String>,
    pub evidence: String,
    pub confidence: String,
    pub flow_key: String,
    pub state_filter: String,
    pub source_filter: String,
    pub session_id: Option<String>,
    pub cursor_ts: Option<i64>,
    pub cursor_id: String,
    pub cursor_num: i64,
    pub offset: u32,
    pub limit: u32,
    pub append: bool,
    pub request_seq: u64,
    pub access: u64,
    pub generation: u64,
    pub service_pipe: Option<String>,
    pub guest_count: u32,
}
impl Selection {
    fn effective_protos(&self) -> Vec<String> {
        if !self.protos.is_empty() {
            return self.protos.clone();
        }
        self.proto
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }
    fn page_limit(&self, default_lim: u32) -> u32 {
        if self.limit == 0 {
            default_lim
        } else {
            self.limit.clamp(10, 250)
        }
    }
}
#[derive(Default)]
pub struct Panel {
    pub selection: Selection,
    pub usage: UsageSummary,
    pub storage: StorageState,
    pub archive: ArchiveSummary,
    pub flows: Vec<FlowView>,
    pub flows_total: u64,
    pub flows_has_more: bool,
    pub flows_next_cursor: Option<(i64, String)>,
    pub domains: Vec<DomainView>,
    pub domains_total: u64,
    pub domains_has_more: bool,
    pub domains_next_cursor: Option<(i64, i64)>,
    pub packets: Vec<PacketView>,
    pub packets_total: u64,
    pub packets_has_more: bool,
    pub packets_next_cursor: Option<(i64, i64)>,
    pub history: Vec<SessionView>,
    pub history_total: u64,
    pub history_has_more: bool,
}
impl Panel {
    pub fn read(
        st: &NetworkStore,
        selection: Selection,
        all: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let now = chrono::Utc::now().timestamp();
        let mut p = Self::default();
        let tab = selection.tab;
        let protos = selection.effective_protos();
        let ses_id = selection.session_id.as_deref();
        let flow_cur = selection
            .cursor_ts
            .filter(|_| !selection.cursor_id.is_empty())
            .map(|t| (t, selection.cursor_id.clone()));
        let num_cur = selection
            .cursor_ts
            .filter(|_| selection.cursor_num > 0)
            .map(|t| (t, selection.cursor_num));
        if tab == 0 || all {
            // Cover up to 365 days by default so historical data isn't hidden by a 30d window.
            p.usage = st.usage_summary(now - 365 * 86400, now + 60, selection.guest_count)?;
            p.storage = st.storage_state()?;
            p.archive = st.archive_summary()?;
        }
        if tab == 1 || all {
            let (rows, total, next, more) = st.list_flows_paged(
                ses_id,
                &selection.query,
                &protos,
                &selection.state_filter,
                selection.page_limit(50),
                flow_cur,
                selection.offset,
            )?;
            p.flows = rows;
            p.flows_total = total;
            p.flows_next_cursor = next;
            p.flows_has_more = more;
        }
        if tab == 4 || all {
            let (rows, total, next, more) = st.list_domains_paged(
                ses_id,
                &selection.query,
                &selection.evidence,
                &selection.confidence,
                selection.page_limit(50),
                num_cur,
                selection.offset,
            )?;
            p.domains = rows;
            p.domains_total = total;
            p.domains_next_cursor = next;
            p.domains_has_more = more;
        }
        if tab == 5 || all {
            let (rows, total, next, more) = st.list_packets_paged(
                ses_id,
                &selection.flow_key,
                &selection.query,
                &protos,
                selection.page_limit(50),
                num_cur,
                selection.offset,
            )?;
            p.packets = rows;
            p.packets_total = total;
            p.packets_next_cursor = next;
            p.packets_has_more = more;
        }
        if tab == 6 || all {
            let (rows, total, more) = st.list_sessions_paged(
                &selection.query,
                &selection.source_filter,
                selection.page_limit(50),
                selection.offset,
                false,
            )?;
            p.history = rows;
            p.history_total = total;
            p.history_has_more = more;
        }
        p.selection = selection;
        Ok(p)
    }

    fn read_from_service(pipe: &str, selection: &Selection, local: Option<&NetworkStore>) -> Option<Self> {
        let now = chrono::Utc::now().timestamp();
        let mut p = Self {
            selection: selection.clone(),
            ..Default::default()
        };
        let tab = selection.tab;
        let protos = selection.effective_protos();
        let flow_cur = selection
            .cursor_ts
            .filter(|_| !selection.cursor_id.is_empty())
            .map(|t| (t, selection.cursor_id.clone()));
        let num_cur = selection
            .cursor_ts
            .filter(|_| selection.cursor_num > 0)
            .map(|t| (t, selection.cursor_num));
        if tab == 0 {
            if let Ok(IpcResponse::Usage { summary, archive, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::GetUsageSummary {
                    start_ts: now - 365 * 86400,
                    end_ts: now + 60,
                    guest_count: selection.guest_count,
                },
            ) {
                p.usage = summary;
                p.archive = archive;
            }
            if let Ok(IpcResponse::Status { storage, .. }) =
                ipc::send_request(pipe, &IpcRequest::GetStatus)
            {
                p.storage = storage;
            }
            return Some(p);
        }
        if tab == 1 {
            if let Ok(IpcResponse::Flows { rows, total, next_cursor, has_more, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ListFlows {
                    session_id: selection.session_id.clone(),
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    protos: protos.clone(),
                    state_filter: (!selection.state_filter.is_empty()).then(|| selection.state_filter.clone()),
                    limit: selection.page_limit(50),
                    cursor: flow_cur,
                    offset: selection.offset,
                },
            ) {
                p.flows = rows;
                p.flows_total = total;
                p.flows_next_cursor = next_cursor;
                p.flows_has_more = has_more;
            }
            // Merge local laptop PID flow history only on the first page.
            if !selection.append
                && selection.offset == 0
                && selection.cursor_ts.is_none()
                && let Some(st) = local
                && let Ok((loc, _, _, _)) = st.list_flows_paged(
                    selection.session_id.as_deref(),
                    &selection.query,
                    &protos,
                    &selection.state_filter,
                    40,
                    None,
                    0,
                )
            {
                for f in loc {
                    if !p.flows.iter().any(|x| x.flow_id == f.flow_id) {
                        p.flows.push(f);
                    }
                }
            }
            return Some(p);
        }
        if tab == 4 {
            if let Ok(IpcResponse::Domains { rows, total, next_cursor, has_more, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ListDomains {
                    session_id: selection.session_id.clone(),
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    evidence: (!selection.evidence.is_empty()).then(|| selection.evidence.clone()),
                    confidence: (!selection.confidence.is_empty()).then(|| selection.confidence.clone()),
                    limit: selection.page_limit(50),
                    cursor: num_cur,
                    offset: selection.offset,
                },
            ) {
                p.domains = rows;
                p.domains_total = total;
                p.domains_next_cursor = next_cursor;
                p.domains_has_more = has_more;
            }
            return Some(p);
        }
        if tab == 5 {
            if let Ok(IpcResponse::Packets { rows, total, next_cursor, has_more, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ListPackets {
                    session_id: selection.session_id.clone(),
                    flow_key: (!selection.flow_key.is_empty()).then(|| selection.flow_key.clone()),
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    protos,
                    proto: None,
                    limit: selection.page_limit(50),
                    cursor: num_cur,
                    offset: selection.offset,
                },
            ) {
                p.packets = rows;
                p.packets_total = total;
                p.packets_next_cursor = next_cursor;
                p.packets_has_more = has_more;
            }
            return Some(p);
        }
        if tab == 6 {
            if let Ok(IpcResponse::History { sessions, total, has_more, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ReadHistory {
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    source_filter: (!selection.source_filter.is_empty()).then(|| selection.source_filter.clone()),
                    limit: selection.page_limit(50),
                    offset: selection.offset,
                },
            ) {
                p.history = sessions;
                p.history_total = total;
                p.history_has_more = has_more;
            }
            return Some(p);
        }
        Some(p)
    }
}

pub fn reader(dir: PathBuf) -> Worker<Selection, Result<Panel, String>> {
    let mut store = None;
    Worker::new("sorela-network-reader", move |selection: Selection| {
        if store.is_none() {
            store = NetworkStore::worker_connection(&dir, false).ok();
        }
        if let Some(ref pipe) = selection.service_pipe
            && let Some(p) = Panel::read_from_service(pipe, &selection, store.as_ref())
        {
            return Ok(p);
        }
        let st = store
            .as_ref()
            .ok_or_else(|| "Database jaringan tidak tersedia.".to_string())?;
        Panel::read(st, selection, false).map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counter_interval_rejects_resets_gaps_and_session_changes() {
        let make = |sid: &str, ts, rx, tx| Reading {
            session: sid.into(),
            at: ts,
            interfaces: [(3, (rx, tx))].into(),
        };
        let a = make("laptop", 10, 20, 7);
        assert_eq!(
            interval(Some(&a), Some(&make("laptop", 12, 45, 10))),
            Some((12, 2, 25, 3))
        );
        for b in [
            make("laptop", 12, 1, 10),
            make("laptop", 16, 25, 10),
            make("next", 12, 45, 10),
        ] {
            assert_eq!(interval(Some(&a), Some(&b)), None);
        }
        assert_eq!(interval(Some(&a), None), None);
    }

    #[test]
    fn stabilize_hotspot_peers_prevents_transient_drop_on_same_adapter() {
        let mut grace = HashMap::new();
        let t0 = Instant::now();
        let mut hs1 = HotspotStatusView {
            state: Some(HotspotState::On),
            client_count: Some(1),
            counters: Some(HotspotCounters {
                luid: 42,
                incoming: 100,
                outgoing: 200,
            }),
            clients: vec![HotspotClientInfo {
                display_name: "HP".into(),
                mac: Some("BE:5B:15:CB:87:C6".into()),
                ip: Some("192.168.137.50".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        stabilize_hotspot_peers(&mut hs1, &mut grace, t0);
        let mut hs2 = HotspotStatusView {
            state: Some(HotspotState::On),
            client_count: Some(0),
            counters: Some(HotspotCounters {
                luid: 42,
                incoming: 100,
                outgoing: 200,
            }),
            clients: Vec::new(),
            ..Default::default()
        };
        stabilize_hotspot_peers(&mut hs2, &mut grace, t0 + Duration::from_secs(10));
        assert_eq!(hs2.clients.len(), 1);
        assert_eq!(hs2.client_count, None);
        assert!(hs2.clients[0].needs_reconfirm && hs2.clients[0].ip.is_none());
        hs2.state = Some(HotspotState::Off);
        stabilize_hotspot_peers(&mut hs2, &mut grace, t0 + Duration::from_secs(11));
        assert!(grace.is_empty());
    }

    #[test]
    fn transient_guest_zero_requires_fresh_evidence_and_never_pins_a_count() {
        let zero = || HotspotStatusView {
            state: Some(HotspotState::On),
            client_count: Some(0),
            counters: Some(HotspotCounters {
                luid: 2,
                incoming: 1,
                outgoing: 2,
            }),
            ..Default::default()
        };
        let mut hs = zero();
        let mut waits = Vec::new();
        assert!(verify_guest_loss(&mut hs, |ms| {
            waits.push(ms);
            let mut next = zero();
            if waits.len() == 2 {
                next.client_count = Some(1);
            }
            next
        }));
        assert_eq!(waits, [150, 350]);
        assert_eq!(hs.client_count, Some(1));
        assert!(!verify_guest_loss(&mut hs, |_| panic!("already confirmed")));
        hs = zero();
        let mut elapsed = 0;
        assert!(verify_guest_loss(&mut hs, |ms| {
            elapsed += ms;
            zero()
        }));
        assert_eq!(elapsed, 1950);
        assert_eq!(hs.client_count, Some(0));
        hs.state = Some(HotspotState::Off);
        assert!(!verify_guest_loss(&mut hs, |_| panic!("off")));
        hs = zero();
        hs.counters = None;
        assert!(!verify_guest_loss(&mut hs, |_| panic!("link missing")));
    }

    #[test]
    fn slow_probe_cannot_block_refresh_or_create_backlog() {
        let (tx, rx) = mpsc::channel();
        let mut worker = Worker::new("test-slow", move |v| {
            rx.recv().unwrap();
            v
        });
        assert!(worker.submit(1));
        for _ in 0..1000 {
            assert!(!worker.submit(2));
            assert!(worker.take().is_none());
        }
        tx.send(()).unwrap();
        let start = Instant::now();
        loop {
            if let Some(v) = worker.take() {
                assert_eq!(v, 1);
                break;
            }
            assert!(start.elapsed().as_secs() < 2);
            std::thread::yield_now();
        }
        assert!(!worker.busy);
    }
}
