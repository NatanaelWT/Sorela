//! Read-only views of local interface counters and the Windows neighbor cache.
//! Never search the LAN. Only use the single active, private hotspot adapter.
use super::AdapterInfo;
use crate::network::core::HotspotCounters;
use std::net::Ipv4Addr;
use windows_sys::Win32::{
    NetworkManagement::{IpHelper::*, Ndis::IfOperStatusUp},
    Networking::WinSock::{
        AF_INET, IpDadStatePreferred, NlnsDelay, NlnsIncomplete, NlnsProbe, NlnsReachable,
        NlnsStale,
    },
};

struct MibAllocation(*const std::ffi::c_void);
impl Drop for MibAllocation {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0) }
    }
}

// The OS returns a header followed by NumEntries rows, with ABI-dependent padding.
// Borrow only until FreeMibTable. addr_of! avoids a reference to a zero-row array.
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

pub fn physical_counters() -> std::collections::BTreeMap<u32, (u64, u64)> {
    let mut rows = std::collections::BTreeMap::new();
    visit(|r| {
        // HardwareInterface is bit 0 in MIB_IF_ROW2. Skip tunnels, virtual
        // adapters and duplicate paths through the hotspot.
        if matches!(r.Type, 6 | 71)
            && r.OperStatus == IfOperStatusUp
            && r.InterfaceAndOperStatusFlags._bitfield & 1 != 0
        {
            rows.insert(r.InterfaceIndex, (r.InOctets, r.OutOctets));
        }
    });
    rows
}

fn hotspot_gateway() -> Option<(u32, Ipv4Addr, u8, HotspotCounters)> {
    let mut adapters = Vec::new();
    visit(|r| {
        if r.OperStatus != IfOperStatusUp {
            return;
        }
        let desc = wide(&r.Description).to_ascii_lowercase();
        if desc.contains("wi-fi direct virtual adapter")
            || desc.contains("hosted network virtual adapter")
        {
            adapters.push((
                r.InterfaceIndex,
                HotspotCounters {
                    luid: unsafe { r.InterfaceLuid.Value },
                    incoming: r.InOctets,
                    outgoing: r.OutOctets,
                },
            ));
        }
    });
    if adapters.is_empty() {
        return None;
    }
    mib_rows!(
        rows,
        GetUnicastIpAddressTable(AF_INET, &mut rows),
        MIB_UNICASTIPADDRESS_TABLE,
        None
    );
    let mut matched = rows.iter().filter_map(|r| {
        let (_, counters) = adapters
            .iter()
            .find(|(index, _)| *index == r.InterfaceIndex)?;
        if r.DadState != IpDadStatePreferred || !(8..=30).contains(&r.OnLinkPrefixLength) {
            return None;
        }
        let ip = Ipv4Addr::from(unsafe { r.Address.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
        let mask = u32::MAX << (32 - r.OnLinkPrefixLength);
        (ip.is_private() && u32::from(ip) & !mask == 1).then_some((
            r.InterfaceIndex,
            ip,
            r.OnLinkPrefixLength,
            *counters,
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

fn valid_peer(gateway: Ipv4Addr, prefix: u8, ip: Ipv4Addr, mac: &[u8], state: i32) -> bool {
    candidate_peer(gateway, prefix, ip, mac)
        && [NlnsReachable, NlnsDelay, NlnsProbe].contains(&state)
}

pub struct HotspotLink {
    pub inconclusive: bool,
    pub counters: HotspotCounters,
    pub peers: Vec<(String, String)>,
}

pub fn hotspot_link() -> Option<HotspotLink> {
    let (idx, gateway, prefix, counters) = hotspot_gateway()?;
    mib_rows!(
        rows,
        GetIpNetTable2(AF_INET, &mut rows),
        MIB_IPNET_TABLE2,
        None
    );
    let mut peers = Vec::new();
    let mut inconclusive = false;
    for r in rows {
        if r.InterfaceIndex != idx || r.PhysicalAddressLength != 6 {
            continue;
        }
        let ip = Ipv4Addr::from(unsafe { r.Address.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes());
        let mac = &r.PhysicalAddress[..6];
        if valid_peer(gateway, prefix, ip, mac, r.State) {
            let mac = mac
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":");
            peers.push((mac, ip.to_string()));
        } else if [NlnsIncomplete, NlnsStale].contains(&r.State)
            && candidate_peer(gateway, prefix, ip, mac)
        {
            // An unresolved neighbor is evidence of uncertainty only. Do not
            // pass its address to the UI, consent manager or history.
            inconclusive = true;
        }
    }
    Some(HotspotLink {
        peers,
        counters,
        inconclusive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignore_lan_stale_self_multicast_and_broadcast() {
        let gw = Ipv4Addr::new(192, 168, 77, 1);
        let check = |ip: &str, first, state| {
            valid_peer(gw, 24, ip.parse().unwrap(), &[first, 1, 2, 3, 4, 5], state)
        };
        assert!(check("192.168.77.22", 2, NlnsReachable));
        assert!(!check(
            "192.168.77.22",
            2,
            windows_sys::Win32::Networking::WinSock::NlnsStale
        ));
        assert!(!check("192.168.77.22", 1, NlnsReachable));
        for ip in [
            "192.168.77.1",
            "192.168.1.3",
            "192.168.77.0",
            "192.168.77.255",
            "224.0.0.1",
        ] {
            assert!(!check(ip, 2, NlnsReachable));
        }
    }
}
