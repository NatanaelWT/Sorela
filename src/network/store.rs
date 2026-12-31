//! Separate `network.sqlite3` database & 10 GB decimal rolling packet archive (K08, K09).
//! Keeps metadata strictly separate from packet segment files (`sorela-net-archive/seg-*.sng`).
//! Enforces: 10 GB shared rolling cap (oldest overwritten first), 48h post-session packet expiry,
//! 30d per-observation metadata expiry, crash recovery without reviving permissions, and
//! immediate read-access revocation before physical deletion.

#![allow(dead_code)]

use crate::network::core::{
    CONSENT_TEXT_VER, DeleteReport, DomainView, ExportReport, FlowView, META_RETENTION_SECS,
    PACKET_QUOTA_BYTES, PACKET_RETENTION_SECS, PacketDetail, PacketView, SegmentView,
    SessionStateKind, SessionView, SourceKind, StorageState, UsageEntry, UsageSummary,
    make_opaque_id, safe_opaque_filename,
};
use crate::network::pcapng::{
    LINKTYPE_RAW, copy_epbs_from_segment, format_hex_dump, parse_packet_summary, read_epb_at,
    write_epb, write_idb, write_shb,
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
                "INSERT INTO net_flows(flow_id,session_id,started_at,ended_at,local_ip,local_port,remote_ip,remote_port,proto,app_name,quality)
                 VALUES (?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(flow_id) DO UPDATE SET ended_at=excluded.ended_at")?;
            for f in rows
                .iter()
                .filter(|f| f.proto == "TCP" && f.session_id == sid && f.source_kind == "laptop")
            {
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
             INSERT OR IGNORE INTO net_meta(key, value) VALUES('schema_version', '1');",
        )?;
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
                "INSERT INTO net_flows(flow_id, session_id, started_at, ended_at, local_ip, local_port, remote_ip, remote_port, proto, app_name, rx_bytes, tx_bytes, quality)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)
                 ON CONFLICT(flow_id) DO UPDATE SET
                   ended_at = MAX(ended_at, excluded.ended_at),
                   rx_bytes = COALESCE(rx_bytes,0) + COALESCE(excluded.rx_bytes,0),
                   tx_bytes = COALESCE(tx_bytes,0) + COALESCE(excluded.tx_bytes,0)",
            )?;
            for f in flows {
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
                dstmt.execute(params![sid, *ts, domain, *ev_kind, *conf])?;
            }
        }
        tx.commit()?;
        if !packets.is_empty() {
            let _ = self.write_packet_segment(sid, now, packets)?;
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
        let exp = ended_at + PACKET_RETENTION_SECS;
        self.conn.execute(
            "UPDATE net_segments SET expires_at=CASE WHEN expires_at=0 OR expires_at > ? THEN ? ELSE expires_at END
             WHERE session_id=? AND status='ready'",
            params![exp, exp, session_id],
        )?;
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
        self.conn.execute(
            "INSERT OR REPLACE INTO net_flows(
                flow_id, session_id, started_at, ended_at, local_ip, local_port,
                remote_ip, remote_port, proto, app_name, rx_bytes, tx_bytes, quality
             ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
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
        let expires_at = end_ts + PACKET_RETENTION_SECS;

        self.conn.execute(
            "INSERT INTO net_segments(segment_id, session_id, started_at, ended_at, size_bytes, packet_count, status, expires_at, file_name)
             VALUES(?,?,?,?,0,0,'writing',?,?)",
            params![seg_id, session_id, start_ts, end_ts, expires_at, file_name],
        )?;

        let mut writer = BufWriter::new(File::create(&file_path)?);
        let mut offset = 0u64;
        offset += write_shb(&mut writer)?;
        offset += write_idb(&mut writer, LINKTYPE_RAW, 65535)?;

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
            let parsed = parse_packet_summary(raw, *orig_len, LINKTYPE_RAW);
            if parsed.truncated {
                truncated_cnt += 1;
            }
            tx.execute(
                "INSERT INTO net_packet_idx(
                    session_id, segment_id, pkt_no, ts_us, file_offset, cap_len, orig_len,
                    src_ip, src_port, dst_ip, dst_port, proto, truncated, encrypted
                 ) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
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

    /// K08: Expire packets older than 48h post-session, metadata older than 30d per observation,
    /// then evict oldest `ready` segments until `used_bytes + incoming_bytes <= quota_bytes`.
    pub fn enforce_retention_and_quota(
        &mut self,
        now: i64,
        incoming_bytes: u64,
    ) -> Result<(u64, u64)> {
        let mut expired_files = 0u64;
        let mut overwritten_files = 0u64;

        // 1) Expire segments whose session ended > 48h ago (or whose expires_at <= now for ended sessions)
        let expired: Vec<(String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT g.segment_id, g.file_name
                 FROM net_segments g
                 JOIN net_sessions s ON s.session_id = g.session_id
                 WHERE g.status = 'ready' AND s.ended_at IS NOT NULL AND g.expires_at <= ?",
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

        // 2) Rolling quota: overwrite oldest `ready` segments (preserving metadata!)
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

        // 3) Metadata retention: 30 days per individual observation (even for long sessions!)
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
        let where_sql = if include_revoked {
            "1=1"
        } else {
            "read_revoked=0"
        };
        let total: i64 = self.conn.query_row(
            &format!("SELECT COUNT(*) FROM net_sessions WHERE {where_sql}"),
            [],
            |r| r.get(0),
        )?;
        let mut stmt = self.conn.prepare(&format!(
            "SELECT s.session_id, s.source_kind, s.connection_id, s.display_label, s.ip, s.mac,
                    s.started_at, s.ended_at, s.state, s.stop_reason, s.quality, s.read_revoked,
                    s.rx_bytes, s.tx_bytes, s.pkts_captured, s.pkts_dropped, s.pkts_truncated,
                    (SELECT COUNT(*) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='ready') AS ready_segs,
                    (SELECT COUNT(*) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='overwritten') AS ov_segs,
                    (SELECT COUNT(*) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='expired') AS ex_segs,
                    (SELECT MAX(g.expires_at) FROM net_segments g WHERE g.session_id=s.session_id AND g.status='ready') AS ret_until
             FROM net_sessions s
             WHERE {where_sql}
             ORDER BY s.started_at DESC
             LIMIT ? OFFSET ?"
        ))?;
        let rows = stmt.query_map(params![limit as i64, offset as i64], |r| {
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
                "kedaluwarsa".into()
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
        Ok((rows.collect::<rusqlite::Result<_>>()?, total.max(0) as u64))
    }

    pub fn list_flows(
        &self,
        session_id: Option<&str>,
        query: &str,
        now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<FlowView>, u64)> {
        let cutoff = now - META_RETENTION_SECS;
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let ses_f = session_id.unwrap_or("");
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_flows f
             JOIN net_sessions s ON s.session_id = f.session_id
             WHERE s.read_revoked=0 AND f.ended_at >= ?
               AND (? = '' OR f.session_id = ?)
               AND (? = '%%' OR LOWER(f.remote_ip) LIKE ? OR LOWER(f.proto) LIKE ? OR LOWER(COALESCE(f.app_name,'')) LIKE ? OR LOWER(s.display_label) LIKE ?)",
            params![cutoff, ses_f, ses_f, q_like, q_like, q_like, q_like, q_like],
            |r| r.get(0),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT f.flow_id, f.session_id, s.display_label, s.source_kind, f.started_at, f.ended_at,
                    f.local_ip, f.local_port, f.remote_ip, f.remote_port, f.proto, f.app_name,
                    f.rx_bytes, f.tx_bytes, f.quality
             FROM net_flows f
             JOIN net_sessions s ON s.session_id = f.session_id
             WHERE s.read_revoked=0 AND f.ended_at >= ?
               AND (? = '' OR f.session_id = ?)
               AND (? = '%%' OR LOWER(f.remote_ip) LIKE ? OR LOWER(f.proto) LIKE ? OR LOWER(COALESCE(f.app_name,'')) LIKE ? OR LOWER(s.display_label) LIKE ?)
             ORDER BY f.ended_at DESC
             LIMIT ? OFFSET ?",
        )?;
        let rows = stmt.query_map(
            params![
                cutoff,
                ses_f,
                ses_f,
                q_like,
                q_like,
                q_like,
                q_like,
                q_like,
                limit as i64,
                offset as i64
            ],
            |r| {
                Ok(FlowView {
                    flow_id: r.get(0)?,
                    session_id: r.get(1)?,
                    source_label: r.get(2)?,
                    source_kind: r.get(3)?,
                    started_at: r.get(4)?,
                    ended_at: r.get(5)?,
                    local_ip: r.get(6)?,
                    local_port: r.get::<_, i64>(7)? as u16,
                    remote_ip: r.get(8)?,
                    remote_port: r.get::<_, i64>(9)? as u16,
                    proto: r.get(10)?,
                    app_name: r.get(11)?,
                    rx_bytes: r.get::<_, Option<i64>>(12)?.map(|v| v.max(0) as u64),
                    tx_bytes: r.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u64),
                    quality: r.get(14)?,
                })
            },
        )?;
        Ok((rows.collect::<rusqlite::Result<_>>()?, total.max(0) as u64))
    }

    pub fn list_domains(
        &self,
        session_id: Option<&str>,
        query: &str,
        now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<DomainView>, u64)> {
        let cutoff = now - META_RETENTION_SECS;
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let ses_f = session_id.unwrap_or("");
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_domains d
             JOIN net_sessions s ON s.session_id = d.session_id
             WHERE s.read_revoked=0 AND d.observed_at >= ?
               AND (? = '' OR d.session_id = ?)
               AND (? = '%%' OR LOWER(d.domain) LIKE ? OR LOWER(s.display_label) LIKE ?)",
            params![cutoff, ses_f, ses_f, q_like, q_like, q_like],
            |r| r.get(0),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT d.id, d.session_id, d.flow_id, s.display_label, d.observed_at, d.domain, d.evidence_kind, d.confidence
             FROM net_domains d
             JOIN net_sessions s ON s.session_id = d.session_id
             WHERE s.read_revoked=0 AND d.observed_at >= ?
               AND (? = '' OR d.session_id = ?)
               AND (? = '%%' OR LOWER(d.domain) LIKE ? OR LOWER(s.display_label) LIKE ?)
             ORDER BY d.observed_at DESC
             LIMIT ? OFFSET ?",
        )?;
        let rows = stmt.query_map(
            params![
                cutoff,
                ses_f,
                ses_f,
                q_like,
                q_like,
                q_like,
                limit as i64,
                offset as i64
            ],
            |r| {
                Ok(DomainView {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    flow_id: r.get(2)?,
                    source_label: r.get(3)?,
                    observed_at: r.get(4)?,
                    domain: r.get(5)?,
                    evidence_kind: r.get(6)?,
                    confidence: r.get(7)?,
                })
            },
        )?;
        Ok((rows.collect::<rusqlite::Result<_>>()?, total.max(0) as u64))
    }

    pub fn list_packets(
        &self,
        session_id: Option<&str>,
        query: &str,
        proto: &str,
        now: i64,
        limit: u32,
        offset: u32,
    ) -> Result<(Vec<PacketView>, u64)> {
        let q_like = format!("%{}%", query.trim().to_ascii_lowercase());
        let ses_f = session_id.unwrap_or("");
        let pr_f = proto.trim().to_ascii_uppercase();
        let total: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM net_packet_idx p
             JOIN net_sessions s ON s.session_id = p.session_id
             JOIN net_segments g ON g.segment_id = p.segment_id
             WHERE s.read_revoked=0 AND g.status='ready'
               AND (s.ended_at IS NULL OR g.expires_at > ?)
               AND (? = '' OR p.session_id = ?)
               AND (? = '' OR UPPER(p.proto) = ?)
               AND (? = '%%' OR LOWER(p.src_ip) LIKE ? OR LOWER(p.dst_ip) LIKE ? OR CAST(p.dst_port AS TEXT) LIKE ? OR LOWER(s.display_label) LIKE ?)",
            params![now, ses_f, ses_f, pr_f, pr_f, q_like, q_like, q_like, q_like, q_like],
            |r| r.get(0),
        )?;
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.session_id, p.segment_id, p.pkt_no, p.ts_us, p.src_ip, p.src_port,
                    p.dst_ip, p.dst_port, p.proto, p.orig_len, p.cap_len, p.truncated, p.encrypted, s.display_label
             FROM net_packet_idx p
             JOIN net_sessions s ON s.session_id = p.session_id
             JOIN net_segments g ON g.segment_id = p.segment_id
             WHERE s.read_revoked=0 AND g.status='ready'
               AND (s.ended_at IS NULL OR g.expires_at > ?)
               AND (? = '' OR p.session_id = ?)
               AND (? = '' OR UPPER(p.proto) = ?)
               AND (? = '%%' OR LOWER(p.src_ip) LIKE ? OR LOWER(p.dst_ip) LIKE ? OR CAST(p.dst_port AS TEXT) LIKE ? OR LOWER(s.display_label) LIKE ?)
             ORDER BY p.ts_us DESC, p.id DESC
             LIMIT ? OFFSET ?",
        )?;
        let rows = stmt.query_map(
            params![
                now,
                ses_f,
                ses_f,
                pr_f,
                pr_f,
                q_like,
                q_like,
                q_like,
                q_like,
                q_like,
                limit as i64,
                offset as i64
            ],
            |r| {
                Ok(PacketView {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    segment_id: r.get(2)?,
                    pkt_no: r.get::<_, i64>(3)? as u64,
                    ts_us: r.get(4)?,
                    src_ip: r.get(5)?,
                    src_port: r.get::<_, i64>(6)? as u16,
                    dst_ip: r.get(7)?,
                    dst_port: r.get::<_, i64>(8)? as u16,
                    proto: r.get(9)?,
                    orig_len: r.get::<_, i64>(10)? as u32,
                    cap_len: r.get::<_, i64>(11)? as u32,
                    truncated: r.get::<_, i32>(12)? != 0,
                    encrypted: r.get::<_, i32>(13)? != 0,
                    source_label: r.get(14)?,
                })
            },
        )?;
        Ok((rows.collect::<rusqlite::Result<_>>()?, total.max(0) as u64))
    }

    pub fn get_packet_detail(&self, packet_id: i64, now: i64) -> Result<Option<PacketDetail>> {
        let row: Option<(PacketView, String, u64, String, Option<i64>, i64)> = self
            .conn
            .query_row(
                "SELECT p.id, p.session_id, p.segment_id, p.pkt_no, p.ts_us, p.src_ip, p.src_port,
                        p.dst_ip, p.dst_port, p.proto, p.orig_len, p.cap_len, p.truncated, p.encrypted, s.display_label,
                        g.file_name, p.file_offset, g.status, s.ended_at, g.expires_at
                 FROM net_packet_idx p
                 JOIN net_sessions s ON s.session_id = p.session_id
                 JOIN net_segments g ON g.segment_id = p.segment_id
                 WHERE p.id=? AND s.read_revoked=0",
                params![packet_id],
                |r| {
                    Ok((
                        PacketView {
                            id: r.get(0)?,
                            session_id: r.get(1)?,
                            segment_id: r.get(2)?,
                            pkt_no: r.get::<_, i64>(3)? as u64,
                            ts_us: r.get(4)?,
                            src_ip: r.get(5)?,
                            src_port: r.get::<_, i64>(6)? as u16,
                            dst_ip: r.get(7)?,
                            dst_port: r.get::<_, i64>(8)? as u16,
                            proto: r.get(9)?,
                            orig_len: r.get::<_, i64>(10)? as u32,
                            cap_len: r.get::<_, i64>(11)? as u32,
                            truncated: r.get::<_, i32>(12)? != 0,
                            encrypted: r.get::<_, i32>(13)? != 0,
                            source_label: r.get(14)?,
                        },
                        r.get(15)?,
                        r.get::<_, i64>(16)?.max(0) as u64,
                        r.get(17)?,
                        r.get(18)?,
                        r.get(19)?,
                    ))
                },
            )
            .optional()?;
        let Some((summary, fname, offset, seg_status, ended_at, exp_at)) = row else {
            return Ok(None);
        };
        if seg_status != "ready"
            || (ended_at.is_some() && exp_at <= now)
            || !safe_opaque_filename(&fname)
        {
            return Ok(Some(PacketDetail {
                summary,
                protocol_notes: vec![
                    "Paket sudah tertimpa, kedaluwarsa, atau tidak tersedia.".into(),
                ],
                hex_dump: String::new(),
                raw_bytes_len: 0,
                status: seg_status,
            }));
        }
        let seg_path = self.archive_dir.join(&fname);
        let (_, orig_len, raw) = read_epb_at(&seg_path, offset)?;
        let parsed = parse_packet_summary(&raw, orig_len, LINKTYPE_RAW);
        let mut notes = parsed.notes;
        if let Some(ref d) = parsed.dns_query {
            notes.push(format!("Kueri DNS teramati: {d}"));
        }
        if let Some(ref sni) = parsed.tls_sni {
            notes.push(format!("Nama server TLS (SNI): {sni}"));
        }
        let hex_dump = format_hex_dump(&raw, 1024);
        Ok(Some(PacketDetail {
            summary,
            protocol_notes: notes,
            hex_dump,
            raw_bytes_len: raw.len(),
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
            "SELECT g.segment_id, g.session_id, g.file_name, g.status, s.ended_at, g.expires_at
             FROM net_segments g
             JOIN net_sessions s ON s.session_id = g.session_id
             WHERE s.read_revoked=0
             ORDER BY g.started_at ASC",
        )?;
        let all_segs: Vec<(String, String, String, String, Option<i64>, i64)> = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let filtered: Vec<_> = all_segs
            .into_iter()
            .filter(|(_, sid, _, _, _, _)| {
                session_ids.is_empty() || session_ids.iter().any(|x| x == sid)
            })
            .collect();
        if filtered.is_empty() {
            return Err("Tidak ada segmen paket yang tersedia untuk diekspor.".into());
        }
        let path = dest.with_file_name(format!(".{}.partial", make_opaque_id("sorela-export")));
        let file = File::create_new(&path)?;
        let staging = StagingFile(path);
        let mut expires_at: Option<i64> = None;
        let mut out = BufWriter::new(file);
        let mut bytes_written = 0u64;
        bytes_written += write_shb(&mut out)?;
        bytes_written += write_idb(&mut out, LINKTYPE_RAW, 65535)?;

        let mut total_pkts = 0u64;
        let mut seg_ok = 0u64;
        let mut skipped = 0u64;
        let mut min_ts: Option<i64> = None;
        let mut max_ts: Option<i64> = None;

        for (_, _, fname, status, ended_at, exp_at) in filtered {
            if status != "ready"
                || (ended_at.is_some() && exp_at <= now)
                || !safe_opaque_filename(&fname)
            {
                skipped += 1;
                continue;
            }
            let p = self.archive_dir.join(&fname);
            if !p.exists() {
                skipped += 1;
                continue;
            }
            if ended_at.is_some() {
                expires_at = Some(expires_at.map_or(exp_at, |t| t.min(exp_at)));
            }
            match copy_epbs_from_segment(&p, &mut out) {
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
    fn quota_overwrites_oldest_keeps_metadata_and_enforces_48h_30d() {
        let dir = std::env::temp_dir().join(format!("sorela-net-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // Tiny quota (1200 bytes) to verify rolling eviction deterministically without filling SSD!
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
            "sni",
            "terlihat",
        )
        .unwrap();

        // Write 5 segments forcing older ones to be overwritten while metadata remains!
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
        // Metadata must still be intact!
        let (flows, total_f) = st.list_flows(Some("S-1"), "", now + 60, 10, 0).unwrap();
        assert_eq!(total_f, 1);
        assert_eq!(flows[0].remote_ip, "203.0.113.20");

        // Export available segments to PCAPNG
        let exp = dir.join("out.pcapng");
        fs::write(&exp, b"original").unwrap();
        let staged = st.prepare_export(&["S-1".into()], &exp, now + 60).unwrap();
        let partial = staged.staging.0.clone();
        assert!(partial.is_file());
        drop(staged);
        assert!(!partial.exists());
        assert_eq!(fs::read(&exp).unwrap(), b"original");
        let rep = st.export_pcapng(&["S-1".into()], &exp, now + 60).unwrap();
        assert!(rep.packet_count >= 1);
        assert!(rep.skipped_segments >= 1);
        assert!(exp.exists());

        // Close session and test 48h expiry
        st.close_session("S-1", now + 100, "disconnected").unwrap();
        let (exp_n, _) = st
            .enforce_retention_and_quota(now + 100 + PACKET_RETENTION_SECS + 1, 0)
            .unwrap();
        assert!(exp_n >= 1);
        let (_, pkt_after) = st
            .list_packets(
                Some("S-1"),
                "",
                "",
                now + 100 + PACKET_RETENTION_SECS + 1,
                10,
                0,
            )
            .unwrap();
        assert_eq!(pkt_after, 0);

        // Read revocation blocks flows/domains immediately
        st.revoke_read_access("S-1", now + 120).unwrap();
        let (_, f_rev) = st.list_flows(Some("S-1"), "", now + 120, 10, 0).unwrap();
        assert_eq!(f_rev, 0);

        // 30d metadata expiry removes old flows even on long sessions
        st.enforce_retention_and_quota(now + META_RETENTION_SECS + 500, 0)
            .unwrap();
        let (_, d_old) = st
            .list_domains(None, "", now + META_RETENTION_SECS + 500, 10, 0)
            .unwrap();
        assert_eq!(d_old, 0);

        let _ = fs::remove_dir_all(&dir);
    }
}
