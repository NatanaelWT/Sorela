//! Native Windows WLAN AutoConfig Operational Event Log reader (zero PowerShell subprocesses).
//! Tracks hosted-network client associations (EventID 20019) and stop/disconnect boundaries
//! (11004, 8003, 8008, 8005, 8006) strictly scoped to the active Wi-Fi Direct virtual adapter GUID.

use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WlanEvent {
    pub event_id: u32,
    pub ts: i64,
    pub guid: String,
    pub peer_mac: Option<String>,
}

fn norm_guid(raw: &str) -> String {
    raw.trim()
        .trim_matches(['{', '}'])
        .to_ascii_lowercase()
}

fn norm_mac(raw: &str) -> Option<String> {
    let clean = raw.trim().replace('-', ":").to_ascii_uppercase();
    let parts: Vec<&str> = clean.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    let mut b = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return None;
        }
        b[i] = u8::from_str_radix(p, 16).ok()?;
    }
    // Reject all-zero, multicast, and Windows placeholder auth MACs (e.g. 02:00:01:00:00:00).
    if b[0] & 1 != 0 || b.iter().all(|&x| x == 0) || b[1..5] == [0x00, 0x01, 0x00, 0x00] {
        return None;
    }
    Some(clean)
}

fn xml_attr<'a>(xml: &'a str, tag: &str, attr: &str) -> Option<&'a str> {
    let pos = xml.find(tag)?;
    let rest = &xml[pos..];
    let end = rest.find('>')?;
    let head = &rest[..end];
    for quote in ['\'', '"'] {
        let key = format!("{attr}={quote}");
        if let Some(a) = head.find(&key) {
            let val = &head[a + key.len()..];
            if let Some(e) = val.find(quote) {
                return Some(&val[..e]);
            }
        }
    }
    None
}

fn xml_data_field<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    for quote in ['\'', '"'] {
        let needle = format!("Name={quote}{name}{quote}>");
        if let Some(p) = xml.find(&needle) {
            let val = &xml[p + needle.len()..];
            if let Some(e) = val.find("</Data>") {
                return Some(&val[..e]);
            }
        }
    }
    None
}

fn xml_tag_text<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let p = xml.find(&open)?;
    let rest = &xml[p + open.len()..];
    let e = rest.find(&close)?;
    Some(rest[..e].trim())
}

pub fn parse_wlan_event_xml(xml: &str) -> Option<WlanEvent> {
    let event_id = xml_tag_text(xml, "EventID")?.parse::<u32>().ok()?;
    let sys_time = xml_attr(xml, "<TimeCreated", "SystemTime")?;
    let ts = chrono::DateTime::parse_from_rfc3339(sys_time)
        .ok()?
        .timestamp();
    let guid_raw = xml_data_field(xml, "InterfaceGuid")
        .or_else(|| xml_data_field(xml, "DeviceGuid"))?;
    let peer_mac = if event_id == 20019 {
        xml_data_field(xml, "PeerMAC").and_then(norm_mac)
    } else {
        None
    };
    Some(WlanEvent {
        event_id,
        ts,
        guid: norm_guid(guid_raw),
        peer_mac,
    })
}

/// Fold events sorted oldest → newest for `adapter_guid`.
/// Returns `(associated_mac -> connected_since_ts, last_security_stop_ts)`.
pub fn reconcile_associated_peers(
    events: &[WlanEvent],
    adapter_guid: &str,
) -> (HashMap<String, i64>, Option<i64>) {
    let target = norm_guid(adapter_guid);
    let mut assoc = HashMap::<String, i64>::new();
    let mut last_stop = None;
    let mut sorted: Vec<&WlanEvent> = events.iter().filter(|e| e.guid == target).collect();
    sorted.sort_by_key(|e| e.ts);
    for ev in sorted {
        match ev.event_id {
            // Hosted network restarted or stopped -> clear previous associations.
            8003 | 8005 | 8006 | 8008 => {
                assoc.clear();
                last_stop = Some(ev.ts);
            }
            // Security stopped: in single-client hotspots this marks disconnect,
            // but callers cross-check live neighbor cache so multi-client peers stay intact.
            11004 => {
                last_stop = Some(ev.ts);
            }
            20019 => {
                if let Some(ref mac) = ev.peer_mac {
                    assoc.insert(mac.clone(), ev.ts);
                }
            }
            _ => {}
        }
    }
    (assoc, last_stop)
}

#[cfg(target_os = "windows")]
pub fn query_hosted_network_peers(adapter_guid: &str) -> (HashMap<String, i64>, Option<i64>) {
    use std::{ffi::c_void, ptr::null_mut};

    const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;
    const EVT_QUERY_REVERSE_DIRECTION: u32 = 0x200;
    const EVT_RENDER_EVENT_XML: u32 = 1;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

    #[link(name = "wevtapi")]
    unsafe extern "system" {
        fn EvtQuery(
            session: *mut c_void,
            path: *const u16,
            query: *const u16,
            flags: u32,
        ) -> *mut c_void;
        fn EvtNext(
            result_set: *mut c_void,
            event_array_size: u32,
            event_array: *mut *mut c_void,
            timeout: u32,
            flags: u32,
            returned: *mut u32,
        ) -> i32;
        fn EvtRender(
            context: *mut c_void,
            fragment: *mut c_void,
            flags: u32,
            buffer_size: u32,
            buffer: *mut c_void,
            buffer_used: *mut u32,
            property_count: *mut u32,
        ) -> i32;
        fn EvtClose(object: *mut c_void) -> i32;
    }

    if adapter_guid.trim().is_empty() {
        return (HashMap::new(), None);
    }
    let channel: Vec<u16> = "Microsoft-Windows-WLAN-AutoConfig/Operational"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let xpath: Vec<u16> = "*[System[(EventID=20019 or EventID=11004 or EventID=8003 or EventID=8005 or EventID=8006 or EventID=8008)]]"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let h_query = unsafe {
        EvtQuery(
            null_mut(),
            channel.as_ptr(),
            xpath.as_ptr(),
            EVT_QUERY_CHANNEL_PATH | EVT_QUERY_REVERSE_DIRECTION,
        )
    };
    if h_query.is_null() {
        return (HashMap::new(), None);
    }
    let mut handles: [*mut c_void; 32] = [null_mut(); 32];
    let mut returned = 0u32;
    let ok = unsafe { EvtNext(h_query, 32, handles.as_mut_ptr(), 1500, 0, &mut returned) };
    let mut events = Vec::new();
    let mut buf = vec![0u16; 2048];
    if ok != 0 {
        for &h_ev in &handles[..returned as usize] {
            if h_ev.is_null() {
                continue;
            }
            let mut used = 0u32;
            let mut prop = 0u32;
            let mut r_ok = unsafe {
                EvtRender(
                    null_mut(),
                    h_ev,
                    EVT_RENDER_EVENT_XML,
                    (buf.len() * 2) as u32,
                    buf.as_mut_ptr().cast(),
                    &mut used,
                    &mut prop,
                )
            };
            if r_ok == 0 && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_INSUFFICIENT_BUFFER as i32) {
                let need = (used as usize / 2 + 16).min(16384);
                buf.resize(need, 0);
                r_ok = unsafe {
                    EvtRender(
                        null_mut(),
                        h_ev,
                        EVT_RENDER_EVENT_XML,
                        (buf.len() * 2) as u32,
                        buf.as_mut_ptr().cast(),
                        &mut used,
                        &mut prop,
                    )
                };
            }
            if r_ok != 0 && used >= 2 {
                let u16_len = (used as usize / 2).min(buf.len());
                let slice = &buf[..u16_len];
                let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
                let xml = String::from_utf16_lossy(&slice[..end]);
                if let Some(ev) = parse_wlan_event_xml(&xml) {
                    events.push(ev);
                }
            }
            unsafe {
                let _ = EvtClose(h_ev);
            }
        }
    }
    unsafe {
        let _ = EvtClose(h_query);
    }
    reconcile_associated_peers(&events, adapter_guid)
}

#[cfg(not(target_os = "windows"))]
pub fn query_hosted_network_peers(_adapter_guid: &str) -> (HashMap<String, i64>, Option<i64>) {
    (HashMap::new(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_wlan_20019_and_11004_xml_and_reconciles() {
        let ev_start = "<Event><System><EventID>8006</EventID><TimeCreated SystemTime='2026-12-31T00:47:01.000Z'/></System><EventData><Data Name='InterfaceGuid'>{7bb45ba4-b85c-42d4-a523-e09ee24f4a60}</Data></EventData></Event>";
        let ev_old = "<Event><System><EventID>20019</EventID><TimeCreated SystemTime='2026-12-31T00:48:59.126Z'/></System><EventData><Data Name='InterfaceGuid'>{7bb45ba4-b85c-42d4-a523-e09ee24f4a60}</Data><Data Name='PeerMAC'>BE:5B:15:CB:87:C6</Data></EventData></Event>";
        let ev_stop = "<Event><System><EventID>11004</EventID><TimeCreated SystemTime='2026-12-31T01:07:41.251Z'/></System><EventData><Data Name='DeviceGuid'>{7bb45ba4-b85c-42d4-a523-e09ee24f4a60}</Data></EventData></Event>";
        let ev_new = "<Event><System><EventID>20019</EventID><TimeCreated SystemTime='2026-12-31T01:38:21.102Z'/></System><EventData><Data Name='InterfaceGuid'>{7bb45ba4-b85c-42d4-a523-e09ee24f4a60}</Data><Data Name='PeerMAC'>BE:5B:15:CB:87:C6</Data></EventData></Event>";
        let ev_bogus = "<Event><System><EventID>20019</EventID><TimeCreated SystemTime='2026-12-31T01:38:22.000Z'/></System><EventData><Data Name='InterfaceGuid'>{7bb45ba4-b85c-42d4-a523-e09ee24f4a60}</Data><Data Name='PeerMAC'>02:00:01:00:00:00</Data></EventData></Event>";
        let ev_other = "<Event><System><EventID>11004</EventID><TimeCreated SystemTime='2026-12-31T01:50:00.000Z'/></System><EventData><Data Name='DeviceGuid'>{18959689-2b09-4978-9b1a-24452a193cf5}</Data></EventData></Event>";
        let parsed: Vec<WlanEvent> = [ev_new, ev_other, ev_bogus, ev_old, ev_stop, ev_start]
            .iter()
            .filter_map(|x| parse_wlan_event_xml(x))
            .collect();
        let (assoc, last_stop) =
            reconcile_associated_peers(&parsed, "7BB45BA4-B85C-42D4-A523-E09EE24F4A60");
        assert_eq!(assoc.len(), 1);
        assert!(assoc["BE:5B:15:CB:87:C6"] > last_stop.unwrap());
    }
}
