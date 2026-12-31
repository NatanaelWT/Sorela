//! Pure-Rust PCAPNG writer, indexed reader, passive packet header parser (IPv4/IPv6/TCP/UDP/DNS/TLS SNI),
//! and Wireshark-style HEX formatter. Zero decryption, zero certificates, zero MITM.

#![allow(dead_code)]

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
};

pub const LINKTYPE_ETHERNET: u16 = 1;
pub const LINKTYPE_RAW: u16 = 101;
pub const SHB_TYPE: u32 = 0x0A0D_0D0A;
pub const IDB_TYPE: u32 = 0x0000_0001;
pub const EPB_TYPE: u32 = 0x0000_0006;
pub const BYTE_ORDER_MAGIC: u32 = 0x1A2B_3C4D;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedPacket {
    pub src_ip: String,
    pub src_port: u16,
    pub dst_ip: String,
    pub dst_port: u16,
    pub proto: String,
    pub truncated: bool,
    pub encrypted: bool,
    pub dns_query: Option<String>,
    pub tls_sni: Option<String>,
    pub notes: Vec<String>,
}

fn pad4(len: usize) -> usize {
    (4 - (len % 4)) % 4
}

pub fn write_shb<W: Write>(w: &mut W) -> std::io::Result<u64> {
    let app = b"Sorela Network";
    let opt_pad = pad4(app.len());
    let opts_len = 4 + app.len() + opt_pad + 4; // opt_shb_userappl + opt_endofopt
    let total = (28 + opts_len) as u32;
    w.write_all(&SHB_TYPE.to_le_bytes())?;
    w.write_all(&total.to_le_bytes())?;
    w.write_all(&BYTE_ORDER_MAGIC.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // major
    w.write_all(&0u16.to_le_bytes())?; // minor
    w.write_all(&(-1i64).to_le_bytes())?; // unspecified section length
    w.write_all(&4u16.to_le_bytes())?; // shb_userappl
    w.write_all(&(app.len() as u16).to_le_bytes())?;
    w.write_all(app)?;
    if opt_pad > 0 {
        w.write_all(&vec![0u8; opt_pad])?;
    }
    w.write_all(&0u32.to_le_bytes())?; // opt_endofopt
    w.write_all(&total.to_le_bytes())?;
    Ok(total as u64)
}

pub fn write_idb<W: Write>(w: &mut W, link_type: u16, snap_len: u32) -> std::io::Result<u64> {
    // Include if_tsresol = 6 (microseconds, 10^-6)
    let opts_len = 4 + 4 + 4; // if_tsresol (4+1+3pad) + opt_endofopt (4)
    let total = (20 + opts_len) as u32;
    w.write_all(&IDB_TYPE.to_le_bytes())?;
    w.write_all(&total.to_le_bytes())?;
    w.write_all(&link_type.to_le_bytes())?;
    w.write_all(&0u16.to_le_bytes())?; // reserved
    w.write_all(&snap_len.to_le_bytes())?;
    w.write_all(&9u16.to_le_bytes())?; // if_tsresol
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&[6u8, 0, 0, 0])?; // microsecond resolution
    w.write_all(&0u32.to_le_bytes())?; // opt_endofopt
    w.write_all(&total.to_le_bytes())?;
    Ok(total as u64)
}

/// Write an Enhanced Packet Block and return `(byte_offset_in_file_if_known, bytes_written)`.
pub fn write_epb<W: Write>(w: &mut W, ts_us: i64, data: &[u8], orig_len: u32) -> std::io::Result<u64> {
    let cap_len = data.len() as u32;
    let data_pad = pad4(data.len());
    let total = (32 + data.len() + data_pad) as u32;
    let ts = ts_us.max(0) as u64;
    let ts_high = (ts >> 32) as u32;
    let ts_low = (ts & 0xFFFF_FFFF) as u32;
    w.write_all(&EPB_TYPE.to_le_bytes())?;
    w.write_all(&total.to_le_bytes())?;
    w.write_all(&0u32.to_le_bytes())?; // interface id 0
    w.write_all(&ts_high.to_le_bytes())?;
    w.write_all(&ts_low.to_le_bytes())?;
    w.write_all(&cap_len.to_le_bytes())?;
    w.write_all(&orig_len.max(cap_len).to_le_bytes())?;
    w.write_all(data)?;
    if data_pad > 0 {
        w.write_all(&vec![0u8; data_pad])?;
    }
    w.write_all(&total.to_le_bytes())?;
    Ok(total as u64)
}

pub fn read_epb_at(path: &Path, file_offset: u64) -> std::io::Result<(i64, u32, Vec<u8>)> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(file_offset))?;
    let mut hdr = [0u8; 28];
    f.read_exact(&mut hdr)?;
    let btype = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
    if btype != EPB_TYPE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Blok segmen bukan EPB PCAPNG.",
        ));
    }
    let total_len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    let ts_high = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as u64;
    let ts_low = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as u64;
    let cap_len = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]) as usize;
    let orig_len = u32::from_le_bytes([hdr[24], hdr[25], hdr[26], hdr[27]]);
    if cap_len > 262_144 || total_len < 32 + cap_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Panjang paket segmen tidak valid.",
        ));
    }
    let mut data = vec![0u8; cap_len];
    f.read_exact(&mut data)?;
    Ok((((ts_high << 32) | ts_low) as i64, orig_len, data))
}

/// Stream every EPB from `src_segment` into an already-opened PCAPNG export writer (with SHB+IDB written).
pub fn copy_epbs_from_segment<W: Write>(src_segment: &Path, dst: &mut W) -> std::io::Result<(u64, Option<i64>, Option<i64>)> {
    let mut f = File::open(src_segment)?;
    let mut count = 0u64;
    let mut min_ts: Option<i64> = None;
    let mut max_ts: Option<i64> = None;
    let mut hdr = [0u8; 8];
    loop {
        match f.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let btype = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let total = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        if total < 12 || total > 1_048_576 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Header blok segmen rusak.",
            ));
        }
        let mut rest = vec![0u8; total - 8];
        f.read_exact(&mut rest)?;
        if btype == EPB_TYPE && rest.len() >= 24 {
            let ts_high = u32::from_le_bytes([rest[4], rest[5], rest[6], rest[7]]) as u64;
            let ts_low = u32::from_le_bytes([rest[8], rest[9], rest[10], rest[11]]) as u64;
            let ts = ((ts_high << 32) | ts_low) as i64;
            min_ts = Some(min_ts.map_or(ts, |m| m.min(ts)));
            max_ts = Some(max_ts.map_or(ts, |m| m.max(ts)));
            dst.write_all(&hdr)?;
            dst.write_all(&rest)?;
            count += 1;
        }
    }
    Ok((count, min_ts, max_ts))
}

pub fn format_hex_dump(bytes: &[u8], max_bytes: usize) -> String {
    let slice = &bytes[..bytes.len().min(max_bytes)];
    let mut out = String::new();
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
            let c = if (0x20..=0x7E).contains(&b) { b as char } else { '.' };
            out.push(c);
        }
        out.push('\n');
    }
    if bytes.len() > max_bytes {
        out.push_str(&format!("… ({} byte lainnya disembunyikan)\n", bytes.len() - max_bytes));
    }
    out.trim_end().to_string()
}

pub fn parse_packet_summary(raw: &[u8], orig_len: u32, link_type: u16) -> ParsedPacket {
    let mut p = ParsedPacket {
        truncated: (raw.len() as u32) < orig_len,
        proto: "RAW".into(),
        ..Default::default()
    };
    let ip_slice = if link_type == LINKTYPE_ETHERNET {
        if raw.len() < 14 {
            p.notes.push("Frame Ethernet terlalu pendek.".into());
            return p;
        }
        let ethertype = u16::from_be_bytes([raw[12], raw[13]]);
        if ethertype == 0x0806 {
            p.proto = "ARP".into();
            p.notes.push("Frame resolusi alamat lokal (ARP).".into());
            return p;
        }
        if ethertype != 0x0800 && ethertype != 0x86DD {
            p.proto = format!("ETH-0x{ethertype:04X}");
            return p;
        }
        &raw[14..]
    } else {
        raw
    };
    if ip_slice.is_empty() {
        return p;
    }
    let ver = ip_slice[0] >> 4;
    let (ip_proto, transport) = if ver == 4 && ip_slice.len() >= 20 {
        let ihl = ((ip_slice[0] & 0x0F) as usize) * 4;
        if ihl < 20 || ip_slice.len() < ihl {
            return p;
        }
        p.src_ip = Ipv4Addr::new(ip_slice[12], ip_slice[13], ip_slice[14], ip_slice[15]).to_string();
        p.dst_ip = Ipv4Addr::new(ip_slice[16], ip_slice[17], ip_slice[18], ip_slice[19]).to_string();
        (ip_slice[9], &ip_slice[ihl..])
    } else if ver == 6 && ip_slice.len() >= 40 {
        let mut s = [0u8; 16];
        let mut d = [0u8; 16];
        s.copy_from_slice(&ip_slice[8..24]);
        d.copy_from_slice(&ip_slice[24..40]);
        p.src_ip = Ipv6Addr::from(s).to_string();
        p.dst_ip = Ipv6Addr::from(d).to_string();
        (ip_slice[6], &ip_slice[40..])
    } else {
        p.notes.push("Header IP tidak lengkap atau tidak didukung.".into());
        return p;
    };

    match ip_proto {
        6 => {
            p.proto = "TCP".into();
            if transport.len() >= 4 {
                p.src_port = u16::from_be_bytes([transport[0], transport[1]]);
                p.dst_port = u16::from_be_bytes([transport[2], transport[3]]);
            }
            if transport.len() >= 13 {
                let data_off = ((transport[12] >> 4) as usize) * 4;
                if data_off >= 20 && transport.len() > data_off {
                    let payload = &transport[data_off..];
                    if p.dst_port == 443 || p.src_port == 443 {
                        p.encrypted = true;
                        p.tls_sni = parse_tls_sni(payload);
                        p.notes.push("Port 443 biasanya terenkripsi; nomor port saja tidak memastikan protokol aplikasi.".into());
                    }
                }
            }
            if p.dst_port == 443 || p.src_port == 443 {
                p.encrypted = true;
            }
        }
        17 => {
            p.proto = "UDP".into();
            if transport.len() >= 8 {
                p.src_port = u16::from_be_bytes([transport[0], transport[1]]);
                p.dst_port = u16::from_be_bytes([transport[2], transport[3]]);
                let payload = &transport[8..];
                if p.dst_port == 53 || p.src_port == 53 {
                    p.dns_query = parse_dns_qname(payload);
                    p.notes.push("Pencarian DNS bukan bukti kunjungan halaman web.".into());
                } else if p.dst_port == 443 || p.src_port == 443 {
                    p.encrypted = true;
                    p.notes.push("UDP port 443 (kemungkinan QUIC/HTTP3 terenkripsi). Isi tidak dapat dibaca.".into());
                }
            }
        }
        1 => p.proto = "ICMP".into(),
        58 => p.proto = "ICMPv6".into(),
        other => p.proto = format!("IP-{other}"),
    }
    if p.truncated {
        p.notes.push(format!(
            "Terpotong: panjang asli {orig_len} B, tersimpan {} B.",
            raw.len()
        ));
    }
    p
}

fn parse_dns_qname(payload: &[u8]) -> Option<String> {
    if payload.len() < 13 {
        return None;
    }
    let qdcount = u16::from_be_bytes([payload[4], payload[5]]);
    if qdcount == 0 {
        return None;
    }
    let mut i = 12usize;
    let mut labels = Vec::new();
    while i < payload.len() {
        let len = payload[i] as usize;
        if len == 0 {
            break;
        }
        if len & 0xC0 != 0 || i + 1 + len > payload.len() {
            return None;
        }
        let s = std::str::from_utf8(&payload[i + 1..i + 1 + len]).ok()?;
        labels.push(s);
        i += 1 + len;
        if labels.len() > 16 {
            return None;
        }
    }
    (!labels.is_empty()).then(|| labels.join("."))
}

fn parse_tls_sni(payload: &[u8]) -> Option<String> {
    // Passive read-only ClientHello SNI parse (no decryption/MITM).
    if payload.len() < 43 || payload[0] != 0x16 || payload[5] != 0x01 {
        return None;
    }
    let mut i = 43usize; // record(5) + hs(4) + ver(2) + random(32)
    if i >= payload.len() {
        return None;
    }
    let sid_len = payload[i] as usize;
    i += 1 + sid_len;
    if i + 2 > payload.len() {
        return None;
    }
    let cs_len = u16::from_be_bytes([payload[i], payload[i + 1]]) as usize;
    i += 2 + cs_len;
    if i >= payload.len() {
        return None;
    }
    let comp_len = payload[i] as usize;
    i += 1 + comp_len;
    if i + 2 > payload.len() {
        return None;
    }
    let ext_total = u16::from_be_bytes([payload[i], payload[i + 1]]) as usize;
    i += 2;
    let ext_end = (i + ext_total).min(payload.len());
    while i + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([payload[i], payload[i + 1]]);
        let ext_len = u16::from_be_bytes([payload[i + 2], payload[i + 3]]) as usize;
        i += 4;
        if i + ext_len > ext_end {
            break;
        }
        if ext_type == 0x0000 && ext_len >= 5 {
            let mut j = i + 2; // list len
            while j + 3 <= i + ext_len {
                let nt = payload[j];
                let nl = u16::from_be_bytes([payload[j + 1], payload[j + 2]]) as usize;
                j += 3;
                if j + nl > i + ext_len {
                    break;
                }
                if nt == 0 && nl > 0 {
                    return std::str::from_utf8(&payload[j..j + nl])
                        .ok()
                        .map(|s| s.to_string());
                }
                j += nl;
            }
        }
        i += ext_len;
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EthernetFrame<'a> {
    pub src_mac: [u8; 6],
    pub dst_mac: [u8; 6],
    pub ethertype: u16,
    pub payload: &'a [u8],
}

pub fn parse_ethernet_frame(raw: &[u8]) -> Option<EthernetFrame<'_>> {
    if raw.len() < 14 {
        return None;
    }
    let mut dst_mac = [0u8; 6];
    let mut src_mac = [0u8; 6];
    dst_mac.copy_from_slice(&raw[0..6]);
    src_mac.copy_from_slice(&raw[6..12]);
    let mut ethertype = u16::from_be_bytes([raw[12], raw[13]]);
    let mut off = 14usize;
    // Handle single 802.1Q VLAN tag cleanly.
    if ethertype == 0x8100 && raw.len() >= 18 {
        ethertype = u16::from_be_bytes([raw[16], raw[17]]);
        off = 18;
    }
    Some(EthernetFrame {
        src_mac,
        dst_mac,
        ethertype,
        payload: &raw[off..],
    })
}

pub fn format_mac(mac: [u8; 6]) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
    )
}

pub fn parse_mac_bytes(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.split([':', '-']).collect();
    if parts.len() != 6 {
        return None;
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return None;
        }
        out[i] = u8::from_str_radix(p, 16).ok()?;
    }
    Some(out)
}

/// Passively extract DHCPv4 Option 12 (Host Name) from an IPv4 UDP port 67/68 packet payload.
pub fn parse_dhcp_hostname(ip_payload: &[u8]) -> Option<String> {
    if ip_payload.len() < 28 || (ip_payload[0] >> 4) != 4 || ip_payload[9] != 17 {
        return None;
    }
    let ihl = ((ip_payload[0] & 0x0F) as usize) * 4;
    if ihl < 20 || ip_payload.len() < ihl + 8 {
        return None;
    }
    let udp = &ip_payload[ihl..];
    let src_p = u16::from_be_bytes([udp[0], udp[1]]);
    let dst_p = u16::from_be_bytes([udp[2], udp[3]]);
    if !((src_p == 68 && dst_p == 67) || (src_p == 67 && dst_p == 68)) {
        return None;
    }
    let bootp = &udp[8..];
    if bootp.len() < 244 || bootp[0] != 1 {
        return None;
    }
    // DHCP magic cookie: 99.130.83.99
    if bootp[236..240] != [99, 130, 83, 99] {
        return None;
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
        i += 2;
        if i + len > bootp.len() {
            break;
        }
        if code == 12 && (1..=63).contains(&len) {
            let name = std::str::from_utf8(&bootp[i..i + len]).ok()?.trim();
            if !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b' '))
            {
                return Some(name.to_string());
            }
        }
        i += len;
    }
    None
}

/// Read all Enhanced Packet Blocks from any PCAPNG file (e.g. `pktmon etl2pcap` output),
/// normalizing timestamps to microseconds according to each IDB's `if_tsresol` (us or ns).
pub fn read_pcapng_packets(
    path: &Path,
    mut on_pkt: impl FnMut(i64, u32, u16, &[u8]),
) -> std::io::Result<u64> {
    let mut f = File::open(path)?;
    let mut hdr = [0u8; 8];
    let mut ifaces: Vec<(u16, f64)> = Vec::new(); // (link_type, ticks_per_microsecond)
    let mut count = 0u64;
    let mut big_endian = false;
    let ru32 = |b: &[u8], be: bool| -> u32 {
        let a = [b[0], b[1], b[2], b[3]];
        if be { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) }
    };
    let ru16 = |b: &[u8], be: bool| -> u16 {
        let a = [b[0], b[1]];
        if be { u16::from_be_bytes(a) } else { u16::from_le_bytes(a) }
    };
    loop {
        match f.read_exact(&mut hdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let raw_type = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        if raw_type == SHB_TYPE {
            // `hdr` already holds block_type (0..4) + total_len (4..8). Read byte-order magic (4 bytes).
            let mut shb_magic = [0u8; 4];
            f.read_exact(&mut shb_magic)?;
            let magic_le = u32::from_le_bytes(shb_magic);
            big_endian = magic_le != BYTE_ORDER_MAGIC;
            let total = ru32(&hdr[4..8], big_endian) as usize;
            if total < 28 || total > 16 * 1024 * 1024 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "SHB PCAPNG tidak valid.",
                ));
            }
            let skip = (total - 12) as i64;
            f.seek(SeekFrom::Current(skip))?;
            ifaces.clear();
            continue;
        }
        let btype = ru32(&hdr[0..4], big_endian);
        let total = ru32(&hdr[4..8], big_endian) as usize;
        if total < 12 || total > 4 * 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Header blok PCAPNG tidak valid.",
            ));
        }
        let mut body = vec![0u8; total - 8];
        f.read_exact(&mut body)?;
        match btype {
            IDB_TYPE if body.len() >= 12 => {
                let link_type = ru16(&body[0..2], big_endian);
                let mut scale_to_us = 1.0f64; // default 10^-6 s = 1 us
                let mut off = 8usize;
                let end = body.len().saturating_sub(4);
                while off + 4 <= end {
                    let opt_code = ru16(&body[off..off + 2], big_endian);
                    let opt_len = ru16(&body[off + 2..off + 4], big_endian) as usize;
                    off += 4;
                    if opt_code == 0 || off + opt_len > end {
                        break;
                    }
                    if opt_code == 9 && opt_len >= 1 {
                        let r = body[off];
                        if r & 0x80 == 0 {
                            let exp = r as i32;
                            scale_to_us = 10f64.powi(6 - exp);
                        } else {
                            let exp = (r & 0x7F) as i32;
                            scale_to_us = 1_000_000.0 / 2f64.powi(exp);
                        }
                    }
                    off += opt_len + pad4(opt_len);
                }
                ifaces.push((link_type, scale_to_us));
            }
            EPB_TYPE if body.len() >= 24 => {
                let if_id = ru32(&body[0..4], big_endian) as usize;
                let ts_high = ru32(&body[4..8], big_endian) as u64;
                let ts_low = ru32(&body[8..12], big_endian) as u64;
                let cap_len = ru32(&body[12..16], big_endian) as usize;
                let orig_len = ru32(&body[16..20], big_endian);
                if cap_len <= 262_144 && 20 + cap_len <= body.len().saturating_sub(4) {
                    let (lt, scale_to_us) = ifaces.get(if_id).copied().unwrap_or((LINKTYPE_ETHERNET, 1.0));
                    let raw_ts = ((ts_high << 32) | ts_low) as f64;
                    let ts_us = (raw_ts * scale_to_us).round() as i64;
                    on_pkt(ts_us, orig_len, lt, &body[20..20 + cap_len]);
                    count += 1;
                }
            }
            _ => {}
        }
    }
    Ok(count)
}

/// Build a tiny synthetic IPv4/UDP packet for unit tests and UI simulation.
pub fn build_synthetic_ipv4_udp(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> Vec<u8> {
    let udp_len = (8 + payload.len()) as u16;
    let ip_len = 20 + udp_len;
    let mut pkt = Vec::with_capacity(ip_len as usize);
    pkt.extend_from_slice(&[
        0x45, 0x00,
        (ip_len >> 8) as u8, ip_len as u8,
        0x12, 0x34, 0x40, 0x00,
        64, 17, 0x00, 0x00,
    ]);
    pkt.extend_from_slice(&src.octets());
    pkt.extend_from_slice(&dst.octets());
    pkt.extend_from_slice(&src_port.to_be_bytes());
    pkt.extend_from_slice(&dst_port.to_be_bytes());
    pkt.extend_from_slice(&udp_len.to_be_bytes());
    pkt.extend_from_slice(&[0x00, 0x00]);
    pkt.extend_from_slice(payload);
    pkt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcapng_roundtrip_and_parse_and_hex() {
        let dir = std::env::temp_dir().join(format!("sorela-pcap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seg = dir.join("seg-test.sng");
        let mut f = File::create(&seg).unwrap();
        let mut off = 0u64;
        off += write_shb(&mut f).unwrap();
        off += write_idb(&mut f, LINKTYPE_RAW, 65535).unwrap();
        let pkt = build_synthetic_ipv4_udp(
            Ipv4Addr::new(192, 168, 137, 12),
            Ipv4Addr::new(203, 0, 113, 20),
            50000,
            443,
            b"synthetic-encrypted-payload",
        );
        let ts_us = 1_767_000_000_123_456i64;
        write_epb(&mut f, ts_us, &pkt, 1250).unwrap();
        drop(f);

        let (r_ts, r_orig, r_data) = read_epb_at(&seg, off).unwrap();
        assert_eq!(r_ts, ts_us);
        assert_eq!(r_orig, 1250);
        assert_eq!(r_data, pkt);
        let parsed = parse_packet_summary(&r_data, r_orig, LINKTYPE_RAW);
        assert_eq!(parsed.src_ip, "192.168.137.12");
        assert_eq!(parsed.dst_ip, "203.0.113.20");
        assert_eq!(parsed.dst_port, 443);
        assert_eq!(parsed.proto, "UDP");
        assert!(parsed.truncated);
        assert!(parsed.encrypted);
        let hx = format_hex_dump(&r_data, 32);
        assert!(hx.contains("0000  45 00"));

        let out = dir.join("export.pcapng");
        let mut fo = File::create(&out).unwrap();
        write_shb(&mut fo).unwrap();
        write_idb(&mut fo, LINKTYPE_RAW, 65535).unwrap();
        let (cnt, mn, mx) = copy_epbs_from_segment(&seg, &mut fo).unwrap();
        assert_eq!(cnt, 1);
        assert_eq!(mn, Some(ts_us));
        assert_eq!(mx, Some(ts_us));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
