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
            hs.clients.push(saved);
        }
        hs.client_count = Some(hs.clients.len() as u32);
        if hs.reason.is_empty() {
            hs.reason = "Menjaga koneksi perangkat stabil saat HP sedang diam.".into();
        }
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
    pub access: u64,
    pub generation: u64,
    pub service_pipe: Option<String>,
    pub guest_count: u32,
}
#[derive(Default)]
pub struct Panel {
    pub selection: Selection,
    pub usage: UsageSummary,
    pub storage: StorageState,
    pub flows: Vec<FlowView>,
    pub domains: Vec<DomainView>,
    pub packets: Vec<PacketView>,
    pub history: Vec<SessionView>,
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
        if tab == 0 || all {
            p.usage = st.usage_summary(now - 30 * 86400, now + 60, selection.guest_count)?;
            p.storage = st.storage_state()?;
        }
        if tab == 1 || all {
            p.flows = st.list_flows(None, &selection.query, now, 120, 0)?.0;
        }
        if tab == 4 || all {
            p.domains = st.list_domains(None, &selection.query, now, 120, 0)?.0;
        }
        if tab == 5 || all {
            p.packets = st
                .list_packets(None, &selection.query, &selection.proto, now, 150, 0)?
                .0;
        }
        if tab == 6 || all {
            p.history = st.list_sessions(100, 0, false)?.0;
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
        if tab == 0 {
            if let Ok(IpcResponse::Usage { summary, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::GetUsageSummary {
                    start_ts: now - 30 * 86400,
                    end_ts: now + 60,
                    guest_count: selection.guest_count,
                },
            ) {
                p.usage = summary;
            }
            if let Ok(IpcResponse::Status { storage, .. }) =
                ipc::send_request(pipe, &IpcRequest::GetStatus)
            {
                p.storage = storage;
            }
            return Some(p);
        }
        if tab == 1 {
            if let Ok(IpcResponse::Flows { rows, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ListFlows {
                    session_id: None,
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    limit: 120,
                    offset: 0,
                },
            ) {
                p.flows = rows;
            }
            // Merge local laptop PID flow history when available.
            if let Some(st) = local
                && let Ok((loc, _)) = st.list_flows(None, &selection.query, now, 60, 0)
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
            if let Ok(IpcResponse::Domains { rows, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ListDomains {
                    session_id: None,
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    limit: 120,
                    offset: 0,
                },
            ) {
                p.domains = rows;
            }
            return Some(p);
        }
        if tab == 5 {
            if let Ok(IpcResponse::Packets { rows, .. }) = ipc::send_request(
                pipe,
                &IpcRequest::ListPackets {
                    session_id: None,
                    query: (!selection.query.is_empty()).then(|| selection.query.clone()),
                    proto: (!selection.proto.is_empty()).then(|| selection.proto.clone()),
                    limit: 150,
                    offset: 0,
                },
            ) {
                p.packets = rows;
            }
            return Some(p);
        }
        if tab == 6 {
            if let Ok(IpcResponse::History { sessions, .. }) =
                ipc::send_request(pipe, &IpcRequest::ReadHistory { limit: 100, offset: 0 })
            {
                p.history = sessions;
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
        assert_eq!(hs2.client_count, Some(1));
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
