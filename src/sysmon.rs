// Native lightweight Windows system performance monitor (CPU, RAM, Disk, WiFi/LAN, GPU).
// Uses kernel32, pdh, and iphlpapi directly with zero extra crates.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SysStats {
    pub cpu_pct: i32,
    pub ram_pct: i32,
    pub disk_pct: i32,
    pub gpu_pct: i32,
    pub net_label: String, // "WiFi" or "LAN"
    pub net_speed: String, // e.g. "0K", "420K", "1.4M"
    pub net_kbps: i32,
}

pub fn format_net_speed(bytes_per_sec: u64) -> String {
    let kbps = bytes_per_sec / 1024;
    if kbps >= 1024 {
        let mb = bytes_per_sec as f64 / (1024.0 * 1024.0);
        if mb >= 10.0 {
            format!("{mb:.0}M")
        } else {
            format!("{mb:.1}M")
        }
    } else {
        format!("{kbps}K")
    }
}

pub fn cpu_percent_from_deltas(idle: u64, kernel: u64, user: u64) -> i32 {
    let total = kernel.saturating_add(user);
    if total == 0 {
        return 0;
    }
    let busy = total.saturating_sub(idle);
    ((busy as f64 / total as f64) * 100.0).round().clamp(0.0, 100.0) as i32
}

#[cfg(not(feature = "ui-test"))]
pub fn is_virtual_adapter(desc: &str) -> bool {
    let lower = desc.to_ascii_lowercase();
    ["virtual", "pseudo", "loopback", "vethernet", "hyper-v", "wan miniport", "teredo", "isatap", "vpn", "tap-", "wintun", "bluetooth"]
        .iter()
        .any(|k| lower.contains(k))
}

pub struct SysMon {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<SysStats>>,
}

#[cfg(feature = "ui-test")]
impl SysMon {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(SysStats {
            cpu_pct: 18,
            ram_pct: 61,
            disk_pct: 4,
            gpu_pct: 22,
            net_label: "WiFi".into(),
            net_speed: "1.4M".into(),
            net_kbps: 1434,
        }));
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            state,
        }
    }
    pub fn snapshot(&self) -> SysStats {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

#[cfg(not(feature = "ui-test"))]
impl SysMon {
    pub fn new() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(SysStats {
            net_label: "LAN".into(),
            net_speed: "0K".into(),
            ..Default::default()
        }));
        let stop_bg = Arc::clone(&stop);
        let shared = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("sorela-sysmon".into())
            .spawn(move || win::worker(stop_bg, shared));
        Self { stop, state }
    }
    pub fn snapshot(&self) -> SysStats {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for SysMon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::{SysStats, cpu_percent_from_deltas, format_net_speed, is_virtual_adapter};
    use std::{
        collections::HashMap,
        ffi::c_void,
        mem::size_of,
        ptr::{null, null_mut},
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    const PDH_FMT_DOUBLE: u32 = 0x0000_0200;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
    const IF_TYPE_IEEE80211: u32 = 71;
    const IF_OPER_STATUS_CONNECTED: u32 = 4;
    const IF_OPER_STATUS_OPERATIONAL: u32 = 5;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    impl FileTime {
        fn u64(self) -> u64 {
            ((self.high as u64) << 32) | self.low as u64
        }
    }

    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PdhFmtValue {
        status: u32,
        _pad: u32,
        value: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PdhFmtItemW {
        name: *mut u16,
        value: PdhFmtValue,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MibIfRow {
        name: [u16; 256],
        index: u32,
        dw_type: u32,
        mtu: u32,
        speed: u32,
        phys_addr_len: u32,
        phys_addr: [u8; 8],
        admin_status: u32,
        oper_status: u32,
        last_change: u32,
        in_octets: u32,
        in_ucast_pkts: u32,
        in_nucast_pkts: u32,
        in_discards: u32,
        in_errors: u32,
        in_unknown_protos: u32,
        out_octets: u32,
        out_ucast_pkts: u32,
        out_nucast_pkts: u32,
        out_discards: u32,
        out_errors: u32,
        out_qlen: u32,
        descr_len: u32,
        descr: [u8; 256],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    }

    #[link(name = "pdh")]
    unsafe extern "system" {
        fn PdhOpenQueryW(source: *const u16, user_data: usize, query: *mut *mut c_void) -> u32;
        fn PdhAddEnglishCounterW(
            query: *mut c_void,
            path: *const u16,
            user_data: usize,
            counter: *mut *mut c_void,
        ) -> u32;
        fn PdhCollectQueryData(query: *mut c_void) -> u32;
        fn PdhGetFormattedCounterValue(
            counter: *mut c_void,
            format: u32,
            ctype: *mut u32,
            value: *mut PdhFmtValue,
        ) -> u32;
        fn PdhGetFormattedCounterArrayW(
            counter: *mut c_void,
            format: u32,
            buf_size: *mut u32,
            item_count: *mut u32,
            items: *mut PdhFmtItemW,
        ) -> u32;
        fn PdhCloseQuery(query: *mut c_void) -> u32;
    }

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetIfTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read_cpu_times() -> Option<(u64, u64, u64)> {
        let (mut i, mut k, mut u) = (FileTime::default(), FileTime::default(), FileTime::default());
        if unsafe { GetSystemTimes(&mut i, &mut k, &mut u) } != 0 {
            Some((i.u64(), k.u64(), u.u64()))
        } else {
            None
        }
    }

    fn read_ram_pct() -> i32 {
        let mut m = MemoryStatusEx {
            length: size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
            m.memory_load.min(100) as i32
        } else {
            0
        }
    }

    fn read_net_totals(buf: &mut Vec<u8>) -> HashMap<u32, (u32, u64)> {
        let mut out = HashMap::new();
        let mut size = buf.len() as u32;
        let mut rc = unsafe { GetIfTable(buf.as_mut_ptr(), &mut size, 0) };
        if rc == ERROR_INSUFFICIENT_BUFFER || rc == 234 {
            buf.resize(size as usize + 64, 0);
            size = buf.len() as u32;
            rc = unsafe { GetIfTable(buf.as_mut_ptr(), &mut size, 0) };
        }
        if rc != 0 || buf.len() < 4 {
            return out;
        }
        let count = unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const u32) } as usize;
        let row_size = size_of::<MibIfRow>();
        for idx in 0..count {
            let offset = 4 + idx * row_size;
            if offset + row_size > buf.len() {
                break;
            }
            let row = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const MibIfRow) };
            if row.dw_type != IF_TYPE_ETHERNET_CSMACD && row.dw_type != IF_TYPE_IEEE80211 {
                continue;
            }
            if row.oper_status != IF_OPER_STATUS_OPERATIONAL && row.oper_status != IF_OPER_STATUS_CONNECTED {
                continue;
            }
            let dlen = (row.descr_len as usize).min(row.descr.len());
            let desc = String::from_utf8_lossy(&row.descr[..dlen]);
            if is_virtual_adapter(&desc) {
                continue;
            }
            let total = row.in_octets as u64 + row.out_octets as u64;
            out.insert(row.index, (row.dw_type, total));
        }
        out
    }

    pub fn worker(stop: Arc<AtomicBool>, shared: Arc<Mutex<SysStats>>) {
        let mut query: *mut c_void = null_mut();
        let mut disk_ctr: *mut c_void = null_mut();
        let mut gpu_ctr: *mut c_void = null_mut();
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut query) == 0 && !query.is_null() {
                let dpath = wide_z(r"\PhysicalDisk(_Total)\% Disk Time");
                let _ = PdhAddEnglishCounterW(query, dpath.as_ptr(), 0, &mut disk_ctr);
                let gpath = wide_z(r"\GPU Engine(*engtype_3D)\Utilization Percentage");
                let _ = PdhAddEnglishCounterW(query, gpath.as_ptr(), 0, &mut gpu_ctr);
                let _ = PdhCollectQueryData(query);
            }
        }

        let mut prev_cpu = read_cpu_times();
        let mut net_buf = vec![0u8; 8192];
        let mut prev_net = read_net_totals(&mut net_buf);
        let mut prev_at = Instant::now();
        let mut gpu_buf = Vec::<u8>::new();

        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1200));
            if stop.load(Ordering::Acquire) {
                break;
            }

            let now = Instant::now();
            let elapsed = now.duration_since(prev_at).as_secs_f64().max(0.25);
            prev_at = now;

            let cpu_pct = match (prev_cpu, read_cpu_times()) {
                (Some((pi, pk, pu)), Some((ci, ck, cu))) => {
                    prev_cpu = Some((ci, ck, cu));
                    cpu_percent_from_deltas(
                        ci.saturating_sub(pi),
                        ck.saturating_sub(pk),
                        cu.saturating_sub(pu),
                    )
                }
                (_, next) => {
                    prev_cpu = next;
                    0
                }
            };
            let ram_pct = read_ram_pct();

            let mut disk_pct = 0i32;
            let mut gpu_pct = 0i32;
            if !query.is_null() && unsafe { PdhCollectQueryData(query) } == 0 {
                if !disk_ctr.is_null() {
                    let mut val = PdhFmtValue {
                        status: 0,
                        _pad: 0,
                        value: 0.0,
                    };
                    if unsafe {
                        PdhGetFormattedCounterValue(disk_ctr, PDH_FMT_DOUBLE, null_mut(), &mut val)
                    } == 0
                        && val.value.is_finite()
                    {
                        disk_pct = val.value.round().clamp(0.0, 100.0) as i32;
                    }
                }
                if !gpu_ctr.is_null() {
                    let mut buf_size = 0u32;
                    let mut item_count = 0u32;
                    let rc = unsafe {
                        PdhGetFormattedCounterArrayW(
                            gpu_ctr,
                            PDH_FMT_DOUBLE,
                            &mut buf_size,
                            &mut item_count,
                            null_mut(),
                        )
                    };
                    if (rc == PDH_MORE_DATA || rc == 0) && buf_size > 0 && buf_size < 1_048_576 {
                        gpu_buf.resize(buf_size as usize, 0);
                        let rc2 = unsafe {
                            PdhGetFormattedCounterArrayW(
                                gpu_ctr,
                                PDH_FMT_DOUBLE,
                                &mut buf_size,
                                &mut item_count,
                                gpu_buf.as_mut_ptr() as *mut PdhFmtItemW,
                            )
                        };
                        if rc2 == 0 {
                            let items = unsafe {
                                std::slice::from_raw_parts(
                                    gpu_buf.as_ptr() as *const PdhFmtItemW,
                                    item_count as usize,
                                )
                            };
                            let mut sum = 0.0f64;
                            for it in items {
                                if it.value.value.is_finite() && it.value.value > 0.0 {
                                    sum += it.value.value;
                                }
                            }
                            gpu_pct = sum.round().clamp(0.0, 100.0) as i32;
                        }
                    }
                }
            }

            let cur_net = read_net_totals(&mut net_buf);
            let mut total_delta = 0u64;
            let mut best_delta = 0u64;
            let mut best_type = 0u32;
            let mut fallback_type = 0u32;
            for (idx, &(dtype, bytes)) in &cur_net {
                if fallback_type == 0 || dtype == IF_TYPE_IEEE80211 {
                    fallback_type = dtype;
                }
                if let Some(&(_, prev_bytes)) = prev_net.get(idx) {
                    let delta = if bytes >= prev_bytes {
                        bytes - prev_bytes
                    } else {
                        0
                    };
                    total_delta = total_delta.saturating_add(delta);
                    if delta > best_delta {
                        best_delta = delta;
                        best_type = dtype;
                    }
                }
            }
            prev_net = cur_net;
            let active_type = if best_type != 0 { best_type } else { fallback_type };
            let net_label = if active_type == IF_TYPE_IEEE80211 {
                "WiFi"
            } else {
                "LAN"
            };
            let bps = (total_delta as f64 / elapsed).round().max(0.0) as u64;

            if let Ok(mut guard) = shared.lock() {
                *guard = SysStats {
                    cpu_pct,
                    ram_pct,
                    disk_pct,
                    gpu_pct,
                    net_label: net_label.into(),
                    net_speed: format_net_speed(bps),
                    net_kbps: (bps / 1024).min(i32::MAX as u64) as i32,
                };
            }
        }

        if !query.is_null() {
            unsafe { PdhCloseQuery(query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_network_speed_and_cpu_delta() {
        assert_eq!(format_net_speed(0), "0K");
        assert_eq!(format_net_speed(420 * 1024), "420K");
        assert_eq!(format_net_speed(1_500_000), "1.4M");
        assert_eq!(format_net_speed(15 * 1024 * 1024), "15M");
        assert_eq!(cpu_percent_from_deltas(75, 100, 0), 25);
        assert_eq!(cpu_percent_from_deltas(0, 0, 0), 0);
        assert_eq!(cpu_percent_from_deltas(0, 50, 50), 100);
    }
}
