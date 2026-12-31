//! The worker owns its WinRT apartment. No PowerShell child processes or UI waits.
use super::{HotspotState, HotspotStatusView, interfaces};
use crate::network::core::HotspotClientInfo;
use windows::{
    Networking::{
        Connectivity::NetworkInformation,
        NetworkOperators::{
            NetworkOperatorTetheringManager as Manager, TetheringOperationStatus,
            TetheringOperationalState as State,
        },
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

fn manager() -> Result<Manager, String> {
    let profile = NetworkInformation::GetInternetConnectionProfile()
        .map_err(|_| "Profil internet Windows tidak tersedia.".to_string())?;
    Manager::CreateFromConnectionProfile(&profile)
        .map_err(|e| format!("Hotspot tidak tersedia. {e}"))
}

fn device(
    name: String,
    ip: Option<String>,
    mac: Option<String>,
    inferred: bool,
) -> HotspotClientInfo {
    HotspotClientInfo {
        connection_id: String::new(),
        display_name: name,
        ip,
        mac,
        connected_since: chrono::Utc::now().timestamp(),
        rx_bytes: None,
        tx_bytes: None,
        authorized: false,
        needs_reconfirm: inferred,
        active_session_id: None,
    }
}

fn mac_key(s: &str) -> String {
    s.chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn merge_neighbors(status: &mut HotspotStatusView, peers: Vec<(String, String)>) {
    if status.state != Some(HotspotState::On) {
        return;
    }
    let mut inferred = false;
    for (mac, ip) in peers {
        let key = mac_key(&mac);
        if let Some(client) = status
            .clients
            .iter_mut()
            .find(|c| c.mac.as_deref().is_some_and(|m| mac_key(m) == key))
        {
            if client.ip.is_none() {
                client.ip = Some(ip);
            }
        } else if !status
            .clients
            .iter()
            .any(|c| c.ip.as_deref() == Some(ip.as_str()))
        {
            status.clients.push(device(
                "Perangkat Wi-Fi Direct".into(),
                Some(ip),
                Some(mac),
                true,
            ));
            inferred = true;
        }
    }
    if inferred {
        status.reason = "Sebagian perangkat terdeteksi lewat adaptor hotspot. Daftar dapat terlambat berubah saat perangkat diam atau terputus.".into();
    }
    if !status.clients.is_empty() {
        status.client_count = Some(
            status
                .client_count
                .unwrap_or(0)
                .max(status.clients.len() as u32),
        );
    }
}

fn merge_link(result: &mut HotspotStatusView, observed: Option<interfaces::HotspotLink>) {
    if let Some(link) = observed {
        result.counters = Some(link.counters);
        merge_neighbors(result, link.peers);
        if link.inconclusive && result.clients.is_empty() && result.client_count.unwrap_or(0) == 0 {
            result.client_count = None;
            result.reason="Windows sedang memeriksa sambungan perangkat. Jumlah klien belum dapat dipastikan.".into();
        }
    } else {
        merge_neighbors(result, Vec::new());
        if result.clients.is_empty() && result.client_count.unwrap_or(0) == 0 {
            result.reason =
                "Windows belum melaporkan klien dan adaptor hotspot belum dapat diverifikasi."
                    .into();
            result.client_count = None;
        }
    }
}

fn status(tm: &Manager) -> Result<HotspotStatusView, String> {
    let (state, raw) = match tm.TetheringOperationalState().map_err(|e| e.to_string())? {
        State::On => (HotspotState::On, "On"),
        State::Off => (HotspotState::Off, "Off"),
        State::InTransition => (HotspotState::InTransition, "InTransition"),
        _ => (HotspotState::Unknown, "Unknown"),
    };
    let mut result = HotspotStatusView {
        state: Some(state),
        state_raw: raw.into(),
        control_supported: matches!(state, HotspotState::On | HotspotState::Off),
        client_count: (state == HotspotState::Off).then_some(0),
        max_clients: tm.MaxClientCount().ok().filter(|&n| n > 0),
        ..Default::default()
    };
    if state != HotspotState::On {
        return Ok(result);
    }
    result.client_count = tm.ClientCount().ok();
    if let Ok(clients) = tm.GetTetheringClients() {
        for c in clients {
            let mac = c
                .MacAddress()
                .ok()
                .map(|v| v.to_string())
                .filter(|s| !s.is_empty());
            let mut ip = None;
            let mut name = None;
            if let Ok(names) = c.HostNames() {
                for host in names {
                    if let Ok(value) = host.DisplayName() {
                        let text = value.to_string();
                        if text.parse::<std::net::IpAddr>().is_ok() {
                            if ip.is_none() || text.parse::<std::net::Ipv4Addr>().is_ok() {
                                ip = Some(text);
                            }
                        } else if !text.is_empty() {
                            name = Some(text);
                        }
                    }
                }
            }
            result.clients.push(device(
                name.unwrap_or_else(|| "Perangkat hotspot".into()),
                ip,
                mac,
                false,
            ));
        }
    } else {
        result.reason = "Windows belum menyediakan identitas klien hotspot.".into();
    }
    merge_link(&mut result, interfaces::hotspot_link());
    Ok(result)
}

pub fn read_or_change(target: Option<bool>) -> Result<HotspotStatusView, String> {
    // windows-rs caches agile activation factories process-wide. The last worker
    // leaving its apartment must not tear down the MTA before a replacement
    // worker reuses a cached factory. Hold one MTA reference until process exit.
    static MTA: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    MTA.get_or_init(|| {
        unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() }
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
    .clone()?;
    thread_local! {
        static APARTMENT: Result<Apartment, String> = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map(|_| Apartment).map_err(|e| e.to_string());
    }
    APARTMENT.with(|result| result.as_ref().map(|_| ()).map_err(Clone::clone))?;
    let tm = manager()?;
    if let Some(enable) = target {
        let op = if enable {
            tm.StartTetheringAsync()
        } else {
            tm.StopTetheringAsync()
        }
        .map_err(|e| e.to_string())?;
        let start = std::time::Instant::now();
        while op.Status().map_err(|e| e.to_string())?.0 == 0 {
            if start.elapsed() >= std::time::Duration::from_secs(15) {
                let _ = op.Cancel();
                return Err(
                    "Windows belum menyelesaikan perubahan hotspot. Periksa status kembali.".into(),
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        let response = op.GetResults().map_err(|e| e.to_string())?;
        let code = response.Status().map_err(|e| e.to_string())?;
        if code != TetheringOperationStatus::Success
            && !(enable && code == TetheringOperationStatus::AlreadyOn)
        {
            return Err(format!(
                "Kontrol hotspot gagal ({}). {}",
                code.0,
                response.AdditionalErrorMessage().unwrap_or_default()
            ));
        }
    }
    status(&tm)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incomplete_neighbor_is_not_a_confirmed_zero_or_an_authorized_client() {
        let link = |inconclusive| {
            Some(interfaces::HotspotLink {
                counters: crate::network::core::HotspotCounters {
                    luid: 1,
                    incoming: 9,
                    outgoing: 10,
                },
                peers: Vec::new(),
                inconclusive,
            })
        };
        let mut status = HotspotStatusView {
            state: Some(HotspotState::On),
            client_count: Some(0),
            ..Default::default()
        };
        merge_link(&mut status, link(false));
        assert_eq!(status.client_count, Some(0));
        merge_link(&mut status, link(true));
        assert_eq!(status.client_count, None);
        assert!(status.clients.is_empty());
        assert!(status.counters.is_some());
        status.client_count = Some(1);
        merge_link(&mut status, link(true));
        assert_eq!(status.client_count, Some(1));
    }

    #[test]
    fn wifi_direct_repairs_zero_and_deduplicates_by_mac() {
        let mut s = HotspotStatusView {
            state: Some(HotspotState::On),
            client_count: Some(0),
            ..Default::default()
        };
        let rows = vec![("AA:BB:CC:11:22:33".to_string(), "192.168.77.2".to_string())];
        merge_neighbors(&mut s, rows.clone());
        assert_eq!(s.client_count, Some(1));
        assert!(!s.clients[0].authorized);
        s.clients[0].mac = Some("aa-bb-cc-11-22-33".into());
        s.clients[0].ip = None;
        merge_neighbors(&mut s, rows.clone());
        assert_eq!(s.clients.len(), 1);
        assert_eq!(s.clients[0].ip.as_deref(), Some("192.168.77.2"));
        s.clients.clear();
        s.state = Some(HotspotState::Off);
        merge_neighbors(&mut s, rows);
        assert!(s.clients.is_empty());
    }
}
