//! Read-only views of local interface counters, WLAN adapter metadata, and the Windows neighbor cache.
//! Never scans the LAN. Uses the single active private hotspot adapter and keeps NUD `Stale` peers stable.
use super::AdapterInfo;
use crate::network::core::HotspotCounters;
use std::net::Ipv4Addr;
use windows_sys::Win32::{
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::{
        AF_INET, IpDadStatePreferred, NlnsDelay, NlnsIncomplete, NlnsProbe, NlnsReachable,
        NlnsStale, NlnsUnreachable,
    },
};

struct MibAllocation(*const std::ffi::c_void);
impl Drop for MibAllocation {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0) }
    }
}

macro_rules! mib_rows {
    ($table:ident, $query:expr, $ty:ty, $fallback:expr) => {
        let mut $table: *mut $ty = std::ptr::null_mut();
        if unsafe { $query } != 0 || $table.is_null() {
            return $fallback;
        }
        let _guard = MibAllocation($table.cast());
        let $table = unsafe {
            std::slice::from_raw_parts(
                std::ptr::addr_of!((*$table).Table[0]),
                (*$table).NumEntries as usize,
            )
        };
    };
}

pub fn visit(mut visitor: impl FnMut(&MIB_IF_ROW2)) {
    mib_rows!(table, GetIfTable2(&mut table), MIB_IF_TABLE2, ());
    for row in table {
        visitor(row);
    }
}

pub fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&v| v == 0).unwrap_or(s.len())])
}

pub fn format_guid(g: &windows_sys::core::GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

fn format_mac(raw: &[u8]) -> String {
    raw.iter()
        .take(6)
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

pub fn adapters() -> Vec<AdapterInfo> {
    let mut list = Vec::new();
    visit(|r| {
        let description = wide(&r.Description);
        list.push(AdapterInfo {
            name: wide(&r.Alias),
            is_virtual: r.InterfaceAndOperStatusFlags._bitfield & 1 == 0,
            description,
            status: if r.OperStatus == IfOperStatusUp {
                "Up"
            } else {
                "Down"
            }
            .into(),
            link_speed: if r.ReceiveLinkSpeed == u64::MAX {
                String::new()
            } else {
                format!("{} Mbps", r.ReceiveLinkSpeed / 1_000_000)
            },
        });
    });
    list
}

#[derive(Clone, Debug)]
pub struct AdapterMeta {
    pub if_index: u32,
    pub alias: String,
    pub description: String,
    pub guid: String,
    pub mac: String,
    pub luid: u64,
    pub counters: HotspotCounters,
}

pub fn hotspot_adapter_meta() -> Option<AdapterMeta> {
    let (idx, _gw, _prefix, meta) = hotspot_gateway()?;
    let _ = idx;
    Some(meta)
}

/// Active physical uplink adapter (Wi-Fi or Ethernet, excluding virtual/tunnel/hotspot adapters).
pub fn primary_uplink_adapter() -> Option<AdapterMeta> {
    let mut best: Option<(u64, AdapterMeta)> = None;
    visit(|r| {
        if matches!(r.Type, 6 | 71)
            && r.OperStatus == IfOperStatusUp
            && r.InterfaceAndOperStatusFlags._bitfield & 1 != 0
            && r.PhysicalAddressLength == 6
        {
            let desc = wide(&r.Description);
            let dl = desc.to_ascii_lowercase();
            if dl.contains("wi-fi direct") || dl.contains("hosted network") || dl.contains("virtual") {
                return;
            }
            let total = r.InOctets.saturating_add(r.OutOctets);
            let meta = AdapterMeta {
                if_index: r.InterfaceIndex,
                alias: wide(&r.Alias),
                description: desc,
                guid: format_guid(&r.InterfaceGuid),
                mac: format_mac(&r.PhysicalAddress),
                luid: unsafe { r.InterfaceLuid.Value },
                counters: HotspotCounters {
                    luid: unsafe { r.InterfaceLuid.Value },
                    incoming: r.InOctets,
                    outgoing: r.OutOctets,
                },
            };
            if best.as_ref().is_none_or(|(b, _)| total >= *b) {
                best = Some((total, meta));
            }
        }
    });
    best.map(|(_, m)| m)
}

pub fn physical_counters() -> std::collections::BTreeMap<u32, (u64, u64)> {
    let mut rows = std::collections::BTreeMap::new();
    visit(|r| {
        if matches!(r.Type, 6 | 71)
            && r.OperStatus == IfOperStatusUp
            && r.InterfaceAndOperStatusFlags._bitfield & 1 != 0
        {
            rows.insert(r.InterfaceIndex, (r.InOctets, r.OutOctets));
        }
    });
    rows
}

fn hotspot_gateway() -> Option<(u32, Ipv4Addr, u8, AdapterMeta)> {
    let mut candidates = Vec::new();
    visit(|r| {
        if r.OperStatus != IfOperStatusUp {
            return;
        }
        let desc = wide(&r.Description);
        let dl = desc.to_ascii_lowercase();
        if dl.contains("wi-fi direct virtual adapter")
            || dl.contains("hosted network virtual adapter")
        {
            let luid = unsafe { r.InterfaceLuid.Value };
            candidates.push(AdapterMeta {
                if_index: r.InterfaceIndex,
                alias: wide(&r.Alias),
                description: desc,
                guid: format_guid(&r.InterfaceGuid),
                mac: format_mac(&r.PhysicalAddress),
                luid,
                counters: HotspotCounters {
                    luid,
                    incoming: r.InOctets,
                    outgoing: r.OutOctets,
                },
            });
        }
    });
    if candidates.is_empty() {
        return None;
    }
    mib_rows!(
        rows,
        GetUnicastIpAddressTable(AF_INET, &mut rows),
        MIB_UNICASTIPADDRESS_TABLE,
        None
    );
    let mut matched = rows.iter().filter_map(|r| {
        let meta = candidates
            .iter()
            .find(|m| m.if_index == r.InterfaceIndex)?
            .clone();
        if r.DadState != IpDadStatePreferred || !(8..=30).contains(&r.OnLinkPrefixLength) {
            return None;
        }
        let ip = Ipv4Addr::from(unsafe { r.Address.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
        let mask = u32::MAX << (32 - r.OnLinkPrefixLength);
        (ip.is_private() && u32::from(ip) & !mask == 1).then_some((
            r.InterfaceIndex,
            ip,
            r.OnLinkPrefixLength,
            meta,
        ))
    });
    let only = matched.next()?;
    matched.next().is_none().then_some(only)
}

fn candidate_peer(gateway: Ipv4Addr, prefix: u8, ip: Ipv4Addr, mac: &[u8]) -> bool {
    let mask = u32::MAX << (32 - prefix);
    let network = u32::from(gateway) & mask;
    let addr = u32::from(ip);
    ip != gateway
        && addr & mask == network
        && addr != network
        && addr != network | !mask
        && mac.len() == 6
        && mac[0] & 1 == 0
        && mac.iter().any(|b| *b != 0)
}

/// Active neighbor states on the private hotspot adapter.
/// `NlnsStale` means the device is still connected at L2 Wi-Fi, merely idle between packets;
/// excluding `Stale` caused false disconnect/reconnect flapping every ~15-45 seconds!
fn valid_peer(gateway: Ipv4Addr, prefix: u8, ip: Ipv4Addr, mac: &[u8], state: i32) -> bool {
    candidate_peer(gateway, prefix, ip, mac)
        && [NlnsReachable, NlnsDelay, NlnsProbe, NlnsStale].contains(&state)
}

#[derive(Clone, Debug)]
pub struct ObservedPeer {
    pub mac: String,
    pub ip: Option<String>,
    pub connected_since: Option<i64>,
    pub stable: bool,
}

pub struct HotspotLink {
    pub guid: String,
    pub local_mac: String,
    pub alias: String,
    pub gateway: Ipv4Addr,
    pub inconclusive: bool,
    pub counters: HotspotCounters,
    pub peers: Vec<ObservedPeer>,
}

pub fn hotspot_link() -> Option<HotspotLink> {
    hotspot_link_with_wlan(true)
}

pub fn hotspot_link_with_wlan(include_wlan: bool) -> Option<HotspotLink> {
    let (idx, gateway, prefix, meta) = hotspot_gateway()?;
    let (wlan_assoc, wlan_stop) = if include_wlan {
        super::wlan_events::query_hosted_network_peers(&meta.guid)
    } else {
        (std::collections::HashMap::new(), None)
    };
    mib_rows!(
        rows,
        GetIpNetTable2(AF_INET, &mut rows),
        MIB_IPNET_TABLE2,
        None
    );
    let mut peers: Vec<ObservedPeer> = Vec::new();
    let mut inconclusive = false;
    for r in rows {
        if r.InterfaceIndex != idx || r.PhysicalAddressLength != 6 {
            continue;
        }
        let ip = Ipv4Addr::from(unsafe { r.Address.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
        let mac_slice = &r.PhysicalAddress[..6];
        let mac = format_mac(mac_slice);
        let since = wlan_assoc.get(&mac).copied();
        let confirmed_by_wlan = since.is_some_and(|t| wlan_stop.is_none_or(|st| t >= st));
        if valid_peer(gateway, prefix, ip, mac_slice, r.State) {
            let is_fresh = [NlnsReachable, NlnsDelay, NlnsProbe].contains(&r.State);
            if !peers.iter().any(|p| p.mac == mac) {
                peers.push(ObservedPeer {
                    mac,
                    ip: Some(ip.to_string()),
                    connected_since: since,
                    stable: is_fresh || confirmed_by_wlan,
                });
            }
        } else if [NlnsIncomplete, NlnsUnreachable].contains(&r.State)
            && candidate_peer(gateway, prefix, ip, mac_slice)
        {
            if confirmed_by_wlan {
                if !peers.iter().any(|p| p.mac == mac) {
                    peers.push(ObservedPeer {
                        mac,
                        ip: Some(ip.to_string()),
                        connected_since: since,
                        stable: true,
                    });
                }
            } else {
                inconclusive = true;
            }
        }
    }
    // Include any peer explicitly associated in WLAN AutoConfig after the last stop,
    // even if its IPv4 neighbor entry has not appeared yet.
    for (mac, since) in wlan_assoc {
        if wlan_stop.is_none_or(|st| since >= st) && !peers.iter().any(|p| p.mac == mac) {
            peers.push(ObservedPeer {
                mac,
                ip: None,
                connected_since: Some(since),
                stable: true,
            });
        }
    }
    Some(HotspotLink {
        guid: meta.guid,
        local_mac: meta.mac,
        alias: meta.alias,
        gateway,
        peers,
        counters: meta.counters,
        inconclusive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_stale_idle_peer_but_ignores_lan_self_multicast_and_broadcast() {
        let gw = Ipv4Addr::new(192, 168, 137, 1);
        let check = |ip: &str, first, state| {
            valid_peer(gw, 24, ip.parse().unwrap(), &[first, 1, 2, 3, 4, 5], state)
        };
        assert!(check("192.168.137.50", 0xBE, NlnsReachable));
        assert!(check("192.168.137.50", 0xBE, NlnsStale));
        assert!(!check("192.168.137.50", 0xBE, NlnsIncomplete));
        assert!(!check("192.168.137.50", 0xBE, NlnsUnreachable));
        assert!(!check("192.168.137.50", 1, NlnsReachable));
        for ip in [
            "192.168.137.1",
            "192.168.1.3",
            "192.168.137.0",
            "192.168.137.255",
            "224.0.0.1",
        ] {
            assert!(!check(ip, 2, NlnsReachable));
        }
    }
}
