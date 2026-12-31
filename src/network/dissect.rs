//! Pure-Rust passive packet dissector (L2-L7) producing Wireshark-style
//! layered trees, concise Info summaries, and canonical protocol labels.
//! Read-only: zero decryption, zero certificates, zero MITM.

use crate::network::core::{PacketField, PacketLayer};
use crate::network::pcapng::{LINKTYPE_ETHERNET, format_mac};
use std::net::{Ipv4Addr, Ipv6Addr};

#[allow(dead_code)]
pub const KNOWN_APP_PROTOS: &[&str] = &[
    "HTTP",
    "HTTPS",
    "TLS",
    "QUIC",
    "DNS",
    "mDNS",
    "DHCP",
    "ARP",
    "ICMP",
    "ICMPv6",
    "SSDP",
    "NTP",
    "SSH",
    "FTP",
    "SMTP",
    "IMAP",
    "POP3",
    "WebSocket",
    "SMB",
    "RDP",
    "STUN",
    "TCP",
    "UDP",
];

#[derive(Clone, Debug, Default)]
pub struct DissectResult {
    pub src_mac: String,
    pub dst_mac: String,
    pub src_ip: String,
    pub src_port: u16,
    pub dst_ip: String,
    pub dst_port: u16,
    /// Transport/network protocol (`TCP`, `UDP`, `ICMP`, `ICMPv6`, `ARP`, `ETH-*`, `RAW`).
    pub proto: String,
    /// Application-layer classification (`HTTPS`, `HTTP`, `TLS`, `QUIC`, `DNS`, `mDNS`, `DHCP`, etc.).
    pub app_proto: String,
    /// Single-line Wireshark-style summary for table `Info` column.
    pub info: String,
    pub truncated: bool,
    pub encrypted: bool,
    pub tcp_flags: u8,
    pub dns_query: Option<String>,
    pub tls_sni: Option<String>,
    pub http_host: Option<String>,
    pub dhcp_hostname: Option<String>,
    pub host_hint: Option<String>,
    pub notes: Vec<String>,
    pub layers: Vec<PacketLayer>,
}

fn clamp_range(off: usize, len: usize, total: usize) -> (u32, u32) {
    let s = off.min(total);
    let e = s.saturating_add(len).min(total);
    (s as u32, (e - s) as u32)
}

fn field(name: impl Into<String>, value: impl Into<String>, off: usize, len: usize, total: usize) -> PacketField {
    let (byte_offset, byte_len) = clamp_range(off, len, total);
    PacketField {
        name: name.into(),
        value: value.into(),
        byte_offset,
        byte_len,
    }
}

/// Format bytes as Wireshark-style `OFFSET  HEX HEX ...  ASCII` (up to `max_bytes`).
pub fn format_hex_ascii(bytes: &[u8], max_bytes: usize) -> (String, bool) {
    let truncated = bytes.len() > max_bytes;
    let slice = &bytes[..bytes.len().min(max_bytes)];
    let mut out = String::with_capacity(slice.len().saturating_mul(5));
    for (row_idx, chunk) in slice.chunks(16).enumerate() {
        let offset = row_idx * 16;
        out.push_str(&format!("{offset:04X}  "));
        for i in 0..16 {
            if let Some(b) = chunk.get(i) {
                out.push_str(&format!("{b:02X} "));
            } else {
                out.push_str("   ");
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        for &b in chunk {
            let c = if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            };
            out.push(c);
        }
        out.push('\n');
    }
    if truncated {
        out.push_str(&format!(
            "… ({} byte lainnya disembunyikan; buka Detail Penuh untuk membaca lebih lanjut)",
            bytes.len() - max_bytes
        ));
    }
    (out.trim_end().to_string(), truncated)
}

/// Fast port-based heuristic used only to backfill historical rows captured before L7 indexing.
pub fn infer_app_proto_from_ports(l4_proto: &str, src_port: u16, dst_port: u16) -> &'static str {
    let p_match = |port: u16| src_port == port || dst_port == port;
    match l4_proto.to_ascii_uppercase().as_str() {
        "ARP" => "ARP",
        "ICMP" => "ICMP",
        "ICMPV6" => "ICMPv6",
        "TCP" => {
            if p_match(443) {
                "HTTPS"
            } else if p_match(80) || p_match(8080) {
                "HTTP"
            } else if p_match(853) || p_match(465) || p_match(993) || p_match(995) {
                "TLS"
            } else if p_match(53) {
                "DNS"
            } else if p_match(22) {
                "SSH"
            } else if p_match(21) || p_match(20) {
                "FTP"
            } else if p_match(25) || p_match(587) {
                "SMTP"
            } else if p_match(143) {
                "IMAP"
            } else if p_match(110) {
                "POP3"
            } else if p_match(445) {
                "SMB"
            } else if p_match(3389) {
                "RDP"
            } else {
                "TCP"
            }
        }
        "UDP" => {
            if p_match(443) {
                "QUIC"
            } else if p_match(53) {
                "DNS"
            } else if p_match(5353) {
                "mDNS"
            } else if p_match(67) || p_match(68) {
                "DHCP"
            } else if p_match(1900) {
                "SSDP"
            } else if p_match(123) {
                "NTP"
            } else if p_match(3478) || p_match(19302) {
                "STUN"
            } else {
                "UDP"
            }
        }
        _ => "Lainnya",
    }
}

pub fn tcp_flags_label(flags: u8) -> String {
    let mut parts = Vec::new();
    for (mask, name) in [
        (0x02, "SYN"),
        (0x10, "ACK"),
        (0x08, "PSH"),
        (0x01, "FIN"),
        (0x04, "RST"),
        (0x20, "URG"),
        (0x40, "ECE"),
        (0x80, "CWR"),
    ] {
        if flags & mask != 0 {
            parts.push(name);
        }
    }
    if parts.is_empty() {
        "NONE".into()
    } else {
        parts.join(", ")
    }
}

/// Dissect a raw frame (Ethernet II or Raw IP) into structured layers, summary, and L7 hints.
pub fn dissect_packet(
    raw: &[u8],
    orig_len: u32,
    link_type: u16,
    pkt_no: u64,
    time_label: &str,
    source_label: &str,
    build_layers: bool,
) -> DissectResult {
    let total = raw.len();
    let truncated = (total as u32) < orig_len;
    let mut res = DissectResult {
        proto: "RAW".into(),
        app_proto: "Lainnya".into(),
        truncated,
        ..Default::default()
    };

    if build_layers {
        let mut f_fields = vec![
            field("Nomor paket", pkt_no.to_string(), 0, total, total),
            field(
                "Waktu tangkap",
                if time_label.is_empty() { "-" } else { time_label },
                0,
                0,
                total,
            ),
            field(
                "Panjang asli (wire)",
                format!("{orig_len} byte"),
                0,
                total,
                total,
            ),
            field(
                "Panjang tersimpan",
                format!(
                    "{total} byte{}",
                    if truncated { " (terpotong)" } else { " (utuh)" }
                ),
                0,
                total,
                total,
            ),
            field(
                "Tipe link",
                if link_type == LINKTYPE_ETHERNET {
                    "Ethernet II (DLT 1)"
                } else {
                    "Raw IP (DLT 101)"
                },
                0,
                total,
                total,
            ),
        ];
        if !source_label.is_empty() {
            f_fields.push(field("Sumber perangkat", source_label, 0, 0, total));
        }
        res.layers.push(PacketLayer {
            id: "frame".into(),
            title: format!("Frame {pkt_no}"),
            summary: format!(
                "{total}/{orig_len} byte{}",
                if truncated { " · terpotong" } else { "" }
            ),
            byte_offset: 0,
            byte_len: total as u32,
            fields: f_fields,
        });
    }

    let (l3_off, ethertype) = if link_type == LINKTYPE_ETHERNET {
        if total < 14 {
            res.info = "Frame Ethernet terlalu pendek".into();
            res.notes.push("Frame Ethernet kurang dari 14 byte.".into());
            return res;
        }
        let mut dst = [0u8; 6];
        let mut src = [0u8; 6];
        dst.copy_from_slice(&raw[0..6]);
        src.copy_from_slice(&raw[6..12]);
        res.dst_mac = format_mac(dst);
        res.src_mac = format_mac(src);
        let mut et = u16::from_be_bytes([raw[12], raw[13]]);
        let mut off = 14usize;
        let mut vlan_tci: Option<u16> = None;
        if et == 0x8100 && total >= 18 {
            vlan_tci = Some(u16::from_be_bytes([raw[14], raw[15]]));
            et = u16::from_be_bytes([raw[16], raw[17]]);
            off = 18;
        }
        if build_layers {
            let et_name = match et {
                0x0800 => "IPv4 (0x0800)",
                0x86DD => "IPv6 (0x86DD)",
                0x0806 => "ARP (0x0806)",
                _ => "EtherType lain",
            };
            let mut e_fields = vec![
                field("MAC Tujuan", res.dst_mac.clone(), 0, 6, total),
                field("MAC Sumber", res.src_mac.clone(), 6, 6, total),
            ];
            if let Some(tci) = vlan_tci {
                let vid = tci & 0x0FFF;
                let pcp = (tci >> 13) & 0x07;
                e_fields.push(field(
                    "802.1Q VLAN",
                    format!("ID={vid} PCP={pcp}"),
                    12,
                    4,
                    total,
                ));
            }
            e_fields.push(field(
                "EtherType",
                format!("{et_name} [0x{et:04X}]"),
                off - 2,
                2,
                total,
            ));
            res.layers.push(PacketLayer {
                id: "eth".into(),
                title: "Ethernet II".into(),
                summary: format!("{} → {}", res.src_mac, res.dst_mac),
                byte_offset: 0,
                byte_len: off as u32,
                fields: e_fields,
            });
        }
        (off, et)
    } else if !raw.is_empty() {
        let ver = raw[0] >> 4;
        (0, if ver == 6 { 0x86DD } else { 0x0800 })
    } else {
        return res;
    };

    if ethertype == 0x0806 {
        dissect_arp(raw, l3_off, total, build_layers, &mut res);
        return res;
    }
    if ethertype != 0x0800 && ethertype != 0x86DD {
        res.proto = format!("ETH-0x{ethertype:04X}");
        res.app_proto = "Lainnya".into();
        res.info = format!("Frame EtherType 0x{ethertype:04X}");
        return res;
    }

    let ip_slice = &raw[l3_off..];
    if ip_slice.is_empty() {
        return res;
    }
    let ver = ip_slice[0] >> 4;
    let (ip_proto, l4_off) = if ver == 4 && ip_slice.len() >= 20 {
        let ihl = ((ip_slice[0] & 0x0F) as usize) * 4;
        if ihl < 20 || ip_slice.len() < ihl {
            res.notes.push("Header IPv4 tidak lengkap.".into());
            return res;
        }
        let dscp = ip_slice[1] >> 2;
        let ecn = ip_slice[1] & 0x03;
        let total_len = u16::from_be_bytes([ip_slice[2], ip_slice[3]]);
        let ident = u16::from_be_bytes([ip_slice[4], ip_slice[5]]);
        let flags_frag = u16::from_be_bytes([ip_slice[6], ip_slice[7]]);
        let df = (flags_frag & 0x4000) != 0;
        let mf = (flags_frag & 0x2000) != 0;
        let frag_off = (flags_frag & 0x1FFF) * 8;
        let ttl = ip_slice[8];
        let proto_n = ip_slice[9];
        let csum = u16::from_be_bytes([ip_slice[10], ip_slice[11]]);
        res.src_ip =
            Ipv4Addr::new(ip_slice[12], ip_slice[13], ip_slice[14], ip_slice[15]).to_string();
        res.dst_ip =
            Ipv4Addr::new(ip_slice[16], ip_slice[17], ip_slice[18], ip_slice[19]).to_string();
        if build_layers {
            let mut flags_s = Vec::new();
            if df {
                flags_s.push("DF");
            }
            if mf {
                flags_s.push("MF");
            }
            let fl_label = if flags_s.is_empty() {
                "Tidak ada".into()
            } else {
                flags_s.join(", ")
            };
            let fields = vec![
                field("Version / IHL", format!("4 / {ihl} byte"), l3_off, 1, total),
                field("DSCP / ECN", format!("{dscp} / {ecn}"), l3_off + 1, 1, total),
                field("Total Length", format!("{total_len} byte"), l3_off + 2, 2, total),
                field("Identification", format!("0x{ident:04X} ({ident})"), l3_off + 4, 2, total),
                field(
                    "Flags / Offset",
                    format!("{fl_label} · offset {frag_off}"),
                    l3_off + 6,
                    2,
                    total,
                ),
                field("TTL", format!("{ttl}"), l3_off + 8, 1, total),
                field(
                    "Protocol",
                    format!("{} ({proto_n})", ip_proto_name(proto_n)),
                    l3_off + 9,
                    1,
                    total,
                ),
                field("Header Checksum", format!("0x{csum:04X}"), l3_off + 10, 2, total),
                field("Alamat Sumber", res.src_ip.clone(), l3_off + 12, 4, total),
                field("Alamat Tujuan", res.dst_ip.clone(), l3_off + 16, 4, total),
            ];
            let (bo, bl) = clamp_range(l3_off, ihl, total);
            res.layers.push(PacketLayer {
                id: "ip".into(),
                title: "Internet Protocol Version 4".into(),
                summary: format!("{} → {} · TTL={ttl}", res.src_ip, res.dst_ip),
                byte_offset: bo,
                byte_len: bl,
                fields,
            });
        }
        (proto_n, l3_off + ihl)
    } else if ver == 6 && ip_slice.len() >= 40 {
        let tc = ((ip_slice[0] & 0x0F) << 4) | (ip_slice[1] >> 4);
        let flow_lbl = ((ip_slice[1] as u32 & 0x0F) << 16)
            | ((ip_slice[2] as u32) << 8)
            | ip_slice[3] as u32;
        let payload_len = u16::from_be_bytes([ip_slice[4], ip_slice[5]]);
        let next_hdr = ip_slice[6];
        let hop_limit = ip_slice[7];
        let mut s = [0u8; 16];
        let mut d = [0u8; 16];
        s.copy_from_slice(&ip_slice[8..24]);
        d.copy_from_slice(&ip_slice[24..40]);
        res.src_ip = Ipv6Addr::from(s).to_string();
        res.dst_ip = Ipv6Addr::from(d).to_string();
        if build_layers {
            let fields = vec![
                field("Version", "6", l3_off, 1, total),
                field("Traffic Class", format!("0x{tc:02X}"), l3_off, 2, total),
                field("Flow Label", format!("0x{flow_lbl:05X}"), l3_off + 1, 3, total),
                field("Payload Length", format!("{payload_len} byte"), l3_off + 4, 2, total),
                field(
                    "Next Header",
                    format!("{} ({next_hdr})", ip_proto_name(next_hdr)),
                    l3_off + 6,
                    1,
                    total,
                ),
                field("Hop Limit", format!("{hop_limit}"), l3_off + 7, 1, total),
                field("Alamat Sumber", res.src_ip.clone(), l3_off + 8, 16, total),
                field("Alamat Tujuan", res.dst_ip.clone(), l3_off + 24, 16, total),
            ];
            let (bo, bl) = clamp_range(l3_off, 40, total);
            res.layers.push(PacketLayer {
                id: "ip".into(),
                title: "Internet Protocol Version 6".into(),
                summary: format!("{} → {} · Hop={hop_limit}", res.src_ip, res.dst_ip),
                byte_offset: bo,
                byte_len: bl,
                fields,
            });
        }
        (next_hdr, l3_off + 40)
    } else {
        res.notes
            .push("Header IP tidak lengkap atau tidak didukung.".into());
        res.info = "Header IP tidak lengkap".into();
        return res;
    };

    let transport = &raw[l4_off..];
    match ip_proto {
        6 => dissect_tcp(raw, l4_off, transport, total, build_layers, &mut res),
        17 => dissect_udp(raw, l4_off, transport, total, build_layers, &mut res),
        1 => dissect_icmp(raw, l4_off, transport, total, false, build_layers, &mut res),
        58 => dissect_icmp(raw, l4_off, transport, total, true, build_layers, &mut res),
        other => {
            res.proto = format!("IP-{other}");
            res.app_proto = "Lainnya".into();
            res.info = format!("IPv{ver} proto={other} ({} byte)", transport.len());
        }
    }

    if res.host_hint.is_none() {
        res.host_hint = res
            .tls_sni
            .clone()
            .or_else(|| res.http_host.clone())
            .or_else(|| res.dns_query.clone())
            .or_else(|| res.dhcp_hostname.clone());
    }
    if res.truncated {
        res.notes.push(format!(
            "Terpotong: panjang asli {orig_len} B, tersimpan {total} B."
        ));
    }
    res
}

fn ip_proto_name(n: u8) -> &'static str {
    match n {
        1 => "ICMP",
        6 => "TCP",
        17 => "UDP",
        58 => "ICMPv6",
        _ => "Lainnya",
    }
}

fn dissect_arp(raw: &[u8], off: usize, total: usize, build_layers: bool, res: &mut DissectResult) {
    res.proto = "ARP".into();
    res.app_proto = "ARP".into();
    let p = &raw[off..];
    if p.len() < 28 {
        res.info = "ARP (header tidak lengkap)".into();
        res.notes.push("Frame ARP tidak lengkap.".into());
        return;
    }
    let htype = u16::from_be_bytes([p[0], p[1]]);
    let ptype = u16::from_be_bytes([p[2], p[3]]);
    let opcode = u16::from_be_bytes([p[6], p[7]]);
    let mut sha = [0u8; 6];
    let mut tha = [0u8; 6];
    sha.copy_from_slice(&p[8..14]);
    tha.copy_from_slice(&p[18..24]);
    let spa = Ipv4Addr::new(p[14], p[15], p[16], p[17]).to_string();
    let tpa = Ipv4Addr::new(p[24], p[25], p[26], p[27]).to_string();
    let sha_s = format_mac(sha);
    let tha_s = format_mac(tha);
    res.src_ip = spa.clone();
    res.dst_ip = tpa.clone();
    let op_lbl = match opcode {
        1 => "Request",
        2 => "Reply",
        _ => "Operasi lain",
    };
    res.info = if opcode == 1 {
        format!("Siapa pemilik {tpa}? Beritahu {spa}")
    } else if opcode == 2 {
        format!("{spa} ada di {sha_s}")
    } else {
        format!("ARP opcode={opcode} {spa} → {tpa}")
    };
    res.notes.push("Resolusi alamat lokal (ARP).".into());
    if build_layers {
        let (bo, bl) = clamp_range(off, 28, total);
        res.layers.push(PacketLayer {
            id: "arp".into(),
            title: "Address Resolution Protocol (ARP)".into(),
            summary: format!("{op_lbl}: {spa} → {tpa}"),
            byte_offset: bo,
            byte_len: bl,
            fields: vec![
                field("Hardware Type", format!("{htype}"), off, 2, total),
                field("Protocol Type", format!("0x{ptype:04X}"), off + 2, 2, total),
                field("Opcode", format!("{op_lbl} ({opcode})"), off + 6, 2, total),
                field("Sender MAC", sha_s, off + 8, 6, total),
                field("Sender IP", spa, off + 14, 4, total),
                field("Target MAC", tha_s, off + 18, 6, total),
                field("Target IP", tpa, off + 24, 4, total),
            ],
        });
    }
}

fn dissect_tcp(
    raw: &[u8],
    l4_off: usize,
    t: &[u8],
    total: usize,
    build_layers: bool,
    res: &mut DissectResult,
) {
    res.proto = "TCP".into();
    res.app_proto = "TCP".into();
    if t.len() < 20 {
        res.info = "TCP (header tidak lengkap)".into();
        return;
    }
    res.src_port = u16::from_be_bytes([t[0], t[1]]);
    res.dst_port = u16::from_be_bytes([t[2], t[3]]);
    let seq = u32::from_be_bytes([t[4], t[5], t[6], t[7]]);
    let ack = u32::from_be_bytes([t[8], t[9], t[10], t[11]]);
    let data_off = ((t[12] >> 4) as usize) * 4;
    let flags = t[13];
    res.tcp_flags = flags;
    let win = u16::from_be_bytes([t[14], t[15]]);
    let csum = u16::from_be_bytes([t[16], t[17]]);
    let urg = u16::from_be_bytes([t[18], t[19]]);
    let hdr_len = data_off.clamp(20, t.len());
    let payload_off = l4_off + hdr_len;
    let payload = &raw[payload_off..];
    let fl_str = tcp_flags_label(flags);

    if build_layers {
        let mut fields = vec![
            field("Port Sumber", res.src_port.to_string(), l4_off, 2, total),
            field("Port Tujuan", res.dst_port.to_string(), l4_off + 2, 2, total),
            field("Sequence Number", seq.to_string(), l4_off + 4, 4, total),
            field("Acknowledgment Number", ack.to_string(), l4_off + 8, 4, total),
            field("Header Length", format!("{hdr_len} byte"), l4_off + 12, 1, total),
            field("Flags", format!("0x{flags:02X} [{fl_str}]"), l4_off + 13, 1, total),
            field("Window Size", win.to_string(), l4_off + 14, 2, total),
            field("Checksum", format!("0x{csum:04X}"), l4_off + 16, 2, total),
            field("Urgent Pointer", urg.to_string(), l4_off + 18, 2, total),
        ];
        if hdr_len > 20 {
            let opt_s = parse_tcp_options(&t[20..hdr_len]);
            if !opt_s.is_empty() {
                fields.push(field("Opsi TCP", opt_s, l4_off + 20, hdr_len - 20, total));
            }
        }
        fields.push(field(
            "Panjang Payload",
            format!("{} byte", payload.len()),
            payload_off,
            payload.len(),
            total,
        ));
        let (bo, bl) = clamp_range(l4_off, hdr_len, total);
        res.layers.push(PacketLayer {
            id: "tcp".into(),
            title: "Transmission Control Protocol (TCP)".into(),
            summary: format!(
                "{} → {} [{fl_str}] Seq={seq} Ack={ack} Win={win}",
                res.src_port, res.dst_port
            ),
            byte_offset: bo,
            byte_len: bl,
            fields,
        });
    }

    let port_hit = |p: u16| res.src_port == p || res.dst_port == p;
    let is_https_port = port_hit(443);

    // Payload-signature classification first (honest passive inspection)
    if let Some((tls_info, tls_layer, sni, alpn)) =
        dissect_tls(payload, payload_off, total, is_https_port, build_layers)
    {
        res.encrypted = true;
        res.app_proto = if is_https_port {
            "HTTPS".into()
        } else {
            "TLS".into()
        };
        res.tls_sni = sni.clone();
        res.info = if let Some(s) = sni {
            if let Some(a) = alpn {
                format!("{tls_info} (SNI={s}, ALPN={a})")
            } else {
                format!("{tls_info} (SNI={s})")
            }
        } else {
            tls_info
        };
        res.notes
            .push("Lalu lintas TLS terenkripsi; isi aplikasi tidak dapat dibaca.".into());
        if let Some(l) = tls_layer {
            res.layers.push(l);
        }
        return;
    }

    if let Some((http_info, http_layer, host, is_ws)) =
        dissect_http(payload, payload_off, total, build_layers)
    {
        res.app_proto = if is_ws { "WebSocket".into() } else { "HTTP".into() };
        res.http_host = host;
        res.info = http_info;
        res.notes.push(
            "HTTP polos (tidak terenkripsi). Nilai Cookie/Authorization disembunyikan di pohon ini (byte mentah tetap di HEX lokal dan tidak dikirim ke AI)."
                .into(),
        );
        if let Some(l) = http_layer {
            res.layers.push(l);
        }
        return;
    }

    if payload.starts_with(b"SSH-") {
        let banner = payload
            .split(|&b| b == b'\r' || b == b'\n')
            .next()
            .and_then(|s| std::str::from_utf8(s).ok())
            .unwrap_or("SSH");
        res.app_proto = "SSH".into();
        res.encrypted = true;
        res.info = format!("Banner: {banner}");
        if build_layers {
            let (bo, bl) = clamp_range(payload_off, payload.len(), total);
            res.layers.push(PacketLayer {
                id: "ssh".into(),
                title: "Secure Shell (SSH)".into(),
                summary: banner.to_string(),
                byte_offset: bo,
                byte_len: bl,
                fields: vec![field("Banner", banner, payload_off, banner.len(), total)],
            });
        }
        return;
    }

    if port_hit(53) && payload.len() >= 14 {
        let dns_len = u16::from_be_bytes([payload[0], payload[1]]) as usize;
        if dns_len >= 12 && 2 + dns_len <= payload.len() {
            if let Some((info, qname, layer)) =
                dissect_dns(&payload[2..2 + dns_len], payload_off + 2, total, false, build_layers)
            {
                res.app_proto = "DNS".into();
                res.dns_query = qname;
                res.info = info;
                if let Some(l) = layer {
                    res.layers.push(l);
                }
                return;
            }
        }
    }

    // Fallback port classification
    let inferred = infer_app_proto_from_ports("TCP", res.src_port, res.dst_port);
    res.app_proto = inferred.into();
    if matches!(inferred, "HTTPS" | "TLS" | "SSH" | "RDP") {
        res.encrypted = true;
    }
    let len_part = if payload.is_empty() {
        String::new()
    } else {
        format!(" Len={}", payload.len())
    };
    res.info = format!(
        "{} → {} [{fl_str}] Seq={seq} Ack={ack} Win={win}{len_part}",
        res.src_port, res.dst_port
    );
    if inferred == "HTTPS" {
        res.notes.push(
            "Port TCP 443 (kemungkinan HTTPS/TLS terenkripsi; nomor port saja tidak memastikan protokol)."
                .into(),
        );
    }
}

fn parse_tcp_options(opts: &[u8]) -> String {
    let mut out = Vec::new();
    let mut i = 0;
    while i < opts.len() {
        match opts[i] {
            0 => break,
            1 => {
                i += 1;
            }
            kind => {
                if i + 1 >= opts.len() {
                    break;
                }
                let len = opts[i + 1] as usize;
                if len < 2 || i + len > opts.len() {
                    break;
                }
                match (kind, len) {
                    (2, 4) => {
                        let mss = u16::from_be_bytes([opts[i + 2], opts[i + 3]]);
                        out.push(format!("MSS={mss}"));
                    }
                    (3, 3) => out.push(format!("WS={}", 1u32 << opts[i + 2].min(14))),
                    (4, 2) => out.push("SACK_OK".into()),
                    (8, 10) => out.push("TS".into()),
                    _ => {}
                }
                i += len;
            }
        }
    }
    out.join(", ")
}

fn dissect_udp(
    raw: &[u8],
    l4_off: usize,
    t: &[u8],
    total: usize,
    build_layers: bool,
    res: &mut DissectResult,
) {
    res.proto = "UDP".into();
    res.app_proto = "UDP".into();
    if t.len() < 8 {
        res.info = "UDP (header tidak lengkap)".into();
        return;
    }
    res.src_port = u16::from_be_bytes([t[0], t[1]]);
    res.dst_port = u16::from_be_bytes([t[2], t[3]]);
    let ulen = u16::from_be_bytes([t[4], t[5]]);
    let csum = u16::from_be_bytes([t[6], t[7]]);
    let payload_off = l4_off + 8;
    let payload = &raw[payload_off..];

    if build_layers {
        let (bo, bl) = clamp_range(l4_off, 8, total);
        res.layers.push(PacketLayer {
            id: "udp".into(),
            title: "User Datagram Protocol (UDP)".into(),
            summary: format!("{} → {} · Panjang={ulen} byte", res.src_port, res.dst_port),
            byte_offset: bo,
            byte_len: bl,
            fields: vec![
                field("Port Sumber", res.src_port.to_string(), l4_off, 2, total),
                field("Port Tujuan", res.dst_port.to_string(), l4_off + 2, 2, total),
                field("Length", format!("{ulen} byte"), l4_off + 4, 2, total),
                field("Checksum", format!("0x{csum:04X}"), l4_off + 6, 2, total),
                field(
                    "Panjang Payload",
                    format!("{} byte", payload.len()),
                    payload_off,
                    payload.len(),
                    total,
                ),
            ],
        });
    }

    let port_hit = |p: u16| res.src_port == p || res.dst_port == p;

    if port_hit(53) || port_hit(5353) {
        let is_mdns = port_hit(5353);
        if let Some((info, qname, layer)) =
            dissect_dns(payload, payload_off, total, is_mdns, build_layers)
        {
            res.app_proto = if is_mdns { "mDNS".into() } else { "DNS".into() };
            res.dns_query = qname;
            res.info = info;
            res.notes
                .push("Pencarian DNS bukan bukti kunjungan halaman web.".into());
            if let Some(l) = layer {
                res.layers.push(l);
            }
            return;
        }
    }

    if port_hit(67) || port_hit(68) {
        if let Some((info, host, layer)) = dissect_dhcp(payload, payload_off, total, build_layers) {
            res.app_proto = "DHCP".into();
            res.dhcp_hostname = host;
            res.info = info;
            if let Some(l) = layer {
                res.layers.push(l);
            }
            return;
        }
    }

    if port_hit(443) {
        res.app_proto = "QUIC".into();
        res.encrypted = true;
        let (q_info, q_layer) = dissect_quic(payload, payload_off, total, build_layers);
        res.info = q_info;
        res.notes
            .push("UDP port 443 (kemungkinan QUIC/HTTP3 terenkripsi). Isi tidak dapat dibaca.".into());
        if let Some(l) = q_layer {
            res.layers.push(l);
        }
        return;
    }

    if port_hit(1900) {
        if let Some((info, layer)) = dissect_ssdp(payload, payload_off, total, build_layers) {
            res.app_proto = "SSDP".into();
            res.info = info;
            if let Some(l) = layer {
                res.layers.push(l);
            }
            return;
        }
    }

    if port_hit(123) && payload.len() >= 48 {
        let li = payload[0] >> 6;
        let vn = (payload[0] >> 3) & 0x07;
        let mode = payload[0] & 0x07;
        let stratum = payload[1];
        let mode_lbl = match mode {
            3 => "Client",
            4 => "Server",
            _ => "Mode lain",
        };
        res.app_proto = "NTP".into();
        res.info = format!("NTPv{vn} {mode_lbl} (Stratum {stratum})");
        if build_layers {
            let (bo, bl) = clamp_range(payload_off, payload.len().min(48), total);
            res.layers.push(PacketLayer {
                id: "ntp".into(),
                title: "Network Time Protocol (NTP)".into(),
                summary: res.info.clone(),
                byte_offset: bo,
                byte_len: bl,
                fields: vec![
                    field("Leap / Version / Mode", format!("LI={li} v{vn} {mode_lbl} ({mode})"), payload_off, 1, total),
                    field("Stratum", stratum.to_string(), payload_off + 1, 1, total),
                ],
            });
        }
        return;
    }

    if payload.len() >= 20 && payload[4..8] == [0x21, 0x12, 0xA4, 0x42] {
        let mtype = u16::from_be_bytes([payload[0], payload[1]]);
        res.app_proto = "STUN".into();
        res.info = format!("STUN Message 0x{mtype:04X} ({} byte)", payload.len());
        return;
    }

    let inferred = infer_app_proto_from_ports("UDP", res.src_port, res.dst_port);
    res.app_proto = inferred.into();
    res.info = format!("{} → {} Len={}", res.src_port, res.dst_port, payload.len());
}

fn dissect_icmp(
    _raw: &[u8],
    l4_off: usize,
    t: &[u8],
    total: usize,
    v6: bool,
    build_layers: bool,
    res: &mut DissectResult,
) {
    res.proto = if v6 { "ICMPv6".into() } else { "ICMP".into() };
    res.app_proto = res.proto.clone();
    if t.len() < 4 {
        res.info = format!("{} (header tidak lengkap)", res.proto);
        return;
    }
    let ty = t[0];
    let code = t[1];
    let csum = u16::from_be_bytes([t[2], t[3]]);
    let label = if v6 {
        match ty {
            1 => "Destination Unreachable",
            128 => "Echo (ping) request",
            129 => "Echo (ping) reply",
            133 => "Router Solicitation",
            134 => "Router Advertisement",
            135 => "Neighbor Solicitation",
            136 => "Neighbor Advertisement",
            _ => "ICMPv6 Lain",
        }
    } else {
        match ty {
            0 => "Echo (ping) reply",
            3 => "Destination Unreachable",
            5 => "Redirect",
            8 => "Echo (ping) request",
            11 => "Time Exceeded",
            _ => "ICMP Lain",
        }
    };
    let id_seq = if t.len() >= 8 && matches!((v6, ty), (false, 0 | 8) | (true, 128 | 129)) {
        let id = u16::from_be_bytes([t[4], t[5]]);
        let seq = u16::from_be_bytes([t[6], t[7]]);
        format!(" id=0x{id:04X} seq={seq}")
    } else {
        String::new()
    };
    res.info = format!("{label}{id_seq}");
    if build_layers {
        let (bo, bl) = clamp_range(l4_off, t.len(), total);
        let mut fields = vec![
            field("Type", format!("{ty} ({label})"), l4_off, 1, total),
            field("Code", code.to_string(), l4_off + 1, 1, total),
            field("Checksum", format!("0x{csum:04X}"), l4_off + 2, 2, total),
        ];
        if !id_seq.is_empty() {
            let id = u16::from_be_bytes([t[4], t[5]]);
            let seq = u16::from_be_bytes([t[6], t[7]]);
            fields.push(field("Identifier", format!("0x{id:04X} ({id})"), l4_off + 4, 2, total));
            fields.push(field("Sequence", seq.to_string(), l4_off + 6, 2, total));
        }
        res.layers.push(PacketLayer {
            id: "icmp".into(),
            title: if v6 { "ICMPv6".into() } else { "Internet Control Message Protocol (ICMP)".into() },
            summary: res.info.clone(),
            byte_offset: bo,
            byte_len: bl,
            fields,
        });
    }
}

fn dissect_http(
    payload: &[u8],
    payload_off: usize,
    total: usize,
    build_layers: bool,
) -> Option<(String, Option<PacketLayer>, Option<String>, bool)> {
    if payload.len() < 8 {
        return None;
    }
    let prefixes: &[&[u8]] = &[
        b"GET ", b"POST ", b"PUT ", b"DELETE ", b"HEAD ", b"OPTIONS ", b"PATCH ", b"CONNECT ",
        b"HTTP/1.",
    ];
    if !prefixes.iter().any(|p| payload.starts_with(p)) {
        return None;
    }
    let end = payload
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|p| p + 4)
        .unwrap_or(payload.len().min(1024));
    let head_txt = std::str::from_utf8(&payload[..end.min(payload.len())]).ok()?;
    let mut lines = head_txt.split("\r\n");
    let start_line = lines.next()?.trim();
    if start_line.is_empty() {
        return None;
    }
    let mut host: Option<String> = None;
    let mut is_ws = false;
    let mut fields = Vec::new();
    let mut cursor_off = payload_off;
    let sl_len = start_line.len();
    if build_layers {
        fields.push(field("Start Line", start_line, cursor_off, sl_len, total));
    }
    cursor_off += sl_len + 2;

    for raw_line in lines {
        if raw_line.is_empty() {
            break;
        }
        let line_len = raw_line.len();
        if let Some((k, v)) = raw_line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let vv = v.trim();
            if kl == "host" && !vv.is_empty() {
                host = Some(vv.to_string());
            }
            if kl == "upgrade" && vv.to_ascii_lowercase().contains("websocket") {
                is_ws = true;
            }
            if build_layers {
                // Privacy default: redact Cookie/Authorization values in structured summary view.
                let display_val = if matches!(
                    kl.as_str(),
                    "cookie" | "set-cookie" | "authorization" | "proxy-authorization"
                ) {
                    "(disembunyikan — lihat HEX lokal bila diperlukan)".to_string()
                } else {
                    vv.chars().take(160).collect()
                };
                if matches!(
                    kl.as_str(),
                    "host"
                        | "user-agent"
                        | "content-type"
                        | "content-length"
                        | "location"
                        | "server"
                        | "upgrade"
                        | "referer"
                        | "cookie"
                        | "set-cookie"
                        | "authorization"
                        | "proxy-authorization"
                ) {
                    fields.push(field(k.trim(), display_val, cursor_off, line_len, total));
                }
            }
        }
        cursor_off += line_len + 2;
    }
    let short_start: String = start_line.chars().take(80).collect();
    let info = if let Some(ref h) = host {
        format!("{short_start} · Host: {h}")
    } else {
        short_start
    };
    let layer = build_layers.then(|| {
        let (bo, bl) = clamp_range(payload_off, end, total);
        PacketLayer {
            id: "http".into(),
            title: if is_ws {
                "HTTP Upgrade / WebSocket".into()
            } else {
                "Hypertext Transfer Protocol (HTTP)".into()
            },
            summary: info.clone(),
            byte_offset: bo,
            byte_len: bl,
            fields,
        }
    });
    Some((info, layer, host, is_ws))
}

fn dissect_tls(
    payload: &[u8],
    payload_off: usize,
    total: usize,
    is_https_port: bool,
    build_layers: bool,
) -> Option<(String, Option<PacketLayer>, Option<String>, Option<String>)> {
    if payload.len() < 5 {
        return None;
    }
    let rec_type = payload[0];
    let maj = payload[1];
    let min = payload[2];
    if maj != 3 || min > 4 || !matches!(rec_type, 0x14 | 0x15 | 0x16 | 0x17) {
        return None;
    }
    let rec_len = u16::from_be_bytes([payload[3], payload[4]]) as usize;
    let ver_lbl = match (maj, min) {
        (3, 1) => "TLS 1.0",
        (3, 2) => "TLS 1.1",
        (3, 3) => "TLS 1.2",
        (3, 4) => "TLS 1.3",
        _ => "TLS",
    };
    let rec_lbl = match rec_type {
        0x14 => "Change Cipher Spec",
        0x15 => "Alert",
        0x16 => "Handshake",
        0x17 => "Application Data (terenkripsi)",
        _ => "TLS",
    };
    let mut sni: Option<String> = None;
    let mut alpn: Option<String> = None;
    let mut hs_label = String::new();
    let mut cipher_cnt: Option<usize> = None;
    if rec_type == 0x16 && payload.len() >= 9 {
        let hs = payload[5];
        hs_label = match hs {
            1 => "Client Hello",
            2 => "Server Hello",
            11 => "Certificate",
            16 => "Client Key Exchange",
            _ => "Handshake",
        }
        .into();
        if hs == 1 {
            let (s, a, cs) = parse_tls_client_hello_exts(payload);
            sni = s;
            alpn = a;
            cipher_cnt = cs;
        }
    }
    let info = if !hs_label.is_empty() {
        format!("{ver_lbl} {hs_label}")
    } else if is_https_port && rec_type == 0x17 {
        format!("{ver_lbl} Application Data ({rec_len} B)")
    } else {
        format!("{ver_lbl} {rec_lbl}")
    };
    let layer = build_layers.then(|| {
        let mut fields = vec![
            field("Tipe Record", format!("{rec_lbl} (0x{rec_type:02X})"), payload_off, 1, total),
            field("Versi", format!("{ver_lbl} (0x{maj:02X}{min:02X})"), payload_off + 1, 2, total),
            field("Panjang Record", format!("{rec_len} byte"), payload_off + 3, 2, total),
        ];
        if !hs_label.is_empty() {
            fields.push(field("Handshake", hs_label.clone(), payload_off + 5, 1, total));
        }
        if let Some(cs) = cipher_cnt {
            fields.push(field("Jumlah Cipher Suite", cs.to_string(), payload_off + 5, 0, total));
        }
        if let Some(ref s) = sni {
            fields.push(field("Server Name (SNI)", s.clone(), payload_off, payload.len().min(rec_len + 5), total));
        }
        if let Some(ref a) = alpn {
            fields.push(field("ALPN", a.clone(), payload_off, payload.len().min(rec_len + 5), total));
        }
        let (bo, bl) = clamp_range(payload_off, payload.len().min(rec_len + 5), total);
        PacketLayer {
            id: "tls".into(),
            title: if is_https_port {
                "HTTPS / Transport Layer Security (TLS)".into()
            } else {
                "Transport Layer Security (TLS)".into()
            },
            summary: info.clone(),
            byte_offset: bo,
            byte_len: bl,
            fields,
        }
    });
    Some((info, layer, sni, alpn))
}

fn parse_tls_client_hello_exts(payload: &[u8]) -> (Option<String>, Option<String>, Option<usize>) {
    if payload.len() < 43 || payload[0] != 0x16 || payload[5] != 0x01 {
        return (None, None, None);
    }
    let mut i = 43usize;
    if i >= payload.len() {
        return (None, None, None);
    }
    i += 1 + payload[i] as usize;
    if i + 2 > payload.len() {
        return (None, None, None);
    }
    let cs_len = u16::from_be_bytes([payload[i], payload[i + 1]]) as usize;
    let cs_count = Some(cs_len / 2);
    i += 2 + cs_len;
    if i >= payload.len() {
        return (None, None, cs_count);
    }
    i += 1 + payload[i] as usize;
    if i + 2 > payload.len() {
        return (None, None, cs_count);
    }
    let ext_total = u16::from_be_bytes([payload[i], payload[i + 1]]) as usize;
    i += 2;
    let ext_end = (i + ext_total).min(payload.len());
    let mut sni = None;
    let mut alpn = None;
    while i + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([payload[i], payload[i + 1]]);
        let ext_len = u16::from_be_bytes([payload[i + 2], payload[i + 3]]) as usize;
        i += 4;
        if i + ext_len > ext_end {
            break;
        }
        if ext_type == 0x0000 && ext_len >= 5 {
            let mut j = i + 2;
            while j + 3 <= i + ext_len {
                let nt = payload[j];
                let nl = u16::from_be_bytes([payload[j + 1], payload[j + 2]]) as usize;
                j += 3;
                if j + nl > i + ext_len {
                    break;
                }
                if nt == 0 && nl > 0 {
                    sni = std::str::from_utf8(&payload[j..j + nl])
                        .ok()
                        .map(str::to_string);
                    break;
                }
                j += nl;
            }
        } else if ext_type == 0x0010 && ext_len >= 4 {
            let mut j = i + 2;
            let mut protos = Vec::new();
            while j < i + ext_len {
                let pl = payload[j] as usize;
                j += 1;
                if j + pl > i + ext_len {
                    break;
                }
                if let Ok(s) = std::str::from_utf8(&payload[j..j + pl]) {
                    protos.push(s);
                }
                j += pl;
            }
            if !protos.is_empty() {
                alpn = Some(protos.join(", "));
            }
        }
        i += ext_len;
    }
    (sni, alpn, cs_count)
}

fn read_dns_name(msg: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut i = start;
    let mut end_after = None;
    let mut hops = 0usize;
    while i < msg.len() && hops < 16 {
        let len = msg[i] as usize;
        if len == 0 {
            if end_after.is_none() {
                end_after = Some(i + 1);
            }
            break;
        }
        if len & 0xC0 == 0xC0 {
            if i + 1 >= msg.len() {
                return None;
            }
            if end_after.is_none() {
                end_after = Some(i + 2);
            }
            let ptr = ((len & 0x3F) << 8) | msg[i + 1] as usize;
            if ptr >= msg.len() {
                return None;
            }
            i = ptr;
            hops += 1;
            continue;
        }
        if len > 63 || i + 1 + len > msg.len() {
            return None;
        }
        let s = std::str::from_utf8(&msg[i + 1..i + 1 + len]).ok()?;
        labels.push(s.to_string());
        i += 1 + len;
        if labels.len() > 24 {
            return None;
        }
    }
    (!labels.is_empty()).then(|| (labels.join("."), end_after.unwrap_or(i)))
}

fn dns_qtype_name(qt: u16) -> &'static str {
    match qt {
        1 => "A",
        2 => "NS",
        5 => "CNAME",
        12 => "PTR",
        16 => "TXT",
        28 => "AAAA",
        33 => "SRV",
        65 => "HTTPS",
        255 => "ANY",
        _ => "TYPE",
    }
}

fn dissect_dns(
    msg: &[u8],
    payload_off: usize,
    total: usize,
    is_mdns: bool,
    build_layers: bool,
) -> Option<(String, Option<String>, Option<PacketLayer>)> {
    if msg.len() < 12 {
        return None;
    }
    let txid = u16::from_be_bytes([msg[0], msg[1]]);
    let flags = u16::from_be_bytes([msg[2], msg[3]]);
    let is_resp = (flags & 0x8000) != 0;
    let rcode = flags & 0x000F;
    let qd = u16::from_be_bytes([msg[4], msg[5]]) as usize;
    let an = u16::from_be_bytes([msg[6], msg[7]]) as usize;
    let ns = u16::from_be_bytes([msg[8], msg[9]]) as usize;
    let ar = u16::from_be_bytes([msg[10], msg[11]]) as usize;
    if qd == 0 && an == 0 {
        return None;
    }
    let mut off = 12usize;
    let mut first_q: Option<String> = None;
    let mut first_qt: u16 = 0;
    let mut fields = Vec::new();
    if build_layers {
        fields.push(field("Transaction ID", format!("0x{txid:04X}"), payload_off, 2, total));
        fields.push(field(
            "Flags",
            format!(
                "0x{flags:04X} ({}{})",
                if is_resp { "Response" } else { "Query" },
                if rcode == 0 {
                    ""
                } else if rcode == 3 {
                    " · NXDOMAIN"
                } else {
                    " · Error"
                }
            ),
            payload_off + 2,
            2,
            total,
        ));
        fields.push(field(
            "Counts",
            format!("QD={qd} AN={an} NS={ns} AR={ar}"),
            payload_off + 4,
            8,
            total,
        ));
    }
    for qi in 0..qd.min(8) {
        let qstart = off;
        let Some((name, next)) = read_dns_name(msg, off) else {
            break;
        };
        if next + 4 > msg.len() {
            break;
        }
        let qt = u16::from_be_bytes([msg[next], msg[next + 1]]);
        off = next + 4;
        if qi == 0 {
            first_q = Some(name.clone());
            first_qt = qt;
        }
        if build_layers {
            fields.push(field(
                format!("Question #{}", qi + 1),
                format!("{} {name}", dns_qtype_name(qt)),
                payload_off + qstart,
                off - qstart,
                total,
            ));
        }
    }
    let mut first_ans = String::new();
    for ai in 0..an.min(8) {
        let astart = off;
        let Some((name, next)) = read_dns_name(msg, off) else {
            break;
        };
        if next + 10 > msg.len() {
            break;
        }
        let rt = u16::from_be_bytes([msg[next], msg[next + 1]]);
        let ttl = u32::from_be_bytes([msg[next + 4], msg[next + 5], msg[next + 6], msg[next + 7]]);
        let rdlen = u16::from_be_bytes([msg[next + 8], msg[next + 9]]) as usize;
        let rdata_off = next + 10;
        if rdata_off + rdlen > msg.len() {
            break;
        }
        let rdata = &msg[rdata_off..rdata_off + rdlen];
        let val = match (rt, rdlen) {
            (1, 4) => Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]).to_string(),
            (28, 16) => {
                let mut b = [0u8; 16];
                b.copy_from_slice(rdata);
                Ipv6Addr::from(b).to_string()
            }
            (5, _) | (2, _) | (12, _) => read_dns_name(msg, rdata_off)
                .map(|(n, _)| n)
                .unwrap_or_else(|| format!("{rdlen} B")),
            _ => format!("{rdlen} B"),
        };
        if first_ans.is_empty() {
            first_ans = format!("{} {val}", dns_qtype_name(rt));
        }
        off = rdata_off + rdlen;
        if build_layers {
            fields.push(field(
                format!("Answer #{}", ai + 1),
                format!("{} {name} → {val} (TTL {ttl}s)", dns_qtype_name(rt)),
                payload_off + astart,
                off - astart,
                total,
            ));
        }
    }
    let kind = if is_resp {
        "Response"
    } else {
        "Query"
    };
    let qn = first_q.as_deref().unwrap_or("-");
    let info = if is_resp && !first_ans.is_empty() {
        format!("{kind} {} {qn} → {first_ans}", dns_qtype_name(first_qt))
    } else {
        format!("{kind} {} {qn}", dns_qtype_name(first_qt))
    };
    let layer = build_layers.then(|| {
        let (bo, bl) = clamp_range(payload_off, msg.len(), total);
        PacketLayer {
            id: "dns".into(),
            title: if is_mdns {
                "Multicast DNS (mDNS)".into()
            } else {
                "Domain Name System (DNS)".into()
            },
            summary: info.clone(),
            byte_offset: bo,
            byte_len: bl,
            fields,
        }
    });
    Some((info, first_q, layer))
}

fn dissect_dhcp(
    bootp: &[u8],
    payload_off: usize,
    total: usize,
    build_layers: bool,
) -> Option<(String, Option<String>, Option<PacketLayer>)> {
    if bootp.len() < 244 || bootp[236..240] != [99, 130, 83, 99] {
        return None;
    }
    let op = bootp[0];
    let ciaddr = Ipv4Addr::new(bootp[12], bootp[13], bootp[14], bootp[15]).to_string();
    let yiaddr = Ipv4Addr::new(bootp[16], bootp[17], bootp[18], bootp[19]).to_string();
    let mut chaddr = [0u8; 6];
    chaddr.copy_from_slice(&bootp[28..34]);
    let mut msg_type = String::new();
    let mut hostname: Option<String> = None;
    let mut fields = Vec::new();
    if build_layers {
        fields.push(field(
            "Opcode",
            if op == 1 { "BOOTREQUEST (1)" } else { "BOOTREPLY (2)" },
            payload_off,
            1,
            total,
        ));
        fields.push(field("Client IP (ciaddr)", ciaddr, payload_off + 12, 4, total));
        fields.push(field("Your IP (yiaddr)", yiaddr.clone(), payload_off + 16, 4, total));
        fields.push(field("Client MAC", format_mac(chaddr), payload_off + 28, 6, total));
    }
    let mut i = 240usize;
    while i < bootp.len() {
        let code = bootp[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        if i + 1 >= bootp.len() {
            break;
        }
        let len = bootp[i + 1] as usize;
        let voff = i + 2;
        if voff + len > bootp.len() {
            break;
        }
        let val = &bootp[voff..voff + len];
        match code {
            53 if len == 1 => {
                msg_type = match val[0] {
                    1 => "Discover",
                    2 => "Offer",
                    3 => "Request",
                    4 => "Decline",
                    5 => "ACK",
                    6 => "NAK",
                    7 => "Release",
                    8 => "Inform",
                    _ => "DHCP",
                }
                .into();
                if build_layers {
                    fields.push(field("Option 53 (Message Type)", msg_type.clone(), payload_off + i, len + 2, total));
                }
            }
            12 if (1..=63).contains(&len) => {
                if let Ok(name) = std::str::from_utf8(val) {
                    let clean = name.trim();
                    if !clean.is_empty()
                        && clean
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b' '))
                    {
                        hostname = Some(clean.to_string());
                        if build_layers {
                            fields.push(field("Option 12 (Hostname)", clean, payload_off + i, len + 2, total));
                        }
                    }
                }
            }
            54 if len == 4 => {
                let ip = Ipv4Addr::new(val[0], val[1], val[2], val[3]).to_string();
                if build_layers {
                    fields.push(field("Option 54 (Server ID)", ip, payload_off + i, len + 2, total));
                }
            }
            3 if len >= 4 => {
                let ip = Ipv4Addr::new(val[0], val[1], val[2], val[3]).to_string();
                if build_layers {
                    fields.push(field("Option 3 (Router)", ip, payload_off + i, len + 2, total));
                }
            }
            51 if len == 4 => {
                let secs = u32::from_be_bytes([val[0], val[1], val[2], val[3]]);
                if build_layers {
                    fields.push(field("Option 51 (Lease Time)", format!("{secs} dtk"), payload_off + i, len + 2, total));
                }
            }
            _ => {}
        }
        i = voff + len;
    }
    let m_lbl = if msg_type.is_empty() { "Message" } else { &msg_type };
    let info = if let Some(ref h) = hostname {
        format!("DHCP {m_lbl} · Hostname: {h}")
    } else if yiaddr != "0.0.0.0" {
        format!("DHCP {m_lbl} · {yiaddr}")
    } else {
        format!("DHCP {m_lbl}")
    };
    let layer = build_layers.then(|| {
        let (bo, bl) = clamp_range(payload_off, bootp.len(), total);
        PacketLayer {
            id: "dhcp".into(),
            title: "Dynamic Host Configuration Protocol (DHCPv4)".into(),
            summary: info.clone(),
            byte_offset: bo,
            byte_len: bl,
            fields,
        }
    });
    Some((info, hostname, layer))
}

fn dissect_quic(
    payload: &[u8],
    payload_off: usize,
    total: usize,
    build_layers: bool,
) -> (String, Option<PacketLayer>) {
    if payload.is_empty() {
        return ("QUIC / HTTP3 (terenkripsi)".into(), None);
    }
    let first = payload[0];
    let long_hdr = (first & 0x80) != 0;
    if long_hdr && payload.len() >= 6 {
        let ver = u32::from_be_bytes([payload[1], payload[2], payload[3], payload[4]]);
        let ptype = match (first >> 4) & 0x03 {
            0 => "Initial",
            1 => "0-RTT",
            2 => "Handshake",
            _ => "Retry",
        };
        let dcid_len = payload[5] as usize;
        let info = format!("QUIC {ptype} (ver=0x{ver:08X}, DCID={dcid_len}B)");
        let layer = build_layers.then(|| {
            let (bo, bl) = clamp_range(payload_off, payload.len(), total);
            PacketLayer {
                id: "quic".into(),
                title: "QUIC (HTTP/3)".into(),
                summary: info.clone(),
                byte_offset: bo,
                byte_len: bl,
                fields: vec![
                    field("Header Form", format!("Long Header · {ptype}"), payload_off, 1, total),
                    field("Version", format!("0x{ver:08X}"), payload_off + 1, 4, total),
                    field("DCID Length", format!("{dcid_len} byte"), payload_off + 5, 1, total),
                    field("Payload", "Terenkripsi TLS 1.3", payload_off, payload.len(), total),
                ],
            }
        });
        (info, layer)
    } else {
        let info = format!("QUIC Protected Payload (1-RTT, {} B)", payload.len());
        let layer = build_layers.then(|| {
            let (bo, bl) = clamp_range(payload_off, payload.len(), total);
            PacketLayer {
                id: "quic".into(),
                title: "QUIC (HTTP/3)".into(),
                summary: info.clone(),
                byte_offset: bo,
                byte_len: bl,
                fields: vec![
                    field("Header Form", "Short Header (1-RTT)", payload_off, 1, total),
                    field("Payload", format!("{} byte terenkripsi", payload.len()), payload_off, payload.len(), total),
                ],
            }
        });
        (info, layer)
    }
}

fn dissect_ssdp(
    payload: &[u8],
    payload_off: usize,
    total: usize,
    build_layers: bool,
) -> Option<(String, Option<PacketLayer>)> {
    let txt = std::str::from_utf8(&payload[..payload.len().min(512)]).ok()?;
    let first = txt.lines().next()?.trim();
    if !(first.starts_with("M-SEARCH")
        || first.starts_with("NOTIFY")
        || first.starts_with("HTTP/1.1"))
    {
        return None;
    }
    let st = txt
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            let kl = k.trim().to_ascii_lowercase();
            (kl == "st" || kl == "nt").then(|| v.trim().to_string())
        })
        .unwrap_or_default();
    let info = if st.is_empty() {
        format!("SSDP {first}")
    } else {
        format!("SSDP {first} · {st}")
    };
    let layer = build_layers.then(|| {
        let (bo, bl) = clamp_range(payload_off, payload.len(), total);
        let mut fields = vec![field("Start Line", first, payload_off, first.len(), total)];
        if !st.is_empty() {
            fields.push(field("Target (ST/NT)", st, payload_off, payload.len().min(256), total));
        }
        PacketLayer {
            id: "ssdp".into(),
            title: "Simple Service Discovery Protocol (SSDP)".into(),
            summary: info.clone(),
            byte_offset: bo,
            byte_len: bl,
            fields,
        }
    });
    Some((info, layer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::pcapng::{LINKTYPE_RAW, build_synthetic_ipv4_udp};

    fn make_eth_ipv4_tcp(src_port: u16, dst_port: u16, flags: u8, payload: &[u8]) -> Vec<u8> {
        let tcp_len = 20 + payload.len();
        let ip_len = (20 + tcp_len) as u16;
        let mut out = Vec::with_capacity(14 + ip_len as usize);
        out.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x02]);
        out.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0x00, 0x00, 0x01]);
        out.extend_from_slice(&0x0800u16.to_be_bytes());
        out.extend_from_slice(&[
            0x45,
            0x00,
            (ip_len >> 8) as u8,
            ip_len as u8,
            0x11,
            0x22,
            0x40,
            0x00,
            64,
            6,
            0,
            0,
            192,
            168,
            137,
            50,
            203,
            0,
            113,
            10,
        ]);
        out.extend_from_slice(&src_port.to_be_bytes());
        out.extend_from_slice(&dst_port.to_be_bytes());
        out.extend_from_slice(&100u32.to_be_bytes());
        out.extend_from_slice(&200u32.to_be_bytes());
        out.extend_from_slice(&[0x50, flags, 0xFA, 0x00, 0, 0, 0, 0]);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn dissects_http_masks_cookie_and_validates_layer_ranges() {
        let http = b"GET /docs HTTP/1.1\r\nHost: example.com\r\nCookie: secret=123\r\nUser-Agent: Sorela\r\n\r\n";
        let frame = make_eth_ipv4_tcp(51000, 80, 0x18, http);
        let d = dissect_packet(&frame, frame.len() as u32, LINKTYPE_ETHERNET, 1, "10:00:00.123", "HP A", true);
        assert_eq!(d.app_proto, "HTTP");
        assert_eq!(d.http_host.as_deref(), Some("example.com"));
        assert!(d.info.contains("GET /docs HTTP/1.1"));
        assert!(d.layers.iter().any(|l| l.id == "eth"));
        assert!(d.layers.iter().any(|l| l.id == "http"));
        let http_l = d.layers.iter().find(|l| l.id == "http").unwrap();
        let cookie = http_l.fields.iter().find(|f| f.name.eq_ignore_ascii_case("Cookie")).unwrap();
        assert!(!cookie.value.contains("secret=123"));
        for l in &d.layers {
            assert!((l.byte_offset + l.byte_len) as usize <= frame.len());
            for f in &l.fields {
                assert!((f.byte_offset + f.byte_len) as usize <= frame.len());
            }
        }
    }

    #[test]
    fn dissects_tls_client_hello_sni_alpn_and_dns_compression() {
        let host = b"media.example";
        let mut sni_ext = Vec::new();
        let list_len = (1 + 2 + host.len()) as u16;
        sni_ext.extend_from_slice(&0x0000u16.to_be_bytes());
        sni_ext.extend_from_slice(&(list_len + 2).to_be_bytes());
        sni_ext.extend_from_slice(&list_len.to_be_bytes());
        sni_ext.push(0);
        sni_ext.extend_from_slice(&(host.len() as u16).to_be_bytes());
        sni_ext.extend_from_slice(host);
        let alpn_val = b"\x02h2";
        sni_ext.extend_from_slice(&0x0010u16.to_be_bytes());
        sni_ext.extend_from_slice(&((alpn_val.len() + 2) as u16).to_be_bytes());
        sni_ext.extend_from_slice(&(alpn_val.len() as u16).to_be_bytes());
        sni_ext.extend_from_slice(alpn_val);

        let mut ch = vec![0x16, 0x03, 0x03, 0, 0, 0x01, 0, 0, 0, 0x03, 0x03];
        ch.extend_from_slice(&[0u8; 32]);
        ch.push(0);
        ch.extend_from_slice(&[0, 2, 0x13, 0x01]);
        ch.extend_from_slice(&[1, 0]);
        ch.extend_from_slice(&(sni_ext.len() as u16).to_be_bytes());
        ch.extend_from_slice(&sni_ext);
        let rlen = (ch.len() - 5) as u16;
        ch[3] = (rlen >> 8) as u8;
        ch[4] = rlen as u8;
        let f_tls = make_eth_ipv4_tcp(51001, 443, 0x18, &ch);
        let d_tls = dissect_packet(&f_tls, f_tls.len() as u32, LINKTYPE_ETHERNET, 2, "", "Laptop", true);
        assert_eq!(d_tls.app_proto, "HTTPS");
        assert!(d_tls.encrypted);
        assert_eq!(d_tls.tls_sni.as_deref(), Some("media.example"));
        assert!(d_tls.info.contains("ALPN=h2"));

        // DNS response with pointer compression 0xC00C
        let mut dns = vec![0xAB, 0xCD, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0];
        dns.extend_from_slice(b"\x07example\x03com\x00\x00\x01\x00\x01");
        dns.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 1, 0x2C, 0, 4, 203, 0, 113, 20]);
        let ip_dns = build_synthetic_ipv4_udp(Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(192, 168, 137, 12), 53, 55000, &dns);
        let d_dns = dissect_packet(&ip_dns, ip_dns.len() as u32, LINKTYPE_RAW, 3, "", "HP A", true);
        assert_eq!(d_dns.app_proto, "DNS");
        assert_eq!(d_dns.dns_query.as_deref(), Some("example.com"));
        assert!(d_dns.info.contains("203.0.113.20"));
    }

    #[test]
    fn dissects_arp_quic_and_dhcp() {
        let mut arp = vec![0xFF; 6];
        arp.extend_from_slice(&[0xBE, 0x5B, 0x15, 0xCB, 0x87, 0xC6]);
        arp.extend_from_slice(&0x0806u16.to_be_bytes());
        arp.extend_from_slice(&[0, 1, 0x08, 0, 6, 4, 0, 1]);
        arp.extend_from_slice(&[0xBE, 0x5B, 0x15, 0xCB, 0x87, 0xC6, 192, 168, 137, 50]);
        arp.extend_from_slice(&[0; 6]);
        arp.extend_from_slice(&[192, 168, 137, 1]);
        let d_arp = dissect_packet(&arp, arp.len() as u32, LINKTYPE_ETHERNET, 4, "", "HP A", true);
        assert_eq!(d_arp.app_proto, "ARP");
        assert!(d_arp.info.contains("192.168.137.1"));

        let quic = build_synthetic_ipv4_udp(
            Ipv4Addr::new(192, 168, 137, 50),
            Ipv4Addr::new(203, 0, 113, 20),
            49900,
            443,
            &[0xC3, 0x00, 0x00, 0x00, 0x01, 0x08, 1, 2, 3, 4, 5, 6, 7, 8],
        );
        let d_q = dissect_packet(&quic, quic.len() as u32, LINKTYPE_RAW, 5, "", "HP A", true);
        assert_eq!(d_q.app_proto, "QUIC");
        assert!(d_q.info.contains("Initial"));

        let mut bootp = vec![0u8; 240];
        bootp[0] = 1;
        bootp[236..240].copy_from_slice(&[99, 130, 83, 99]);
        bootp.extend_from_slice(&[53, 1, 3, 12, 7]);
        bootp.extend_from_slice(b"Pixel-8");
        bootp.push(255);
        let dhcp = build_synthetic_ipv4_udp(Ipv4Addr::new(0, 0, 0, 0), Ipv4Addr::new(255, 255, 255, 255), 68, 67, &bootp);
        let d_d = dissect_packet(&dhcp, dhcp.len() as u32, LINKTYPE_RAW, 6, "", "HP A", true);
        assert_eq!(d_d.app_proto, "DHCP");
        assert_eq!(d_d.dhcp_hostname.as_deref(), Some("Pixel-8"));
    }
}
