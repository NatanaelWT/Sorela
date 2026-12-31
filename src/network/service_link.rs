//! Ordered desktop control for the separate Windows service. Only the latest
//! desired session is retained while a pipe call is outstanding. No IPC waits
//! run on the Slint event loop.
use super::{core::*, ipc, worker::Worker};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

struct Check {
    local: Option<String>,
    reason: String,
    revision: u64,
    created: Instant,
}

pub struct Status {
    pub version: String,
    pub session_active: bool,
}

type Reply = Result<Status, String>;

pub struct ServiceLink {
    worker: Worker<Check, (u64, Reply)>,
    next: Option<Check>,
    revision: Arc<AtomicU64>,
    desired: Option<String>,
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
            bound: None,
            may_own: false,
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
            desired: None,
            monitor_requested: false,
        }
    }

    pub fn request(&mut self, local: Option<String>, reason: &str) {
        let changed = local != self.desired;
        if changed {
            self.desired = local.clone();
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        self.monitor_requested |= local.is_some();
        let job = Check {
            local,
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
        if self.desired.is_none() && result.is_ok() {
            self.monitor_requested = false;
        }
        Some(result)
    }

    pub fn finish_shutdown(&mut self) {
        let start = Instant::now();
        while self.worker.busy && start.elapsed() < Duration::from_millis(350) {
            let _ = self.take();
            if self.worker.busy {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
    }
}

#[derive(Clone)]
struct Binding {
    local: String,
    remote: String,
    generation: u64,
}

struct Control {
    instance_id: String,
    bound: Option<Binding>,
    // A lost ACK does not prove the service never received StartSession.
    may_own: bool,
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
        if let Some(bound) = self.bound.clone()
            && job.local.as_deref() == Some(&bound.local)
            && generation == bound.generation
        {
            let reply = send(&IpcRequest::Heartbeat {
                instance_id: self.instance_id.clone(),
                session_id: bound.remote.clone(),
                generation,
            })?;
            let beat = ack(reply);
            if matches!(&beat,Ok((Some(id),g)) if id==&bound.remote && *g==generation) {
                return Ok(Status {
                    version,
                    session_active: true,
                });
            }
            self.bound = None;
            return Err("Sesi layanan berakhir. Menunggu pemeriksaan ulang.".into());
        }
        if self.may_own {
            // Also handles a changed local session and a previous lost ACK.
            let (_, new_gen) = ack(send(&IpcRequest::StopAll {
                proto_version: NETWORK_PROTO_VERSION,
                instance_id: self.instance_id.clone(),
                request_id: make_opaque_id("stop"),
                generation,
                reason: if job.local.is_some() {
                    "session_changed".into()
                } else {
                    job.reason.clone()
                },
            })?)?;
            generation = new_gen;
            self.bound = None;
            self.may_own = false;
        }
        let Some(local) = &job.local else {
            return Ok(Status {
                version,
                session_active: false,
            });
        };
        if !valid() {
            return Err("Izin sudah berubah.".into());
        }
        self.may_own = true;
        let (remote, new_generation) = ack(send(&IpcRequest::StartSession {
            instance_id: self.instance_id.clone(),
            proto_version: NETWORK_PROTO_VERSION,
            request_id: make_opaque_id("start"),
            source_kind: SourceKind::Laptop,
            connection_id: local.clone(),
            display_label: "Laptop".into(),
            ip: None,
            mac: None,
            consent_confirmed: true,
            generation,
        })?)?;
        let remote = remote
            .filter(|id| !id.is_empty())
            .ok_or("ID sesi layanan tidak tersedia.")?;
        self.bound = Some(Binding {
            local: local.clone(),
            remote,
            generation: new_generation,
        });
        Ok(Status {
            version,
            session_active: true,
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
    fn accepted(id: Option<String>, generation: u64) -> IpcResponse {
        IpcResponse::Ack {
            ok: true,
            session_id: id,
            message: String::new(),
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
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn no_opt_in_no_start_then_start_heartbeat_stop_in_order() {
        let (tx, rx) = mpsc::channel();
        let mut generation = 1;
        let mut link = ServiceLink::with_sender("test-app".into(), move |q| {
            Ok(match q {
                IpcRequest::Hello { .. } => hello(generation),
                IpcRequest::StartSession {
                    consent_confirmed: true,
                    connection_id,
                    source_kind: SourceKind::Laptop,
                    generation: 1,
                    ..
                } => {
                    assert_eq!(connection_id, "grant-1");
                    tx.send("start").unwrap();
                    generation = 2;
                    accepted(Some("remote".into()), generation)
                }
                IpcRequest::Heartbeat {
                    session_id,
                    instance_id,
                    generation: 2,
                } => {
                    assert_eq!(instance_id, "test-app");
                    assert_eq!(session_id, "remote");
                    tx.send("beat").unwrap();
                    accepted(Some("remote".into()), generation)
                }
                IpcRequest::StopAll {
                    generation: 2,
                    reason,
                    ..
                } => {
                    assert_eq!(reason, "user_disabled");
                    generation = 3;
                    tx.send("stop").unwrap();
                    accepted(None, generation)
                }
                _ => panic!("Unexpected request"),
            })
        });
        link.request(None, "refresh");
        assert!(!wait(&mut link).unwrap().session_active);
        assert!(rx.try_recv().is_err());
        for _ in 0..2 {
            link.request(Some("grant-1".into()), "refresh");
            assert!(wait(&mut link).unwrap().session_active);
        }
        link.request(None, "user_disabled");
        assert!(!wait(&mut link).unwrap().session_active);
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), ["start", "beat", "stop"]);
    }

    #[test]
    fn revocation_while_hello_is_blocked_never_queues_a_start() {
        let (notify, ready) = mpsc::channel();
        let (proceed, gate) = mpsc::channel();
        let mut first = true;
        let mut link = ServiceLink::with_sender("client".into(), move |req| {
            assert!(matches!(req, IpcRequest::Hello { .. }));
            if first {
                first = false;
                notify.send(()).unwrap();
                gate.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            Ok(hello(1))
        });
        link.request(Some("old".into()), "opt_in");
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        for _ in 0..50 {
            link.request(Some("old".into()), "refresh");
        }
        link.request(None, "read_revoked");
        proceed.send(()).unwrap();
        assert!(!wait(&mut link).unwrap().session_active);
    }

    #[test]
    fn lost_start_response_is_followed_by_an_explicit_stop() {
        let (tx, rx) = mpsc::channel();
        let mut link = ServiceLink::with_sender("client".into(), move |q| match q {
            IpcRequest::Hello { .. } => Ok(hello(1)),
            IpcRequest::StartSession { .. } => Err("Disconnected".into()),
            IpcRequest::StopAll { .. } => {
                tx.send(()).unwrap();
                Ok(accepted(None, 2))
            }
            _ => panic!("unexpected request"),
        });
        link.request(Some("grant".into()), "opt_in");
        assert!(wait(&mut link).is_err());
        link.request(None, "app_exit");
        link.finish_shutdown();
        assert!(rx.try_recv().is_ok());
    }
}
