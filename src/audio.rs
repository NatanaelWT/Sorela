// Pure user-mode WASAPI audio router (1 playback source -> multiple outputs).
// Captures the chosen playback endpoint via WASAPI loopback and never touches
// any microphone/capture endpoint so Windows default microphone stays intact.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering},
    },
    thread::JoinHandle,
};
#[cfg(any(not(feature = "ui-test"), test))]
use std::collections::VecDeque;
#[cfg(not(feature = "ui-test"))]
use std::{
    thread,
    time::{Duration, Instant},
};

#[cfg(not(feature = "ui-test"))]
const WAVE_FORMAT_PCM: u16 = 1;
#[cfg(not(feature = "ui-test"))]
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
#[cfg(not(feature = "ui-test"))]
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
#[cfg(not(feature = "ui-test"))]
const KSDATAFORMAT_SUBTYPE_PCM_D1: u32 = 0x0000_0001;
#[cfg(not(feature = "ui-test"))]
const KSDATAFORMAT_SUBTYPE_FLOAT_D1: u32 = 0x0000_0003;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioOutputConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub volume: i32,
    pub muted: bool,
    pub delay_ms: i32,
}
impl Default for AudioOutputConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: false,
            volume: 100,
            muted: false,
            delay_ms: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AudioPreset {
    pub name: String,
    pub outputs: Vec<AudioOutputConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioOptions {
    pub enabled: bool,
    pub source_id: String,
    pub outputs: Vec<AudioOutputConfig>,
    pub presets: Vec<AudioPreset>,
}
impl Default for AudioOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            source_id: String::new(),
            outputs: Vec::new(),
            presets: Vec::new(),
        }
    }
}
impl AudioOptions {
    pub fn normalize(&mut self) {
        let mut seen = HashSet::new();
        self.outputs.retain_mut(|o| {
            o.volume = o.volume.clamp(0, 100);
            o.delay_ms = o.delay_ms.clamp(0, 300);
            !o.id.is_empty() && seen.insert(o.id.clone())
        });
        let mut p_seen = HashSet::new();
        self.presets.retain_mut(|p| {
            p.name = p.name.trim().chars().take(28).collect();
            for o in &mut p.outputs {
                o.volume = o.volume.clamp(0, 100);
                o.delay_ms = o.delay_ms.clamp(0, 300);
            }
            !p.name.is_empty() && p_seen.insert(p.name.to_lowercase())
        });
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Clone, Debug)]
pub struct OutputRow {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub volume: i32,
    pub muted: bool,
    pub delay_ms: i32,
    pub connected: bool,
    pub is_default: bool,
    pub is_source: bool,
    pub status: String,
    pub error: bool,
}

#[derive(Clone, Debug)]
pub struct AudioSnapshot {
    pub summary: String,
    pub error: bool,
    pub level: f32,
    pub rows: Vec<OutputRow>,
}

// --- Pure PCM / Ring Buffer DSP (unit tested) ---

#[cfg(any(not(feature = "ui-test"), test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleKind {
    Float32,
    Int16,
    Int24,
    Int32,
}

#[cfg(any(not(feature = "ui-test"), test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamFormat {
    sample_rate: u32,
    channels: usize,
    bits_per_sample: u16,
    kind: SampleKind,
}
#[cfg(any(not(feature = "ui-test"), test))]
impl StreamFormat {
    fn block_align(self) -> usize {
        self.channels * (self.bits_per_sample as usize / 8)
    }
}

#[cfg(any(not(feature = "ui-test"), test))]
struct RingBuffer {
    data: VecDeque<f32>,
    sample_rate: u32,
    delay_ms: i32,
    max_samples: usize,
    high_water: usize,
    target_fill: usize,
    pre_roll: usize,
    primed: bool,
}
#[cfg(any(not(feature = "ui-test"), test))]
impl RingBuffer {
    fn new(sample_rate: u32) -> Self {
        let mut s = Self {
            data: VecDeque::with_capacity((sample_rate as usize * 250 / 1000).max(1) * 2),
            sample_rate,
            delay_ms: 0,
            max_samples: 0,
            high_water: 0,
            target_fill: 0,
            pre_roll: 0,
            primed: false,
        };
        s.set_delay_ms(0);
        s
    }
    fn set_delay_ms(&mut self, delay_ms: i32) {
        let d = delay_ms.clamp(0, 300);
        let frames = |ms: usize| (self.sample_rate as usize * ms / 1000).max(1) * 2;
        let extra = if d > 0 { frames(d as usize) } else { 0 };
        if self.delay_ms != d || self.max_samples == 0 {
            self.delay_ms = d;
            // Tight low-latency targets so wired secondary speakers stay closely aligned.
            self.pre_roll = frames(8) + extra;
            self.target_fill = frames(16) + extra;
            self.high_water = frames(40) + extra;
            self.max_samples = frames(160) + extra;
            if extra > 0 && self.data.len() < self.pre_roll {
                self.primed = false;
            }
        }
    }
    fn push_stereo(&mut self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        self.data.extend(samples.iter().copied());
        if self.data.len() > self.high_water {
            let keep = self.target_fill.min(self.max_samples);
            let drop = self.data.len().saturating_sub(keep);
            self.data.drain(..drop);
        }
    }
    fn pop_into(&mut self, out: &mut [f32], gain: f32) -> bool {
        if !self.primed {
            if self.data.len() < self.pre_roll {
                out.fill(0.0);
                return false;
            }
            self.primed = true;
        }
        if self.data.len() < out.len() {
            let avail = self.data.len() & !1;
            for (dst, src) in out[..avail].iter_mut().zip(self.data.drain(..avail)) {
                *dst = (src * gain).clamp(-1.0, 1.0);
            }
            out[avail..].fill(0.0);
            self.primed = false;
            return avail > 0;
        }
        let need = out.len();
        for (dst, src) in out.iter_mut().zip(self.data.drain(..need)) {
            *dst = (src * gain).clamp(-1.0, 1.0);
        }
        true
    }
}

#[cfg(any(not(feature = "ui-test"), test))]
fn read_sample(frame: &[u8], ch: usize, kind: SampleKind) -> f32 {
    match kind {
        SampleKind::Float32 => {
            let i = ch * 4;
            f32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]])
        }
        SampleKind::Int16 => {
            let i = ch * 2;
            i16::from_le_bytes([frame[i], frame[i + 1]]) as f32 / 32768.0
        }
        SampleKind::Int24 => {
            let i = ch * 3;
            let raw = ((frame[i] as i32) << 8)
                | ((frame[i + 1] as i32) << 16)
                | ((frame[i + 2] as i32) << 24);
            (raw >> 8) as f32 / 8_388_608.0
        }
        SampleKind::Int32 => {
            let i = ch * 4;
            i32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]]) as f32
                / 2_147_483_648.0
        }
    }
}

#[cfg(any(not(feature = "ui-test"), test))]
fn convert_to_stereo(raw: &[u8], frames: usize, fmt: StreamFormat, out: &mut Vec<f32>) -> f32 {
    let stride = fmt.block_align();
    out.clear();
    out.reserve(frames * 2);
    let mut peak = 0.0f32;
    if stride == 0 || fmt.channels == 0 || raw.len() < frames * stride {
        out.resize(frames * 2, 0.0);
        return 0.0;
    }
    for f in 0..frames {
        let frame = &raw[f * stride..(f + 1) * stride];
        let (l, r) = match fmt.channels {
            1 => {
                let m = read_sample(frame, 0, fmt.kind);
                (m, m)
            }
            2 => (
                read_sample(frame, 0, fmt.kind),
                read_sample(frame, 1, fmt.kind),
            ),
            c => {
                let mut left = read_sample(frame, 0, fmt.kind);
                let mut right = read_sample(frame, 1, fmt.kind);
                if c >= 3 {
                    let center = read_sample(frame, 2, fmt.kind) * 0.707;
                    left += center;
                    right += center;
                }
                if c >= 6 {
                    left += read_sample(frame, 4, fmt.kind) * 0.5;
                    right += read_sample(frame, 5, fmt.kind) * 0.5;
                }
                (left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0))
            }
        };
        let l = if l.is_finite() { l } else { 0.0 };
        let r = if r.is_finite() { r } else { 0.0 };
        peak = peak.max(l.abs()).max(r.abs());
        out.push(l);
        out.push(r);
    }
    peak
}

fn resolve_source_id<'a>(opts: &'a AudioOptions, devices: &'a [DeviceInfo]) -> Option<&'a str> {
    if !opts.source_id.is_empty() {
        return Some(opts.source_id.as_str());
    }
    devices
        .iter()
        .find(|d| d.is_default)
        .map(|d| d.id.as_str())
}

// --- Shared runtime state between supervisor, output workers & UI ---

#[cfg(not(feature = "ui-test"))]
struct OutputShared {
    ring: Mutex<RingBuffer>,
    volume: AtomicI32,
    muted: AtomicBool,
    delay_ms: AtomicI32,
    stop: AtomicBool,
    status: Mutex<(String, bool)>,
}
#[cfg(feature = "ui-test")]
struct OutputShared {
    volume: AtomicI32,
    muted: AtomicBool,
    delay_ms: AtomicI32,
}

struct RuntimeState {
    source_id: String,
    summary: String,
    error: bool,
    output_status: HashMap<String, (String, bool)>,
}
impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            source_id: String::new(),
            summary: "Nonaktif".into(),
            error: false,
            output_status: HashMap::new(),
        }
    }
}

pub struct AudioEngine {
    stop: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    runtime: Arc<Mutex<RuntimeState>>,
    targets: Arc<Mutex<HashMap<String, Arc<OutputShared>>>>,
    worker: Option<JoinHandle<()>>,
    running_key: Option<(String, Vec<String>)>,
}
impl Default for AudioEngine {
    fn default() -> Self {
        Self::new()
    }
}
impl AudioEngine {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            level_bits: Arc::new(AtomicU32::new(0)),
            runtime: Arc::new(Mutex::new(RuntimeState::default())),
            targets: Arc::new(Mutex::new(HashMap::new())),
            worker: None,
            running_key: None,
        }
    }
    pub fn configure(&mut self, mut opts: AudioOptions) {
        opts.normalize();
        let active_ids: Vec<String> = opts
            .outputs
            .iter()
            .filter(|o| o.enabled)
            .map(|o| o.id.clone())
            .collect();
        let next_key = opts.enabled.then(|| (opts.source_id.clone(), active_ids));

        // Fast-path: update volume/mute live without restarting audio streams.
        if self.running_key.is_some() && self.running_key == next_key {
            if let Ok(map) = self.targets.lock() {
                for o in &opts.outputs {
                    if let Some(shared) = map.get(&o.id) {
                        shared.volume.store(o.volume.clamp(0, 100), Ordering::Relaxed);
                        shared.muted.store(o.muted, Ordering::Relaxed);
                        shared.delay_ms.store(o.delay_ms.clamp(0, 300), Ordering::Relaxed);
                    }
                }
            }
            return;
        }

        self.shutdown();
        if !opts.enabled {
            if let Ok(mut rt) = self.runtime.lock() {
                *rt = RuntimeState::default();
            }
            return;
        }

        #[cfg(feature = "ui-test")]
        {
            self.running_key = next_key;
            self.level_bits.store(0.28f32.to_bits(), Ordering::Relaxed);
            if let Ok(mut rt) = self.runtime.lock() {
                rt.summary = "Aktif (mode uji UI)".into();
                rt.error = false;
                rt.source_id = opts.source_id;
                rt.output_status.clear();
            }
            return;
        }

        #[cfg(not(feature = "ui-test"))]
        {
            self.running_key = next_key;
            self.stop.store(false, Ordering::Relaxed);
            let stop = self.stop.clone();
            let level = self.level_bits.clone();
            let runtime = self.runtime.clone();
            let targets = self.targets.clone();
            self.worker = Some(thread::spawn(move || {
                run_supervisor(opts, stop, level, runtime, targets);
            }));
        }
    }
    pub fn set_volume(&self, id: &str, volume: i32) {
        if let Ok(map) = self.targets.lock()
            && let Some(shared) = map.get(id)
        {
            shared.volume.store(volume.clamp(0, 100), Ordering::Relaxed);
        }
    }
    pub fn set_delay(&self, id: &str, delay_ms: i32) {
        if let Ok(map) = self.targets.lock()
            && let Some(shared) = map.get(id)
        {
            shared.delay_ms.store(delay_ms.clamp(0, 300), Ordering::Relaxed);
        }
    }
    pub fn level(&self, enabled: bool) -> f32 {
        if enabled {
            f32::from_bits(self.level_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        if let Ok(mut map) = self.targets.lock() {
            map.clear();
        }
        self.running_key = None;
        self.level_bits.store(0, Ordering::Relaxed);
    }
    pub fn snapshot(&self, opts: &AudioOptions, devices: &[DeviceInfo]) -> AudioSnapshot {
        let rt = self.runtime.lock().ok();
        let effective_src = rt
            .as_ref()
            .filter(|r| !r.source_id.is_empty())
            .map(|r| r.source_id.as_str())
            .or_else(|| resolve_source_id(opts, devices));
        let summary = if !opts.enabled {
            "Nonaktif".to_string()
        } else {
            rt.as_ref()
                .map(|r| r.summary.clone())
                .unwrap_or_else(|| "Memulai…".into())
        };
        let error = opts.enabled && rt.as_ref().is_some_and(|r| r.error);
        let level = if opts.enabled {
            f32::from_bits(self.level_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let mut rows = Vec::with_capacity(devices.len() + opts.outputs.len());
        let mut seen = HashSet::new();
        let saved_map: HashMap<&str, &AudioOutputConfig> =
            opts.outputs.iter().map(|o| (o.id.as_str(), o)).collect();

        for d in devices {
            seen.insert(d.id.as_str());
            let cfg = saved_map.get(d.id.as_str()).copied();
            let is_source = effective_src == Some(d.id.as_str());
            let enabled = cfg.is_some_and(|c| c.enabled);
            let (volume, muted) = if is_source {
                get_endpoint_volume(&d.id)
            } else {
                (cfg.map_or(100, |c| c.volume), cfg.is_some_and(|c| c.muted))
            };
            let delay_ms = cfg.map_or(0, |c| c.delay_ms);
            let live = rt
                .as_ref()
                .and_then(|r| r.output_status.get(&d.id))
                .cloned();
            let (status, row_err) = if is_source {
                (
                    if d.is_default {
                        "Sumber aktif • Default Windows (langsung)".to_string()
                    } else {
                        "Sumber aktif • Berbunyi langsung".to_string()
                    },
                    false,
                )
            } else if let Some((msg, is_err)) = live {
                (msg, is_err)
            } else if opts.enabled && enabled {
                if muted {
                    ("Aktif • Dibisukan".to_string(), false)
                } else {
                    ("Siap dihubungkan".to_string(), false)
                }
            } else if d.is_default {
                ("Default Windows".to_string(), false)
            } else {
                ("Tersambung".to_string(), false)
            };
            rows.push(OutputRow {
                id: d.id.clone(),
                name: d.name.clone(),
                enabled,
                volume,
                muted,
                delay_ms,
                connected: true,
                is_default: d.is_default,
                is_source,
                status,
                error: row_err,
            });
        }

        for saved in &opts.outputs {
            if !seen.contains(saved.id.as_str()) {
                rows.push(OutputRow {
                    id: saved.id.clone(),
                    name: if saved.name.is_empty() {
                        saved.id.clone()
                    } else {
                        saved.name.clone()
                    },
                    enabled: saved.enabled,
                    volume: saved.volume,
                    muted: saved.muted,
                    delay_ms: saved.delay_ms,
                    connected: false,
                    is_default: false,
                    is_source: effective_src == Some(saved.id.as_str()),
                    status: "Tidak terhubung".to_string(),
                    error: saved.enabled && opts.enabled,
                });
            }
        }

        rows.sort_by(|a, b| {
            b.is_source
                .cmp(&a.is_source)
                .then(b.connected.cmp(&a.connected))
                .then(b.enabled.cmp(&a.enabled))
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        AudioSnapshot {
            summary,
            error,
            level,
            rows,
        }
    }
}
impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// --- Win32 WASAPI backend ---

#[cfg(feature = "ui-test")]
pub fn enumerate_outputs() -> Vec<DeviceInfo> {
    vec![
        DeviceInfo {
            id: "mock-speaker".into(),
            name: "Speakers (Realtek Audio)".into(),
            is_default: true,
        },
        DeviceInfo {
            id: "mock-bt".into(),
            name: "Headset Bluetooth".into(),
            is_default: false,
        },
        DeviceInfo {
            id: "mock-hdmi".into(),
            name: "Monitor HDMI".into(),
            is_default: false,
        },
    ]
}

#[cfg(not(feature = "ui-test"))]
pub fn enumerate_outputs() -> Vec<DeviceInfo> {
    use windows::{
        Win32::{
            Media::Audio::{
                DEVICE_STATE_ACTIVE, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
            },
            System::Com::{CLSCTX_ALL, CoCreateInstance},
        },
    };
    let _com = ComGuard::init();
    unsafe {
        let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let default_id = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .ok()
            .and_then(|d| device_id(&d));
        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let Ok(count) = collection.GetCount() else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            let Ok(dev) = collection.Item(i) else {
                continue;
            };
            let Some(id) = device_id(&dev) else {
                continue;
            };
            let name = device_name(&dev).unwrap_or_else(|| id.clone());
            let is_default = default_id.as_deref() == Some(id.as_str());
            out.push(DeviceInfo {
                id,
                name,
                is_default,
            });
        }
        out.sort_by(|a, b| {
            b.is_default
                .cmp(&a.is_default)
                .then(a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        out
    }
}

#[cfg(not(feature = "ui-test"))]
struct ComGuard(bool);
#[cfg(not(feature = "ui-test"))]
impl ComGuard {
    fn init() -> Self {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}
#[cfg(not(feature = "ui-test"))]
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

#[cfg(not(feature = "ui-test"))]
fn device_id(dev: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    unsafe {
        let raw = dev.GetId().ok()?;
        let s = raw.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as _));
        s
    }
}

#[cfg(not(feature = "ui-test"))]
fn device_name(dev: &windows::Win32::Media::Audio::IMMDevice) -> Option<String> {
    use windows::Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        System::{
            Com::{STGM_READ, StructuredStorage::PropVariantClear},
            Variant::VT_LPWSTR,
        },
    };
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ).ok()?;
        let mut prop = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let result = if prop.Anonymous.Anonymous.vt == VT_LPWSTR {
            let ptr = prop.Anonymous.Anonymous.Anonymous.pwszVal;
            (!ptr.is_null()).then(|| ptr.to_string().ok()).flatten()
        } else {
            None
        };
        let _ = PropVariantClear(&mut prop);
        result
    }
}

#[cfg(not(feature = "ui-test"))]
fn parse_mix_format(
    ptr: *const windows::Win32::Media::Audio::WAVEFORMATEX,
) -> Option<StreamFormat> {
    use windows::Win32::Media::Audio::WAVEFORMATEXTENSIBLE;
    unsafe {
        let tag = std::ptr::addr_of!((*ptr).wFormatTag).read_unaligned();
        let channels = std::ptr::addr_of!((*ptr).nChannels).read_unaligned() as usize;
        let sample_rate = std::ptr::addr_of!((*ptr).nSamplesPerSec).read_unaligned();
        let bits = std::ptr::addr_of!((*ptr).wBitsPerSample).read_unaligned();
        if channels == 0 || sample_rate == 0 {
            return None;
        }
        let kind = match tag {
            WAVE_FORMAT_IEEE_FLOAT if bits == 32 => SampleKind::Float32,
            WAVE_FORMAT_PCM if bits == 16 => SampleKind::Int16,
            WAVE_FORMAT_PCM if bits == 24 => SampleKind::Int24,
            WAVE_FORMAT_PCM if bits == 32 => SampleKind::Int32,
            WAVE_FORMAT_EXTENSIBLE => {
                let ext = ptr as *const WAVEFORMATEXTENSIBLE;
                let sub = std::ptr::addr_of!((*ext).SubFormat).read_unaligned();
                if sub.data1 == KSDATAFORMAT_SUBTYPE_FLOAT_D1 && bits == 32 {
                    SampleKind::Float32
                } else if sub.data1 == KSDATAFORMAT_SUBTYPE_PCM_D1 && bits == 16 {
                    SampleKind::Int16
                } else if sub.data1 == KSDATAFORMAT_SUBTYPE_PCM_D1 && bits == 24 {
                    SampleKind::Int24
                } else if sub.data1 == KSDATAFORMAT_SUBTYPE_PCM_D1 && bits == 32 {
                    SampleKind::Int32
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        Some(StreamFormat {
            sample_rate,
            channels,
            bits_per_sample: bits,
            kind,
        })
    }
}

#[cfg(not(feature = "ui-test"))]
fn stereo_float_format(sample_rate: u32) -> windows::Win32::Media::Audio::WAVEFORMATEX {
    let channels: u16 = 2;
    let bits: u16 = 32;
    let block_align = channels * (bits / 8);
    windows::Win32::Media::Audio::WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate * block_align as u32,
        nBlockAlign: block_align,
        wBitsPerSample: bits,
        cbSize: 0,
    }
}

#[cfg(not(feature = "ui-test"))]
fn get_device(
    enumerator: &windows::Win32::Media::Audio::IMMDeviceEnumerator,
    id: &str,
) -> windows::core::Result<windows::Win32::Media::Audio::IMMDevice> {
    use windows::Win32::Media::Audio::{eConsole, eRender};
    unsafe {
        if id.is_empty() {
            enumerator.GetDefaultAudioEndpoint(eRender, eConsole)
        } else {
            let h = windows::core::HSTRING::from(id);
            enumerator.GetDevice(&h)
        }
    }
}

#[cfg(not(feature = "ui-test"))]
fn run_supervisor(
    opts: AudioOptions,
    stop: Arc<AtomicBool>,
    level_bits: Arc<AtomicU32>,
    runtime: Arc<Mutex<RuntimeState>>,
    targets: Arc<Mutex<HashMap<String, Arc<OutputShared>>>>,
) {
    let _com = ComGuard::init();
    while !stop.load(Ordering::Relaxed) {
        if let Err(err) = run_session(&opts, &stop, &level_bits, &runtime, &targets) {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            if let Ok(mut rt) = runtime.lock() {
                rt.summary = err;
                rt.error = true;
            }
            level_bits.store(0, Ordering::Relaxed);
            for _ in 0..10 {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    level_bits.store(0, Ordering::Relaxed);
}

#[cfg(not(feature = "ui-test"))]
fn run_session(
    opts: &AudioOptions,
    stop: &Arc<AtomicBool>,
    level_bits: &Arc<AtomicU32>,
    runtime: &Arc<Mutex<RuntimeState>>,
    targets: &Arc<Mutex<HashMap<String, Arc<OutputShared>>>>,
) -> Result<(), String> {
    use windows::Win32::{
        Media::Audio::{
            AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
    };

    let enumerator: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| format!("Audio Windows tidak tersedia ({})", e.code()))?;
    let source_dev = get_device(&enumerator, &opts.source_id)
        .map_err(|_| "Perangkat sumber tidak ditemukan. Tekan Segarkan.".to_string())?;
    let src_id = device_id(&source_dev).ok_or("ID sumber tidak terbaca.")?;
    let src_name = device_name(&source_dev).unwrap_or_else(|| "Sumber".into());

    let client: IAudioClient = unsafe { source_dev.Activate(CLSCTX_ALL, None) }
        .map_err(|e| format!("Gagal membuka sumber audio ({})", e.code()))?;
    let mix_ptr = unsafe { client.GetMixFormat() }
        .map_err(|e| format!("Format audio sumber tidak tersedia ({})", e.code()))?;
    struct MixFormatGuard(*mut windows::Win32::Media::Audio::WAVEFORMATEX);
    impl Drop for MixFormatGuard {
        fn drop(&mut self) {
            unsafe {
                CoTaskMemFree(Some(self.0 as _));
            }
        }
    }
    let _mix_guard = MixFormatGuard(mix_ptr);
    let fmt = parse_mix_format(mix_ptr).ok_or("Format PCM sumber belum didukung.")?;

    // 20 ms shared-mode loopback buffer using the source device's exact mix format.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            200_000,
            0,
            mix_ptr,
            None,
        )
    }
    .map_err(|_| "Gagal memulai loopback. Coba ubah sumber suara.".to_string())?;
    drop(_mix_guard);

    let capture: IAudioCaptureClient = unsafe { client.GetService() }
        .map_err(|e| format!("Layanan capture tidak tersedia ({})", e.code()))?;
    unsafe { client.Start() }.map_err(|e| format!("Gagal memulai aliran ({})", e.code()))?;

    // Spawn output render threads for every enabled target except the source itself.
    let mut workers: Vec<(String, Arc<OutputShared>, JoinHandle<()>)> = Vec::new();
    let mut active_map = HashMap::new();
    for out_cfg in opts.outputs.iter().filter(|o| o.enabled && o.id != src_id) {
        let shared = Arc::new(OutputShared {
            ring: Mutex::new(RingBuffer::new(fmt.sample_rate)),
            volume: AtomicI32::new(out_cfg.volume.clamp(0, 100)),
            muted: AtomicBool::new(out_cfg.muted),
            delay_ms: AtomicI32::new(out_cfg.delay_ms.clamp(0, 300)),
            stop: AtomicBool::new(false),
            status: Mutex::new(("Menghubungkan…".into(), false)),
        });
        active_map.insert(out_cfg.id.clone(), shared.clone());
        let target_id = out_cfg.id.clone();
        let sample_rate = fmt.sample_rate;
        let w_shared = shared.clone();
        let handle = thread::spawn(move || {
            run_output_worker(target_id, sample_rate, w_shared);
        });
        workers.push((out_cfg.id.clone(), shared, handle));
    }
    if let Ok(mut map) = targets.lock() {
        *map = active_map;
    }

    let update_status = |level_val: f32, rt: &Arc<Mutex<RuntimeState>>, workers: &[(String, Arc<OutputShared>, JoinHandle<()>)]| {
        if let Ok(mut state) = rt.lock() {
            state.source_id = src_id.clone();
            state.error = false;
            state.summary = if workers.is_empty() {
                format!("Aktif • Pilih minimal 1 output selain {}", src_name)
            } else if level_val > 0.01 {
                format!("Aktif • {} output  ({} Hz)", workers.len(), fmt.sample_rate)
            } else {
                format!("Aktif • Hening  ({} output)", workers.len())
            };
            state.output_status.clear();
            for (id, shared, _) in workers {
                if let Ok(st) = shared.status.lock() {
                    state.output_status.insert(id.clone(), st.clone());
                }
            }
        }
    };
    update_status(0.0, runtime, &workers);

    let mut stereo = Vec::with_capacity(2048);
    let mut smooth_peak = 0.0f32;
    let mut last_check = Instant::now();
    let mut last_ui_sync = Instant::now();
    let mut restart = false;

    while !stop.load(Ordering::Relaxed) {
        let mut had_packet = false;
        let mut packet_peak = 0.0f32;
        loop {
            let next = unsafe { capture.GetNextPacketSize() };
            let frames_available = match next {
                Ok(n) => n,
                Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                    restart = true;
                    break;
                }
                Err(_) => break,
            };
            if frames_available == 0 {
                break;
            }
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut frames_read = 0u32;
            let mut flags = 0u32;
            let hr = unsafe { capture.GetBuffer(&mut ptr, &mut frames_read, &mut flags, None, None) };
            if let Err(e) = hr {
                if e.code() == AUDCLNT_E_DEVICE_INVALIDATED {
                    restart = true;
                }
                break;
            }
            had_packet = true;
            if frames_read > 0 {
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || ptr.is_null() {
                    stereo.clear();
                    stereo.resize(frames_read as usize * 2, 0.0);
                } else {
                    let bytes = frames_read as usize * fmt.block_align();
                    let raw = unsafe { std::slice::from_raw_parts(ptr, bytes) };
                    let p = convert_to_stereo(raw, frames_read as usize, fmt, &mut stereo);
                    packet_peak = packet_peak.max(p);
                }
                for (_, shared, _) in &workers {
                    if let Ok(mut ring) = shared.ring.lock() {
                        ring.push_stereo(&stereo);
                    }
                }
            }
            let _ = unsafe { capture.ReleaseBuffer(frames_read) };
        }
        if restart {
            break;
        }
        smooth_peak = if had_packet {
            smooth_peak.max(packet_peak) * 0.88 + packet_peak * 0.12
        } else {
            smooth_peak * 0.78
        };
        if smooth_peak < 0.002 {
            smooth_peak = 0.0;
        }
        level_bits.store(smooth_peak.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);

        if last_ui_sync.elapsed() >= Duration::from_millis(220) {
            update_status(smooth_peak, runtime, &workers);
            last_ui_sync = Instant::now();
        }
        // Re-bind automatically if Windows default playback device changes.
        if opts.source_id.is_empty() && last_check.elapsed() >= Duration::from_millis(1200) {
            last_check = Instant::now();
            if let Ok(cur) = get_device(&enumerator, "")
                && let Some(cur_id) = device_id(&cur)
                && cur_id != src_id
            {
                break;
            }
        }
        thread::sleep(Duration::from_millis(if had_packet { 2 } else { 5 }));
    }

    let _ = unsafe { client.Stop() };
    for (_, shared, _) in &workers {
        shared.stop.store(true, Ordering::Relaxed);
    }
    for (_, _, handle) in workers {
        let _ = handle.join();
    }
    if let Ok(mut map) = targets.lock() {
        map.clear();
    }
    Ok(())
}

#[cfg(not(feature = "ui-test"))]
fn run_output_worker(target_id: String, sample_rate: u32, shared: Arc<OutputShared>) {
    use windows::Win32::{
        Media::Audio::{
            AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            IAudioClient, IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
        },
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    };
    let _com = ComGuard::init();
    let set_status = |msg: &str, err: bool| {
        if let Ok(mut s) = shared.status.lock() {
            *s = (msg.to_string(), err);
        }
    };

    while !shared.stop.load(Ordering::Relaxed) {
        let enumerator: Result<IMMDeviceEnumerator, _> =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) };
        let Ok(enumerator) = enumerator else {
            set_status("Audio Windows tidak tersedia", true);
            sleep_stop(&shared.stop, 1500);
            continue;
        };
        let Ok(dev) = get_device(&enumerator, &target_id) else {
            set_status("Terputus • Menunggu perangkat", true);
            sleep_stop(&shared.stop, 1500);
            continue;
        };
        let Ok(client): Result<IAudioClient, _> = (unsafe { dev.Activate(CLSCTX_ALL, None) })
        else {
            set_status("Gagal membuka output", true);
            sleep_stop(&shared.stop, 1500);
            continue;
        };
        let wf = stereo_float_format(sample_rate);
        let init = unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                260_000, // 26 ms low-latency shared-mode buffer
                0,
                &wf,
                None,
            )
        };
        if let Err(e) = init {
            set_status(&format!("Tidak dapat memulai ({})", e.code()), true);
            sleep_stop(&shared.stop, 2000);
            continue;
        }
        let Ok(buffer_frames) = (unsafe { client.GetBufferSize() }) else {
            set_status("Buffer output gagal", true);
            sleep_stop(&shared.stop, 1500);
            continue;
        };
        let Ok(render): Result<IAudioRenderClient, _> = (unsafe { client.GetService() }) else {
            set_status("Layanan render gagal", true);
            sleep_stop(&shared.stop, 1500);
            continue;
        };
        if unsafe { client.Start() }.is_err() {
            set_status("Gagal menjalankan output", true);
            sleep_stop(&shared.stop, 1500);
            continue;
        }

        let mut temp = vec![0.0f32; buffer_frames as usize * 2];
        let mut last_muted: Option<bool> = None;
        set_status("Aktif • Terhubung", false);
        while !shared.stop.load(Ordering::Relaxed) {
            let padding = match unsafe { client.GetCurrentPadding() } {
                Ok(p) => p,
                Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                    set_status("Terputus • Mencoba ulang…", true);
                    break;
                }
                Err(_) => break,
            };
            let free = buffer_frames.saturating_sub(padding) as usize;
            if free > 0 {
                let slice = &mut temp[..free * 2];
                let muted = shared.muted.load(Ordering::Relaxed);
                let gain = if muted {
                    0.0
                } else {
                    shared.volume.load(Ordering::Relaxed).clamp(0, 100) as f32 / 100.0
                };
                if let Ok(mut ring) = shared.ring.lock() {
                    ring.set_delay_ms(shared.delay_ms.load(Ordering::Relaxed));
                    ring.pop_into(slice, gain);
                } else {
                    slice.fill(0.0);
                }
                let ptr = match unsafe { render.GetBuffer(free as u32) } {
                    Ok(p) => p,
                    Err(e) if e.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                        set_status("Terputus • Mencoba ulang…", true);
                        break;
                    }
                    Err(_) => break,
                };
                unsafe {
                    std::ptr::copy_nonoverlapping(slice.as_ptr(), ptr as *mut f32, free * 2);
                    let _ = render.ReleaseBuffer(free as u32, 0);
                }
                if last_muted != Some(muted) {
                    last_muted = Some(muted);
                    set_status(
                        if muted {
                            "Aktif • Dibisukan"
                        } else {
                            "Aktif • Terhubung"
                        },
                        false,
                    );
                }
            }
            thread::sleep(Duration::from_millis(3));
        }
        let _ = unsafe { client.Stop() };
        if !shared.stop.load(Ordering::Relaxed) {
            sleep_stop(&shared.stop, 1200);
        }
    }
}

#[cfg(not(feature = "ui-test"))]
fn sleep_stop(stop: &AtomicBool, ms: u64) {
    let steps = (ms / 100).max(1);
    for _ in 0..steps {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppAudioSession {
    pub pid: u32,
    pub name: String,
    pub exe_path: String,
    pub volume: i32,
    pub muted: bool,
}

#[cfg(any(not(feature = "ui-test"), test))]
fn is_hidden_audio_process(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower == "audiodg" || lower == "audiodg.exe"
}

#[cfg(feature = "ui-test")]
pub fn list_app_sessions() -> Vec<AppAudioSession> {
    vec![
        AppAudioSession {
            pid: 1001,
            name: "Chrome".into(),
            exe_path: "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".into(),
            volume: 80,
            muted: false,
        },
        AppAudioSession {
            pid: 1002,
            name: "Spotify".into(),
            exe_path: "C:\\Users\\Demo\\AppData\\Roaming\\Spotify\\Spotify.exe".into(),
            volume: 65,
            muted: false,
        },
        AppAudioSession {
            pid: 1003,
            name: "Discord".into(),
            exe_path: "C:\\Users\\Demo\\AppData\\Local\\Discord\\Update.exe".into(),
            volume: 100,
            muted: true,
        },
    ]
}

#[cfg(feature = "ui-test")]
pub fn set_app_session_volume(_pid: u32, _volume: i32) {}
#[cfg(feature = "ui-test")]
pub fn set_app_session_mute(_pid: u32, _muted: bool) {}
#[cfg(feature = "ui-test")]
pub fn test_output_chime(_device_id: String) {}
#[cfg(feature = "ui-test")]
pub fn get_endpoint_volume(_device_id: &str) -> (i32, bool) {
    (100, false)
}
#[cfg(feature = "ui-test")]
pub fn set_endpoint_volume(_device_id: &str, _volume: i32) {}
#[cfg(feature = "ui-test")]
pub fn set_endpoint_mute(_device_id: &str, _muted: bool) {}

#[cfg(not(feature = "ui-test"))]
fn with_endpoint_volume<T>(
    device_id: &str,
    f: impl FnOnce(&windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume) -> Option<T>,
) -> Option<T> {
    use windows::Win32::{
        Media::Audio::{Endpoints::IAudioEndpointVolume, IMMDeviceEnumerator, MMDeviceEnumerator},
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    };
    let _com = ComGuard::init();
    unsafe {
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = get_device(&en, device_id).ok()?;
        let ep: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).ok()?;
        f(&ep)
    }
}

#[cfg(not(feature = "ui-test"))]
pub fn get_endpoint_volume(device_id: &str) -> (i32, bool) {
    with_endpoint_volume(device_id, |ep| unsafe {
        let vol = ep.GetMasterVolumeLevelScalar().ok()?;
        let muted = ep.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        Some(((vol * 100.0).round().clamp(0.0, 100.0) as i32, muted))
    })
    .unwrap_or((100, false))
}

#[cfg(not(feature = "ui-test"))]
pub fn set_endpoint_volume(device_id: &str, volume: i32) {
    let level = (volume.clamp(0, 100) as f32) / 100.0;
    let _ = with_endpoint_volume(device_id, |ep| unsafe {
        let _ = ep.SetMasterVolumeLevelScalar(level, std::ptr::null());
        Some(())
    });
}

#[cfg(not(feature = "ui-test"))]
pub fn set_endpoint_mute(device_id: &str, muted: bool) {
    let _ = with_endpoint_volume(device_id, |ep| unsafe {
        let _ = ep.SetMute(muted, std::ptr::null());
        Some(())
    });
}

#[cfg(not(feature = "ui-test"))]
pub fn test_output_chime(device_id: String) {
    thread::spawn(move || {
        use windows::Win32::{
            Media::Audio::{
                AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
                AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient,
                IMMDeviceEnumerator, MMDeviceEnumerator,
            },
            System::Com::{CLSCTX_ALL, CoCreateInstance},
        };
        let _com = ComGuard::init();
        let Ok(en): windows::core::Result<IMMDeviceEnumerator> =
            (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
        else {
            return;
        };
        let Ok(dev) = get_device(&en, &device_id) else {
            return;
        };
        let Ok(client): windows::core::Result<IAudioClient> =
            (unsafe { dev.Activate(CLSCTX_ALL, None) })
        else {
            return;
        };
        let sr = 48_000u32;
        let wf = stereo_float_format(sr);
        if unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                800_000,
                0,
                &wf,
                None,
            )
        }
        .is_err()
        {
            return;
        }
        let Ok(buf_frames) = (unsafe { client.GetBufferSize() }) else {
            return;
        };
        let Ok(render): windows::core::Result<IAudioRenderClient> = (unsafe { client.GetService() })
        else {
            return;
        };
        if unsafe { client.Start() }.is_err() {
            return;
        }
        let total = (sr as f32 * 0.55) as usize;
        let mut cursor = 0usize;
        let mut temp = vec![0.0f32; buf_frames as usize * 2];
        while cursor < total {
            let Ok(pad) = (unsafe { client.GetCurrentPadding() }) else {
                break;
            };
            let free = buf_frames.saturating_sub(pad) as usize;
            if free > 0 {
                let n = free.min(total - cursor);
                let slice = &mut temp[..n * 2];
                for i in 0..n {
                    let t = (cursor + i) as f32 / sr as f32;
                    let n1 = (t * std::f32::consts::TAU * 523.25).sin() * (-t * 7.5).exp();
                    let t2 = (t - 0.12).max(0.0);
                    let n2 = if t >= 0.12 {
                        (t2 * std::f32::consts::TAU * 783.99).sin() * (-t2 * 6.5).exp()
                    } else {
                        0.0
                    };
                    let atk = (t / 0.01).min(1.0);
                    let v = ((n1 * 0.35 + n2 * 0.35) * atk).clamp(-0.9, 0.9);
                    slice[i * 2] = v;
                    slice[i * 2 + 1] = v;
                }
                if let Ok(ptr) = unsafe { render.GetBuffer(n as u32) } {
                    unsafe {
                        std::ptr::copy_nonoverlapping(slice.as_ptr(), ptr as *mut f32, n * 2);
                        let _ = render.ReleaseBuffer(n as u32, 0);
                    }
                }
                cursor += n;
            }
            thread::sleep(Duration::from_millis(8));
        }
        thread::sleep(Duration::from_millis(120));
        let _ = unsafe { client.Stop() };
    });
}

#[cfg(not(feature = "ui-test"))]
fn toolhelp_process_map() -> HashMap<u32, String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    let mut map = HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return map;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if !exe.is_empty() {
                    map.insert(entry.th32ProcessID, exe);
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    map
}

#[cfg(not(feature = "ui-test"))]
fn resolve_process(pid: u32, snap: &HashMap<u32, String>) -> (String, String) {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    };
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !h.is_null() {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok != 0 {
                let path = String::from_utf16_lossy(&buf[..len as usize]);
                let exe = path.rsplit('\\').next().unwrap_or(&path);
                return (crate::store::friendly_app_name(exe), path);
            }
        }
    }
    // Fallback for elevated/service processes (e.g., Sunshine) where OpenProcess is denied.
    if let Some(exe) = snap.get(&pid) {
        return (crate::store::friendly_app_name(exe), String::new());
    }
    (String::new(), String::new())
}

#[cfg(not(feature = "ui-test"))]
pub fn list_app_sessions() -> Vec<AppAudioSession> {
    use windows::{
        Win32::{
            Media::Audio::{
                AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2,
                IMMDeviceEnumerator, ISimpleAudioVolume, MMDeviceEnumerator, eConsole, eRender,
            },
            System::Com::{CLSCTX_ALL, CoCreateInstance},
        },
        core::Interface,
    };
    let _com = ComGuard::init();
    let snap = toolhelp_process_map();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let Ok(en): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return out;
        };
        let Ok(mgr): windows::core::Result<IAudioSessionManager2> =
            dev.Activate(CLSCTX_ALL, None)
        else {
            return out;
        };
        let Ok(list) = mgr.GetSessionEnumerator() else {
            return out;
        };
        let Ok(count) = list.GetCount() else {
            return out;
        };
        for i in 0..count {
            let Ok(ctrl) = list.GetSession(i) else {
                continue;
            };
            if ctrl.GetState().ok() == Some(AudioSessionStateExpired) {
                continue;
            }
            let Ok(ctrl2): windows::core::Result<IAudioSessionControl2> = ctrl.cast() else {
                continue;
            };
            let Ok(pid) = ctrl2.GetProcessId() else {
                continue;
            };
            if pid == 0 || !seen.insert(pid) {
                continue;
            }
            let (mut name, mut exe_path) = resolve_process(pid, &snap);
            if name.is_empty()
                && let Ok(disp) = ctrl.GetDisplayName()
            {
                let d = disp.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(disp.0 as _));
                let d = d.trim();
                if !d.is_empty() && !d.starts_with('@') {
                    name = d.to_string();
                }
            }
            if name.is_empty() {
                name = format!("App {pid}");
            }
            if is_hidden_audio_process(&name)
                || is_hidden_audio_process(exe_path.rsplit('\\').next().unwrap_or(""))
            {
                continue;
            }
            if exe_path.is_empty()
                && let Ok(ip) = ctrl.GetIconPath()
            {
                let raw = ip.to_string().unwrap_or_default();
                windows::Win32::System::Com::CoTaskMemFree(Some(ip.0 as _));
                let clean = raw.split(',').next().unwrap_or("").trim().trim_matches('"');
                if !clean.is_empty() && !clean.starts_with('@') && std::path::Path::new(clean).exists()
                {
                    exe_path = clean.to_string();
                }
            }
            let Ok(vol): windows::core::Result<ISimpleAudioVolume> = ctrl.cast() else {
                continue;
            };
            let level = vol.GetMasterVolume().unwrap_or(1.0);
            let muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
            out.push(AppAudioSession {
                pid,
                name,
                exe_path,
                volume: (level * 100.0).round().clamp(0.0, 100.0) as i32,
                muted,
            });
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

#[cfg(not(feature = "ui-test"))]
fn with_app_session_volume(pid: u32, f: impl Fn(&windows::Win32::Media::Audio::ISimpleAudioVolume)) {
    use windows::{
        Win32::{
            Media::Audio::{
                IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
                ISimpleAudioVolume, MMDeviceEnumerator, eConsole, eRender,
            },
            System::Com::{CLSCTX_ALL, CoCreateInstance},
        },
        core::Interface,
    };
    let _com = ComGuard::init();
    unsafe {
        let Ok(en): windows::core::Result<IMMDeviceEnumerator> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return;
        };
        let Ok(dev) = en.GetDefaultAudioEndpoint(eRender, eConsole) else {
            return;
        };
        let Ok(mgr): windows::core::Result<IAudioSessionManager2> =
            dev.Activate(CLSCTX_ALL, None)
        else {
            return;
        };
        let Ok(list) = mgr.GetSessionEnumerator() else {
            return;
        };
        let Ok(count) = list.GetCount() else {
            return;
        };
        for i in 0..count {
            if let Ok(ctrl) = list.GetSession(i)
                && let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>()
                && ctrl2.GetProcessId().ok() == Some(pid)
                && let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>()
            {
                f(&vol);
            }
        }
    }
}

#[cfg(not(feature = "ui-test"))]
pub fn set_app_session_volume(pid: u32, volume: i32) {
    let level = (volume.clamp(0, 100) as f32) / 100.0;
    with_app_session_volume(pid, |vol| {
        let _ = unsafe { vol.SetMasterVolume(level, std::ptr::null()) };
    });
}

#[cfg(not(feature = "ui-test"))]
pub fn set_app_session_mute(pid: u32, muted: bool) {
    with_app_session_volume(pid, |vol| {
        let _ = unsafe { vol.SetMute(muted, std::ptr::null()) };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_fifo_and_drift_drop() {
        let mut r = RingBuffer::new(1000); // 1 frame/ms -> pre_roll=16, target=32, high=80
        let a: Vec<f32> = (0..60).map(|i| i as f32 * 0.01).collect();
        r.push_stereo(&a);
        let mut out = [0.0f32; 20];
        assert!(r.pop_into(&mut out, 0.5));
        assert!((out[1] - 0.005).abs() < 1e-6);

        // Push well beyond high_water to confirm drift drop trims oldest samples.
        let big: Vec<f32> = vec![0.25; 500];
        r.push_stereo(&big);
        assert!(r.data.len() <= r.high_water);

        // Underrun fills remaining samples cleanly with silence.
        let mut large_out = vec![1.0f32; 400];
        let _ = r.pop_into(&mut large_out, 1.0);
        assert_eq!(*large_out.last().unwrap(), 0.0);
        assert!(!r.primed);
    }

    #[test]
    fn convert_formats_to_stereo() {
        let mut out = Vec::new();
        // 16-bit mono -> duplicated L/R
        let mono_fmt = StreamFormat {
            sample_rate: 48000,
            channels: 1,
            bits_per_sample: 16,
            kind: SampleKind::Int16,
        };
        let raw_i16 = 16384i16.to_le_bytes();
        let peak = convert_to_stereo(&raw_i16, 1, mono_fmt, &mut out);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.5).abs() < 1e-4 && (out[1] - 0.5).abs() < 1e-4);
        assert!((peak - 0.5).abs() < 1e-4);

        // 32-bit float stereo
        let f32_fmt = StreamFormat {
            sample_rate: 48000,
            channels: 2,
            bits_per_sample: 32,
            kind: SampleKind::Float32,
        };
        let mut raw_f = Vec::new();
        raw_f.extend_from_slice(&0.25f32.to_le_bytes());
        raw_f.extend_from_slice(&(-0.75f32).to_le_bytes());
        let peak = convert_to_stereo(&raw_f, 1, f32_fmt, &mut out);
        assert!((out[0] - 0.25).abs() < 1e-6);
        assert!((out[1] + 0.75).abs() < 1e-6);
        assert!((peak - 0.75).abs() < 1e-6);
    }

    #[test]
    fn options_normalize_and_source_skip() {
        let mut opts = AudioOptions {
            enabled: false,
            source_id: String::new(),
            outputs: vec![
                AudioOutputConfig {
                    id: "a".into(),
                    name: "A".into(),
                    enabled: true,
                    volume: 150,
                    muted: false,
                    delay_ms: 0,
                },
                AudioOutputConfig {
                    id: "a".into(),
                    name: "Dup".into(),
                    enabled: false,
                    volume: -5,
                    muted: true,
                    delay_ms: 0,
                },
                AudioOutputConfig {
                    id: "b".into(),
                    name: "B".into(),
                    enabled: true,
                    volume: -10,
                    muted: false,
                    delay_ms: 999,
                },
            ],
            presets: Vec::new(),
        };
        opts.normalize();
        assert_eq!(opts.outputs.len(), 2);
        assert_eq!(opts.outputs[0].volume, 100);
        assert_eq!(opts.outputs[1].volume, 0);
        assert_eq!(opts.outputs[1].delay_ms, 300);

        let devs = vec![
            DeviceInfo {
                id: "a".into(),
                name: "Speaker".into(),
                is_default: true,
            },
            DeviceInfo {
                id: "b".into(),
                name: "BT".into(),
                is_default: false,
            },
        ];
        assert_eq!(resolve_source_id(&opts, &devs), Some("a"));
        let snap = AudioEngine::new().snapshot(&opts, &devs);
        assert!(snap.rows.iter().find(|r| r.id == "a").unwrap().is_source);
        assert!(!snap.rows.iter().find(|r| r.id == "b").unwrap().is_source);
    }

    #[test]
    fn enumerate_outputs_safe() {
        let devs = enumerate_outputs();
        let ids: HashSet<_> = devs.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids.len(), devs.len());
    }

    #[test]
    fn audio_session_filter_and_toolhelp() {
        assert!(is_hidden_audio_process("audiodg"));
        assert!(is_hidden_audio_process("AudioDG.EXE"));
        assert!(!is_hidden_audio_process("chrome.exe"));
        #[cfg(not(feature = "ui-test"))]
        {
            let snap = toolhelp_process_map();
            assert!(snap.contains_key(&std::process::id()));
        }
    }
}
