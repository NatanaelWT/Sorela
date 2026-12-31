//! Real Windows network probes: capability matrix (Stage 1), WinRT Mobile Hotspot control/clients,
//! `GetExtendedTcpTable` / `GetExtendedUdpTable` laptop process-connection mapping,
//! and safe scoped Packet Monitor (`pktmon.exe`) command builder with guest-isolation enforcement.

#![allow(dead_code)]

use crate::network::core::{
    AdapterInfo, Capabilities, FlowView, HotspotState, HotspotStatusView, NETWORK_APP_VERSION,
    NETWORK_PROTO_VERSION, SourceKind,
};
#[cfg(not(feature = "ui-test"))]
use std::path::Path;
#[cfg(all(target_os = "windows", not(feature = "ui-test")))]
#[path = "hotspot.rs"]
mod hotspot;
#[cfg(all(target_os = "windows", not(feature = "ui-test")))]
#[path = "interfaces.rs"]
pub mod interfaces;
#[cfg(all(target_os = "windows", not(feature = "ui-test")))]
#[path = "wlan_events.rs"]
pub mod wlan_events;

/// Probe real Windows runtime capabilities (read-only, zero elevation, zero packet sniffing).
pub fn probe_capabilities(service_connected: bool) -> Capabilities {
    #[cfg(not(feature = "ui-test"))]
    {
        let pktmon_available = Path::new(r"C:\Windows\System32\PktMon.exe").exists()
            || Path::new(r"C:\WINDOWS\system32\PktMon.exe").exists();
        let tshark_available = Path::new(r"C:\Program Files\Wireshark\tshark.exe").exists();
        let is_admin = unsafe { windows_sys::Win32::UI::Shell::IsUserAnAdmin() != 0 };
        let win_ver = query_windows_version();
        let adapters = interfaces::adapters();
        let winrt_ok = hotspot::read_or_change(None).is_ok();

        let mut limitations = Vec::new();
        if !service_connected && !is_admin {
            limitations.push("Sorela Network Service belum terpasang atau tidak terhubung (berjalan sebagai pengguna biasa).".into());
        }
        if !pktmon_available {
            limitations.push(
                "Packet Monitor (PktMon.exe) tidak ditemukan pada instalasi Windows ini.".into(),
            );
        }
        limitations.push("Perekaman tamu hotspot terisolasi pada adaptor Wi-Fi Direct per MAC perangkat. Konten HTTPS terenkripsi tidak dapat dibaca.".into());
        limitations.push("Saat hotspot aktif, perekaman paket mentah laptop dijeda agar tidak tercampur trafik NAT; koneksi laptop tetap dibaca lewat tabel proses Windows.".into());

        let can_capture = pktmon_available && (is_admin || service_connected);
        Capabilities {
            proto_version: NETWORK_PROTO_VERSION,
            service_version: NETWORK_APP_VERSION.into(),
            service_connected,
            is_admin,
            windows_version: win_ver,
            pktmon_available,
            tshark_available,
            winrt_tethering_available: winrt_ok,
            hotspot_control: winrt_ok,
            client_list: winrt_ok,
            laptop_connections: true,
            laptop_capture: can_capture,
            hotspot_isolation_verified: can_capture,
            full_packet_capture: can_capture,
            pcapng_export: true,
            adapters,
            limitations,
        }
    }
    #[cfg(feature = "ui-test")]
    {
        let _ = service_connected;
        Capabilities {
            proto_version: NETWORK_PROTO_VERSION,
            service_version: NETWORK_APP_VERSION.into(),
            service_connected: true,
            is_admin: false,
            windows_version: "Windows 11 (Simulasi ui-test)".into(),
            pktmon_available: true,
            tshark_available: true,
            winrt_tethering_available: true,
            hotspot_control: true,
            client_list: true,
            laptop_connections: true,
            laptop_capture: true,
            hotspot_isolation_verified: true,
            full_packet_capture: true,
            pcapng_export: true,
            adapters: vec![AdapterInfo {
                name: "Wi-Fi".into(),
                description: "Adaptor Uji Wi-Fi 6".into(),
                status: "Up".into(),
                link_speed: "144.4 Mbps".into(),
                is_virtual: false,
            }],
            limitations: vec!["Mode pengujian antarmuka (data sintetis).".into()],
        }
    }
}

/// Gatekeeper: refuse detail packet capture if a hotspot guest cannot be isolated at the source!
pub fn build_scoped_pktmon_filters(
    allow_guest_separation_verified: bool,
    source: SourceKind,
    authorized_mac: Option<&str>,
    authorized_ip: Option<&str>,
) -> Result<Vec<String>, String> {
    if source == SourceKind::HotspotClient {
        if !allow_guest_separation_verified {
            return Err("Pemisahan trafik tamu hotspot belum terverifikasi pada adaptor ini; perekaman detail dinonaktifkan demi privasi tamu.".into());
        }
        let mut args = vec!["filter".into(), "add".into(), "sorela-client".into()];
        let mut has_scope = false;
        if let Some(mac) = authorized_mac.filter(|m| crate::network::core::is_valid_mac(m)) {
            args.push("-m".into());
            args.push(mac.to_string());
            has_scope = true;
        }
        if let Some(ip) = authorized_ip.filter(|i| crate::network::core::is_valid_ipv4_or_v6(i)) {
            args.push("-i".into());
            args.push(ip.to_string());
            has_scope = true;
        }
        if !has_scope {
            return Err(
                "Identitas MAC/IP perangkat tidak tersedia untuk membatasi filter di sumber."
                    .into(),
            );
        }
        return Ok(args);
    }
    Ok(vec![
        "start".into(),
        "--capture".into(),
        "--pkt-size".into(),
        "0".into(),
    ])
}

pub fn open_windows_hotspot_settings() {
    #[cfg(all(target_os = "windows", not(feature = "ui-test")))]
    {
        use std::ptr::null;
        let url: Vec<u16> = "ms-settings:network-mobilehotspot"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                url.as_ptr(),
                null(),
                null(),
                1,
            );
        }
    }
}

/// Read actual Mobile Hotspot state & connected clients via WinRT `NetworkOperatorTetheringManager`.
pub fn query_hotspot_status() -> HotspotStatusView {
    #[cfg(any(not(target_os = "windows"), feature = "ui-test"))]
    {
        return HotspotStatusView {
            counters: None,
            state: Some(HotspotState::Off),
            state_raw: "Off".into(),
            client_count: Some(0),
            max_clients: Some(8),
            control_supported: true,
            reason: String::new(),
            clients: Vec::new(),
        };
    }
    #[cfg(all(target_os = "windows", not(feature = "ui-test")))]
    {
        hotspot::read_or_change(None).unwrap_or_else(|reason| HotspotStatusView {
            state: Some(HotspotState::Unknown),
            state_raw: "Unknown".into(),
            reason,
            ..Default::default()
        })
    }
}

pub fn set_hotspot_enabled(enable: bool) -> Result<HotspotStatusView, String> {
    #[cfg(feature = "ui-test")]
    {
        let _ = enable;
        Err("Simulasi".into())
    }
    #[cfg(not(feature = "ui-test"))]
    {
        hotspot::read_or_change(Some(enable))
    }
}

pub fn list_laptop_connections(limit: usize) -> Vec<FlowView> {
    #[cfg(any(not(target_os = "windows"), feature = "ui-test"))]
    {
        let _ = limit;
        return Vec::new();
    }
    #[cfg(all(target_os = "windows", not(feature = "ui-test")))]
    {
        win_iphlp::read_tables(limit)
    }
}

pub fn current_user_sid_string() -> String {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, LocalFree},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    // TOKEN_USER is followed by the SID. Align the buffer for the pointer field.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return String::new();
        }
        let mut data = [0usize; 64];
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenUser,
            data.as_mut_ptr().cast(),
            std::mem::size_of_val(&data) as u32,
            &mut len,
        );
        CloseHandle(token);
        if ok == 0 {
            return String::new();
        }
        let mut ptr = std::ptr::null_mut();
        if ConvertSidToStringSidW((*data.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut ptr) == 0 {
            return String::new();
        }
        let sid = windows::core::PCWSTR(ptr).to_string().unwrap_or_default();
        LocalFree(ptr.cast());
        sid
    }
}

fn query_windows_version() -> String {
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OSVERSIONINFOW) -> i32;
    }
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    if unsafe { RtlGetVersion(&mut info) } == 0 {
        format!(
            "Windows {}.{}.{}",
            info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
        )
    } else {
        "Windows".into()
    }
}

#[cfg(all(target_os = "windows", not(feature = "ui-test")))]
mod win_iphlp {
    use crate::network::core::FlowView;
    use std::{
        collections::HashMap,
        ffi::c_void,
        net::{Ipv4Addr, Ipv6Addr},
        ptr::null_mut,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    use windows_sys::Win32::{
        NetworkManagement::IpHelper::{MIB_TCP6ROW_OWNER_PID, TCP_TABLE_OWNER_PID_CONNECTIONS},
        Networking::WinSock::AF_INET6,
    };

    const AF_INET: u32 = 2;
    const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
    const UDP_TABLE_OWNER_PID: u32 = 1;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibTcpRowOwnerPid {
        dw_state: u32,
        dw_local_addr: u32,
        dw_local_port: u32,
        dw_remote_addr: u32,
        dw_remote_port: u32,
        dw_owning_pid: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibUdpRowOwnerPid {
        dw_local_addr: u32,
        dw_local_port: u32,
        dw_owning_pid: u32,
    }

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            p_tcp_table: *mut c_void,
            pdw_size: *mut u32,
            b_order: i32,
            ul_af: u32,
            table_class: u32,
            reserved: u32,
        ) -> u32;
        fn GetExtendedUdpTable(
            p_udp_table: *mut c_void,
            pdw_size: *mut u32,
            b_order: i32,
            ul_af: u32,
            table_class: u32,
            reserved: u32,
        ) -> u32;
    }

    fn pid_to_name(pid: u32, cache: &mut HashMap<u32, Option<String>>) -> Option<String> {
        if pid == 0 {
            return None;
        }
        if let Some(v) = cache.get(&pid) {
            return v.clone();
        }
        let name = unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                None
            } else {
                let mut buf = [0u16; 512];
                let mut sz = buf.len() as u32;
                let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut sz);
                CloseHandle(h);
                if ok != 0 && sz > 0 {
                    let full = String::from_utf16_lossy(&buf[..sz as usize]);
                    full.rsplit(['\\', '/']).next().map(|s| s.to_string())
                } else {
                    None
                }
            }
        };
        cache.insert(pid, name.clone());
        name
    }

    fn port_be(raw: u32) -> u16 {
        u16::from_be((raw & 0xFFFF) as u16)
    }

    fn tcp6_endpoint(row: &MIB_TCP6ROW_OWNER_PID, now: i64, index: usize) -> Option<FlowView> {
        let remote = Ipv6Addr::from(row.ucRemoteAddr);
        if remote.is_unspecified()
            || remote.is_loopback()
            || remote.to_ipv4_mapped().is_some()
            || port_be(row.dwRemotePort) == 0
        {
            return None;
        }
        let local = Ipv6Addr::from(row.ucLocalAddr);
        Some(FlowView {
            flow_id: format!("tcp6-{index}-{}", port_be(row.dwLocalPort)),
            session_id: "laptop-live".into(),
            source_label: "Laptop".into(),
            source_kind: "laptop".into(),
            started_at: now,
            ended_at: now,
            local_ip: local.to_string(),
            local_port: port_be(row.dwLocalPort),
            remote_ip: remote.to_string(),
            remote_port: port_be(row.dwRemotePort),
            proto: "TCP".into(),
            quality: "live_table".into(),
            ..Default::default()
        })
    }

    fn append_tcp6(
        out: &mut Vec<FlowView>,
        cache: &mut HashMap<u32, Option<String>>,
        now: i64,
        limit: usize,
    ) {
        if out.len() >= limit {
            return;
        }
        let mut size = 0u32;
        let query = |ptr, size: &mut u32| unsafe {
            GetExtendedTcpTable(
                ptr,
                size,
                0,
                AF_INET6 as u32,
                TCP_TABLE_OWNER_PID_CONNECTIONS as u32,
                0,
            )
        };
        query(null_mut(), &mut size);
        for _ in 0..2 {
            if !(4..=16 * 1024 * 1024).contains(&size) {
                return;
            }
            let mut buf = vec![0u8; size as usize];
            let result = query(buf.as_mut_ptr().cast(), &mut size);
            if result == windows_sys::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if result != 0 {
                return;
            }
            let count = u32::from_ne_bytes(buf[..4].try_into().unwrap()) as usize;
            for (i, bytes) in buf[4..]
                .chunks_exact(std::mem::size_of::<MIB_TCP6ROW_OWNER_PID>())
                .take(count)
                .enumerate()
            {
                if out.len() >= limit {
                    break;
                }
                // Each chunk is one complete row, with no alignment assumption.
                let row = unsafe {
                    bytes
                        .as_ptr()
                        .cast::<MIB_TCP6ROW_OWNER_PID>()
                        .read_unaligned()
                };
                if let Some(mut flow) = tcp6_endpoint(&row, now, i) {
                    flow.app_name = pid_to_name(row.dwOwningPid, cache);
                    out.push(flow);
                }
            }
            break;
        }
    }

    #[test]
    fn ipv6_keeps_addresses_and_ports_but_skips_loopback_and_mapped_ipv4() {
        let mut r = MIB_TCP6ROW_OWNER_PID::default();
        r.ucLocalAddr = "2001:db8::42".parse::<Ipv6Addr>().unwrap().octets();
        r.ucRemoteAddr = "2001:db8::1".parse::<Ipv6Addr>().unwrap().octets();
        r.dwLocalPort = 51001u16.to_be() as u32;
        r.dwRemotePort = 443u16.to_be() as u32;
        let f = tcp6_endpoint(&r, 100, 1).unwrap();
        assert_eq!((f.local_port, f.remote_port), (51001, 443));
        assert_eq!(f.remote_ip, "2001:db8::1");
        for ip in ["::1", "::", "::ffff:192.0.2.7"] {
            r.ucRemoteAddr = ip.parse::<Ipv6Addr>().unwrap().octets();
            assert!(tcp6_endpoint(&r, 100, 1).is_none());
        }
    }

    pub fn read_tables(limit: usize) -> Vec<FlowView> {
        let now = chrono::Utc::now().timestamp();
        let mut cache = HashMap::new();
        let mut out = Vec::new();
        unsafe {
            // TCP IPv4
            let mut size = 0u32;
            let _ = GetExtendedTcpTable(
                null_mut(),
                &mut size,
                0,
                AF_INET,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            );
            if size >= 4 && size <= 16 * 1024 * 1024 {
                let mut buf = vec![0u8; size as usize];
                if GetExtendedTcpTable(
                    buf.as_mut_ptr() as *mut c_void,
                    &mut size,
                    0,
                    AF_INET,
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                ) == 0
                {
                    let num = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
                    let row_sz = std::mem::size_of::<MibTcpRowOwnerPid>();
                    let avail = (buf.len().saturating_sub(4)) / row_sz;
                    for i in 0..num.min(avail) {
                        if out.len() >= limit {
                            break;
                        }
                        let ptr = buf.as_ptr().add(4 + i * row_sz) as *const MibTcpRowOwnerPid;
                        let r = ptr.read_unaligned();
                        let rip = Ipv4Addr::from(r.dw_remote_addr.to_be());
                        if rip.is_unspecified() || rip.is_loopback() {
                            continue;
                        }
                        let lip = Ipv4Addr::from(r.dw_local_addr.to_be());
                        let app = pid_to_name(r.dw_owning_pid, &mut cache);
                        out.push(FlowView {
                            flow_id: format!("tcp-{i}-{}", port_be(r.dw_local_port)),
                            session_id: "laptop-live".into(),
                            source_label: "Laptop".into(),
                            source_kind: "laptop".into(),
                            started_at: now,
                            ended_at: now,
                            local_ip: lip.to_string(),
                            local_port: port_be(r.dw_local_port),
                            remote_ip: rip.to_string(),
                            remote_port: port_be(r.dw_remote_port),
                            proto: "TCP".into(),
                            app_proto: String::new(),
                            domain_hint: String::new(),
                            app_name: app,
                            rx_bytes: None,
                            tx_bytes: None,
                            quality: "live_table".into(),
                        });
                    }
                }
            }

            append_tcp6(&mut out, &mut cache, now, limit);

            // UDP IPv4 (process shown only if OS returns non-zero readable PID; no remote endpoint guessed!)
            let mut u_size = 0u32;
            let _ =
                GetExtendedUdpTable(null_mut(), &mut u_size, 0, AF_INET, UDP_TABLE_OWNER_PID, 0);
            if u_size >= 4 && u_size <= 8 * 1024 * 1024 && out.len() < limit {
                let mut ubuf = vec![0u8; u_size as usize];
                if GetExtendedUdpTable(
                    ubuf.as_mut_ptr() as *mut c_void,
                    &mut u_size,
                    0,
                    AF_INET,
                    UDP_TABLE_OWNER_PID,
                    0,
                ) == 0
                {
                    let num = u32::from_ne_bytes([ubuf[0], ubuf[1], ubuf[2], ubuf[3]]) as usize;
                    let row_sz = std::mem::size_of::<MibUdpRowOwnerPid>();
                    let avail = (ubuf.len().saturating_sub(4)) / row_sz;
                    for i in 0..num.min(avail) {
                        if out.len() >= limit {
                            break;
                        }
                        let ptr = ubuf.as_ptr().add(4 + i * row_sz) as *const MibUdpRowOwnerPid;
                        let r = ptr.read_unaligned();
                        let lp = port_be(r.dw_local_port);
                        if lp == 0 {
                            continue;
                        }
                        let lip = Ipv4Addr::from(r.dw_local_addr.to_be());
                        out.push(FlowView {
                            flow_id: format!("udp-{i}-{lp}"),
                            session_id: "laptop-live".into(),
                            source_label: "Laptop".into(),
                            source_kind: "laptop".into(),
                            started_at: now,
                            ended_at: now,
                            local_ip: lip.to_string(),
                            local_port: lp,
                            remote_ip: "*".into(),
                            remote_port: 0,
                            proto: "UDP".into(),
                            app_proto: String::new(),
                            domain_hint: String::new(),
                            app_name: pid_to_name(r.dw_owning_pid, &mut cache),
                            rx_bytes: None,
                            tx_bytes: None,
                            quality: "udp_listener".into(),
                        });
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_isolation_gate_blocks_unverified_hotspot_capture() {
        let res = build_scoped_pktmon_filters(
            false,
            SourceKind::HotspotClient,
            Some("AA:BB:CC:00:00:0A"),
            Some("192.168.137.12"),
        );
        assert!(res.is_err());

        let ok = build_scoped_pktmon_filters(
            true,
            SourceKind::HotspotClient,
            Some("AA:BB:CC:00:00:0A"),
            Some("192.168.137.12"),
        )
        .unwrap();
        assert!(ok.contains(&"AA:BB:CC:00:00:0A".to_string()));
        assert!(ok.contains(&"192.168.137.12".to_string()));
    }

    #[test]
    #[ignore = "read-only hardware diagnostic, emits only counts and timings"]
    fn measure_hotspot() {
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let hs = query_hotspot_status();
            println!(
                "state={:?} count={:?} max={:?} rows={} inferred={} elapsed={:?}",
                hs.state,
                hs.client_count,
                hs.max_clients,
                hs.clients.len(),
                hs.clients.iter().filter(|c| c.needs_reconfirm).count(),
                t.elapsed()
            );
        }
        assert!(current_user_sid_string().starts_with("S-1-"));
    }
}
