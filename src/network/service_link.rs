//! Ordered multi-session desktop control for `sorela-network-service`.
//! Synchronizes Laptop + ALL consented Hotspot clients cleanly off the Slint UI thread.
use super::{core::*, ipc, worker::Worker};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesiredSession {
    pub local_id: String,
    pub source_kind: SourceKind,
    pub connection_id: String,
    pub display_label: String,
    pub ip: Option<String>,
    pub mac: Option<String>,
}

struct Check {
    desired: Vec<DesiredSession>,
    reason: String,
    revision: u64,
    created: Instant,
}

#[derive(Clone, Debug)]
pub struct ServiceSnapshot {
    pub version: String,
    pub caps: Capabilities,
    pub health: CaptureHealth,
    pub sessions: Vec<(String, SessionView)>, // (local_session_id, remote SessionView)
}

type Reply = Result<ServiceSnapshot, String>;

pub struct ServiceLink {
    worker: Worker<Check, (u64, Reply)>,
    next: Option<Check>,
    revision: Arc<AtomicU64>,
    desired: Vec<DesiredSession>,
    monitor_requested: bool,
}

impl ServiceLink {
    pub fn new(pipe: String, instance_id: String) -> Self {
        Self::with_sender(instance_id, move |req| {
            if pipe.is_empty() {
                return Err("Identitas Windows tidak tersedia.".into());
            }
            ipc::send_request(&pipe, req)
        })
    }

    fn with_sender(
        instance_id: String,
        mut send: impl FnMut(&IpcRequest) -> Result<IpcResponse, String> + Send + 'static,
    ) -> Self {
        let revision = Arc::new(AtomicU64::new(1));
        let current = revision.clone();
        let mut control = Control {
            instance_id,
            bindings: HashMap::new(),
            may_own: false,
            cached_caps: None,
        };
        let worker = Worker::new("sorela-network-ipc", move |job: Check| {
            let valid = || {
                job.revision == current.load(Ordering::Acquire)
                    && job.created.elapsed() < Duration::from_secs(4)
            };
            (job.revision, control.sync(&job, valid, &mut send))
        });
        Self {
            worker,
            next: None,
            revision,
            desired: Vec::new(),
            monitor_requested: false,
        }
    }

    pub fn request(&mut self, desired: Vec<DesiredSession>, reason: &str) {
        let changed = desired != self.desired;
        if changed {
            self.desired = desired.clone();
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        self.monitor_requested |= !desired.is_empty();
        let job = Check {
            desired,
            reason: reason.into(),
            revision: self.revision.load(Ordering::Acquire),
            created: Instant::now(),
        };
        if self.worker.busy {
            if changed || self.next.is_none() {
                self.next = Some(job);
            }
        } else {
            self.worker.submit(job);
        }
    }

    pub fn had_monitor(&self) -> bool {
        self.monitor_requested
    }

    pub fn take(&mut self) -> Option<Reply> {
        let (revision, result) = self.worker.take()?;
        if let Some(job) = self.next.take() {
            self.worker.submit(job);
        }
        if revision != self.revision.load(Ordering::Acquire) {
            return None;
        }
        if self.desired.is_empty() && result.is_ok() {
            self.monitor_requested = false;
        }
        Some(result)
    }

    pub fn finish_shutdown(&mut self) {
        let start = Instant::now();
        while self.worker.busy && start.elapsed() < Duration::from_millis(450) {
            let _ = self.take();
            if self.worker.busy {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

struct Control {
    instance_id: String,
    /// `local_session_id -> remote_session_id`
    bindings: HashMap<String, String>,
    may_own: bool,
    cached_caps: Option<Capabilities>,
}

fn ack(response: IpcResponse) -> Result<(Option<String>, u64), String> {
    match response {
        IpcResponse::Ack {
            ok: true,
            session_id,
            generation,
            ..
        } => Ok((session_id, generation)),
        IpcResponse::Error { message, .. } => Err(message),
        _ => Err("Layanan tidak mengonfirmasi perubahan sesi.".into()),
    }
}

impl Control {
    fn sync(
        &mut self,
        job: &Check,
        valid: impl Fn() -> bool,
        send: &mut impl FnMut(&IpcRequest) -> Result<IpcResponse, String>,
    ) -> Reply {
        let (version, mut generation) = match send(&IpcRequest::Hello {
            proto_version: NETWORK_PROTO_VERSION,
            app_version: NETWORK_APP_VERSION.into(),
            instance_id: self.instance_id.clone(),
        })? {
            IpcResponse::HelloAck {
                compatible: true,
                proto_version: NETWORK_PROTO_VERSION,
                service_version,
                generation,
                ..
            } => (service_version, generation),
            IpcResponse::HelloAck { reason, .. } => return Err(reason),
            _ => return Err("Respons layanan tidak dikenali.".into()),
        };
        if !valid() {
            return Err("Status sesi telah berubah.".into());
        }
        let caps = if let Some(ref c) = self.cached_caps {
            c.clone()
        } else {
            let c = match send(&IpcRequest::GetCapabilities)? {
                IpcResponse::Capabilities { caps, generation: g } => {
                    generation = g;
                    caps
                }
                _ => Capabilities {
                    service_connected: true,
                    service_version: version.clone(),
                    proto_version: NETWORK_PROTO_VERSION,
                    ..Default::default()
                },
            };
            self.cached_caps = Some(c.clone());
            c
        };

        let wanted: HashSet<&str> = job.desired.iter().map(|d| d.local_id.as_str()).collect();
        if wanted.is_empty() {
            if self.may_own {
                let _ = ack(send(&IpcRequest::StopAll {
                    proto_version: NETWORK_PROTO_VERSION,
                    instance_id: self.instance_id.clone(),
                    request_id: make_opaque_id("stopall"),
                    generation,
                    reason: job.reason.clone(),
                })?)?;
                self.bindings.clear();
                self.may_own = false;
            }
            return Ok(ServiceSnapshot {
                version,
                caps,
                health: CaptureHealth::default(),
                sessions: Vec::new(),
            });
        }

        // Stop any previously bound session no longer desired.
        let remove_locals: Vec<String> = self
            .bindings
            .keys()
            .filter(|lid| !wanted.contains(lid.as_str()))
            .cloned()
            .collect();
        for lid in remove_locals {
            if let Some(remote_id) = self.bindings.remove(&lid) {
                if let Ok((_, g)) = ack(send(&IpcRequest::StopSession {
                    instance_id: self.instance_id.clone(),
                    proto_version: NETWORK_PROTO_VERSION,
                    request_id: make_opaque_id("stop"),
                    session_id: remote_id,
                    reason: job.reason.clone(),
                    generation,
                })?) {
                    generation = g;
                }
            }
        }

        // Start any newly desired sessions.
        for d in &job.desired {
            if self.bindings.contains_key(&d.local_id) {
                continue;
            }
            if !valid() {
                return Err("Izin sudah berubah.".into());
            }
            self.may_own = true;
            let (remote_opt, new_gen) = ack(send(&IpcRequest::StartSession {
                instance_id: self.instance_id.clone(),
                proto_version: NETWORK_PROTO_VERSION,
                request_id: make_opaque_id("start"),
                source_kind: d.source_kind,
                connection_id: d.connection_id.clone(),
                display_label: d.display_label.clone(),
                ip: d.ip.clone(),
                mac: d.mac.clone(),
                consent_confirmed: true,
                generation,
            })?)?;
            generation = new_gen;
            if let Some(rid) = remote_opt.filter(|s| !s.is_empty()) {
                self.bindings.insert(d.local_id.clone(), rid);
            }
        }

        // Send one combined heartbeat for all active sessions.
        let rids: Vec<String> = self.bindings.values().cloned().collect();
        if !rids.is_empty() {
            let reply = send(&IpcRequest::Heartbeat {
                instance_id: self.instance_id.clone(),
                session_ids: rids,
                generation,
            })?;
            if ack(reply).is_err() {
                self.bindings.clear();
                return Err("Sesi layanan berakhir. Menunggu pemeriksaan ulang.".into());
            }
        }

        // Read live captured byte counts, packet counters, health, and discovered hostnames.
        let mut sessions_out = Vec::new();
        let mut health = CaptureHealth::default();
        if let Ok(IpcResponse::Status {
            sessions,
            health: h,
            ..
        }) = send(&IpcRequest::GetStatus)
        {
            health = h;
            for (local_id, remote_id) in &self.bindings {
                if let Some(sv) = sessions.iter().find(|s| &s.session_id == remote_id) {
                    sessions_out.push((local_id.clone(), sv.clone()));
                }
            }
        }

        Ok(ServiceSnapshot {
            version,
            caps,
            health,
            sessions: sessions_out,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn hello(generation: u64) -> IpcResponse {
        IpcResponse::HelloAck {
            proto_version: NETWORK_PROTO_VERSION,
            service_version: "test".into(),
            compatible: true,
            reason: String::new(),
            generation,
        }
    }
    fn wait(link: &mut ServiceLink) -> Reply {
        let start = Instant::now();
        loop {
            if let Some(reply) = link.take() {
                return reply;
            }
            assert!(start.elapsed() < Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn syncs_laptop_and_hotspot_client_together_and_stops_cleanly() {
        let (tx, rx) = mpsc::channel();
        let mut generation = 1u64;
        let mut seq = 0u32;
        let mut link = ServiceLink::with_sender("test-app".into(), move |q| {
            Ok(match q {
                IpcRequest::Hello { .. } => hello(generation),
                IpcRequest::GetCapabilities => IpcResponse::Capabilities {
                    caps: Capabilities {
                        service_connected: true,
                        full_packet_capture: true,
                        hotspot_isolation_verified: true,
                        laptop_capture: true,
                        ..Default::default()
                    },
                    generation,
                },
                IpcRequest::StartSession {
                    source_kind,
                    connection_id,
                    ..
                } => {
                    seq += 1;
                    generation += 1;
                    let rid = format!("R-{seq}");
                    tx.send(format!("start:{}:{connection_id}", source_kind.as_str()))
                        .unwrap();
                    IpcResponse::Ack {
                        ok: true,
                        session_id: Some(rid),
                        message: String::new(),
                        generation,
                    }
                }
                IpcRequest::Heartbeat { session_ids, .. } => {
                    tx.send(format!("beat:{}", session_ids.len())).unwrap();
                    IpcResponse::Ack {
                        ok: true,
                        session_id: session_ids.first().cloned(),
                        message: String::new(),
                        generation,
                    }
                }
                IpcRequest::GetStatus => IpcResponse::Status {
                    sessions: Vec::new(),
                    storage: StorageState::default(),
                    health: CaptureHealth::default(),
                    generation,
                },
                IpcRequest::StopAll { .. } => {
                    generation += 1;
                    tx.send("stopall".into()).unwrap();
                    IpcResponse::Ack {
                        ok: true,
                        session_id: None,
                        message: String::new(),
                        generation,
                    }
                }
                _ => panic!("unexpected req: {q:?}"),
            })
        });
        link.request(
            vec![
                DesiredSession {
                    local_id: "L1".into(),
                    source_kind: SourceKind::Laptop,
                    connection_id: "c-lap".into(),
                    display_label: "Laptop".into(),
                    ip: None,
                    mac: None,
                },
                DesiredSession {
                    local_id: "H1".into(),
                    source_kind: SourceKind::HotspotClient,
                    connection_id: "c-hp1".into(),
                    display_label: "HP A".into(),
                    ip: Some("192.168.137.50".into()),
                    mac: Some("BE:5B:15:CB:87:C6".into()),
                },
            ],
            "opt_in",
        );
        assert!(wait(&mut link).is_ok());
        link.request(Vec::new(), "app_exit");
        assert!(wait(&mut link).is_ok());
        let events: Vec<String> = rx.try_iter().collect();
        assert_eq!(
            events,
            vec![
                "start:laptop:c-lap",
                "start:hotspot_client:c-hp1",
                "beat:2",
                "stopall"
            ]
        );
    }
}
