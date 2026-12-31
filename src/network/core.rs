//! Shared types, constants, protocol contract, and validation for Sorela Network & Hotspot.
//! Used by both `Sorela.exe` (standard-user UI) and `sorela-network-service.exe` (elevated service).

#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use std::fmt;

pub const NETWORK_PROTO_VERSION: u32 = 4;
pub const NETWORK_APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// K08: 10 GB decimal rolling quota shared across laptop + authorized hotspot sessions.
/// No time-based expiry: packets stay until manually deleted or evicted by this 10 GB FIFO cap.
pub const PACKET_QUOTA_BYTES: u64 = 10_000_000_000;
/// Disabled by default per user policy (keep data until manual delete or 10 GB FIFO cap).
pub const TIME_EXPIRY_ENABLED: bool = false;
/// Legacy constants kept only for reference / opt-in tests.
pub const PACKET_RETENTION_SECS: i64 = 48 * 3600;
pub const META_RETENTION_SECS: i64 = 30 * 24 * 3600;
/// Target deadline for stopping capture after desktop heartbeat loss (Ch. 4 & 10).
pub const HEARTBEAT_TIMEOUT_SECS: i64 = 5;
/// Default Packet Monitor capture truncation length to detect partial captures.
pub const DEFAULT_PKTMON_SNAP_LEN: u32 = 128;
/// Max serialized IPC JSON frame size (4 MiB).
pub const MAX_IPC_MSG_BYTES: usize = 4 * 1024 * 1024;
/// Current consent confirmation text revision.
pub const CONSENT_TEXT_VER: u32 = 1;

pub fn pipe_name_for_key(account_key: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in account_key.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!(r"\\.\pipe\SorelaNetwork-{hash:016x}")
}

pub fn make_opaque_id(prefix: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let pid = std::process::id() as u64;
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}-{nanos:016x}-{pid:x}-{seq:x}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Laptop,
    HotspotClient,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Laptop => "laptop",
            Self::HotspotClient => "hotspot_client",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "hotspot_client" => Self::HotspotClient,
            _ => Self::Laptop,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStateKind {
    Preparing,
    Recording,
    Limited,
    Stopped,
    Failed,
}

impl SessionStateKind {
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Preparing => "Menyiapkan",
            Self::Recording => "Merekam",
            Self::Limited => "Terbatas",
            Self::Stopped => "Dihentikan",
            Self::Failed => "Gagal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotspotState {
    Off,
    On,
    InTransition,
    Unsupported,
    Unknown,
}

impl HotspotState {
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Off => "Mati",
            Self::On => "Nyala",
            Self::InTransition => "Berubah…",
            Self::Unsupported => "Tidak didukung",
            Self::Unknown => "Belum terverifikasi",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Dns,
    TlsSni,
    HttpHost,
    IpOnly,
    Unknown,
}

impl EvidenceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dns => "dns",
            Self::TlsSni => "sni",
            Self::HttpHost => "http_host",
            Self::IpOnly => "ip_only",
            Self::Unknown => "unknown",
        }
    }
    pub fn from_raw(s: &str) -> Self {
        match s {
            "dns" => Self::Dns,
            "sni" | "tls_sni" => Self::TlsSni,
            "http_host" => Self::HttpHost,
            "ip_only" => Self::IpOnly,
            _ => Self::Unknown,
        }
    }
    pub fn label_id(self) -> &'static str {
        match self {
            Self::Dns => "DNS (perkiraan)",
            Self::TlsSni => "Nama server (SNI)",
            Self::HttpHost => "HTTP Host",
            Self::IpOnly => "Hanya IP",
            Self::Unknown => "Tidak terlihat",
        }
    }
    pub fn confidence_label(self) -> &'static str {
        match self {
            Self::TlsSni | Self::HttpHost => "terlihat",
            Self::Dns => "perkiraan",
            Self::IpOnly | Self::Unknown => "tidak terlihat",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterInfo {
    pub name: String,
    pub description: String,
    pub status: String,
    pub link_speed: String,
    pub is_virtual: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub proto_version: u32,
    pub service_version: String,
    pub service_connected: bool,
    pub is_admin: bool,
    pub windows_version: String,
    pub pktmon_available: bool,
    pub tshark_available: bool,
    pub winrt_tethering_available: bool,
    pub hotspot_control: bool,
    pub client_list: bool,
    pub laptop_connections: bool,
    pub laptop_capture: bool,
    pub hotspot_isolation_verified: bool,
    pub full_packet_capture: bool,
    pub pcapng_export: bool,
    pub adapters: Vec<AdapterInfo>,
    pub limitations: Vec<String>,
}

impl Capabilities {
    pub fn versions_compatible(&self, app_proto: u32) -> bool {
        self.proto_version == app_proto
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotClientInfo {
    /// Ephemeral connection identity generated per connection event (NOT IP/MAC/name!).
    pub connection_id: String,
    pub display_name: String,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub connected_since: i64,
    /// None means unmeasured (never silently show 0 as verified!).
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub authorized: bool,
    pub needs_reconfirm: bool,
    pub active_session_id: Option<String>,
}

/// Per-adapter readings stay in memory. These counters include every station
/// on the private side of ICS and must never be attributed to a single client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotspotCounters {
    pub luid: u64,
    pub incoming: u64,
    pub outgoing: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotspotStatusView {
    #[serde(skip)]
    pub counters: Option<HotspotCounters>,
    pub state: Option<HotspotState>,
    pub state_raw: String,
    pub client_count: Option<u32>,
    pub max_clients: Option<u32>,
    pub control_supported: bool,
    pub reason: String,
    pub clients: Vec<HotspotClientInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub session_id: String,
    pub source_kind: SourceKind,
    pub connection_id: String,
    pub display_label: String,
    pub ip: Option<String>,
    pub mac: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub state: SessionStateKind,
    pub stop_reason: String,
    pub quality: String,
    pub read_revoked: bool,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub pkts_captured: u64,
    pub pkts_dropped: u64,
    pub pkts_truncated: u64,
    pub packet_status: String,
    pub retention_until: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowView {
    pub flow_id: String,
    pub session_id: String,
    pub source_label: String,
    pub source_kind: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub local_ip: String,
    pub local_port: u16,
    pub remote_ip: String,
    pub remote_port: u16,
    pub proto: String,
    #[serde(default)]
    pub app_proto: String,
    #[serde(default)]
    pub domain_hint: String,
    /// Only populated for local laptop connections when PID + start time match.
    pub app_name: Option<String>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub quality: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainView {
    pub id: i64,
    pub session_id: String,
    pub flow_id: Option<String>,
    pub source_label: String,
    pub observed_at: i64,
    pub domain: String,
    pub evidence_kind: String,
    pub confidence: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketField {
    pub name: String,
    pub value: String,
    pub byte_offset: u32,
    pub byte_len: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketLayer {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub byte_offset: u32,
    pub byte_len: u32,
    pub fields: Vec<PacketField>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketView {
    pub id: i64,
    pub session_id: String,
    pub segment_id: String,
    pub pkt_no: u64,
    pub ts_us: i64,
    pub src_ip: String,
    pub src_port: u16,
    pub dst_ip: String,
    pub dst_port: u16,
    pub proto: String,
    #[serde(default)]
    pub app_proto: String,
    #[serde(default)]
    pub info: String,
    #[serde(default)]
    pub src_mac: String,
    #[serde(default)]
    pub dst_mac: String,
    #[serde(default)]
    pub host_hint: String,
    #[serde(default)]
    pub tcp_flags: u8,
    #[serde(default)]
    pub link_type: u16,
    pub orig_len: u32,
    pub cap_len: u32,
    pub truncated: bool,
    pub encrypted: bool,
    pub source_label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketDetail {
    pub summary: PacketView,
    pub protocol_notes: Vec<String>,
    #[serde(default)]
    pub layers: Vec<PacketLayer>,
    pub hex_dump: String,
    pub raw_bytes_len: usize,
    #[serde(default)]
    pub full_len: usize,
    #[serde(default)]
    pub hex_truncated: bool,
    pub status: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProtocolStat {
    pub proto: String,
    pub packet_count: u64,
    pub bytes: u64,
    pub share_pct: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ArchiveSummary {
    pub total_sessions: u64,
    pub total_flows: u64,
    pub total_domains: u64,
    pub total_packets: u64,
    pub total_measured_rx: u64,
    pub total_measured_tx: u64,
    pub protocols: Vec<ProtocolStat>,
    pub top_domains: Vec<(String, u64)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentView {
    pub segment_id: String,
    pub session_id: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub size_bytes: u64,
    pub packet_count: u64,
    pub status: String,
    pub expires_at: i64,
    pub file_name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageState {
    pub quota_bytes: u64,
    pub used_bytes: u64,
    pub segment_count: u64,
    pub overwritten_count: u64,
    pub expired_count: u64,
    pub oldest_packet_ts: Option<i64>,
    pub newest_packet_ts: Option<i64>,
    pub disk_free_bytes: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureHealth {
    pub state: String,
    pub active_sessions: u32,
    pub total_dropped: u64,
    pub total_truncated: u64,
    pub last_gap_reason: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RatePoint {
    pub ts: i64,
    pub rx_mbps: f64,
    pub tx_mbps: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageEntry {
    pub source_kind: String,
    pub session_id: String,
    pub label: String,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub share_pct: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageSummary {
    pub start_ts: i64,
    pub end_ts: i64,
    pub measured_rx_total: u64,
    pub measured_tx_total: u64,
    pub unmeasured_sources: u32,
    pub guest_unmeasured_note: String,
    pub items: Vec<UsageEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportReport {
    pub path: String,
    pub packet_count: u64,
    pub segment_count: u64,
    pub skipped_segments: u64,
    pub start_ts: Option<i64>,
    pub end_ts: Option<i64>,
    pub bytes_written: u64,
    pub warning: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteReport {
    pub sessions_affected: u64,
    pub packets_removed: u64,
    pub metadata_removed: u64,
    pub files_removed: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    Hello {
        proto_version: u32,
        app_version: String,
        instance_id: String,
    },
    GetCapabilities,
    GetStatus,
    Heartbeat {
        session_ids: Vec<String>,
        instance_id: String,
        generation: u64,
    },
    StartSession {
        instance_id: String,
        proto_version: u32,
        request_id: String,
        source_kind: SourceKind,
        connection_id: String,
        display_label: String,
        ip: Option<String>,
        mac: Option<String>,
        consent_confirmed: bool,
        generation: u64,
    },
    StopSession {
        instance_id: String,
        proto_version: u32,
        request_id: String,
        session_id: String,
        reason: String,
        generation: u64,
    },
    StopAll {
        instance_id: String,
        proto_version: u32,
        request_id: String,
        reason: String,
        generation: u64,
    },
    GetUsageSummary {
        start_ts: i64,
        end_ts: i64,
        guest_count: u32,
    },
    DeleteData {
        instance_id: String,
        proto_version: u32,
        session_id: Option<String>,
        delete_packets: bool,
        delete_metadata: bool,
    },
    ExportPrepare {
        session_ids: Vec<String>,
    },
    ExportReadChunk {
        export_id: String,
        offset: u64,
        max_bytes: u32,
    },
    ExportClose {
        export_id: String,
    },
    ListFlows {
        session_id: Option<String>,
        query: Option<String>,
        #[serde(default)]
        protos: Vec<String>,
        #[serde(default)]
        state_filter: Option<String>,
        limit: u32,
        #[serde(default)]
        cursor: Option<(i64, String)>,
        #[serde(default)]
        offset: u32,
    },
    ListDomains {
        session_id: Option<String>,
        query: Option<String>,
        #[serde(default)]
        evidence: Option<String>,
        #[serde(default)]
        confidence: Option<String>,
        limit: u32,
        #[serde(default)]
        cursor: Option<(i64, i64)>,
        #[serde(default)]
        offset: u32,
    },
    ListPackets {
        session_id: Option<String>,
        #[serde(default)]
        flow_key: Option<String>,
        query: Option<String>,
        #[serde(default)]
        protos: Vec<String>,
        #[serde(default)]
        proto: Option<String>,
        limit: u32,
        #[serde(default)]
        cursor: Option<(i64, i64)>,
        #[serde(default)]
        offset: u32,
    },
    GetPacketDetail {
        packet_id: i64,
        #[serde(default)]
        max_hex_bytes: Option<u32>,
    },
    ReadHistory {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        source_filter: Option<String>,
        limit: u32,
        offset: u32,
    },
    RevokeReadAccess {
        session_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "res", rename_all = "snake_case")]
pub enum IpcResponse {
    HelloAck {
        proto_version: u32,
        service_version: String,
        compatible: bool,
        reason: String,
        generation: u64,
    },
    Capabilities {
        caps: Capabilities,
        generation: u64,
    },
    Status {
        sessions: Vec<SessionView>,
        storage: StorageState,
        health: CaptureHealth,
        generation: u64,
    },
    Ack {
        ok: bool,
        session_id: Option<String>,
        message: String,
        generation: u64,
    },
    Flows {
        rows: Vec<FlowView>,
        total: u64,
        #[serde(default)]
        next_cursor: Option<(i64, String)>,
        #[serde(default)]
        has_more: bool,
        generation: u64,
    },
    Domains {
        rows: Vec<DomainView>,
        total: u64,
        #[serde(default)]
        next_cursor: Option<(i64, i64)>,
        #[serde(default)]
        has_more: bool,
        generation: u64,
    },
    Packets {
        rows: Vec<PacketView>,
        total: u64,
        #[serde(default)]
        next_cursor: Option<(i64, i64)>,
        #[serde(default)]
        has_more: bool,
        generation: u64,
    },
    Packet {
        detail: Option<PacketDetail>,
        status: String,
        generation: u64,
    },
    History {
        sessions: Vec<SessionView>,
        total: u64,
        #[serde(default)]
        has_more: bool,
        generation: u64,
    },
    Usage {
        summary: UsageSummary,
        #[serde(default)]
        archive: ArchiveSummary,
        generation: u64,
    },
    Deleted {
        report: DeleteReport,
        generation: u64,
    },
    ExportReady {
        export_id: String,
        total_bytes: u64,
        report: ExportReport,
        generation: u64,
    },
    ExportData {
        export_id: String,
        offset: u64,
        data_b64: String,
        eof: bool,
        generation: u64,
    },
    Error {
        code: String,
        message: String,
        generation: u64,
    },
}

const B64_TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TBL[((n >> 18) & 0x3F) as usize] as char);
        out.push(B64_TBL[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            B64_TBL[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            B64_TBL[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn b64_decode(input: &str) -> Result<Vec<u8>, String> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("Base64 tidak valid.".into());
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0]).ok_or("Base64 tidak valid.")?;
        let b = val(chunk[1]).ok_or("Base64 tidak valid.")?;
        let pad_c = chunk[2] == b'=';
        let pad_d = chunk[3] == b'=';
        let c = if pad_c {
            0
        } else {
            val(chunk[2]).ok_or("Base64 tidak valid.")?
        };
        let d = if pad_d {
            0
        } else {
            val(chunk[3]).ok_or("Base64 tidak valid.")?
        };
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xFF) as u8);
        if !pad_c {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if !pad_d {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

pub fn format_bytes_dec(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_rate_mbps(mbps: f64) -> String {
    if !mbps.is_finite() || mbps < 0.0 {
        return "—".into();
    }
    if mbps >= 100.0 {
        format!("{mbps:.0} Mbps")
    } else if mbps >= 10.0 {
        format!("{mbps:.1} Mbps")
    } else {
        format!("{mbps:.2} Mbps")
    }
}

/// Rough retention estimate per Ch. 7: seconds = quota_gb * 8000 / combined_mbps.
pub fn estimate_retention_secs(quota_bytes: u64, combined_mbps: f64) -> Option<u64> {
    if !combined_mbps.is_finite() || combined_mbps <= 0.0 {
        return None;
    }
    let gb = quota_bytes as f64 / 1_000_000_000.0;
    Some(((gb * 8_000.0) / combined_mbps).round() as u64)
}

pub fn format_duration_id(secs: i64) -> String {
    let s = secs.max(0);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let rem = s % 60;
    if h > 0 {
        format!("{h} jam {m} mnt")
    } else if m > 0 {
        if rem > 0 {
            format!("{m} mnt {rem} dtk")
        } else {
            format!("{m} mnt")
        }
    } else {
        format!("{rem} dtk")
    }
}

pub fn is_valid_ipv4_or_v6(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
}

pub fn is_valid_mac(s: &str) -> bool {
    let parts: Vec<&str> = s.split([':', '-']).collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn safe_opaque_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 96
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[derive(Debug, Clone)]
pub struct NetError(pub String);
impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for NetError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_duration_and_formats_match_spec() {
        // Ch. 7 table: 10 GB at 10/20/50 Mbps => 8000s / 4000s / 1600s
        assert_eq!(
            estimate_retention_secs(PACKET_QUOTA_BYTES, 10.0),
            Some(8000)
        );
        assert_eq!(
            estimate_retention_secs(PACKET_QUOTA_BYTES, 20.0),
            Some(4000)
        );
        assert_eq!(
            estimate_retention_secs(PACKET_QUOTA_BYTES, 50.0),
            Some(1600)
        );
        assert_eq!(estimate_retention_secs(PACKET_QUOTA_BYTES, 0.0), None);
        assert_eq!(format_bytes_dec(480_000_000), "480.0 MB");
        assert_eq!(format_bytes_dec(10_000_000_000), "10.00 GB");
    }

    #[test]
    fn ipc_validation_and_pipe_isolation() {
        let p1 = pipe_name_for_key("S-1-5-21-1001");
        let p2 = pipe_name_for_key("S-1-5-21-1002");
        assert_ne!(p1, p2);
        assert!(p1.starts_with(r"\\.\pipe\SorelaNetwork-"));
        assert!(is_valid_mac("AA:BB:CC:00:00:0A"));
        assert!(!is_valid_mac("bad-mac"));
        assert!(is_valid_ipv4_or_v6("203.0.113.20"));
        assert!(is_valid_ipv4_or_v6("2001:db8::1"));
        assert!(!safe_opaque_filename("../secret.sng"));
        assert!(safe_opaque_filename("seg-0123abcd.sng"));
    }
}
