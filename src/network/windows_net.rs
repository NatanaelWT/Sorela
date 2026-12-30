//! Real Windows network probes: capability matrix (Stage 1), WinRT Mobile Hotspot control/clients,
//! `GetExtendedTcpTable` / `GetExtendedUdpTable` laptop process-connection mapping,
//! and safe scoped Packet Monitor (`pktmon.exe`) command builder with guest-isolation enforcement.

#![allow(dead_code)]

use crate::network::core::{AdapterInfo, Capabilities, FlowView, HotspotState, HotspotStatusView, NETWORK_APP_VERSION, NETWORK_PROTO_VERSION, SourceKind};
#[cfg(not(feature = "ui-test"))]
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Probe real Windows runtime capabilities (read-only, zero elevation, zero packet sniffing).
pub fn probe_capabilities(service_connected: bool) -> Capabilities {
    #[cfg(not(feature = "ui-test"))]
    {
        let pktmon_available = Path::new(r"C:\Windows\System32\PktMon.exe").exists()
            || Path::new(r"C:\WINDOWS\system32\PktMon.exe").exists();
        let tshark_available = Path::new(r"C:\Program Files\Wireshark\tshark.exe").exists();
        let is_admin = check_is_admin();
        let win_ver = query_windows_version();
        let adapters = query_adapters();
        let winrt_ok = check_winrt_tethering_available();

        let mut limitations = Vec::new();
        if !is_admin && !service_connected {
            limitations.push("Sorela Network Service belum terpasang atau tidak terhubung (berjalan sebagai pengguna biasa).".into());
        }
        if !pktmon_available {
            limitations.push("Packet Monitor (PktMon.exe) tidak ditemukan pada instalasi Windows ini.".into());
        }
        limitations.push("Pemisahan trafik tamu hotspot pada adaptor Wi-Fi Direct belum terverifikasi di perangkat fisik (butuh 2 HP uji + layanan admin).".into());
        limitations.push("Konten HTTPS terenkripsi tidak dapat dibaca; nama aplikasi di HP tidak ditebak tanpa bukti.".into());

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
            laptop_capture: pktmon_available && (is_admin || service_connected),
            hotspot_isolation_verified: false, // Honest: requires live 2-phone Stage 1 test!
            full_packet_capture: pktmon_available && (is_admin || service_connected),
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
            return Err("Identitas MAC/IP perangkat tidak tersedia untuk membatasi filter di sumber.".into());
        }
        return Ok(args);
    }
    Ok(vec!["start".into(), "--capture".into(), "--pkt-size".into(), "0".into()])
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
        let script = r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$cp=[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime]::GetInternetConnectionProfile()
if($null -eq $cp){ @{ok=$false;state='Unknown';reason='Tidak ada profil koneksi internet aktif.'} | ConvertTo-Json -Compress; exit 0 }
$tm=[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime]::CreateFromConnectionProfile($cp)
$cl=@()
foreach($c in $tm.GetTetheringClients()){
  $cl += @{ name=$c.HostNames -join ', '; mac=$c.MacAddress }
}
@{ok=$true;state=$tm.TetheringOperationalState.ToString();count=[int]$tm.ClientCount;max=[int]$tm.MaxClientCount;clients=$cl} | ConvertTo-Json -Compress -Depth 4
"#;
        match run_ps(script) {
            Ok(out) => parse_hotspot_json(&out),
            Err(e) => HotspotStatusView {
                state: Some(HotspotState::Unknown),
                state_raw: "Unknown".into(),
                client_count: None,
                max_clients: None,
                control_supported: false,
                reason: e,
                clients: Vec::new(),
            },
        }
    }
}

pub fn set_hotspot_enabled(enable: bool) -> Result<HotspotStatusView, String> {
    #[cfg(any(not(target_os = "windows"), feature = "ui-test"))]
    {
        return Ok(HotspotStatusView {
            state: Some(if enable { HotspotState::On } else { HotspotState::Off }),
            state_raw: if enable { "On" } else { "Off" }.into(),
            client_count: Some(0),
            max_clients: Some(8),
            control_supported: true,
            reason: String::new(),
            clients: Vec::new(),
        });
    }
    #[cfg(all(target_os = "windows", not(feature = "ui-test")))]
    {
        let call = if enable { "StartTetheringAsync()" } else { "StopTetheringAsync()" };
        let script = format!(
            r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask=([System.WindowsRuntimeSystemExtensions].GetMethods()|?{{$_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'}})[0]
$cp=[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime]::GetInternetConnectionProfile()
if($null -eq $cp){{ throw 'Tidak ada koneksi internet aktif untuk Mobile Hotspot.' }}
$tm=[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime]::CreateFromConnectionProfile($cp)
$op=$tm.{call}
$netTask=$asTask.MakeGenericMethod([Windows.Networking.NetworkOperators.NetworkOperatorTetheringOperationResult]).Invoke($null,@($op))
$netTask.Wait(15000)|Out-Null
$res=$netTask.Result
@{{ok=($res.Status.ToString() -eq 'Success');status=$res.Status.ToString();msg=$res.AdditionalErrorMessage;state=$tm.TetheringOperationalState.ToString();count=[int]$tm.ClientCount;max=[int]$tm.MaxClientCount}} | ConvertTo-Json -Compress
"#
        );
        let raw = run_ps(&script)?;
        let v: serde_json::Value = serde_json::from_str(raw.trim()).map_err(|_| "Respons hotspot Windows tidak valid.".to_string())?;
        if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
            let st = v.get("status").and_then(|x| x.as_str()).unwrap_or("Gagal");
            let msg = v.get("msg").and_then(|x| x.as_str()).unwrap_or("");
            return Err(format!("Kontrol hotspot gagal ({st}). {msg}").trim().to_string());
        }
        Ok(query_hotspot_status())
    }
}

fn parse_hotspot_json(raw: &str) -> HotspotStatusView {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
        return HotspotStatusView {
            state: Some(HotspotState::Unknown),
            state_raw: "Unknown".into(),
            control_supported: false,
            reason: "Respons status hotspot tidak terbaca.".into(),
            ..Default::default()
        };
    };
    if v.get("ok").and_then(|x| x.as_bool()) != Some(true) {
        return HotspotStatusView {
            state: Some(HotspotState::Unsupported),
            state_raw: v.get("state").and_then(|x| x.as_str()).unwrap_or("Unknown").into(),
            control_supported: false,
            reason: v.get("reason").and_then(|x| x.as_str()).unwrap_or("Hotspot tidak tersedia.").into(),
            ..Default::default()
        };
    }
    let sr = v.get("state").and_then(|x| x.as_str()).unwrap_or("Unknown");
    let state = match sr {
        "On" => HotspotState::On,
        "Off" => HotspotState::Off,
        "InTransition" => HotspotState::InTransition,
        _ => HotspotState::Unknown,
    };
    let mut clients = Vec::new();
    if let Some(arr) = v.get("clients").and_then(|x| x.as_array()) {
        for c in arr {
            let name = c.get("name").and_then(|x| x.as_str()).unwrap_or("").trim();
            let mac = c.get("mac").and_then(|x| x.as_str()).unwrap_or("").trim();
            clients.push(crate::network::core::HotspotClientInfo {
                connection_id: String::new(),
                display_name: if name.is_empty() {
                    format!("Perangkat ({mac})")
                } else {
                    name.to_string()
                },
                ip: None,
                mac: (!mac.is_empty()).then(|| mac.to_string()),
                connected_since: chrono::Utc::now().timestamp(),
                rx_bytes: None,
                tx_bytes: None,
                authorized: false,
                needs_reconfirm: false,
                active_session_id: None,
            });
        }
    }
    HotspotStatusView {
        state: Some(state),
        state_raw: sr.into(),
        client_count: v.get("count").and_then(|x| x.as_u64()).map(|x| x as u32),
        max_clients: v.get("max").and_then(|x| x.as_u64()).map(|x| x as u32),
        control_supported: true,
        reason: String::new(),
        clients,
    }
}

/// Real Win32 `GetExtendedTcpTable` & `GetExtendedUdpTable` mapping active laptop connections
/// to their owning process executable (never guesses UDP or inaccessible PIDs!).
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
    #[cfg(target_os = "windows")]
    {
        if let Ok(out) = run_ps("[System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value") {
            let s = out.trim();
            if s.starts_with("S-1-") {
                return s.to_string();
            }
        }
    }
    std::env::var("USERNAME").unwrap_or_else(|_| "default".into())
}

fn check_is_admin() -> bool {
    #[cfg(target_os = "windows")]
    {
        let script = "([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)";
        run_ps(script).is_ok_and(|s| s.trim().eq_ignore_ascii_case("true"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

fn query_windows_version() -> String {
    run_ps("[System.Environment]::OSVersion.VersionString")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "Windows".into())
}

fn check_winrt_tethering_available() -> bool {
    let script = "Add-Type -AssemblyName System.Runtime.WindowsRuntime; $null=[Windows.Networking.NetworkOperators.NetworkOperatorTetheringManager,Windows.Networking.NetworkOperators,ContentType=WindowsRuntime]; 'OK'";
    run_ps(script).is_ok_and(|s| s.trim() == "OK")
}

fn query_adapters() -> Vec<AdapterInfo> {
    let script = "Get-NetAdapter -ErrorAction SilentlyContinue | Select-Object Name,InterfaceDescription,Status,LinkSpeed,Virtual | ConvertTo-Json -Compress";
    let Ok(raw) = run_ps(script) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
        return Vec::new();
    };
    let arr: Vec<&serde_json::Value> = match &v {
        serde_json::Value::Array(a) => a.iter().collect(),
        serde_json::Value::Object(_) => vec![&v],
        _ => return Vec::new(),
    };
    arr.into_iter()
        .map(|o| AdapterInfo {
            name: o.get("Name").and_then(|x| x.as_str()).unwrap_or("").into(),
            description: o.get("InterfaceDescription").and_then(|x| x.as_str()).unwrap_or("").into(),
            status: o.get("Status").and_then(|x| x.as_str()).unwrap_or("").into(),
            link_speed: o.get("LinkSpeed").and_then(|x| x.as_str()).unwrap_or("").into(),
            is_virtual: o.get("Virtual").and_then(|x| x.as_bool()).unwrap_or(false),
        })
        .collect()
}

fn run_ps(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("Gagal menjalankan probe Windows: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { "Perintah Windows gagal.".into() } else { err });
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

#[cfg(all(target_os = "windows", not(feature = "ui-test")))]
mod win_iphlp {
    use crate::network::core::FlowView;
    use std::{collections::HashMap, ffi::c_void, net::Ipv4Addr, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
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

    pub fn read_tables(limit: usize) -> Vec<FlowView> {
        let now = chrono::Utc::now().timestamp();
        let mut cache = HashMap::new();
        let mut out = Vec::new();
        unsafe {
            // TCP IPv4
            let mut size = 0u32;
            let _ = GetExtendedTcpTable(null_mut(), &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0);
            if size >= 4 && size <= 16 * 1024 * 1024 {
                let mut buf = vec![0u8; size as usize];
                if GetExtendedTcpTable(buf.as_mut_ptr() as *mut c_void, &mut size, 0, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) == 0 {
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
                            app_name: app,
                            rx_bytes: None,
                            tx_bytes: None,
                            quality: "live_table".into(),
                        });
                    }
                }
            }

            // UDP IPv4 (process shown only if OS returns non-zero readable PID; no remote endpoint guessed!)
            let mut u_size = 0u32;
            let _ = GetExtendedUdpTable(null_mut(), &mut u_size, 0, AF_INET, UDP_TABLE_OWNER_PID, 0);
            if u_size >= 4 && u_size <= 8 * 1024 * 1024 && out.len() < limit {
                let mut ubuf = vec![0u8; u_size as usize];
                if GetExtendedUdpTable(ubuf.as_mut_ptr() as *mut c_void, &mut u_size, 0, AF_INET, UDP_TABLE_OWNER_PID, 0) == 0 {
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
    fn parses_hotspot_json_safely() {
        let v = parse_hotspot_json(r#"{"ok":true,"state":"On","count":1,"max":8,"clients":[{"name":"HP-Uji","mac":"AA:BB:CC:11:22:33"}]}"#);
        assert_eq!(v.state, Some(HotspotState::On));
        assert_eq!(v.client_count, Some(1));
        assert_eq!(v.clients[0].display_name, "HP-Uji");
        assert!(v.clients[0].rx_bytes.is_none()); // unmeasured, NOT fake 0!
    }
}
