//! Windows packet capture coordinator for the Sorela Network Service.
//! Runs strictly on authorized sessions:
//! - Hotspot guests are isolated on the dedicated Wi-Fi Direct adapter and filtered
//!   both by the capture backend and by the Ethernet header before storage.
//! - Laptop traffic is captured on the active physical uplink only when hotspot is OFF so ICS NAT
//!   rewritten guest packets can never leak into Laptop packet archives. When hotspot is ON, Laptop
//!   still tracks exact non-hotspot byte deltas + PID-owned TCP/UDP sockets.

use crate::network::{
    core::{FlowView, SourceKind},
    pcapng::{
        LINKTYPE_ETHERNET, LINKTYPE_RAW, format_mac, parse_dhcp_hostname, parse_ethernet_frame,
        parse_mac_bytes, parse_packet_summary, read_pcapng_packets,
    },
    store::NetworkStore,
    windows_net,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[cfg(windows)]
#[path = "npcap.rs"]
mod npcap;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const FLUSH_INTERVAL: Duration = Duration::from_secs(4);
const MAX_PACKETS_PER_BATCH: usize = 3500;
const MAX_BYTES_PER_BATCH: usize = 8 * 1024 * 1024;
const ETL_SIZE_MB: &str = "64";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaptureTarget {
    pub session_id: String,
    pub source_kind: SourceKind,
    pub mac: Option<[u8; 6]>,
    pub ip: Option<String>,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PktMonComp {
    pub id: u32,
    pub mac: Option<[u8; 6]>,
    pub name: String,
}

#[derive(Default)]
pub struct AttributedBatch {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub pkts_dropped: u64,
    pub discovered_name: Option<String>,
    pub link_type: u16,
    /// (rx, tx, min_ts, max_ts, app_proto, domain_hint)
    pub flows: HashMap<(String, u16, String, u16, String), (u64, u64, i64, i64, String, String)>,
    pub domains: Vec<(i64, String, &'static str, &'static str)>, // (ts, domain, evidence, confidence)
    /// (ts_us, orig_len, raw_frame_bytes) — preserves full Ethernet II header when available!
    pub packets: Vec<(i64, u32, Vec<u8>)>,
    pub raw_bytes_acc: usize,
}

pub fn parse_pktmon_components(stdout: &str) -> Vec<PktMonComp> {
    let mut out = Vec::new();
    let mut cur_id: Option<u32> = None;
    let mut cur_mac: Option<[u8; 6]> = None;
    let mut cur_name = String::new();
    let flush = |id: &mut Option<u32>,
                 mac: &mut Option<[u8; 6]>,
                 name: &mut String,
                 out: &mut Vec<PktMonComp>| {
        if let Some(cid) = id.take() {
            out.push(PktMonComp {
                id: cid,
                mac: mac.take(),
                name: std::mem::take(name),
            });
        }
    };
    for line in stdout.lines() {
        let trim = line.trim();
        if let Some((k, v)) = trim.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "id" {
                if let Ok(cid) = val.parse::<u32>() {
                    flush(&mut cur_id, &mut cur_mac, &mut cur_name, &mut out);
                    cur_id = Some(cid);
                }
            } else if key == "mac address" || key == "mac" {
                cur_mac = parse_mac_bytes(val);
            } else if key == "name" || key == "description" {
                if cur_name.is_empty() && !val.is_empty() {
                    cur_name = val.to_string();
                }
            }
        } else {
            // Table layout fallback: "  12  8E-B8-7E-8F-43-E6  Microsoft Wi-Fi Direct Virtual Adapter #2"
            let parts: Vec<&str> = trim.split_whitespace().collect();
            if parts.len() >= 2
                && let Ok(cid) = parts[0].parse::<u32>()
                && !out.iter().any(|c| c.id == cid)
            {
                let mac = parse_mac_bytes(parts[1]);
                let name = if mac.is_some() && parts.len() >= 3 {
                    parts[2..].join(" ")
                } else {
                    parts[1..].join(" ")
                };
                if mac.is_some() || name.to_ascii_lowercase().contains("wi-fi") || name.to_ascii_lowercase().contains("ethernet") {
                    out.push(PktMonComp { id: cid, mac, name });
                }
            }
        }
    }
    flush(&mut cur_id, &mut cur_mac, &mut cur_name, &mut out);
    out
}

/// Strictly attribute captured frames to authorized targets by L2 MAC address.
/// Unauthorized devices' frames are dropped immediately and never stored or counted.
pub fn attribute_frame_batch(
    pcap_path: &Path,
    targets: &[CaptureTarget],
    laptop_mac: Option<[u8; 6]>,
    hotspot_active: bool,
) -> std::io::Result<HashMap<String, AttributedBatch>> {
    collect_batches(targets, laptop_mac, hotspot_active, |accept| {
        read_pcapng_packets(pcap_path, accept).map(|_| ())
    })
}

fn collect_batches(
    targets: &[CaptureTarget],
    laptop_mac: Option<[u8; 6]>,
    hotspot_active: bool,
    read: impl FnOnce(&mut dyn FnMut(i64, u32, u16, &[u8])) -> std::io::Result<()>,
) -> std::io::Result<HashMap<String, AttributedBatch>> {
    let mut batches: HashMap<String, AttributedBatch> = HashMap::new();
    let guest_targets: Vec<&CaptureTarget> = targets
        .iter()
        .filter(|t| t.source_kind == SourceKind::HotspotClient && t.mac.is_some())
        .collect();
    let laptop_target: Option<&CaptureTarget> = if !hotspot_active {
        targets
            .iter()
            .find(|t| t.source_kind == SourceKind::Laptop)
    } else {
        None
    };
    let mut seen_domains: HashMap<(String, String, i64), ()> = HashMap::new();

    read(&mut |ts_us, orig_len, lt, raw| {
        let (src_mac, dst_mac, ip_slice, ethertype) = if lt == LINKTYPE_ETHERNET {
            let Some(eth) = parse_ethernet_frame(raw) else {
                return;
            };
            (Some(eth.src_mac), Some(eth.dst_mac), eth.payload, eth.ethertype)
        } else {
            (None, None, raw, 0x0800)
        };
        // Keep IPv4 (0x0800), IPv6 (0x86DD), and ARP (0x0806) for full L2-L7 inspection.
        if ethertype != 0x0800 && ethertype != 0x86DD && ethertype != 0x0806 {
            return;
        }
        if ethertype != 0x0806 && ip_slice.len() < 20 {
            return;
        }
        // Match authorized hotspot guest strictly by MAC first (100% L2 isolation).
        let matched: Option<(&CaptureTarget, bool)> = if let (Some(sm), Some(dm)) = (src_mac, dst_mac) {
            if let Some(gt) = guest_targets.iter().copied().find(|t| t.mac == Some(dm)) {
                // Packet sent TO guest phone => guest download (rx_bytes)
                Some((gt, true))
            } else if let Some(gt) = guest_targets.iter().copied().find(|t| t.mac == Some(sm)) {
                // Packet sent FROM guest phone => guest upload (tx_bytes)
                Some((gt, false))
            } else if let (Some(lt_t), Some(lm)) = (laptop_target, laptop_mac) {
                if dm == lm {
                    Some((lt_t, true))
                } else if sm == lm {
                    Some((lt_t, false))
                } else {
                    None
                }
            } else {
                None
            }
        } else if let Some(lt_t) = laptop_target {
            Some((lt_t, true))
        } else {
            None
        };
        let Some((target, is_download)) = matched else {
            return;
        };

        let parsed = parse_packet_summary(raw, orig_len, lt);
        if parsed.src_ip.is_empty() && parsed.dst_ip.is_empty() && ethertype != 0x0806 {
            return;
        }
        let batch = batches
            .entry(target.session_id.clone())
            .or_default();
        batch.link_type = lt;
        let eth_hdr = if lt == LINKTYPE_ETHERNET && ethertype != 0x0806 { 14 } else { 0 };
        let counted_len = if ethertype == 0x0806 {
            orig_len.max(raw.len() as u32) as u64
        } else {
            orig_len.saturating_sub(eth_hdr).max(ip_slice.len() as u32) as u64
        };
        if ethertype != 0x0806 {
            if is_download {
                batch.rx_bytes = batch.rx_bytes.saturating_add(counted_len);
            } else {
                batch.tx_bytes = batch.tx_bytes.saturating_add(counted_len);
            }
        }
        let ts_s = (ts_us / 1_000_000).max(0);
        if ethertype != 0x0806 && !parsed.src_ip.is_empty() && !parsed.dst_ip.is_empty() {
            let (lip, lp, rip, rp) = if is_download {
                (parsed.dst_ip.clone(), parsed.dst_port, parsed.src_ip.clone(), parsed.src_port)
            } else {
                (parsed.src_ip.clone(), parsed.src_port, parsed.dst_ip.clone(), parsed.dst_port)
            };
            let fkey = (lip, lp, rip, rp, parsed.proto.clone());
            let fe = batch
                .flows
                .entry(fkey)
                .or_insert_with(|| (0, 0, ts_s, ts_s, parsed.app_proto.clone(), String::new()));
            if is_download {
                fe.0 = fe.0.saturating_add(counted_len);
            } else {
                fe.1 = fe.1.saturating_add(counted_len);
            }
            fe.2 = fe.2.min(ts_s);
            fe.3 = fe.3.max(ts_s);
            if matches!(fe.4.as_str(), "" | "TCP" | "UDP") && !matches!(parsed.app_proto.as_str(), "" | "TCP" | "UDP") {
                fe.4 = parsed.app_proto.clone();
            }
            if fe.5.is_empty() {
                if let Some(ref h) = parsed.tls_sni.as_ref().or(parsed.http_host.as_ref()).or(parsed.dns_query.as_ref()) {
                    fe.5 = (*h).clone();
                }
            }
        }

        let bucket = ts_s / 10;
        if let Some(ref dns) = parsed.dns_query {
            if !dns.is_empty()
                && seen_domains
                    .insert((target.session_id.clone(), dns.to_ascii_lowercase(), bucket), ())
                    .is_none()
            {
                batch.domains.push((ts_s, dns.clone(), "dns", "perkiraan"));
            }
        }
        if let Some(ref sni) = parsed.tls_sni {
            if !sni.is_empty()
                && seen_domains
                    .insert((target.session_id.clone(), sni.to_ascii_lowercase(), bucket), ())
                    .is_none()
            {
                batch.domains.push((ts_s, sni.clone(), "sni", "terlihat"));
            }
        }
        if let Some(ref host) = parsed.http_host {
            if !host.is_empty()
                && seen_domains
                    .insert((target.session_id.clone(), host.to_ascii_lowercase(), bucket), ())
                    .is_none()
            {
                batch.domains.push((ts_s, host.clone(), "http_host", "terlihat"));
            }
        }
        if target.source_kind == SourceKind::HotspotClient && batch.discovered_name.is_none() && ethertype == 0x0800 {
            if let Some(host) = parse_dhcp_hostname(ip_slice) {
                batch.discovered_name = Some(host);
            }
        }
        // Preserve full original frame (Ethernet II when available) so MAC, VLAN, and ARP survive in PCAPNG!
        if batch.packets.len() < MAX_PACKETS_PER_BATCH
            && batch.raw_bytes_acc + raw.len() <= MAX_BYTES_PER_BATCH
        {
            batch.raw_bytes_acc += raw.len();
            batch.packets.push((ts_us, orig_len.max(raw.len() as u32), raw.to_vec()));
        } else {
            batch.pkts_dropped = batch.pkts_dropped.saturating_add(1);
        }
    })?;
    Ok(batches)
}

fn pktmon_cmd(args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new(r"C:\Windows\System32\PktMon.exe");
    cmd.args(args).stdin(Stdio::null());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("PktMon gagal dijalankan: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        let msg = if stderr.trim().is_empty() { stdout.trim() } else { stderr.trim() };
        Err(msg.to_string())
    }
}

// PktMon is shared by the machine. Do not stop a trace at startup or
// inherit filters left by another diagnostic application.
fn filters_empty(output: &str) -> bool {
    let mut lines = output.lines().map(str::trim).filter(|line| !line.is_empty());
    let Some(mut line) = lines.next() else {
        return true;
    };
    if line.eq_ignore_ascii_case("Packet Filters:") {
        let Some(body) = lines.next() else {
            return false;
        };
        line = body;
    }
    lines.next().is_none()
        && matches!(
            line.trim_end_matches('.').to_ascii_lowercase().as_str(),
            "none" | "no filters configured" | "no packet filters specified" | "no active filters"
        )
}

fn require_idle()->Result<(),String>{
    let status=pktmon_cmd(&["status"]).unwrap_or_else(|s|s).to_ascii_lowercase();
    if !status.contains("not running") && !status.contains("stopped") && !status.contains("no active") {
        return Err("Packet Monitor sedang dipakai atau statusnya belum terverifikasi.".into());
    }
    if !filters_empty(&pktmon_cmd(&["filter","list"])?) {
        return Err("Filter Packet Monitor lain terdeteksi. Sorela tidak mengubahnya.".into());
    }
    Ok(())
}

fn clear_installed_filters() {
    // Reached only following an empty-set check and our own successful add.
    if let Ok(list)=pktmon_cmd(&["filter","list"])
        && list.to_ascii_lowercase().contains("sorela-g") {
        let _=pktmon_cmd(&["filter","remove"]);
    }
}

fn stop_owned_trace(hotspot:bool)->Result<(),String>{
    pktmon_cmd(&["stop"])?;
    if hotspot {clear_installed_filters();}
    Ok(())
}

fn allowed_guest(target:&CaptureTarget, peer:&windows_net::interfaces::ObservedPeer)->bool {
    target.source_kind==SourceKind::HotspotClient && peer.stable &&
        target.mac.is_some() && target.mac==parse_mac_bytes(&peer.mac) &&
        target.ip.as_ref().is_none_or(|ip|peer.ip.as_ref()==Some(ip))
}

fn verified_guest_link(
    guests: &[&CaptureTarget],
) -> Result<windows_net::interfaces::HotspotLink, String> {
    let link = windows_net::interfaces::hotspot_link_with_wlan(false)
        .ok_or("Adaptor hotspot belum dapat diverifikasi.")?;
    if guests.is_empty()
        || guests.len() > 16
        || guests.iter().any(|target| !link.peers.iter().any(|peer| allowed_guest(target, peer)))
    {
        return Err("Menunggu konfirmasi sambungan perangkat berizin.".into());
    }
    Ok(link)
}

pub struct CaptureHandle {
    targets: Arc<Mutex<Vec<CaptureTarget>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    pub status: Arc<Mutex<String>>,
    pub last_error: Arc<Mutex<String>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl CaptureHandle {
    pub fn spawn(
        data_dir: PathBuf,
        state: Arc<Mutex<(crate::sessions::SessionManager, NetworkStore)>>,
    ) -> Self {
        let targets = Arc::new(Mutex::new(Vec::<CaptureTarget>::new()));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let status = Arc::new(Mutex::new("idle".into()));
        let last_error = Arc::new(Mutex::new(String::new()));
        let discovered_names = Arc::new(Mutex::new(HashMap::new()));

        let t_c = Arc::clone(&targets);
        let s_c = Arc::clone(&stop);
        let st_c = Arc::clone(&status);
        let err_c = Arc::clone(&last_error);
        let nm_c = Arc::clone(&discovered_names);

        let thread = std::thread::Builder::new()
            .name("network-capture".into())
            .spawn(move || {
                capture_loop(data_dir, state, t_c, s_c, st_c, err_c, nm_c);
            })
            .ok();

        Self {
            targets,
            stop,
            status,
            last_error,
            thread,
        }
    }

    pub fn sync_targets(&self, list: Vec<CaptureTarget>) {
        if let Ok(mut g) = self.targets.lock() {
            *g = list;
        }
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

fn find_comp_id(comps: &[PktMonComp], mac: &str, desc_hint: &str) -> Option<u32> {
    if let Some(mb) = parse_mac_bytes(mac)
        && let Some(c) = comps.iter().find(|c| c.mac == Some(mb))
    {
        return Some(c.id);
    }
    let dl = desc_hint.to_ascii_lowercase();
    comps
        .iter()
        .find(|c| !dl.is_empty() && c.name.to_ascii_lowercase().contains(&dl))
        .map(|c| c.id)
}

fn start_pktmon_for_targets(
    etl_path: &Path,
    targets: &[CaptureTarget],
) -> Result<(Option<[u8; 6]>, bool), String> {
    require_idle()?;
    let comps_raw = pktmon_cmd(&["comp", "list"])?;
    let comps = parse_pktmon_components(&comps_raw);

    let hs_meta = windows_net::interfaces::hotspot_adapter_meta();
    let hs_on = hs_meta.is_some();
    let uplink_meta = windows_net::interfaces::primary_uplink_adapter();
    let laptop_mac = uplink_meta.as_ref().and_then(|u| parse_mac_bytes(&u.mac));

    let guest_targets: Vec<&CaptureTarget> = targets
        .iter()
        .filter(|t| t.source_kind == SourceKind::HotspotClient && t.mac.is_some())
        .collect();
    let want_laptop = !hs_on && targets.iter().any(|t| t.source_kind == SourceKind::Laptop);

    if !guest_targets.is_empty() {
        verified_guest_link(&guest_targets)?;
    }
    if want_laptop && windows_net::query_hotspot_status().state!=Some(crate::network::core::HotspotState::Off) {
        return Err("Perekaman laptop dijeda sampai hotspot terkonfirmasi mati.".into());
    }

    let mut comp_ids: Vec<String> = Vec::new();
    if !guest_targets.is_empty()
        && let Some(ref hs) = hs_meta
        && let Some(cid) = find_comp_id(&comps, &hs.mac, &hs.description)
    {
        comp_ids.push(cid.to_string());
    }
    if want_laptop
        && let Some(ref up) = uplink_meta
        && let Some(cid) = find_comp_id(&comps, &up.mac, &up.description)
    {
        let s = cid.to_string();
        if !comp_ids.contains(&s) {
            comp_ids.push(s);
        }
    }
    if comp_ids.is_empty() {
        return Err("Adaptor jaringan aktif untuk perekaman belum ditemukan.".into());
    }

    // Kernel-level filter when ONLY hotspot guest(s) are targeted so unauthorized devices are dropped in kernel.
    if !want_laptop && !guest_targets.is_empty() {
        for (idx, gt) in guest_targets.iter().take(16).enumerate() {
            if let Some(m) = gt.mac {
                let mac_s = format_mac(m).replace(':', "-");
                let fname = format!("sorela-g{idx}");
                if pktmon_cmd(&["filter", "add", &fname, "-m", &mac_s]).is_err() {
                    if idx>0 { clear_installed_filters(); }
                    return Err("Filter izin gagal diterapkan. Perekaman dibatalkan.".into());
                }
            }
        }
    }

    let etl_s = etl_path.to_string_lossy().to_string();
    let mut args = vec![
        "start",
        "--capture",
        "--pkt-size",
        "0",
        "--log-mode",
        "circular",
        "--file-size",
        ETL_SIZE_MB,
        "--file-name",
        &etl_s,
        "--comp",
    ];
    for id in &comp_ids {
        args.push(id.as_str());
    }
    if let Err(error)=pktmon_cmd(&args) {
        if !guest_targets.is_empty() {clear_installed_filters();}
        return Err(error);
    }
    Ok((laptop_mac, hs_on))
}

fn flush_etl_to_store(
    etl_path: &Path,
    pcap_path: &Path,
    targets: &[CaptureTarget],
    laptop_mac: Option<[u8; 6]>,
    hs_on: bool,
    state: &Arc<Mutex<(crate::sessions::SessionManager, NetworkStore)>>,
    discovered: &Arc<Mutex<HashMap<String, String>>>,
) -> Result<(), String> {
    if !etl_path.is_file() {
        return Ok(());
    }
    let _ = fs::remove_file(pcap_path);
    let etl_s = etl_path.to_string_lossy().to_string();
    let pcap_s = pcap_path.to_string_lossy().to_string();
    let conv = pktmon_cmd(&["etl2pcap", &etl_s, "--out", &pcap_s]);
    let _ = fs::remove_file(etl_path);
    conv?;
    if !pcap_path.is_file() {
        return Ok(());
    }
    let batches = attribute_frame_batch(pcap_path, targets, laptop_mac, hs_on)
        .map_err(|e| format!("Gagal membaca PCAPNG sementara: {e}"));
    let _ = fs::remove_file(pcap_path);
    let batches = batches?;
    store_batches(batches, state, discovered, "pktmon")
}

fn store_batches(
    batches: HashMap<String, AttributedBatch>,
    state: &Mutex<(crate::sessions::SessionManager, NetworkStore)>,
    discovered: &Mutex<HashMap<String, String>>,
    quality: &str,
) -> Result<(), String> {
    if batches.is_empty() {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp();
    let mut guard = state.lock().map_err(|_| "State layanan terkunci.".to_string())?;
    let (sm, store) = &mut *guard;
    for (sid, b) in batches {
        if !sm.active_sessions.get(&sid).is_some_and(|s|!s.read_revoked) {continue;}
        if let Some(ref host) = b.discovered_name {
            if let Ok(mut nm) = discovered.lock() {
                nm.insert(sid.clone(), host.clone());
            }
            if let Some(ses) = sm.active_sessions.get_mut(&sid) {
                ses.display_label = host.clone();
            }
            let _ = store.update_session_label(&sid, host);
        }
        let flow_views: Vec<FlowView> = b
            .flows
            .into_iter()
            .map(|((lip, lp, rip, rp, proto), (rx, tx, t0, t1, app_proto, domain_hint))| FlowView {
                flow_id: format!("fl-{sid}-{lip}-{lp}-{rip}-{rp}-{proto}-{t0}"),
                session_id: sid.clone(),
                source_label: String::new(),
                source_kind: String::new(),
                started_at: t0,
                ended_at: t1,
                local_ip: lip,
                local_port: lp,
                remote_ip: rip,
                remote_port: rp,
                proto,
                app_proto,
                domain_hint,
                app_name: None,
                rx_bytes: Some(rx),
                tx_bytes: Some(tx),
                quality: quality.into(),
            })
            .collect();
        let link_type = if b.link_type == 0 { LINKTYPE_RAW } else { b.link_type };
        if let Err(e) = store.record_captured_batch_with_link(
            &sid,
            now,
            b.rx_bytes,
            b.tx_bytes,
            b.pkts_dropped,
            &flow_views,
            &b.domains,
            &b.packets,
            link_type,
        ) {
            return Err(e.to_string());
        }
        if let Some(ses) = sm.active_sessions.get_mut(&sid) {
            ses.rx_bytes = Some(ses.rx_bytes.unwrap_or(0).saturating_add(b.rx_bytes));
            ses.tx_bytes = Some(ses.tx_bytes.unwrap_or(0).saturating_add(b.tx_bytes));
            ses.pkts_captured = ses.pkts_captured.saturating_add(b.packets.len() as u64);
            ses.pkts_dropped = ses.pkts_dropped.saturating_add(b.pkts_dropped);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn run_npcap_hotspot(
    api: &npcap::Npcap,
    desired: &[CaptureTarget],
    targets: &Mutex<Vec<CaptureTarget>>,
    stop: &std::sync::atomic::AtomicBool,
    state: &Mutex<(crate::sessions::SessionManager, NetworkStore)>,
    status: &Mutex<String>,
    last_error: &Mutex<String>,
    discovered: &Mutex<HashMap<String, String>>,
) -> Result<(), String> {
    let guests: Vec<_> = desired
        .iter()
        .filter(|target| target.source_kind == SourceKind::HotspotClient)
        .collect();
    let link = verified_guest_link(&guests)?;
    let macs: Vec<_> = guests.iter().filter_map(|target| target.mac).collect();
    let mut reader = api.open(&link.guid, &macs)?;
    let still_authorized = || {
        !stop.load(std::sync::atomic::Ordering::Acquire)
            && targets.lock().is_ok_and(|current| current.as_slice() == desired)
    };
    if let Ok(mut value) = status.lock() {
        *value = "active".into();
    }
    if let Ok(mut value) = last_error.lock() {
        value.clear();
    }
    while still_authorized() {
        let started = Instant::now();
        let batches = collect_batches(desired, None, true, |accept| {
            while started.elapsed() < FLUSH_INTERVAL && still_authorized() {
                // Bound each read burst so a busy link cannot defer revocation.
                for _ in 0..128 {
                    let Some((time, length, bytes)) =
                        reader.next_packet().map_err(std::io::Error::other)?
                    else {
                        std::thread::sleep(Duration::from_millis(20));
                        break;
                    };
                    accept(time, length, LINKTYPE_ETHERNET, bytes);
                }
            }
            Ok(())
        })
        .map_err(|error| error.to_string())?;
        if !still_authorized() {
            break;
        }
        let current = verified_guest_link(&guests)?;
        if current.guid != link.guid || current.counters.luid != link.counters.luid {
            return Err("Adaptor hotspot berubah. Menunggu konfirmasi sambungan perangkat.".into());
        }
        store_batches(batches, state, discovered, "npcap")?;
    }
    Ok(())
}

fn capture_loop(
    data_dir: PathBuf,
    state: Arc<Mutex<(crate::sessions::SessionManager, NetworkStore)>>,
    targets: Arc<Mutex<Vec<CaptureTarget>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    status: Arc<Mutex<String>>,
    last_error: Arc<Mutex<String>>,
    discovered: Arc<Mutex<HashMap<String, String>>>,
) {
    let cap_dir = data_dir.join("tmp-capture");
    let _ = fs::create_dir_all(&cap_dir);
    let active_etl = cap_dir.join("active.etl");
    let flush_etl = cap_dir.join("flush.etl");
    let flush_pcap = cap_dir.join("flush.pcapng");
    let _ = fs::remove_file(&active_etl);
    let _ = fs::remove_file(&flush_etl);
    let _ = fs::remove_file(&flush_pcap);

    let mut running_targets: Vec<CaptureTarget> = Vec::new();
    let mut running_ctx: Option<(Option<[u8; 6]>, bool)> = None;
    let mut last_flush = Instant::now();

    #[cfg(windows)]
    let npcap = npcap::Npcap::load();

    while !stop.load(std::sync::atomic::Ordering::Acquire) {
        let desired = targets.lock().map(|g| g.clone()).unwrap_or_default();
        #[cfg(windows)]
        let use_npcap = npcap.is_some()
            && desired.iter().any(|target| target.source_kind == SourceKind::HotspotClient);
        #[cfg(not(windows))]
        let use_npcap = false;
        #[cfg(windows)]
        if use_npcap && running_ctx.is_none() && let Some(api) = npcap.as_ref() {
            running_targets.clone_from(&desired);
            if let Err(error) = run_npcap_hotspot(
                api, &desired, &targets, &stop, &state, &status, &last_error, &discovered,
            ) {
                if let Ok(mut value) = status.lock() {
                    *value = "error".into();
                }
                if let Ok(mut value) = last_error.lock() {
                    *value = error;
                }
                std::thread::sleep(Duration::from_millis(1200));
            }
            continue;
        }
        let hs_on = windows_net::interfaces::hotspot_adapter_meta().is_some();
        let need_pktmon = !use_npcap
            && desired.iter().any(|t| {
                (t.source_kind == SourceKind::HotspotClient && t.mac.is_some())
                    || (t.source_kind == SourceKind::Laptop && !hs_on)
            });

        let state_changed = desired != running_targets
            || running_ctx.is_some_and(|(_, prev_hs)| prev_hs != hs_on);

        if state_changed || (running_ctx.is_some() && last_flush.elapsed() >= FLUSH_INTERVAL) {
            if running_ctx.is_some() {
                let (lm, prev_hs) = running_ctx.take().unwrap();
                if let Err(e)=stop_owned_trace(prev_hs) {
                    running_ctx=Some((lm,prev_hs));
                    if let Ok(mut st)=status.lock(){*st="error".into();}
                    if let Ok(mut er)=last_error.lock(){*er=e;}
                    std::thread::sleep(Duration::from_millis(350));
                    continue;
                }
                let _ = fs::rename(&active_etl, &flush_etl);
                let prev_targets = std::mem::take(&mut running_targets);
                if need_pktmon {
                    match start_pktmon_for_targets(&active_etl, &desired) {
                        Ok(ctx) => {
                            running_targets = desired.clone();
                            running_ctx = Some(ctx);
                            last_flush = Instant::now();
                            if let Ok(mut st) = status.lock() {
                                *st = "active".into();
                            }
                            if let Ok(mut er) = last_error.lock() {
                                er.clear();
                            }
                        }
                        Err(e) => {
                            if let Ok(mut st) = status.lock() {
                                *st = "error".into();
                            }
                            if let Ok(mut er) = last_error.lock() {
                                *er = e;
                            }
                        }
                    }
                } else {
                    if let Ok(mut st) = status.lock() {
                        *st = if desired.is_empty() { "idle" } else { "laptop_paused_hs" }.into();
                    }
                }
                if let Err(e) = flush_etl_to_store(
                    &flush_etl,
                    &flush_pcap,
                    &prev_targets,
                    lm,
                    prev_hs,
                    &state,
                    &discovered,
                ) && let Ok(mut er) = last_error.lock()
                {
                    *er = e;
                }
            } else if need_pktmon {
                match start_pktmon_for_targets(&active_etl, &desired) {
                    Ok(ctx) => {
                        running_targets = desired;
                        running_ctx = Some(ctx);
                        last_flush = Instant::now();
                        if let Ok(mut st) = status.lock() {
                            *st = "active".into();
                        }
                        if let Ok(mut er) = last_error.lock() {
                            er.clear();
                        }
                    }
                    Err(e) => {
                        if let Ok(mut st) = status.lock() {
                            *st = "error".into();
                        }
                        if let Ok(mut er) = last_error.lock() {
                            *er = e;
                        }
                        std::thread::sleep(Duration::from_millis(1200));
                    }
                }
            } else if let Ok(mut st) = status.lock() {
                *st = if desired.is_empty() { "idle" } else { "laptop_paused_hs" }.into();
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    if let Some((lm, prev_hs)) = running_ctx.take() {
        let _=stop_owned_trace(prev_hs);
        let _ = fs::rename(&active_etl, &flush_etl);
        let _ = flush_etl_to_store(
            &flush_etl,
            &flush_pcap,
            &running_targets,
            lm,
            prev_hs,
            &state,
            &discovered,
        );
    }
    let _ = fs::remove_file(&active_etl);
    let _ = fs::remove_file(&flush_etl);
    let _ = fs::remove_file(&flush_pcap);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::pcapng::{build_synthetic_ipv4_udp, write_epb, write_idb, write_shb};
    use std::{fs::File, net::Ipv4Addr};

    #[test]
    fn reads_the_windows_packet_filter_list_with_an_empty_header() {
        assert!(filters_empty("Packet Filters:\r\n    None\r\n"));
        assert!(filters_empty("No packet filters specified.\r\n"));
        assert!(!filters_empty("Packet Filters:\r\n"));
        assert!(!filters_empty("Packet Filters:\r\n    Diagnostic\r\n"));
        assert!(!filters_empty("Packet Filters:\r\n    None\r\n    Diagnostic\r\n"));
    }

    #[test]
    fn unknown_filters_and_stale_or_reassigned_clients_fail_closed() {
        assert!(filters_empty("No filters configured."));
        assert!(!filters_empty("Existing monitor"));
        let mut peer=windows_net::interfaces::ObservedPeer{mac:"02:00:00:00:00:01".into(),ip:Some("192.0.2.1".into()),stable:false,connected_since:None};
        let t=CaptureTarget{source_kind:SourceKind::HotspotClient,session_id:"test".into(),mac:Some([2,0,0,0,0,1]),ip:peer.ip.clone(),label:"client".into()};
        assert!(!allowed_guest(&t,&peer));
        peer.stable=true;
        assert!(allowed_guest(&t,&peer));
        peer.ip=Some("192.0.2.9".into());
        assert!(!allowed_guest(&t,&peer));
    }

    fn eth_frame(src_mac: [u8; 6], dst_mac: [u8; 6], ip: &[u8]) -> Vec<u8> {
        let mut f = Vec::with_capacity(14 + ip.len());
        f.extend_from_slice(&dst_mac);
        f.extend_from_slice(&src_mac);
        f.extend_from_slice(&0x0800u16.to_be_bytes());
        f.extend_from_slice(ip);
        f
    }

    #[test]
    fn parses_pktmon_comp_list_and_isolates_authorized_guest_only() {
        let sample = "\
Id: 12\n\
  MAC Address: 8E-B8-7E-8F-43-E6\n\
  Name: Microsoft Wi-Fi Direct Virtual Adapter #2\n\
Id: 5\n\
  MAC Address: 8C-B8-7E-8F-43-E6\n\
  Name: Intel(R) Wi-Fi 6 AX201 160MHz\n";
        let comps = parse_pktmon_components(sample);
        assert_eq!(comps.len(), 2);
        assert_eq!(find_comp_id(&comps, "8E:B8:7E:8F:43:E6", ""), Some(12));

        let dir = std::env::temp_dir().join(format!("sorela-cap-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("mix.pcapng");
        let mut f = File::create(&p).unwrap();
        write_shb(&mut f).unwrap();
        write_idb(&mut f, LINKTYPE_ETHERNET, 65535).unwrap();

        let mac_ap = [0x8E, 0xB8, 0x7E, 0x8F, 0x43, 0xE6];
        let mac_a = [0xBE, 0x5B, 0x15, 0xCB, 0x87, 0xC6];
        let mac_b = [0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x0B];

        // DNS query from HP A (authorized) -> upload
        let mut dns = vec![0x12, 0x34, 0x01, 0x00, 0x00, 0x01, 0, 0, 0, 0, 0, 0];
        dns.extend_from_slice(&[7]);
        dns.extend_from_slice(b"example");
        dns.extend_from_slice(&[3]);
        dns.extend_from_slice(b"com");
        dns.push(0);
        dns.extend_from_slice(&[0, 1, 0, 1]);
        let ip_a_up = build_synthetic_ipv4_udp(
            Ipv4Addr::new(192, 168, 137, 50),
            Ipv4Addr::new(1, 1, 1, 1),
            51234,
            53,
            &dns,
        );
        let fr_a_up = eth_frame(mac_a, mac_ap, &ip_a_up);
        write_epb(&mut f, 1_798_683_000_000_000, &fr_a_up, fr_a_up.len() as u32).unwrap();

        // Download to HP A (authorized)
        let ip_a_dn = build_synthetic_ipv4_udp(
            Ipv4Addr::new(203, 0, 113, 20),
            Ipv4Addr::new(192, 168, 137, 50),
            443,
            51235,
            &[1u8; 100],
        );
        let fr_a_dn = eth_frame(mac_ap, mac_a, &ip_a_dn);
        write_epb(&mut f, 1_798_683_001_000_000, &fr_a_dn, fr_a_dn.len() as u32).unwrap();

        // Unauthorized HP B packet -> MUST be dropped!
        let ip_b = build_synthetic_ipv4_udp(
            Ipv4Addr::new(192, 168, 137, 99),
            Ipv4Addr::new(8, 8, 8, 8),
            50000,
            53,
            &dns,
        );
        let fr_b = eth_frame(mac_b, mac_ap, &ip_b);
        write_epb(&mut f, 1_798_683_002_000_000, &fr_b, fr_b.len() as u32).unwrap();
        drop(f);

        let targets = vec![CaptureTarget {
            session_id: "S-A".into(),
            source_kind: SourceKind::HotspotClient,
            mac: Some(mac_a),
            ip: Some("192.168.137.50".into()),
            label: "HP A".into(),
        }];
        let out = attribute_frame_batch(&p, &targets, None, true).unwrap();
        assert_eq!(out.len(), 1);
        let a = &out["S-A"];
        assert_eq!(a.tx_bytes, ip_a_up.len() as u64);
        assert_eq!(a.rx_bytes, ip_a_dn.len() as u64);
        assert_eq!(a.packets.len(), 2);
        assert_eq!(a.domains.len(), 1);
        assert_eq!(a.domains[0].1, "example.com");
        let _ = fs::remove_dir_all(&dir);
    }
}
