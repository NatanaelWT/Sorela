// Native lightweight Windows system performance monitor (CPU, RAM, Disk, WiFi/LAN, GPU).
// Uses kernel32, pdh, and iphlpapi directly with zero extra crates.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SysStats {
    pub cpu_pct: i32,
    pub ram_pct: i32,
    pub disk_pct: i32,
    pub gpu_pct: i32,
    pub net_label: String, // "WiFi" or "LAN"
    pub net_speed: String, // e.g. "0.0 Mbps", "1.6 Mbps", "100 Mbps"
    pub net_kbps: i32,
}

/// Format bytes/sec as Mbps (megabits/sec), matching Speedtest and Windows Task Manager units.
pub fn format_net_speed(bytes_per_sec: u64) -> String {
    let mbps = (bytes_per_sec as f64 * 8.0) / 1_000_000.0;
    if mbps >= 100.0 {
        format!("{mbps:.0} Mbps")
    } else {
        format!("{mbps:.1} Mbps")
    }
}

/// Logarithmic 0..=1 fill ratio for network speed bars (0..100+ Mbps feels balanced).
pub fn net_bar_ratio(net_kbps: i32) -> f32 {
    if net_kbps <= 0 {
        return 0.0;
    }
    let mbps = (net_kbps as f32 * 8.0) / 1000.0;
    ((1.0 + mbps).ln() / 101.0f32.ln()).clamp(0.08, 1.0)
}

/// Convert PDH `% Idle Time` into Task Manager-style disk active percentage.
pub fn disk_percent_from_idle(idle_pct: f64) -> i32 {
    if !idle_pct.is_finite() {
        return 0;
    }
    (100.0 - idle_pct).round().clamp(0.0, 100.0) as i32
}

/// Group GPU engine counters by (adapter luid, engtype) and return the max engine utilization.
pub fn gpu_engine_bucket(instance: &str) -> String {
    let luid = instance
        .find("luid_")
        .map(|i| {
            let rest = &instance[i..];
            match rest.find("_phys_") {
                Some(end) => &rest[..end],
                None => rest,
            }
        })
        .unwrap_or("gpu0");
    let eng = instance
        .find("engtype_")
        .map(|i| &instance[i..])
        .unwrap_or("3D");
    format!("{luid}:{eng}")
}

pub fn gpu_max_percent(samples: &[(&str, f64)]) -> i32 {
    let mut buckets: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    for &(name, val) in samples {
        if val.is_finite() && val > 0.0 {
            *buckets.entry(gpu_engine_bucket(name)).or_insert(0.0) += val;
        }
    }
    let max_val = buckets.values().copied().fold(0.0f64, f64::max);
    max_val.round().clamp(0.0, 100.0) as i32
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
    active: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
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
            net_speed: "1.6 Mbps".into(),
            net_kbps: 200,
        }));
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            active: Arc::new(AtomicBool::new(true)),
            generation: Arc::new(AtomicU64::new(1)),
            state,
        }
    }
    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Relaxed);
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
    pub fn snapshot(&self) -> SysStats {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

#[cfg(not(feature = "ui-test"))]
impl SysMon {
    pub fn new() -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicBool::new(true));
        let generation = Arc::new(AtomicU64::new(0));
        let state = Arc::new(Mutex::new(SysStats {
            net_label: "LAN".into(),
            net_speed: "0.0 Mbps".into(),
            ..Default::default()
        }));
        let stop_bg = Arc::clone(&stop);
        let active_bg = Arc::clone(&active);
        let gen_bg = Arc::clone(&generation);
        let shared = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("sorela-sysmon".into())
            .spawn(move || win::worker(stop_bg, active_bg, gen_bg, shared));
        Self {
            stop,
            active,
            generation,
            state,
        }
    }
    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Relaxed);
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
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
    use super::{
        SysStats, cpu_percent_from_deltas, disk_percent_from_idle, format_net_speed,
        gpu_max_percent, is_virtual_adapter,
    };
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

    fn read_net_totals(buf: &mut Vec<u8>, out: &mut HashMap<u32, (u32, u64)>) {
        out.clear();
        let mut size = buf.len() as u32;
        let mut rc = unsafe { GetIfTable(buf.as_mut_ptr(), &mut size, 0) };
        if rc == ERROR_INSUFFICIENT_BUFFER || rc == 234 {
            buf.resize(size as usize + 64, 0);
            size = buf.len() as u32;
            rc = unsafe { GetIfTable(buf.as_mut_ptr(), &mut size, 0) };
        }
        if rc != 0 || buf.len() < 4 {
            return;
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
    }

    pub fn worker(
        stop: Arc<AtomicBool>,
        active: Arc<AtomicBool>,
        generation: Arc<std::sync::atomic::AtomicU64>,
        shared: Arc<Mutex<SysStats>>,
    ) {
        let mut query: *mut c_void = null_mut();
        let mut disk_ctr: *mut c_void = null_mut();
        let mut gpu_ctr: *mut c_void = null_mut();
        unsafe {
            if PdhOpenQueryW(null(), 0, &mut query) == 0 && !query.is_null() {
                let dpath = wide_z(r"\PhysicalDisk(_Total)\% Idle Time");
                let _ = PdhAddEnglishCounterW(query, dpath.as_ptr(), 0, &mut disk_ctr);
                let gpath = wide_z(r"\GPU Engine(*)\Utilization Percentage");
                let _ = PdhAddEnglishCounterW(query, gpath.as_ptr(), 0, &mut gpu_ctr);
                let _ = PdhCollectQueryData(query);
            }
        }

        let mut prev_cpu = read_cpu_times();
        let mut net_buf = vec![0u8; 8192];
        let mut prev_net = HashMap::new();
        let mut cur_net = HashMap::new();
        read_net_totals(&mut net_buf, &mut prev_net);
        let mut prev_at = Instant::now();
        let mut gpu_buf = Vec::<u8>::new();
        let mut owned: Vec<(String, f64)> = Vec::new();

        while !stop.load(Ordering::Acquire) {
            let is_active = active.load(Ordering::Relaxed);
            let sleep_ms = if is_active { 1200 } else { 4000 };
            for _ in 0..(sleep_ms / 200) {
                std::thread::sleep(Duration::from_millis(200));
                if stop.load(Ordering::Acquire) {
                    if !query.is_null() {
                        unsafe { PdhCloseQuery(query) };
                    }
                    return;
                }
                if !is_active && active.load(Ordering::Relaxed) {
                    break;
                }
            }
            if !active.load(Ordering::Relaxed) {
                continue;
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
                    {
                        disk_pct = disk_percent_from_idle(val.value);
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
                            owned.clear();
                            for it in items {
                                if it.name.is_null() || !it.value.value.is_finite() || it.value.value <= 0.0 {
                                    continue;
                                }
                                let mut len = 0usize;
                                while len < 256 && unsafe { *it.name.add(len) } != 0 {
                                    len += 1;
                                }
                                let slice = unsafe { std::slice::from_raw_parts(it.name, len) };
                                owned.push((String::from_utf16_lossy(slice), it.value.value));
                            }
                            let refs: Vec<(&str, f64)> =
                                owned.iter().map(|(s, v)| (s.as_str(), *v)).collect();
                            gpu_pct = gpu_max_percent(&refs);
                        }
                    }
                }
            }

            read_net_totals(&mut net_buf, &mut cur_net);
            let mut total_delta = 0u64;
            let mut best_delta = 0u64;
            let mut best_type = 0u32;
            let mut fallback_bytes = 0u64;
            let mut fallback_type = 0u32;
            for (idx, &(dtype, bytes)) in &cur_net {
                if bytes >= fallback_bytes {
                    fallback_bytes = bytes;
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
            std::mem::swap(&mut prev_net, &mut cur_net);
            let active_type = if best_type != 0 { best_type } else { fallback_type };
            let net_label = if active_type == IF_TYPE_IEEE80211 {
                "WiFi"
            } else {
                "LAN"
            };
            let bps = (total_delta as f64 / elapsed).round().max(0.0) as u64;
            let next = SysStats {
                cpu_pct,
                ram_pct,
                disk_pct,
                gpu_pct,
                net_label: net_label.into(),
                net_speed: format_net_speed(bps),
                net_kbps: (bps / 1024).min(i32::MAX as u64) as i32,
            };
            if let Ok(mut guard) = shared.lock()
                && *guard != next
            {
                *guard = next;
                generation.fetch_add(1, Ordering::Relaxed);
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
    fn formats_network_mbps_disk_idle_gpu_and_cpu() {
        assert_eq!(format_net_speed(0), "0.0 Mbps");
        assert_eq!(format_net_speed(194 * 1024), "1.6 Mbps");
        assert_eq!(format_net_speed(12_500_000), "100 Mbps");
        assert_eq!(disk_percent_from_idle(82.0), 18);
        assert_eq!(disk_percent_from_idle(-5.0), 100);
        assert_eq!(disk_percent_from_idle(f64::NAN), 0);
        let gpu_samples = [
            ("pid_100_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 12.0),
            ("pid_200_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 8.0),
            ("pid_300_luid_0x0_0x1_phys_0_eng_1_engtype_VideoDecode", 34.0),
        ];
        assert_eq!(gpu_max_percent(&gpu_samples), 34);
        assert_eq!(cpu_percent_from_deltas(75, 100, 0), 25);
        assert_eq!(cpu_percent_from_deltas(0, 0, 0), 0);
        assert_eq!(cpu_percent_from_deltas(0, 50, 50), 100);
        assert_eq!(net_bar_ratio(0), 0.0);
        let mid = net_bar_ratio(200);
        assert!(mid > 0.18 && mid < 0.25);
        assert_eq!(net_bar_ratio(12_500), 1.0);
    }
}
