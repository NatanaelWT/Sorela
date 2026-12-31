//! Separate `network.sqlite3` database & 10 GB decimal rolling packet archive (K08, K09).
//! Keeps metadata strictly separate from packet segment files (`sorela-net-archive/seg-*.sng`).
//! Enforces: 10 GB shared rolling cap (oldest overwritten first), 48h post-session packet expiry,
//! 30d per-observation metadata expiry, crash recovery without reviving permissions, and
//! immediate read-access revocation before physical deletion.

#![allow(dead_code)]

use crate::network::core::{
    ArchiveSummary, CONSENT_TEXT_VER, DeleteReport, DomainView, ExportReport, FlowView,
    META_RETENTION_SECS, PACKET_QUOTA_BYTES, PACKET_RETENTION_SECS, PacketDetail, PacketView,
    ProtocolStat, SegmentView, SessionStateKind, SessionView, SourceKind, StorageState,
    TIME_EXPIRY_ENABLED, UsageEntry, UsageSummary, make_opaque_id, safe_opaque_filename,
};
use crate::network::dissect::{dissect_packet, format_hex_ascii, infer_app_proto_from_ports};
use crate::network::pcapng::{
    LINKTYPE_ETHERNET, LINKTYPE_RAW, copy_epbs_from_segment_remapped, parse_packet_summary,
    read_epb_at, write_epb, write_idb, write_shb,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const ARCHIVE_DIR_NAME: &str = "sorela-net-archive";
pub const DB_FILE_NAME: &str = "network.sqlite3";

/// Export to a sibling file. Preserve an existing destination if the user
/// revokes access, a segment disappears or a write fails before publication.
struct StagingFile(PathBuf);

impl Drop for StagingFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub struct PendingExport {
    staging: StagingFile,
    dest: PathBuf,
    expires_at: Option<i64>,
    report: ExportReport,
}

impl PendingExport {
    pub fn publish(self, now: i64) -> Result<ExportReport> {
        if self.expires_at.is_some_and(|expiry| now >= expiry) {
            return Err(
                "Paket kedaluwarsa saat diekspor. Pilih ulang rentang yang tersedia.".into(),
            );
        }
        fs::rename(&self.staging.0, &self.dest)?;
        Ok(self.report)
    }
}

pub struct NetworkStore {
    conn: Connection,
    pub base_dir: PathBuf,
    pub archive_dir: PathBuf,
    pub quota_bytes: u64,
}

impl NetworkStore {
    /// Secondary worker connections must never run startup recovery on active sessions.
    pub fn worker_connection(base_dir: &Path, writable: bool) -> Result<Self> {
        use rusqlite::OpenFlags;
        let flags = if writable {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
        let conn = Connection::open_with_flags(base_dir.join(DB_FILE_NAME), flags)?;
        conn.busy_timeout(std::time::Duration::from_millis(150))?;
        conn.execute_batch("PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;")?;
        Ok(Self {
            conn,
            base_dir: base_dir.to_path_buf(),
            archive_dir: base_dir.join(ARCHIVE_DIR_NAME),
            quota_bytes: PACKET_QUOTA_BYTES,
        })
    }

    /// Recheck opt-in inside the same write transaction so a late probe can't
    /// resurrect a stopped, deleted, or revoked session. Only local TCP endpoints.
    pub fn record_connections(
        &mut self,
        sid: &str,
        rows: &[FlowView],
        delta: Option<(i64, i64, u64, u64)>,
    ) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let allowed:bool=tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM net_sessions s JOIN net_permissions p ON p.session_id=s.session_id
             WHERE s.session_id=? AND s.ended_at IS NULL AND s.read_revoked=0 AND s.source_kind='laptop'
             AND p.scope='connections' AND p.status='granted' AND p.revoked_at IS NULL)",[sid],|r|r.get(0))?;
        if !allowed {
            return Ok(());
        }
        if let Some((ts, dt, rx, sent)) = delta {
            let (rx, sent) = (i64::try_from(rx)?, i64::try_from(sent)?);
            let n=tx.execute("INSERT OR IGNORE INTO net_buckets(session_id,bucket_ts,interval_secs,rx_bytes,tx_bytes)
                         VALUES(?,?,?,?,?)",params![sid,ts,dt,rx,sent])?;
            if n == 1 {
                tx.execute("UPDATE net_sessions SET rx_bytes=COALESCE(rx_bytes,0)+?, tx_bytes=COALESCE(tx_bytes,0)+? WHERE session_id=?",
                           params![rx,sent,sid])?;
            }
        }
        {
            let mut stmt=tx.prepare_cached(
                "INSERT INTO net_flows(flow_id,session_id,started_at,ended_at,local_ip,local_port,remote_ip,remote_port,proto,app_proto,domain_hint,app_name,quality)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(flow_id) DO UPDATE SET ended_at=excluded.ended_at")?;
            for f in rows
                .iter()
                .filter(|f| f.proto == "TCP" && f.session_id == sid && f.source_kind == "laptop")
            {
                let ap = if f.app_proto.is_empty() {
                    infer_app_proto_from_ports(&f.proto, f.local_port, f.remote_port).to_string()
                } else {
                    f.app_proto.clone()
                };
                stmt.execute(params![
                    f.flow_id,
                    sid,
                    f.started_at,
                    f.ended_at,
                    f.local_ip,
                    f.local_port,
                    f.remote_ip,
                    f.remote_port,
                    f.proto,
                    ap,
                    f.domain_hint,
                    f.app_name,
                    f.quality
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn open(base_dir: &Path) -> Result<Self> {
        Self::open_with_quota(base_dir, PACKET_QUOTA_BYTES)
    }

    pub fn open_with_quota(base_dir: &Path, quota_bytes: u64) -> Result<Self> {
        let archive_dir = base_dir.join(ARCHIVE_DIR_NAME);
        fs::create_dir_all(&archive_dir)?;
        #[cfg(all(target_os = "windows", not(feature = "ui-test")))]
        restrict_dir_to_current_user(&archive_dir);
        let db_path = base_dir.join(DB_FILE_NAME);
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;
             PRAGMA foreign_keys=ON;
             PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS net_meta(
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS net_sessions(
                 session_id TEXT PRIMARY KEY,
                 source_kind TEXT NOT NULL,
                 connection_id TEXT NOT NULL,
                 display_label TEXT NOT NULL,
                 ip TEXT,
                 mac TEXT,
                 started_at INTEGER NOT NULL,
                 ended_at INTEGER,
                 state TEXT NOT NULL,
                 stop_reason TEXT NOT NULL DEFAULT '',
                 quality TEXT NOT NULL DEFAULT 'ok',
                 read_revoked INTEGER NOT NULL DEFAULT 0,
                 rx_bytes INTEGER,
                 tx_bytes INTEGER,
                 pkts_captured INTEGER NOT NULL DEFAULT 0,
                 pkts_dropped INTEGER NOT NULL DEFAULT 0,
                 pkts_truncated INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS net_permissions(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id TEXT NOT NULL REFERENCES net_sessions(session_id) ON DELETE CASCADE,
                 scope TEXT NOT NULL,
                 granted_at INTEGER NOT NULL,
                 revoked_at INTEGER,
                 status TEXT NOT NULL,
                 text_version INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS net_flows(
                 flow_id TEXT PRIMARY KEY,
                 session_id TEXT NOT NULL REFERENCES net_sessions(session_id) ON DELETE CASCADE,
                 started_at INTEGER NOT NULL,
                 ended_at INTEGER NOT NULL,
                 local_ip TEXT NOT NULL,
                 local_port INTEGER NOT NULL,
                 remote_ip TEXT NOT NULL,
                 remote_port INTEGER NOT NULL,
                 proto TEXT NOT NULL,
                 app_name TEXT,
                 rx_bytes INTEGER,
                 tx_bytes INTEGER,
                 quality TEXT NOT NULL DEFAULT 'ok'
             );
             CREATE TABLE IF NOT EXISTS net_domains(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id TEXT NOT NULL REFERENCES net_sessions(session_id) ON DELETE CASCADE,
                 flow_id TEXT,
                 observed_at INTEGER NOT NULL,
                 domain TEXT NOT NULL,
                 evidence_kind TEXT NOT NULL,
                 confidence TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS net_buckets(
                 session_id TEXT NOT NULL REFERENCES net_sessions(session_id) ON DELETE CASCADE,
                 bucket_ts INTEGER NOT NULL,
                 interval_secs INTEGER NOT NULL,
                 rx_bytes INTEGER NOT NULL DEFAULT 0,
                 tx_bytes INTEGER NOT NULL DEFAULT 0,
                 packets INTEGER NOT NULL DEFAULT 0,
                 dropped INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(session_id, bucket_ts, interval_secs)
             );
             CREATE TABLE IF NOT EXISTS net_segments(
                 segment_id TEXT PRIMARY KEY,
                 session_id TEXT NOT NULL REFERENCES net_sessions(session_id) ON DELETE CASCADE,
                 started_at INTEGER NOT NULL,
                 ended_at INTEGER NOT NULL,
                 size_bytes INTEGER NOT NULL DEFAULT 0,
                 packet_count INTEGER NOT NULL DEFAULT 0,
                 status TEXT NOT NULL,
                 expires_at INTEGER NOT NULL,
                 file_name TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS net_packet_idx(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id TEXT NOT NULL REFERENCES net_sessions(session_id) ON DELETE CASCADE,
                 segment_id TEXT NOT NULL REFERENCES net_segments(segment_id) ON DELETE CASCADE,
                 pkt_no INTEGER NOT NULL,
                 ts_us INTEGER NOT NULL,
                 file_offset INTEGER NOT NULL,
                 cap_len INTEGER NOT NULL,
                 orig_len INTEGER NOT NULL,
                 src_ip TEXT NOT NULL,
                 src_port INTEGER NOT NULL,
                 dst_ip TEXT NOT NULL,
                 dst_port INTEGER NOT NULL,
                 proto TEXT NOT NULL,
                 truncated INTEGER NOT NULL DEFAULT 0,
                 encrypted INTEGER NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS net_events(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 ts INTEGER NOT NULL,
                 session_id TEXT,
                 kind TEXT NOT NULL,
                 reason_code TEXT NOT NULL,
                 detail_code TEXT NOT NULL DEFAULT ''
             );
             CREATE INDEX IF NOT EXISTS idx_net_flows_end ON net_flows(ended_at DESC);
             CREATE INDEX IF NOT EXISTS idx_net_domains_time ON net_domains(observed_at DESC);
             CREATE INDEX IF NOT EXISTS idx_net_packets_time ON net_packet_idx(ts_us DESC);
             CREATE INDEX IF NOT EXISTS idx_net_flows_ses_ts ON net_flows(session_id, started_at DESC);
             CREATE INDEX IF NOT EXISTS idx_net_dom_ses_ts ON net_domains(session_id, observed_at DESC);
             CREATE INDEX IF NOT EXISTS idx_net_dom_name ON net_domains(domain, observed_at DESC);
             CREATE INDEX IF NOT EXISTS idx_net_seg_status_end ON net_segments(status, ended_at ASC);
             CREATE INDEX IF NOT EXISTS idx_net_pkt_ses_ts ON net_packet_idx(session_id, ts_us DESC);
             CREATE INDEX IF NOT EXISTS idx_net_pkt_seg ON net_packet_idx(segment_id);
             INSERT OR IGNORE INTO net_meta(key, value) VALUES('schema_version', '2');",
        )?;
        migrate_network_schema(&conn)?;
        let mut store = Self {
            conn,
            base_dir: base_dir.to_path_buf(),
            archive_dir,
            quota_bytes: quota_bytes.max(1024),
        };
        let now = chrono::Utc::now().timestamp();
        store.recover_on_open(now)?;
        store.enforce_retention_and_quota(now, 0)?;
        Ok(store)
    }

    /// Crash recovery: close dangling active sessions/segments, mark missing files corrupt/overwritten,
    /// NEVER revive hotspot permissions from archive.
    pub fn recover_on_open(&mut self, now: i64) -> Result<()> {
        let exp = now + PACKET_RETENTION_SECS;
        self.conn.execute(
            "UPDATE net_sessions SET ended_at=COALESCE(ended_at, ?), state='stopped', stop_reason='recovered_after_exit', quality='interrupted'
             WHERE ended_at IS NULL",
            params![now],
        )?;
        self.conn.execute(
            "UPDATE net_segments SET status='corrupt', expires_at=CASE WHEN expires_at=0 THEN ? ELSE expires_at END
             WHERE status='writing'",
            params![exp],
        )?;
        let mut missing_ids = Vec::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT segment_id, file_name FROM net_segments WHERE status IN ('ready','corrupt')",
            )?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (sid, fname) = row?;
                if !safe_opaque_filename(&fname) || !self.archive_dir.join(&fname).exists() {
                    missing_ids.push(sid);
                }
            }
        }
        for sid in missing_ids {
            self.conn.execute(
                "UPDATE net_segments SET status='corrupt' WHERE segment_id=?",
                params![sid],
            )?;
            self.conn.execute(
                "DELETE FROM net_packet_idx WHERE segment_id=?",
                params![sid],
            )?;
        }
        Ok(())
    }

    pub fn log_event(
        &self,
        ts: i64,
        session_id: Option<&str>,
        kind: &str,
        reason_code: &str,
        detail_code: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO net_events(ts, session_id, kind, reason_code, detail_code) VALUES(?,?,?,?,?)",
            params![ts, session_id, kind, reason_code, detail_code],
        )?;
        Ok(())
    }

    pub fn update_session_label(&self, session_id: &str, label: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE net_sessions SET display_label=? WHERE session_id=? AND read_revoked=0",
            params![label, session_id],
        )?;
        Ok(())
    }

    /// Atomically persist one captured `PktMon` micro-batch (bytes, flows, domains, PCAPNG packets).
    /// Rechecks session active & non-revoked status inside the same transaction so stopped/revoked
    /// sessions never receive late packets.
    #[allow(clippy::too_many_arguments)]
    pub fn record_captured_batch(
        &mut self,
        sid: &str,
        now: i64,
        rx_delta: u64,
        tx_delta: u64,
        pkts_dropped: u64,
        flows: &[FlowView],
        domains: &[(i64, String, &str, &str)],
        packets: &[(i64, u32, Vec<u8>)],
    ) -> Result<bool> {
        self.record_captured_batch_with_link(
            sid,
            now,
            rx_delta,
            tx_delta,
            pkts_dropped,
            flows,
            domains,
            packets,
            LINKTYPE_RAW,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_captured_batch_with_link(
        &mut self,
        sid: &str,
        now: i64,
        rx_delta: u64,
        tx_delta: u64,
        pkts_dropped: u64,
        flows: &[FlowView],
        domains: &[(i64, String, &str, &str)],
        packets: &[(i64, u32, Vec<u8>)],
        link_type: u16,
    ) -> Result<bool> {
        let allowed: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM net_sessions s
             WHERE s.session_id=? AND s.ended_at IS NULL AND s.read_revoked=0)",
            params![sid],
            |r| r.get(0),
        )?;
        if !allowed {
            return Ok(false);
        }
        let tx = self.conn.unchecked_transaction()?;
        let bucket_ts = (now / 10) * 10;
        let pkts_cnt = packets.len() as u64;
        if rx_delta > 0 || tx_delta > 0 || pkts_cnt > 0 || pkts_dropped > 0 {
            tx.execute(
                "INSERT INTO net_buckets(session_id, bucket_ts, interval_secs, rx_bytes, tx_bytes, packets, dropped)
                 VALUES(?,?,10,?,?,?,?)
                 ON CONFLICT(session_id, bucket_ts, interval_secs) DO UPDATE SET
                   rx_bytes = rx_bytes + excluded.rx_bytes,
                   tx_bytes = tx_bytes + excluded.tx_bytes,
                   packets = packets + excluded.packets,
                   dropped = dropped + excluded.dropped",
                params![sid, bucket_ts, rx_delta as i64, tx_delta as i64, pkts_cnt as i64, pkts_dropped as i64],
            )?;
            tx.execute(
                "UPDATE net_sessions SET rx_bytes=COALESCE(rx_bytes,0)+?, tx_bytes=COALESCE(tx_bytes,0)+?, pkts_dropped=pkts_dropped+?, state='recording', quality='ok'
                 WHERE session_id=? AND ended_at IS NULL AND read_revoked=0",
                params![rx_delta as i64, tx_delta as i64, pkts_dropped as i64, sid],
            )?;
        }
        {
            let mut fstmt = tx.prepare_cached(
                "INSERT INTO net_flows(flow_id, session_id, started_at, ended_at, local_ip, local_port, remote_ip, remote_port, proto, app_proto, domain_hint, app_name, rx_bytes, tx_bytes, quality)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(flow_id) DO UPDATE SET
                   ended_at = MAX(ended_at, excluded.ended_at),
                   app_proto = CASE WHEN excluded.app_proto NOT IN ('','TCP','UDP') THEN excluded.app_proto ELSE net_flows.app_proto END,
                   domain_hint = CASE WHEN net_flows.domain_hint='' THEN excluded.domain_hint ELSE net_flows.domain_hint END,
                   rx_bytes = COALESCE(rx_bytes,0) + COALESCE(excluded.rx_bytes,0),
                   tx_bytes = COALESCE(tx_bytes,0) + COALESCE(excluded.tx_bytes,0)",
            )?;
            for f in flows {
                let ap = if f.app_proto.is_empty() {
                    infer_app_proto_from_ports(&f.proto, f.local_port, f.remote_port).to_string()
                } else {
                    f.app_proto.clone()
                };
                fstmt.execute(params![
                    f.flow_id,
                    sid,
                    f.started_at,
                    f.ended_at,
                    f.local_ip,
                    f.local_port as i64,
                    f.remote_ip,
                    f.remote_port as i64,
                    f.proto,
                    ap,
                    f.domain_hint,
                    f.app_name,
                    f.rx_bytes.map(|v| v as i64),
                    f.tx_bytes.map(|v| v as i64),
                    f.quality,
                ])?;
            }
        }
        {
            let mut dstmt = tx.prepare_cached(
                "INSERT INTO net_domains(session_id, flow_id, observed_at, domain, evidence_kind, confidence)
                 VALUES(?,NULL,?,?,?,?)",
            )?;
            for (ts, domain, ev_kind, conf) in domains {
                let norm_ev = if *ev_kind == "tls_sni" { "sni" } else { *ev_kind };
                dstmt.execute(params![sid, *ts, domain, norm_ev, *conf])?;
            }
        }
        tx.commit()?;
        if !packets.is_empty() {
            let _ = self.write_packet_segment_with_link(sid, now, packets, link_type)?;
        }
        Ok(true)
    }

    pub fn insert_session(&self, s: &SessionView, consent_granted: bool) -> Result<()> {
        let state_s = match s.state {
            SessionStateKind::Preparing => "preparing",
            SessionStateKind::Recording => "recording",
            SessionStateKind::Limited => "limited",
            SessionStateKind::Stopped => "stopped",
            SessionStateKind::Failed => "failed",
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO net_sessions(
                session_id, source_kind, connection_id, display_label, ip, mac,
                started_at, ended_at, state, stop_reason, quality, read_revoked,
                rx_bytes, tx_bytes, pkts_captured, pkts_dropped, pkts_truncated
             ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                s.session_id,
                s.source_kind.as_str(),
                s.connection_id,
                s.display_label,
                s.ip,
                s.mac,
                s.started_at,
                s.ended_at,
                state_s,
                s.stop_reason,
                s.quality,
                s.read_revoked as i32,
                s.rx_bytes.map(|v| v as i64),
                s.tx_bytes.map(|v| v as i64),
                s.pkts_captured as i64,
                s.pkts_dropped as i64,
                s.pkts_truncated as i64,
            ],
        )?;
        if consent_granted {
            for scope in ["connections", "domains", "full_packets"] {
                self.conn.execute(
                    "INSERT INTO net_permissions(session_id, scope, granted_at, status, text_version)
                     VALUES(?,?,?,'granted',?)",
                    params![s.session_id, scope, s.started_at, CONSENT_TEXT_VER],
                )?;
            }
        }
        Ok(())
    }

    pub fn close_session(&self, session_id: &str, ended_at: i64, reason: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE net_sessions SET ended_at=?, state='stopped', stop_reason=? WHERE session_id=?",
            params![ended_at, reason, session_id],
        )?;
        // No time expiry by default: keep expires_at = 0 so packets stay until manual delete or 10 GB FIFO.
        if TIME_EXPIRY_ENABLED {
            let exp = ended_at + PACKET_RETENTION_SECS;
            self.conn.execute(
                "UPDATE net_segments SET expires_at=CASE WHEN expires_at=0 OR expires_at > ? THEN ? ELSE expires_at END
                 WHERE session_id=? AND status='ready'",
                params![exp, exp, session_id],
            )?;
        }
        self.conn.execute(
            "UPDATE net_permissions SET revoked_at=? WHERE session_id=? AND revoked_at IS NULL",
            params![ended_at, session_id],
        )?;
        self.log_event(ended_at, Some(session_id), "session_end", reason, "")?;
        Ok(())
    }

    pub fn revoke_read_access(&self, session_id: &str, now: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE net_sessions SET read_revoked=1 WHERE session_id=?",
            params![session_id],
        )?;
        self.conn.execute(
            "UPDATE net_permissions SET status='read_revoked', revoked_at=? WHERE session_id=?",
            params![now, session_id],
        )?;
        self.log_event(now, Some(session_id), "read_revoked", "user_action", "")?;
        Ok(())
    }

    pub fn add_flow(&self, f: &FlowView) -> Result<()> {
        let ap = if f.app_proto.is_empty() {
            infer_app_proto_from_ports(&f.proto, f.local_port, f.remote_port).to_string()
        } else {
            f.app_proto.clone()
        };
        self.conn.execute(
            "INSERT OR REPLACE INTO net_flows(
                flow_id, session_id, started_at, ended_at, local_ip, local_port,
                remote_ip, remote_port, proto, app_proto, domain_hint, app_name, rx_bytes, tx_bytes, quality
             ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                f.flow_id,
                f.session_id,
                f.started_at,
                f.ended_at,
                f.local_ip,
                f.local_port as i64,
                f.remote_ip,
                f.remote_port as i64,
                f.proto,
                ap,
                f.domain_hint,
                f.app_name,
                f.rx_bytes.map(|v| v as i64),
                f.tx_bytes.map(|v| v as i64),
                f.quality,
            ],
        )?;
        Ok(())
    }

    pub fn add_domain(
        &self,
        session_id: &str,
        flow_id: Option<&str>,
        observed_at: i64,
        domain: &str,
        evidence_kind: &str,
        confidence: &str,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO net_domains(session_id, flow_id, observed_at, domain, evidence_kind, confidence)
             VALUES(?,?,?,?,?,?)",
            params![session_id, flow_id, observed_at, domain, evidence_kind, confidence],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn upsert_bucket(
        &self,
        session_id: &str,
        bucket_ts: i64,
        interval_secs: i64,
        rx: u64,
        tx: u64,
        pkts: u64,
        dropped: u64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO net_buckets(session_id, bucket_ts, interval_secs, rx_bytes, tx_bytes, packets, dropped)
             VALUES(?,?,?,?,?,?,?)
             ON CONFLICT(session_id, bucket_ts, interval_secs) DO UPDATE SET
                 rx_bytes = rx_bytes + excluded.rx_bytes,
                 tx_bytes = tx_bytes + excluded.tx_bytes,
                 packets = packets + excluded.packets,
                 dropped = dropped + excluded.dropped",
            params![session_id, bucket_ts, interval_secs, rx as i64, tx as i64, pkts as i64, dropped as i64],
        )?;
        Ok(())
    }

    /// Write a real PCAPNG segment for authorized session packets, enforcing rolling 10 GB quota first.
    /// Returns `(segment_id, packet_count)`.
    pub fn write_packet_segment(
        &mut self,
        session_id: &str,
        now: i64,
        packets: &[(i64, u32, Vec<u8>)], // (ts_us, orig_len, raw_ip_bytes)
    ) -> Result<(String, u64)> {
        self.write_packet_segment_with_link(session_id, now, packets, LINKTYPE_RAW)
    }

    pub fn write_packet_segment_with_link(
        &mut self,
        session_id: &str,
        now: i64,
        packets: &[(i64, u32, Vec<u8>)],
        link_type: u16,
    ) -> Result<(String, u64)> {
        if packets.is_empty() {
            return Ok((String::new(), 0));
        }
        let est_bytes: u64 = packets
            .iter()
            .map(|(_, _, b)| 32 + b.len() as u64 + 4)
            .sum::<u64>()
            + 64;
        if est_bytes > self.quota_bytes {
            return Err("Segmen melebihi kuota arsip.".into());
        }
        self.enforce_retention_and_quota(now, est_bytes)?;

        let seg_id = make_opaque_id("seg");
        let file_name = format!("{seg_id}.sng");
        let file_path = self.archive_dir.join(&file_name);
        let start_ts = packets
            .iter()
            .map(|(t, _, _)| *t / 1_000_000)
            .min()
            .unwrap_or(now);
        let end_ts = packets
            .iter()
            .map(|(t, _, _)| *t / 1_000_000)
            .max()
            .unwrap_or(now);
        let expires_at = if TIME_EXPIRY_ENABLED {
            end_ts + PACKET_RETENTION_SECS
        } else {
            0
        };

        self.conn.execute(
            "INSERT INTO net_segments(segment_id, session_id, started_at, ended_at, size_bytes, packet_count, status, expires_at, file_name, link_type)
             VALUES(?,?,?,?,0,0,'writing',?,?,?)",
            params![seg_id, session_id, start_ts, end_ts, expires_at, file_name, link_type as i64],
        )?;

        let mut writer = BufWriter::new(File::create(&file_path)?);
        let mut offset = 0u64;
        offset += write_shb(&mut writer)?;
        offset += write_idb(&mut writer, link_type, 65535)?;

        let base_pkt_no: u64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(pkt_no), 0) FROM net_packet_idx WHERE session_id=?",
                params![session_id],
                |r| r.get::<_, i64>(0),
            )?
            .max(0) as u64;

        let mut truncated_cnt = 0u64;
        let tx = self.conn.unchecked_transaction()?;
        for (idx, (ts_us, orig_len, raw)) in packets.iter().enumerate() {
            let pkt_off = offset;
            let written = write_epb(&mut writer, *ts_us, raw, *orig_len)?;
            offset += written;
            let parsed = parse_packet_summary(raw, *orig_len, link_type);
            if parsed.truncated {
                truncated_cnt += 1;
            }
            let host_hint = parsed.host_hint.unwrap_or_default();
            tx.execute(
                "INSERT INTO net_packet_idx(
                    session_id, segment_id, pkt_no, ts_us, file_offset, cap_len, orig_len,
                    src_ip, src_port, dst_ip, dst_port, proto, app_proto, info, src_mac, dst_mac, host_hint, tcp_flags, truncated, encrypted
                 ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    session_id,
                    seg_id,
                    (base_pkt_no + idx as u64 + 1) as i64,
                    *ts_us,
                    pkt_off as i64,
                    raw.len() as i64,
                    *orig_len as i64,
                    parsed.src_ip,
                    parsed.src_port as i64,
                    parsed.dst_ip,
                    parsed.dst_port as i64,
                    parsed.proto,
                    parsed.app_proto,
                    parsed.info,
                    parsed.src_mac,
                    parsed.dst_mac,
                    host_hint,
                    parsed.tcp_flags as i64,
                    parsed.truncated as i32,
                    parsed.encrypted as i32,
                ],
            )?;
        }
        writer.flush()?;
        let final_size = offset;
        tx.execute(
            "UPDATE net_segments SET size_bytes=?, packet_count=?, status='ready' WHERE segment_id=?",
            params![final_size as i64, packets.len() as i64, seg_id],
        )?;
        tx.execute(
            "UPDATE net_sessions SET pkts_captured = pkts_captured + ?, pkts_truncated = pkts_truncated + ? WHERE session_id=?",
            params![packets.len() as i64, truncated_cnt as i64, session_id],
        )?;
        tx.commit()?;
        self.enforce_retention_and_quota(now, 0)?;
        Ok((seg_id, packets.len() as u64))
    }

    /// Enforce ONLY the 10 GB decimal rolling FIFO packet quota by default (no time-based deletion).
    /// Metadata (`net_flows`, `net_domains`, `net_sessions`, `net_buckets`) is preserved until manual deletion.
    pub fn enforce_retention_and_quota(
        &mut self,
        now: i64,
        incoming_bytes: u64,
    ) -> Result<(u64, u64)> {
        let mut expired_files = 0u64;
        let mut overwritten_files = 0u64;

        // Time-based expiry is disabled by default (TIME_EXPIRY_ENABLED == false).
        if TIME_EXPIRY_ENABLED {
            let expired: Vec<(String, String)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT g.segment_id, g.file_name
                     FROM net_segments g
                     JOIN net_sessions s ON s.session_id = g.session_id
                     WHERE g.status = 'ready' AND s.ended_at IS NOT NULL AND g.expires_at > 0 AND g.expires_at <= ?",
                )?;
                let rows = stmt.query_map(params![now], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (seg_id, fname) in expired {
                if safe_opaque_filename(&fname) {
                    let _ = fs::remove_file(self.archive_dir.join(&fname));
                }
                self.conn.execute(
                    "DELETE FROM net_packet_idx WHERE segment_id=?",
                    params![seg_id],
                )?;
                self.conn.execute(
                    "UPDATE net_segments SET status='expired', size_bytes=0 WHERE segment_id=?",
                    params![seg_id],
                )?;
                expired_files += 1;
            }
        }

        // Rolling FIFO quota (10 GB decimal): overwrite oldest `ready` segments, keeping all metadata!
        let mut used: u64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(size_bytes), 0) FROM net_segments WHERE status='ready'",
                [],
                |r| r.get::<_, i64>(0),
            )?
            .max(0) as u64;
        if used.saturating_add(incoming_bytes) > self.quota_bytes {
            let candidates: Vec<(String, String, u64)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT segment_id, file_name, size_bytes FROM net_segments
                     WHERE status='ready' ORDER BY ended_at ASC, started_at ASC, rowid ASC",
                )?;
                let rows = stmt.query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.max(0) as u64))
                })?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (seg_id, fname, sz) in candidates {
                if used.saturating_add(incoming_bytes) <= self.quota_bytes {
                    break;
                }
                if safe_opaque_filename(&fname) {
                    let _ = fs::remove_file(self.archive_dir.join(&fname));
                }
                self.conn.execute(
                    "DELETE FROM net_packet_idx WHERE segment_id=?",
                    params![seg_id],
                )?;
                self.conn.execute(
                    "UPDATE net_segments SET status='overwritten', size_bytes=0 WHERE segment_id=?",
                    params![seg_id],
                )?;
                used = used.saturating_sub(sz);
                overwritten_files += 1;
            }
        }

        // Metadata time-expiry is disabled unless TIME_EXPIRY_ENABLED is explicitly enabled.
        if TIME_EXPIRY_ENABLED {
            let meta_cutoff = now - META_RETENTION_SECS;
            self.conn.execute(
                "DELETE FROM net_flows WHERE ended_at < ?",
                params![meta_cutoff],
            )?;
            self.conn.execute(
                "DELETE FROM net_domains WHERE observed_at < ?",
                params![meta_cutoff],
            )?;
            self.conn.execute(
                "DELETE FROM net_buckets WHERE bucket_ts < ?",
                params![meta_cutoff],
            )?;
            self.conn
                .execute("DELETE FROM net_events WHERE ts < ?", params![meta_cutoff])?;
            self.conn.execute("DELETE FROM net_sessions WHERE ended_at IS NOT NULL AND ended_at < ?
                AND NOT EXISTS (SELECT 1 FROM net_segments g WHERE g.session_id=net_sessions.session_id AND g.status='ready')", [meta_cutoff])?;
        }

        Ok((expired_files, overwritten_files))
    }

    pub fn storage_state(&self) -> Result<StorageState> {
        let (used_bytes, segment_count, oldest_ts, newest_ts): (
            i64,
            i64,
            Option<i64>,
            Option<i64>,
        ) = self.conn.query_row(
            "SELECT COALESCE(SUM(size_bytes),0), COUNT(*), MIN(started_at), MAX(ended_at)
             FROM net_segments WHERE status='ready'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let overwritten_count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_segments WHERE status='overwritten'",
            [],
            |r| r.get(0),
        )?;
        let expired_count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_segments WHERE status='expired'",
            [],
            |r| r.get(0),
        )?;
        Ok(StorageState {
            quota_bytes: self.quota_bytes,
            used_bytes: used_bytes.max(0) as u64,
            segment_count: segment_count.max(0) as u64,
            overwritten_count: overwritten_count.max(0) as u64,
            expired_count: expired_count.max(0) as u64,
            oldest_packet_ts: oldest_ts,
            newest_packet_ts: newest_ts,
            disk_free_bytes: None,
        })
    }

    pub fn list_sessions(
        &self,
        limit: u32,
        offset: u32,
        include_revoked: bool,
    ) -> Result<(Vec<SessionView>, u64)> {
        let (rows, total, _) = self.list_sessions_paged("", "", limit, offset, include_revoked)?;
        Ok((rows, total))
    }

    pub fn list_sessions_paged(
        &self,
        query: &str,
        source_filter: &str,
        limit: u32,
        offset: u32,
        include_revoked: bool,
    ) -> Result<(Vec<SessionView>, u64, bool)> {
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let src_f = match source_filter.trim().to_ascii_lowercase().as_str() {
            "laptop" => "laptop",
            "hotspot" | "hotspot_client" | "perangkat" => "hotspot_client",
            _ => "",
        };
        let revoked_sql = if include_revoked { "1=1" } else { "s.read_revoked=0" };
        let filter_sql = format!(
            "{revoked_sql}
             AND (?1 = '' OR s.source_kind = ?1)
             AND (?2 = '%%' OR LOWER(s.display_label) LIKE ?2 OR LOWER(COALESCE(s.ip,'')) LIKE ?2
                  OR LOWER(COALESCE(s.mac,'')) LIKE ?2 OR LOWER(s.session_id) LIKE ?2
                  OR LOWER(s.stop_reason) LIKE ?2)"
        );
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM net_sessions s WHERE {filter_sql}"),
            params![src_f, q_like],
            |r| r.get(0),
        )?;
        let fetch_limit = limit.clamp(1, 500) as i64 + 1;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.session_id, s.source_kind, s.connection_id, s.display_label, s.ip, s.mac,
                    s.started_at, s.ended_at, s.state, s.stop_reason, s.quality, s.read_revoked,
                    s.rx_bytes, s.tx_bytes, s.pkts_captured, s.pkts_dropped, s.pkts_truncated,
                    (SELECT COUNT(*) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='ready') AS ready_segs,
                    (SELECT COUNT(*) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='overwritten') AS ov_segs,
                    (SELECT COUNT(*) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='expired') AS ex_segs,
                    (SELECT MAX(NULLIF(g.expires_at,0)) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='ready') AS ret_until
             FROM net_sessions s
             WHERE {filter_sql}
             ORDER BY s.started_at DESC, s.session_id DESC
             LIMIT ?3 OFFSET ?4"
        ))?;
        let rows_iter = stmt.query_map(params![src_f, q_like, fetch_limit, offset as i64], |r| {
            let state_s: String = r.get(8)?;
            let state = match state_s.as_str() {
                "preparing" => SessionStateKind::Preparing,
                "recording" => SessionStateKind::Recording,
                "limited" => SessionStateKind::Limited,
                "failed" => SessionStateKind::Failed,
                _ => SessionStateKind::Stopped,
            };
            let ready: i64 = r.get(17)?;
            let ov: i64 = r.get(18)?;
            let ex: i64 = r.get(19)?;
            let packet_status = if ready > 0 && ov > 0 {
                "sebagian tertimpa".into()
            } else if ready > 0 {
                "tersedia".into()
            } else if ov > 0 {
                "tertimpa".into()
            } else if ex > 0 {
                "dihapus".into()
            } else {
                "tanpa paket".into()
            };
            Ok(SessionView {
                session_id: r.get(0)?,
                source_kind: SourceKind::parse(&r.get::<_, String>(1)?),
                connection_id: r.get(2)?,
                display_label: r.get(3)?,
                ip: r.get(4)?,
                mac: r.get(5)?,
                started_at: r.get(6)?,
                ended_at: r.get(7)?,
                state,
                stop_reason: r.get(9)?,
                quality: r.get(10)?,
                read_revoked: r.get::<_, i32>(11)? != 0,
                rx_bytes: r.get::<_, Option<i64>>(12)?.map(|v| v.max(0) as u64),
                tx_bytes: r.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                pkts_captured: r.get::<_, i64>(14)?.max(0) as u64,
                pkts_dropped: r.get::<_, i64>(15)?.max(0) as u64,
                pkts_truncated: r.get::<_, i64>(16)?.max(0) as u64,
                packet_status,
                retention_until: r.get(20)?,
            })
        })?;
        let mut rows: Vec<SessionView> = rows_iter.collect::<rusqlite::Result<_>>()?;
        let cap = limit.clamp(1, 500) as usize;
        let has_more = rows.len() > cap;
        if has_more {
            rows.truncate(cap);
        }
        Ok((rows, total.max(0) as u64, has_more))
    }

    pub fn list_flows(
        &self,
        session_id: Option<&str>,
        query: &str,
        _now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<FlowView>, u64)> {
        let (rows, total, _, _) =
            self.list_flows_paged(session_id, query, &[], "", limit, None, offset)?;
        Ok((rows, total))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_flows_paged(
        &self,
        session_id: Option<&str>,
        query: &str,
        protos: &[String],
        state_filter: &str,
        limit: u32,
        cursor: Option<(i64, String)>,
        offset: u32,
    ) -> Result<(Vec<FlowView>, u64, Option<(i64, String)>, bool)> {
        use rusqlite::types::Value;
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let ses_f = session_id.unwrap_or("").to_string();
        let state_sql = match state_filter.trim().to_ascii_lowercase().as_str() {
            "active" | "aktif" => "s.ended_at IS NULL",
            "closed" | "selesai" | "stopped" => "s.ended_at IS NOT NULL",
            _ => "1=1",
        };
        let (p_sql, p_binds) = proto_filter_sql(
            "CASE WHEN f.app_proto='' THEN f.proto ELSE f.app_proto END",
            "f.proto",
            protos,
            3,
        );
        let where_base = format!(
            "s.read_revoked=0 AND {state_sql}
             AND (?1 = '' OR f.session_id = ?1)
             AND (?2 = '%%' OR LOWER(f.remote_ip) LIKE ?2 OR LOWER(f.local_ip) LIKE ?2
                  OR CAST(f.remote_port AS TEXT) LIKE ?2 OR CAST(f.local_port AS TEXT) LIKE ?2
                  OR LOWER(f.proto) LIKE ?2 OR LOWER(f.app_proto) LIKE ?2
                  OR LOWER(f.domain_hint) LIKE ?2 OR LOWER(COALESCE(f.app_name,'')) LIKE ?2
                  OR LOWER(s.display_label) LIKE ?2)
             AND ({p_sql})"
        );
        let mut count_params: Vec<Value> = vec![Value::Text(ses_f), Value::Text(q_like)];
        count_params.extend(p_binds.iter().cloned().map(Value::Text));
        let total: i64 = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM net_flows f JOIN net_sessions s ON s.session_id = f.session_id WHERE {where_base}"
            ),
            rusqlite::params_from_iter(count_params.iter()),
            |r| r.get(0),
        )?;
        let cap = limit.clamp(1, 500) as usize;
        let next_idx = 3 + p_binds.len();
        let mut row_params = count_params;
        let (cursor_sql, offset_sql) = if let Some((c_ts, c_id)) = cursor {
            row_params.push(Value::Integer(c_ts));
            row_params.push(Value::Text(c_id));
            row_params.push(Value::Integer(cap as i64 + 1));
            (
                format!(
                    "AND (f.ended_at < ?{next_idx} OR (f.ended_at = ?{next_idx} AND f.flow_id < ?{}))",
                    next_idx + 1
                ),
                format!("LIMIT ?{}", next_idx + 2),
            )
        } else {
            row_params.push(Value::Integer(cap as i64 + 1));
            row_params.push(Value::Integer(offset as i64));
            (
                String::new(),
                format!("LIMIT ?{next_idx} OFFSET ?{}", next_idx + 1),
            )
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT f.flow_id, f.session_id, s.display_label, s.source_kind, f.started_at, f.ended_at,
                    f.local_ip, f.local_port, f.remote_ip, f.remote_port, f.proto, f.app_proto, f.domain_hint, f.app_name,
                    f.rx_bytes, f.tx_bytes, f.quality
             FROM net_flows f
             JOIN net_sessions s ON s.session_id = f.session_id
             WHERE {where_base} {cursor_sql}
             ORDER BY f.ended_at DESC, f.flow_id DESC
             {offset_sql}"
        ))?;
        let mut rows: Vec<FlowView> = stmt
            .query_map(rusqlite::params_from_iter(row_params.iter()), |r| {
                let l4: String = r.get(10)?;
                let l_port = r.get::<_, i64>(7)? as u16;
                let r_port = r.get::<_, i64>(9)? as u16;
                let raw_ap: String = r.get(11)?;
                let app_proto = if raw_ap.is_empty() {
                    infer_app_proto_from_ports(&l4, l_port, r_port).to_string()
                } else {
                    raw_ap
                };
                Ok(FlowView {
                    flow_id: r.get(0)?,
                    session_id: r.get(1)?,
                    source_label: r.get(2)?,
                    source_kind: r.get(3)?,
                    started_at: r.get(4)?,
                    ended_at: r.get(5)?,
                    local_ip: r.get(6)?,
                    local_port: l_port,
                    remote_ip: r.get(8)?,
                    remote_port: r_port,
                    proto: l4,
                    app_proto,
                    domain_hint: r.get(12)?,
                    app_name: r.get(13)?,
                    rx_bytes: r.get::<_, Option<i64>>(14)?.map(|v| v.max(0) as u64),
                    tx_bytes: r.get::<_, Option<i64>>(15)?.map(|v| v.max(0) as u64),
                    quality: r.get(16)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let has_more = rows.len() > cap;
        if has_more {
            rows.truncate(cap);
        }
        let next_cursor = if has_more {
            rows.last().map(|r| (r.ended_at, r.flow_id.clone()))
        } else {
            None
        };
        Ok((rows, total.max(0) as u64, next_cursor, has_more))
    }

    pub fn list_domains(
        &self,
        session_id: Option<&str>,
        query: &str,
        _now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<DomainView>, u64)> {
        let (rows, total, _, _) =
            self.list_domains_paged(session_id, query, "", "", limit, None, offset)?;
        Ok((rows, total))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_domains_paged(
        &self,
        session_id: Option<&str>,
        query: &str,
        evidence: &str,
        confidence: &str,
        limit: u32,
        cursor: Option<(i64, i64)>,
        offset: u32,
    ) -> Result<(Vec<DomainView>, u64, Option<(i64, i64)>, bool)> {
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let ses_f = session_id.unwrap_or("");
        let ev_f = match evidence.trim().to_ascii_lowercase().as_str() {
            "sni" | "tls_sni" => "sni",
            "dns" => "dns",
            "http" | "http_host" => "http_host",
            "ip" | "ip_only" => "ip_only",
            _ => "",
        };
        let conf_f = match confidence.trim().to_ascii_lowercase().as_str() {
            "terlihat" | "perkiraan" | "tidak terlihat" => confidence.trim().to_ascii_lowercase(),
            _ => String::new(),
        };
        let where_base = "s.read_revoked=0
            AND (?1 = '' OR d.session_id = ?1)
            AND (?2 = '' OR CASE WHEN d.evidence_kind='tls_sni' THEN 'sni' ELSE LOWER(d.evidence_kind) END = ?2)
            AND (?3 = '' OR LOWER(d.confidence) = ?3)
            AND (?4 = '%%' OR LOWER(d.domain) LIKE ?4 OR LOWER(s.display_label) LIKE ?4 OR LOWER(d.evidence_kind) LIKE ?4)";
        let total: i64 = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM net_domains d JOIN net_sessions s ON s.session_id = d.session_id WHERE {where_base}"
            ),
            params![ses_f, ev_f, conf_f, q_like],
            |r| r.get(0),
        )?;
        let cap = limit.clamp(1, 500) as usize;
        let mut rows = if let Some((c_ts, c_id)) = cursor {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT d.id, d.session_id, d.flow_id, s.display_label, d.observed_at, d.domain, d.evidence_kind, d.confidence
                 FROM net_domains d
                 JOIN net_sessions s ON s.session_id = d.session_id
                 WHERE {where_base} AND (d.observed_at < ?5 OR (d.observed_at = ?5 AND d.id < ?6))
                 ORDER BY d.observed_at DESC, d.id DESC
                 LIMIT ?7"
            ))?;
            stmt.query_map(
                params![ses_f, ev_f, conf_f, q_like, c_ts, c_id, cap as i64 + 1],
                map_domain_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT d.id, d.session_id, d.flow_id, s.display_label, d.observed_at, d.domain, d.evidence_kind, d.confidence
                 FROM net_domains d
                 JOIN net_sessions s ON s.session_id = d.session_id
                 WHERE {where_base}
                 ORDER BY d.observed_at DESC, d.id DESC
                 LIMIT ?5 OFFSET ?6"
            ))?;
            stmt.query_map(
                params![ses_f, ev_f, conf_f, q_like, cap as i64 + 1, offset as i64],
                map_domain_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let has_more = rows.len() > cap;
        if has_more {
            rows.truncate(cap);
        }
        let next_cursor = if has_more {
            rows.last().map(|r| (r.observed_at, r.id))
        } else {
            None
        };
        Ok((rows, total.max(0) as u64, next_cursor, has_more))
    }

    pub fn list_packets(
        &self,
        session_id: Option<&str>,
        query: &str,
        proto: &str,
        _now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<PacketView>, u64)> {
        let protos: Vec<String> = proto
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let (rows, total, _, _) =
            self.list_packets_paged(session_id, "", query, &protos, limit, None, offset)?;
        Ok((rows, total))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn list_packets_paged(
        &self,
        session_id: Option<&str>,
        flow_key: &str,
        query: &str,
        protos: &[String],
        limit: u32,
        cursor: Option<(i64, i64)>,
        offset: u32,
    ) -> Result<(Vec<PacketView>, u64, Option<(i64, i64)>, bool)> {
        use rusqlite::types::Value;
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let ses_f = session_id.unwrap_or("").to_string();
        let mut params_vec: Vec<Value> = vec![Value::Text(ses_f), Value::Text(q_like)];
        let (p_sql, p_binds) = proto_filter_sql(
            "CASE WHEN p.app_proto='' THEN p.proto ELSE p.app_proto END",
            "p.proto",
            protos,
            3,
        );
        params_vec.extend(p_binds.iter().cloned().map(Value::Text));
        let mut idx = 3 + p_binds.len();
        let flow_sql = if let Some((a, b)) = parse_flow_key(flow_key) {
            match (a, b) {
                ((ip_a, Some(pa)), (ip_b, Some(pb))) => {
                    let s = format!(
                        "((p.src_ip=?{idx} AND p.src_port=?{} AND p.dst_ip=?{} AND p.dst_port=?{}) \
                         OR (p.src_ip=?{} AND p.src_port=?{} AND p.dst_ip=?{idx} AND p.dst_port=?{}))",
                        idx + 1, idx + 2, idx + 3, idx + 2, idx + 3, idx + 1
                    );
                    params_vec.push(Value::Text(ip_a));
                    params_vec.push(Value::Integer(pa as i64));
                    params_vec.push(Value::Text(ip_b));
                    params_vec.push(Value::Integer(pb as i64));
                    idx += 4;
                    s
                }
                ((ip_a, None), (ip_b, None)) => {
                    let s = format!(
                        "((p.src_ip=?{idx} AND p.dst_ip=?{}) OR (p.src_ip=?{} AND p.dst_ip=?{idx}))",
                        idx + 1, idx + 1
                    );
                    params_vec.push(Value::Text(ip_a));
                    params_vec.push(Value::Text(ip_b));
                    idx += 2;
                    s
                }
                _ => "1=1".to_string(),
            }
        } else {
            "1=1".to_string()
        };
        let where_base = format!(
            "s.read_revoked=0 AND g.status='ready'
             AND (?1 = '' OR p.session_id = ?1)
             AND ({p_sql})
             AND ({flow_sql})
             AND (?2 = '%%' OR LOWER(p.src_ip) LIKE ?2 OR LOWER(p.dst_ip) LIKE ?2
                  OR CAST(p.src_port AS TEXT) LIKE ?2 OR CAST(p.dst_port AS TEXT) LIKE ?2
                  OR LOWER(p.src_mac) LIKE ?2 OR LOWER(p.dst_mac) LIKE ?2
                  OR LOWER(p.proto) LIKE ?2 OR LOWER(p.app_proto) LIKE ?2
                  OR LOWER(p.info) LIKE ?2 OR LOWER(p.host_hint) LIKE ?2
                  OR LOWER(s.display_label) LIKE ?2)"
        );
        let total: i64 = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM net_packet_idx p
                 JOIN net_sessions s ON s.session_id = p.session_id
                 JOIN net_segments g ON g.segment_id = p.segment_id
                 WHERE {where_base}"
            ),
            rusqlite::params_from_iter(params_vec.iter()),
            |r| r.get(0),
        )?;
        let cap = limit.clamp(1, 500) as usize;
        let (cursor_sql, page_sql) = if let Some((c_ts, c_id)) = cursor {
            params_vec.push(Value::Integer(c_ts));
            params_vec.push(Value::Integer(c_id));
            params_vec.push(Value::Integer(cap as i64 + 1));
            (
                format!(
                    "AND (p.ts_us < ?{idx} OR (p.ts_us = ?{idx} AND p.id < ?{}))",
                    idx + 1
                ),
                format!("LIMIT ?{}", idx + 2),
            )
        } else {
            params_vec.push(Value::Integer(cap as i64 + 1));
            params_vec.push(Value::Integer(offset as i64));
            (String::new(), format!("LIMIT ?{idx} OFFSET ?{}", idx + 1))
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT p.id, p.session_id, p.segment_id, p.pkt_no, p.ts_us, p.src_ip, p.src_port,
                    p.dst_ip, p.dst_port, p.proto, p.app_proto, p.info, p.src_mac, p.dst_mac,
                    p.host_hint, p.tcp_flags, g.link_type, p.orig_len, p.cap_len, p.truncated,
                    p.encrypted, s.display_label
             FROM net_packet_idx p
             JOIN net_sessions s ON s.session_id = p.session_id
             JOIN net_segments g ON g.segment_id = p.segment_id
             WHERE {where_base} {cursor_sql}
             ORDER BY p.ts_us DESC, p.id DESC
             {page_sql}"
        ))?;
        let mut rows: Vec<PacketView> = stmt
            .query_map(rusqlite::params_from_iter(params_vec.iter()), map_packet_row)?
            .collect::<rusqlite::Result<_>>()?;
        let has_more = rows.len() > cap;
        if has_more {
            rows.truncate(cap);
        }
        let next_cursor = if has_more {
            rows.last().map(|r| (r.ts_us, r.id))
        } else {
            None
        };
        Ok((rows, total.max(0) as u64, next_cursor, has_more))
    }

    pub fn archive_summary(&self) -> Result<ArchiveSummary> {
        let (total_sessions, total_measured_rx, total_measured_tx): (i64, i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(rx_bytes),0), COALESCE(SUM(tx_bytes),0)
             FROM net_sessions WHERE read_revoked=0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let total_flows: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_flows f JOIN net_sessions s ON s.session_id=f.session_id WHERE s.read_revoked=0",
            [],
            |r| r.get(0),
        )?;
        let total_domains: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_domains d JOIN net_sessions s ON s.session_id=d.session_id WHERE s.read_revoked=0",
            [],
            |r| r.get(0),
        )?;
        let total_packets: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_packet_idx p
             JOIN net_sessions s ON s.session_id=p.session_id
             JOIN net_segments g ON g.segment_id=p.segment_id
             WHERE s.read_revoked=0 AND g.status='ready'",
            [],
            |r| r.get(0),
        )?;
        let mut protocols: Vec<ProtocolStat> = if total_packets > 0 {
            let mut stmt = self.conn.prepare(
                "SELECT CASE WHEN p.app_proto='' THEN p.proto ELSE p.app_proto END AS ap,
                        COUNT(*) AS cnt, COALESCE(SUM(p.orig_len),0) AS bytes
                 FROM net_packet_idx p
                 JOIN net_sessions s ON s.session_id=p.session_id
                 JOIN net_segments g ON g.segment_id=p.segment_id
                 WHERE s.read_revoked=0 AND g.status='ready'
                 GROUP BY ap
                 ORDER BY cnt DESC
                 LIMIT 12",
            )?;
            let tot = total_packets.max(1) as f64;
            stmt.query_map([], |r| {
                let cnt: i64 = r.get(1)?;
                let bytes: i64 = r.get(2)?;
                Ok(ProtocolStat {
                    proto: r.get(0)?,
                    packet_count: cnt.max(0) as u64,
                    bytes: bytes.max(0) as u64,
                    share_pct: (cnt.max(0) as f64 / tot) * 100.0,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        } else if total_flows > 0 {
            let mut stmt = self.conn.prepare(
                "SELECT CASE WHEN f.app_proto='' THEN f.proto ELSE f.app_proto END AS ap,
                        COUNT(*) AS cnt, COALESCE(SUM(COALESCE(f.rx_bytes,0)+COALESCE(f.tx_bytes,0)),0) AS bytes
                 FROM net_flows f
                 JOIN net_sessions s ON s.session_id=f.session_id
                 WHERE s.read_revoked=0
                 GROUP BY ap
                 ORDER BY cnt DESC
                 LIMIT 12",
            )?;
            let tot = total_flows.max(1) as f64;
            stmt.query_map([], |r| {
                let cnt: i64 = r.get(1)?;
                let bytes: i64 = r.get(2)?;
                Ok(ProtocolStat {
                    proto: r.get(0)?,
                    packet_count: cnt.max(0) as u64,
                    bytes: bytes.max(0) as u64,
                    share_pct: (cnt.max(0) as f64 / tot) * 100.0,
                })
            })?
            .collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        };
        protocols.retain(|p| !p.proto.trim().is_empty());
        let mut top_domains_stmt = self.conn.prepare(
            "SELECT d.domain, COUNT(*) AS cnt
             FROM net_domains d
             JOIN net_sessions s ON s.session_id=d.session_id
             WHERE s.read_revoked=0 AND LOWER(d.evidence_kind) != 'ip_only' AND d.domain != ''
             GROUP BY LOWER(d.domain)
             ORDER BY cnt DESC
             LIMIT 8",
        )?;
        let top_domains: Vec<(String, u64)> = top_domains_stmt
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(ArchiveSummary {
            total_sessions: total_sessions.max(0) as u64,
            total_flows: total_flows.max(0) as u64,
            total_domains: total_domains.max(0) as u64,
            total_packets: total_packets.max(0) as u64,
            total_measured_rx: total_measured_rx.max(0) as u64,
            total_measured_tx: total_measured_tx.max(0) as u64,
            protocols,
            top_domains,
        })
    }

    pub fn get_packet_detail(&self, packet_id: i64, now: i64) -> Result<Option<PacketDetail>> {
        self.get_packet_detail_with_max(packet_id, now, 4096)
    }

    pub fn get_packet_detail_with_max(
        &self,
        packet_id: i64,
        now: i64,
        max_hex_bytes: usize,
    ) -> Result<Option<PacketDetail>> {
        let row: Option<(PacketView, String, u64, String, Option<i64>, i64, u16)> = self
            .conn
            .query_row(
                "SELECT p.id, p.session_id, p.segment_id, p.pkt_no, p.ts_us, p.src_ip, p.src_port,
                        p.dst_ip, p.dst_port, p.proto, p.app_proto, p.info, p.src_mac, p.dst_mac,
                        p.host_hint, p.tcp_flags, g.link_type, p.orig_len, p.cap_len, p.truncated,
                        p.encrypted, s.display_label,
                        g.file_name, p.file_offset, g.status, s.ended_at, g.expires_at
                 FROM net_packet_idx p
                 JOIN net_sessions s ON s.session_id = p.session_id
                 JOIN net_segments g ON g.segment_id = p.segment_id
                 WHERE p.id=? AND s.read_revoked=0",
                params![packet_id],
                |r| {
                    let lt = r
                        .get::<_, i64>(16)
                        .unwrap_or(LINKTYPE_RAW as i64)
                        .clamp(0, u16::MAX as i64) as u16;
                    Ok((
                        map_packet_row(r)?,
                        r.get(22)?,
                        r.get::<_, i64>(23)?.max(0) as u64,
                        r.get(24)?,
                        r.get(25)?,
                        r.get(26)?,
                        lt,
                    ))
                },
            )
            .optional()?;
        let Some((summary, fname, offset, seg_status, ended_at, exp_at, link_type)) = row else {
            return Ok(None);
        };
        let expired = TIME_EXPIRY_ENABLED && ended_at.is_some() && exp_at > 0 && exp_at <= now;
        if seg_status != "ready" || expired || !safe_opaque_filename(&fname) {
            return Ok(Some(PacketDetail {
                summary,
                protocol_notes: vec![
                    "Paket sudah tertimpa kuota 10 GB, dihapus, atau tidak tersedia.".into(),
                ],
                layers: Vec::new(),
                hex_dump: String::new(),
                raw_bytes_len: 0,
                full_len: 0,
                hex_truncated: false,
                status: seg_status,
            }));
        }
        let seg_path = self.archive_dir.join(&fname);
        let (_, orig_len, raw) = read_epb_at(&seg_path, offset)?;
        let time_label = chrono::DateTime::from_timestamp(
            summary.ts_us.div_euclid(1_000_000),
            summary.ts_us.rem_euclid(1_000_000) as u32 * 1_000,
        )
        .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string())
        .unwrap_or_default();
        let dissected = dissect_packet(
            &raw,
            orig_len,
            link_type,
            summary.pkt_no,
            &time_label,
            &summary.source_label,
            true,
        );
        let mut notes = dissected.notes;
        if let Some(ref d) = dissected.dns_query {
            notes.push(format!("Kueri DNS teramati: {d}"));
        }
        if let Some(ref sni) = dissected.tls_sni {
            notes.push(format!("Nama server TLS (SNI): {sni}"));
        }
        if let Some(ref h) = dissected.http_host {
            notes.push(format!("Host HTTP teramati: {h}"));
        }
        let cap_hex = max_hex_bytes.clamp(256, 65_536);
        let (hex_dump, hex_truncated) = format_hex_ascii(&raw, cap_hex);
        let mut summary = summary;
        if summary.app_proto.is_empty() {
            summary.app_proto = dissected.app_proto;
        }
        if summary.info.is_empty() {
            summary.info = dissected.info;
        }
        if summary.src_mac.is_empty() {
            summary.src_mac = dissected.src_mac;
        }
        if summary.dst_mac.is_empty() {
            summary.dst_mac = dissected.dst_mac;
        }
        if summary.host_hint.is_empty()
            && let Some(h) = dissected.host_hint
        {
            summary.host_hint = h;
        }
        summary.link_type = link_type;
        Ok(Some(PacketDetail {
            summary,
            protocol_notes: notes,
            layers: dissected.layers,
            hex_dump,
            raw_bytes_len: raw.len(),
            full_len: raw.len(),
            hex_truncated,
            status: "tersedia".into(),
        }))
    }

    pub fn usage_summary(
        &self,
        start_ts: i64,
        end_ts: i64,
        guest_count: u32,
    ) -> Result<UsageSummary> {
        let mut stmt = self.conn.prepare(
            "SELECT s.session_id, s.source_kind, s.display_label,
                    COALESCE(SUM(b.rx_bytes), CASE WHEN s.started_at >= ?1 AND COALESCE(s.ended_at,?2) <= ?2 THEN s.rx_bytes END),
                    COALESCE(SUM(b.tx_bytes), CASE WHEN s.started_at >= ?1 AND COALESCE(s.ended_at,?2) <= ?2 THEN s.tx_bytes END)
             FROM net_sessions s
             LEFT JOIN net_buckets b ON b.session_id=s.session_id AND b.bucket_ts BETWEEN ?1 AND ?2
             WHERE s.read_revoked=0 AND s.started_at <= ? AND COALESCE(s.ended_at, ?) >= ?
             GROUP BY s.session_id
             ORDER BY 4 DESC",
        )?;
        let raw: Vec<(String, String, String, Option<u64>, Option<u64>)> = stmt
            .query_map(params![start_ts, end_ts, end_ts, end_ts, start_ts], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, Option<i64>>(3)?.map(|v| v.max(0) as u64),
                    r.get::<_, Option<i64>>(4)?.map(|v| v.max(0) as u64),
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let missing = raw
            .iter()
            .filter(|r| r.3.is_none() || r.4.is_none())
            .count() as u32;
        let measured_rx_total: u64 = raw.iter().filter_map(|r| r.3).sum();
        let measured_tx_total: u64 = raw.iter().filter_map(|r| r.4).sum();
        let items = raw
            .into_iter()
            .map(|(sid, kind, label, rx, tx)| UsageEntry {
                source_kind: kind,
                session_id: sid,
                label,
                rx_bytes: rx,
                tx_bytes: tx,
                share_pct: if measured_rx_total > 0 {
                    rx.map(|v| (v as f64 / measured_rx_total as f64) * 100.0)
                } else {
                    None
                },
            })
            .collect();
        let guest_unmeasured_note = if guest_count > 0 {
            format!(
                "Persentase hanya dihitung dari sumber terukur (ada {guest_count} perangkat tamu tanpa rekaman detail)."
            )
        } else {
            "Persentase hanya berlaku untuk sumber yang berhasil diukur dalam rentang waktu ini."
                .into()
        };
        Ok(UsageSummary {
            start_ts,
            end_ts,
            measured_rx_total,
            measured_tx_total,
            unmeasured_sources: guest_count.saturating_add(missing),
            guest_unmeasured_note,
            items,
        })
    }

    pub fn export_pcapng(
        &self,
        session_ids: &[String],
        dest: &Path,
        now: i64,
    ) -> Result<ExportReport> {
        self.prepare_export(session_ids, dest, now)?.publish(now)
    }

    pub fn prepare_export(
        &self,
        session_ids: &[String],
        dest: &Path,
        now: i64,
    ) -> Result<PendingExport> {
        if !dest
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("pcapng"))
        {
            return Err("Pilih berkas .pcapng untuk ekspor.".into());
        }
        let mut stmt = self.conn.prepare(
            "SELECT g.segment_id, g.session_id, g.file_name, g.status, s.ended_at, g.expires_at, g.link_type
             FROM net_segments g
             JOIN net_sessions s ON s.session_id = g.session_id
             WHERE s.read_revoked=0
             ORDER BY g.started_at ASC",
        )?;
        let all_segs: Vec<(String, String, String, String, Option<i64>, i64, u16)> = stmt
            .query_map([], |r| {
                let lt = r
                    .get::<_, i64>(6)
                    .unwrap_or(LINKTYPE_RAW as i64)
                    .clamp(0, u16::MAX as i64) as u16;
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    lt,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let filtered: Vec<_> = all_segs
            .into_iter()
            .filter(|(_, sid, _, _, _, _, _)| {
                session_ids.is_empty() || session_ids.iter().any(|x| x == sid)
            })
            .collect();
        if filtered.is_empty() {
            return Err("Tidak ada segmen paket yang tersedia untuk diekspor.".into());
        }
        let has_raw = filtered
            .iter()
            .any(|(_, _, _, st, _, _, lt)| st == "ready" && *lt != LINKTYPE_ETHERNET);
        let has_eth = filtered
            .iter()
            .any(|(_, _, _, st, _, _, lt)| st == "ready" && *lt == LINKTYPE_ETHERNET);
        let path = dest.with_file_name(format!(".{}.partial", make_opaque_id("sorela-export")));
        let file = File::create_new(&path)?;
        let staging = StagingFile(path);
        let mut expires_at: Option<i64> = None;
        let mut out = BufWriter::new(file);
        let mut bytes_written = 0u64;
        bytes_written += write_shb(&mut out)?;
        let (raw_if_id, eth_if_id) = match (has_raw, has_eth) {
            (true, true) => {
                bytes_written += write_idb(&mut out, LINKTYPE_RAW, 65535)?;
                bytes_written += write_idb(&mut out, LINKTYPE_ETHERNET, 65535)?;
                (0u32, 1u32)
            }
            (false, true) => {
                bytes_written += write_idb(&mut out, LINKTYPE_ETHERNET, 65535)?;
                (0u32, 0u32)
            }
            _ => {
                bytes_written += write_idb(&mut out, LINKTYPE_RAW, 65535)?;
                (0u32, 0u32)
            }
        };

        let mut total_pkts = 0u64;
        let mut seg_ok = 0u64;
        let mut skipped = 0u64;
        let mut min_ts: Option<i64> = None;
        let mut max_ts: Option<i64> = None;

        for (_, _, fname, status, ended_at, exp_at, link_type) in filtered {
            let expired = TIME_EXPIRY_ENABLED && ended_at.is_some() && exp_at > 0 && exp_at <= now;
            if status != "ready" || expired || !safe_opaque_filename(&fname) {
                skipped += 1;
                continue;
            }
            let p = self.archive_dir.join(&fname);
            if !p.exists() {
                skipped += 1;
                continue;
            }
            if TIME_EXPIRY_ENABLED && ended_at.is_some() && exp_at > 0 {
                expires_at = Some(expires_at.map_or(exp_at, |t| t.min(exp_at)));
            }
            let if_id = if link_type == LINKTYPE_ETHERNET {
                eth_if_id
            } else {
                raw_if_id
            };
            match copy_epbs_from_segment_remapped(&p, &mut out, if_id) {
                Ok((cnt, mn, mx)) => {
                    total_pkts += cnt;
                    seg_ok += 1;
                    if let Some(a) = mn {
                        min_ts = Some(min_ts.map_or(a, |cur| cur.min(a)));
                    }
                    if let Some(b) = mx {
                        max_ts = Some(max_ts.map_or(b, |cur| cur.max(b)));
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        out.flush()?;
        drop(out);
        if seg_ok == 0 || total_pkts == 0 {
            return Err("Semua segmen paket sudah tertimpa, kedaluwarsa, atau hilang.".into());
        }
        if let Ok(meta) = fs::metadata(&staging.0) {
            bytes_written = meta.len();
        }
        let warning = if skipped > 0 {
            format!("{skipped} segmen sudah tertimpa/kedaluwarsa sehingga tidak ikut diekspor.")
        } else {
            String::new()
        };
        let report = ExportReport {
            path: dest.to_string_lossy().to_string(),
            packet_count: total_pkts,
            segment_count: seg_ok,
            skipped_segments: skipped,
            start_ts: min_ts.map(|t| t / 1_000_000),
            end_ts: max_ts.map(|t| t / 1_000_000),
            bytes_written,
            warning,
        };
        Ok(PendingExport {
            staging,
            dest: dest.to_owned(),
            expires_at,
            report,
        })
    }

    pub fn delete_data(
        &mut self,
        session_id: Option<&str>,
        delete_packets: bool,
        delete_metadata: bool,
    ) -> Result<DeleteReport> {
        let mut rep = DeleteReport::default();
        if delete_packets {
            let segs: Vec<(String, String, u64)> = {
                let mut stmt = self.conn.prepare(
                    "SELECT segment_id, file_name, packet_count FROM net_segments
                     WHERE (? IS NULL OR session_id = ?)",
                )?;
                let rows = stmt.query_map(params![session_id, session_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.max(0) as u64))
                })?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (seg_id, fname, pcnt) in segs {
                if safe_opaque_filename(&fname)
                    && fs::remove_file(self.archive_dir.join(&fname)).is_ok()
                {
                    rep.files_removed += 1;
                }
                self.conn.execute(
                    "DELETE FROM net_packet_idx WHERE segment_id=?",
                    params![seg_id],
                )?;
                self.conn.execute(
                    "UPDATE net_segments SET status='expired', size_bytes=0 WHERE segment_id=?",
                    params![seg_id],
                )?;
                rep.packets_removed += pcnt;
            }
        }
        if delete_metadata {
            if let Some(sid) = session_id {
                let seg_files: Vec<String> = {
                    let mut stmt = self
                        .conn
                        .prepare("SELECT file_name FROM net_segments WHERE session_id=?")?;
                    let rows = stmt.query_map(params![sid], |r| r.get(0))?;
                    rows.collect::<rusqlite::Result<_>>()?
                };
                for fname in seg_files {
                    if safe_opaque_filename(&fname)
                        && fs::remove_file(self.archive_dir.join(&fname)).is_ok()
                    {
                        rep.files_removed += 1;
                    }
                }
                let n = self
                    .conn
                    .execute("DELETE FROM net_sessions WHERE session_id=?", params![sid])?;
                rep.sessions_affected = n as u64;
                rep.metadata_removed = n as u64;
            } else {
                let seg_files: Vec<String> = {
                    let mut stmt = self.conn.prepare("SELECT file_name FROM net_segments")?;
                    let rows = stmt.query_map([], |r| r.get(0))?;
                    rows.collect::<rusqlite::Result<_>>()?
                };
                for fname in seg_files {
                    if safe_opaque_filename(&fname)
                        && fs::remove_file(self.archive_dir.join(&fname)).is_ok()
                    {
                        rep.files_removed += 1;
                    }
                }
                let n = self.conn.execute("DELETE FROM net_sessions", [])?;
                let _ = self.conn.execute("DELETE FROM net_events", [])?;
                rep.sessions_affected = n as u64;
                rep.metadata_removed = n as u64;
            }
        }
        Ok(rep)
    }

    pub fn list_segments(&self, session_id: Option<&str>) -> Result<Vec<SegmentView>> {
        let mut stmt = self.conn.prepare(
            "SELECT segment_id, session_id, started_at, ended_at, size_bytes, packet_count, status, expires_at, file_name
             FROM net_segments WHERE (? IS NULL OR session_id=?) ORDER BY started_at DESC LIMIT 200",
        )?;
        let rows = stmt.query_map(params![session_id, session_id], |r| {
            Ok(SegmentView {
                segment_id: r.get(0)?,
                session_id: r.get(1)?,
                started_at: r.get(2)?,
                ended_at: r.get(3)?,
                size_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                packet_count: r.get::<_, i64>(5)?.max(0) as u64,
                status: r.get(6)?,
                expires_at: r.get(7)?,
                file_name: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

fn add_column_if_missing(conn: &Connection, table: &str, col: &str, decl: &str) -> Result<()> {
    let mut exists = false;
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for c in cols {
        if c?.eq_ignore_ascii_case(col) {
            exists = true;
            break;
        }
    }
    if !exists {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"), [])?;
    }
    Ok(())
}

fn migrate_network_schema(conn: &Connection) -> Result<()> {
    add_column_if_missing(conn, "net_segments", "link_type", "INTEGER NOT NULL DEFAULT 101")?;
    add_column_if_missing(conn, "net_flows", "app_proto", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_flows", "domain_hint", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_packet_idx", "app_proto", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_packet_idx", "info", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_packet_idx", "src_mac", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_packet_idx", "dst_mac", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_packet_idx", "host_hint", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "net_packet_idx", "tcp_flags", "INTEGER NOT NULL DEFAULT 0")?;

    // Normalize legacy `tls_sni` rows to canonical `sni` so UI badges match real captures.
    conn.execute(
        "UPDATE net_domains SET evidence_kind='sni', confidence='terlihat' WHERE evidence_kind='tls_sni'",
        [],
    )?;
    if !TIME_EXPIRY_ENABLED {
        conn.execute(
            "UPDATE net_segments SET expires_at=0 WHERE status='ready' AND expires_at > 0",
            [],
        )?;
    }

    // Backfill empty app_proto on existing flows & packets using distinct (proto, src_port, dst_port) tuples.
    let flow_tuples: Vec<(String, u16, u16)> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT proto, local_port, remote_port FROM net_flows WHERE app_proto=''",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?.clamp(0, u16::MAX as i64) as u16,
                r.get::<_, i64>(2)?.clamp(0, u16::MAX as i64) as u16,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    for (proto, lp, rp) in flow_tuples {
        let ap = infer_app_proto_from_ports(&proto, lp, rp);
        conn.execute(
            "UPDATE net_flows SET app_proto=? WHERE app_proto='' AND proto=? AND local_port=? AND remote_port=?",
            params![ap, proto, lp as i64, rp as i64],
        )?;
    }

    let pkt_tuples: Vec<(String, u16, u16)> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT proto, src_port, dst_port FROM net_packet_idx WHERE app_proto=''",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?.clamp(0, u16::MAX as i64) as u16,
                r.get::<_, i64>(2)?.clamp(0, u16::MAX as i64) as u16,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?
    };
    for (proto, sp, dp) in pkt_tuples {
        let ap = infer_app_proto_from_ports(&proto, sp, dp);
        conn.execute(
            "UPDATE net_packet_idx SET app_proto=? WHERE app_proto='' AND proto=? AND src_port=? AND dst_port=?",
            params![ap, proto, sp as i64, dp as i64],
        )?;
    }

    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_net_flows_cursor ON net_flows(ended_at DESC, flow_id DESC);
         CREATE INDEX IF NOT EXISTS idx_net_flows_app_proto ON net_flows(app_proto, ended_at DESC);
         CREATE INDEX IF NOT EXISTS idx_net_domains_cursor ON net_domains(observed_at DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_net_domains_ev ON net_domains(evidence_kind, observed_at DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_net_packets_cursor ON net_packet_idx(ts_us DESC, id DESC);
         CREATE INDEX IF NOT EXISTS idx_net_packets_app_proto ON net_packet_idx(app_proto, ts_us DESC, id DESC);
         INSERT OR REPLACE INTO net_meta(key, value) VALUES('schema_version', '2');",
    )?;
    Ok(())
}

fn proto_filter_sql(app_col: &str, l4_col: &str, protos: &[String], start_idx: usize) -> (String, Vec<String>) {
    let cleaned: Vec<String> = protos
        .iter()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() || cleaned.iter().any(|s| s == "ALL" || s == "SEMUA") {
        return ("1=1".into(), Vec::new());
    }
    let mut clauses = Vec::new();
    let mut binds = Vec::new();
    let mut idx = start_idx;
    for p in cleaned {
        match p.as_str() {
            "TLS" => {
                clauses.push(format!("UPPER({app_col}) IN ('TLS','HTTPS')"));
            }
            "HTTP" => {
                clauses.push(format!("UPPER({app_col}) IN ('HTTP','WEBSOCKET')"));
            }
            "TCP" | "UDP" => {
                clauses.push(format!("UPPER({l4_col}) = ?{idx}"));
                binds.push(p);
                idx += 1;
            }
            "LAINNYA" | "OTHER" => {
                clauses.push(format!(
                    "UPPER({app_col}) NOT IN ('HTTP','HTTPS','TLS','QUIC','DNS','MDNS','DHCP','ARP','ICMP','ICMPV6','SSDP','NTP','SSH','FTP','SMTP','IMAP','POP3','WEBSOCKET','SMB','RDP','STUN')"
                ));
            }
            _ => {
                clauses.push(format!("UPPER({app_col}) = ?{idx}"));
                binds.push(p);
                idx += 1;
            }
        }
    }
    if clauses.is_empty() {
        ("1=1".into(), Vec::new())
    } else {
        (clauses.join(" OR "), binds)
    }
}

fn parse_endpoint(raw: &str) -> Option<(String, Option<u16>)> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('[')
        && let Some((ip, tail)) = rest.split_once(']')
    {
        let port = tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
        return Some((ip.to_string(), port));
    }
    if let Some((ip, p)) = s.rsplit_once(':')
        && !ip.contains(':')
        && let Ok(port) = p.parse::<u16>()
    {
        return Some((ip.to_string(), Some(port)));
    }
    Some((s.to_string(), None))
}

fn parse_flow_key(flow_key: &str) -> Option<((String, Option<u16>), (String, Option<u16>))> {
    let (a, b) = flow_key.trim().split_once('|')?;
    Some((parse_endpoint(a)?, parse_endpoint(b)?))
}

fn map_domain_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<DomainView> {
    let raw_ev: String = r.get(6)?;
    let norm_ev = if raw_ev == "tls_sni" {
        "sni".to_string()
    } else {
        raw_ev
    };
    Ok(DomainView {
        id: r.get(0)?,
        session_id: r.get(1)?,
        flow_id: r.get(2)?,
        source_label: r.get(3)?,
        observed_at: r.get(4)?,
        domain: r.get(5)?,
        evidence_kind: norm_ev,
        confidence: r.get(7)?,
    })
}

fn map_packet_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<PacketView> {
    let l4: String = r.get(9)?;
    let sp = r.get::<_, i64>(6)? as u16;
    let dp = r.get::<_, i64>(8)? as u16;
    let raw_ap: String = r.get(10)?;
    let app_proto = if raw_ap.is_empty() {
        infer_app_proto_from_ports(&l4, sp, dp).to_string()
    } else {
        raw_ap
    };
    Ok(PacketView {
        id: r.get(0)?,
        session_id: r.get(1)?,
        segment_id: r.get(2)?,
        pkt_no: r.get::<_, i64>(3)? as u64,
        ts_us: r.get(4)?,
        src_ip: r.get(5)?,
        src_port: sp,
        dst_ip: r.get(7)?,
        dst_port: dp,
        proto: l4,
        app_proto,
        info: r.get(11)?,
        src_mac: r.get(12)?,
        dst_mac: r.get(13)?,
        host_hint: r.get(14)?,
        tcp_flags: r.get::<_, i64>(15).unwrap_or(0).clamp(0, u8::MAX as i64) as u8,
        link_type: r
            .get::<_, i64>(16)
            .unwrap_or(LINKTYPE_RAW as i64)
            .clamp(0, u16::MAX as i64) as u16,
        orig_len: r.get::<_, i64>(17)? as u32,
        cap_len: r.get::<_, i64>(18)? as u32,
        truncated: r.get::<_, i32>(19)? != 0,
        encrypted: r.get::<_, i32>(20)? != 0,
        source_label: r.get(21)?,
    })
}

#[cfg(all(target_os = "windows", not(feature = "ui-test")))]
fn restrict_dir_to_current_user(dir: &Path) {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let user = std::env::var("USERNAME").unwrap_or_default();
    if user.is_empty()
        || !user
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return;
    }
    let grant_user = format!("{user}:(OI)(CI)F");
    let _ = Command::new("icacls")
        .arg(dir)
        .args([
            "/inheritance:r",
            "/grant:r",
            "SYSTEM:(OI)(CI)F",
            "Administrators:(OI)(CI)F",
            &grant_user,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::pcapng::build_synthetic_ipv4_udp;
    use std::net::Ipv4Addr;

    #[test]
    fn quota_overwrites_oldest_keeps_metadata_and_persists_past_120_days() {
        let dir = std::env::temp_dir().join(format!("sorela-net-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // Tiny quota (1200 bytes) to verify rolling FIFO eviction deterministically without filling SSD!
        let mut st = NetworkStore::open_with_quota(&dir, 1200).unwrap();
        let now = 1_767_000_000i64;
        let ses = SessionView {
            session_id: "S-1".into(),
            source_kind: SourceKind::HotspotClient,
            connection_id: "C-1".into(),
            display_label: "HP A".into(),
            ip: Some("192.168.137.12".into()),
            mac: Some("AA:BB:CC:00:00:0A".into()),
            started_at: now,
            ended_at: None,
            state: SessionStateKind::Recording,
            stop_reason: String::new(),
            quality: "ok".into(),
            read_revoked: false,
            rx_bytes: Some(480_000_000),
            tx_bytes: Some(36_000_000),
            pkts_captured: 0,
            pkts_dropped: 0,
            pkts_truncated: 0,
            packet_status: "aktif".into(),
            retention_until: None,
        };
        st.insert_session(&ses, true).unwrap();
        let laptop = SessionView {
            session_id: "S-L".into(),
            source_kind: SourceKind::Laptop,
            connection_id: "C-L".into(),
            display_label: "Laptop".into(),
            ip: None,
            mac: None,
            started_at: now,
            ended_at: None,
            state: SessionStateKind::Recording,
            stop_reason: String::new(),
            quality: "ok".into(),
            read_revoked: false,
            rx_bytes: Some(120_000_000),
            tx_bytes: Some(10_000_000),
            pkts_captured: 0,
            pkts_dropped: 0,
            pkts_truncated: 0,
            packet_status: "aktif".into(),
            retention_until: None,
        };
        st.insert_session(&laptop, true).unwrap();

        // Check AI math: HP A 480 MB / (480 + 120) MB = 80.0%
        let usage = st.usage_summary(now - 60, now + 60, 1).unwrap();
        assert_eq!(usage.measured_rx_total, 600_000_000);
        assert!((usage.items[0].share_pct.unwrap() - 80.0).abs() < 0.01);
        assert!(usage.guest_unmeasured_note.contains("1 perangkat tamu"));

        let flow = FlowView {
            flow_id: "F-1".into(),
            session_id: "S-1".into(),
            source_label: "HP A".into(),
            source_kind: "hotspot_client".into(),
            started_at: now,
            ended_at: now + 10,
            local_ip: "192.168.137.12".into(),
            local_port: 50001,
            remote_ip: "203.0.113.20".into(),
            remote_port: 443,
            proto: "UDP".into(),
            app_proto: "QUIC".into(),
            domain_hint: "media.example".into(),
            app_name: None,
            rx_bytes: Some(480_000_000),
            tx_bytes: Some(36_000_000),
            quality: "ok".into(),
        };
        st.add_flow(&flow).unwrap();
        st.add_domain(
            "S-1",
            Some("F-1"),
            now + 5,
            "media.example",
            "tls_sni", // intentionally legacy label to verify normalization on read
            "terlihat",
        )
        .unwrap();

        // Write 5 RAW segments forcing older ones to be overwritten while metadata remains!
        for i in 0..5 {
            let payload = vec![0x41u8; 400];
            let pkt = build_synthetic_ipv4_udp(
                Ipv4Addr::new(192, 168, 137, 12),
                Ipv4Addr::new(203, 0, 113, 20),
                50000 + i as u16,
                443,
                &payload,
            );
            st.write_packet_segment(
                "S-1",
                now + i * 10,
                &[((now + i * 10) * 1_000_000, 1250, pkt)],
            )
            .unwrap();
        }
        let ss = st.storage_state().unwrap();
        assert!(ss.used_bytes <= 1200);
        assert!(ss.overwritten_count >= 1);
        let (flows, total_f) = st.list_flows(Some("S-1"), "", now + 60, 10, 0).unwrap();
        assert_eq!(total_f, 1);
        assert_eq!(flows[0].remote_ip, "203.0.113.20");
        assert_eq!(flows[0].app_proto, "QUIC");

        // Close session and confirm data persists past 48h and 120 days (no time expiry!)
        st.close_session("S-1", now + 100, "disconnected").unwrap();
        let future_120d = now + 120 * 86_400;
        let (exp_n, _) = st.enforce_retention_and_quota(future_120d, 0).unwrap();
        assert_eq!(exp_n, 0);
        let (pkts_after, pkt_total, _, _) = st
            .list_packets_paged(Some("S-1"), "", "", &[], 10, None, 0)
            .unwrap();
        assert!(pkt_total >= 1);
        let det = st
            .get_packet_detail_with_max(pkts_after[0].id, future_120d, 2048)
            .unwrap()
            .unwrap();
        assert!(!det.layers.is_empty());
        assert_eq!(det.status, "tersedia");

        // Check normalized evidence_kind & archive summary
        let (doms, dom_total, _, _) = st
            .list_domains_paged(None, "", "sni", "", 10, None, 0)
            .unwrap();
        assert_eq!(dom_total, 1);
        assert_eq!(doms[0].evidence_kind, "sni");
        let summary = st.archive_summary().unwrap();
        assert_eq!(summary.total_flows, 1);
        assert_eq!(summary.total_domains, 1);
        assert!(summary.total_packets >= 1);

        // Export available segments to PCAPNG
        let exp = dir.join("out.pcapng");
        fs::write(&exp, b"original").unwrap();
        let staged = st.prepare_export(&["S-1".into()], &exp, future_120d).unwrap();
        let partial = staged.staging.0.clone();
        assert!(partial.is_file());
        drop(staged);
        assert!(!partial.exists());
        assert_eq!(fs::read(&exp).unwrap(), b"original");
        let rep = st.export_pcapng(&["S-1".into()], &exp, future_120d).unwrap();
        assert!(rep.packet_count >= 1);
        assert!(rep.skipped_segments >= 1);
        assert!(exp.exists());

        // Read revocation blocks flows/domains immediately
        st.revoke_read_access("S-1", future_120d).unwrap();
        let (_, f_rev) = st.list_flows(Some("S-1"), "", future_120d, 10, 0).unwrap();
        assert_eq!(f_rev, 0);
        let (_, d_rev) = st.list_domains(None, "", future_120d, 10, 0).unwrap();
        assert_eq!(d_rev, 0);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cursor_pagination_and_mixed_linktype_export_and_migration() {
        let dir = std::env::temp_dir().join(format!("sorela-net-mig-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Open store, insert mixed RAW + ETHERNET segments, verify cursor paging across 10 packets.
        let mut st = NetworkStore::open_with_quota(&dir, 5_000_000).unwrap();
        let now = 1_767_100_000i64;
        st.insert_session(
            &SessionView {
                session_id: "S-M".into(),
                source_kind: SourceKind::Laptop,
                connection_id: "C-M".into(),
                display_label: "Laptop".into(),
                ip: None,
                mac: None,
                started_at: now,
                ended_at: None,
                state: SessionStateKind::Recording,
                stop_reason: String::new(),
                quality: "ok".into(),
                read_revoked: false,
                rx_bytes: Some(1000),
                tx_bytes: Some(500),
                pkts_captured: 0,
                pkts_dropped: 0,
                pkts_truncated: 0,
                packet_status: "aktif".into(),
                retention_until: None,
            },
            true,
        )
        .unwrap();
        let raw_udp = build_synthetic_ipv4_udp(
            Ipv4Addr::new(192, 168, 1, 10),
            Ipv4Addr::new(8, 8, 8, 8),
            55000,
            53,
            b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01",
        );
        let mut eth_frame = vec![
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, // dst mac
            0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, // src mac
            0x08, 0x00, // IPv4
        ];
        eth_frame.extend_from_slice(&raw_udp);
        let raw_batch: Vec<(i64, u32, Vec<u8>)> = (0..5)
            .map(|i| ((now + i) * 1_000_000, raw_udp.len() as u32, raw_udp.clone()))
            .collect();
        let eth_batch: Vec<(i64, u32, Vec<u8>)> = (5..10)
            .map(|i| ((now + i) * 1_000_000, eth_frame.len() as u32, eth_frame.clone()))
            .collect();
        st.write_packet_segment_with_link("S-M", now, &raw_batch, LINKTYPE_RAW)
            .unwrap();
        st.write_packet_segment_with_link("S-M", now + 5, &eth_batch, LINKTYPE_ETHERNET)
            .unwrap();

        let (p1, tot, cur1, more1) = st
            .list_packets_paged(None, "", "", &["DNS".into()], 4, None, 0)
            .unwrap();
        assert_eq!(tot, 10);
        assert_eq!(p1.len(), 4);
        assert!(more1);
        assert_eq!(p1[0].src_mac, "AA:BB:CC:DD:EE:FF");
        let (p2, _, cur2, more2) = st
            .list_packets_paged(None, "", "", &["DNS".into()], 4, cur1, 0)
            .unwrap();
        assert_eq!(p2.len(), 4);
        assert!(more2);
        let (p3, _, _, more3) = st
            .list_packets_paged(None, "", "", &["DNS".into()], 4, cur2, 0)
            .unwrap();
        assert_eq!(p3.len(), 2);
        assert!(!more3);

        // Mixed LINKTYPE_RAW + LINKTYPE_ETHERNET export must produce valid PCAPNG with both link types!
        let exp = dir.join("mixed.pcapng");
        let rep = st.export_pcapng(&["S-M".into()], &exp, now + 20).unwrap();
        assert_eq!(rep.packet_count, 10);
        let mut seen_lt = Vec::new();
        let read_cnt = crate::network::pcapng::read_pcapng_packets(&exp, |_, _, lt, _| {
            seen_lt.push(lt);
        })
        .unwrap();
        assert_eq!(read_cnt, 10);
        assert!(seen_lt.contains(&LINKTYPE_RAW));
        assert!(seen_lt.contains(&LINKTYPE_ETHERNET));

        let _ = fs::remove_dir_all(&dir);
    }
}
