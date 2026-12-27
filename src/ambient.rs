// Procedural ambient sound generator (rain, brown noise, evening breeze).
// Synthesized in memory with zero external audio assets and smooth fade-in/out.
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, Ordering},
};
#[cfg(not(feature = "ui-test"))]
use std::{
    thread::{self, JoinHandle},
    time::Duration,
};

#[cfg(any(not(feature = "ui-test"), test))]
#[derive(Clone)]
struct Rng(u64);
#[cfg(any(not(feature = "ui-test"), test))]
impl Rng {
    fn next_f32(&mut self) -> f32 {
        // xorshift64* -> [-1.0, 1.0]
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        let v = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        ((v >> 40) as f32 / (1u32 << 23) as f32) - 1.0
    }
}

#[cfg(any(not(feature = "ui-test"), test))]
struct Synth {
    rng_l: Rng,
    rng_r: Rng,
    brown_l: f32,
    brown_r: f32,
    rain_l: f32,
    rain_r: f32,
    wind_l: f32,
    wind_r: f32,
    wind_phase: f32,
    drop_env: f32,
    drop_phase: f32,
    drop_freq: f32,
    drop_pan: f32,
    fade: f32,
    sample_rate: f32,
}
#[cfg(any(not(feature = "ui-test"), test))]
impl Synth {
    fn new(sample_rate: u32) -> Self {
        Self {
            rng_l: Rng(0x9E37_79B9_7F4A_7C15),
            rng_r: Rng(0xD1B5_4A32_D192_ED03),
            brown_l: 0.0,
            brown_r: 0.0,
            rain_l: 0.0,
            rain_r: 0.0,
            wind_l: 0.0,
            wind_r: 0.0,
            wind_phase: 0.0,
            drop_env: 0.0,
            drop_phase: 0.0,
            drop_freq: 1800.0,
            drop_pan: 0.5,
            fade: 0.0,
            sample_rate: sample_rate.max(8000) as f32,
        }
    }
    fn fill(&mut self, out: &mut [f32], mode: i32, target_gain: f32, active: bool) {
        let step = 1.0 / (self.sample_rate * 0.65);
        let goal = if active && mode > 0 { 1.0 } else { 0.0 };
        let frames = out.len() / 2;
        for f in 0..frames {
            if self.fade < goal {
                self.fade = (self.fade + step).min(goal);
            } else if self.fade > goal {
                self.fade = (self.fade - step).max(goal);
            }
            let wl = self.rng_l.next_f32();
            let wr = self.rng_r.next_f32();
            let (l, r) = match mode {
                1 => {
                    // Soft rain: gentle low-passed hiss + occasional delicate droplets.
                    self.rain_l = self.rain_l * 0.86 + wl * 0.14;
                    self.rain_r = self.rain_r * 0.86 + wr * 0.14;
                    if self.drop_env < 0.002 && wl > 0.9965 {
                        self.drop_env = 0.08 + wr.abs() * 0.07;
                        self.drop_freq = 1200.0 + wr.abs() * 1600.0;
                        self.drop_pan = 0.25 + (wl + 1.0) * 0.25;
                        self.drop_phase = 0.0;
                    }
                    let drop = if self.drop_env >= 0.002 {
                        self.drop_phase += std::f32::consts::TAU * self.drop_freq / self.sample_rate;
                        let s = self.drop_phase.sin() * self.drop_env;
                        self.drop_env *= 0.997;
                        s
                    } else {
                        0.0
                    };
                    (
                        self.rain_l * 0.55 + drop * (1.0 - self.drop_pan),
                        self.rain_r * 0.55 + drop * self.drop_pan,
                    )
                }
                2 => {
                    // Deep warm brown noise.
                    self.brown_l = (self.brown_l + wl * 0.028) * 0.994;
                    self.brown_r = (self.brown_r + wr * 0.028) * 0.994;
                    (self.brown_l * 2.2, self.brown_r * 2.2)
                }
                3 => {
                    // Evening breeze: slow swaying filter over soft noise.
                    self.wind_phase = (self.wind_phase + 0.09 / self.sample_rate) % 1.0;
                    let swell = 0.5 + 0.5 * (self.wind_phase * std::f32::consts::TAU).sin();
                    let alpha = 0.015 + swell * 0.055;
                    self.wind_l = self.wind_l * (1.0 - alpha) + wl * alpha;
                    self.wind_r = self.wind_r * (1.0 - alpha) + wr * alpha;
                    let env = 0.45 + swell * 0.55;
                    (self.wind_l * 2.8 * env, self.wind_r * 2.8 * env)
                }
                _ => (0.0, 0.0),
            };
            let g = target_gain * self.fade;
            out[f * 2] = (l * g).clamp(-0.95, 0.95);
            out[f * 2 + 1] = (r * g).clamp(-0.95, 0.95);
        }
    }
}

pub struct AmbientEngine {
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    mode: Arc<AtomicI32>,
    volume: Arc<AtomicI32>,
    #[cfg(not(feature = "ui-test"))]
    worker: Option<JoinHandle<()>>,
}
impl Default for AmbientEngine {
    fn default() -> Self {
        Self::new()
    }
}
impl AmbientEngine {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            active: Arc::new(AtomicBool::new(false)),
            mode: Arc::new(AtomicI32::new(0)),
            volume: Arc::new(AtomicI32::new(45)),
            #[cfg(not(feature = "ui-test"))]
            worker: None,
        }
    }
    pub fn update(&mut self, mode: i32, volume: i32, should_play: bool) {
        let mode = mode.clamp(0, 3);
        let volume = volume.clamp(0, 100);
        self.mode.store(mode, Ordering::Relaxed);
        self.volume.store(volume, Ordering::Relaxed);
        let want = should_play && mode > 0 && volume > 0;
        self.active.store(want, Ordering::Relaxed);

        #[cfg(not(feature = "ui-test"))]
        {
            if want && self.worker.is_none() {
                self.stop.store(false, Ordering::Relaxed);
                let stop = self.stop.clone();
                let active = self.active.clone();
                let m = self.mode.clone();
                let v = self.volume.clone();
                self.worker = Some(thread::spawn(move || {
                    run_ambient(stop, active, m, v);
                }));
            } else if !want && self.worker.is_some() {
                // Allow brief fade-out inside worker; if mode==0 join on drop or next tick.
                if let Some(h) = self.worker.as_ref()
                    && h.is_finished()
                {
                    let _ = self.worker.take().unwrap().join();
                }
            }
        }
    }
    pub fn shutdown(&mut self) {
        self.active.store(false, Ordering::Relaxed);
        self.stop.store(true, Ordering::Relaxed);
        #[cfg(not(feature = "ui-test"))]
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}
impl Drop for AmbientEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(not(feature = "ui-test"))]
fn run_ambient(
    stop: Arc<AtomicBool>,
    active: Arc<AtomicBool>,
    mode: Arc<AtomicI32>,
    volume: Arc<AtomicI32>,
) {
    use windows::Win32::{
        Media::Audio::{
            AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioRenderClient,
            IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, eConsole, eRender,
        },
        System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize},
    };
    let com_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _g = Guard(com_hr.is_ok());

    let sr = 48_000u32;
    let wf = WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: 2,
        nSamplesPerSec: sr,
        nAvgBytesPerSec: sr * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let Ok(en): windows::core::Result<IMMDeviceEnumerator> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return;
    };
    let Ok(dev) = (unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole) }) else {
        return;
    };
    let Ok(client): windows::core::Result<IAudioClient> =
        (unsafe { dev.Activate(CLSCTX_ALL, None) })
    else {
        return;
    };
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

    let mut synth = Synth::new(sr);
    let mut temp = vec![0.0f32; buf_frames as usize * 2];
    let mut idle_ticks = 0u32;
    while !stop.load(Ordering::Relaxed) {
        let on = active.load(Ordering::Relaxed);
        let cur_mode = mode.load(Ordering::Relaxed);
        let gain = volume.load(Ordering::Relaxed).clamp(0, 100) as f32 / 100.0 * 0.45;
        if let Ok(pad) = unsafe { client.GetCurrentPadding() } {
            let free = buf_frames.saturating_sub(pad) as usize;
            if free > 0 {
                let slice = &mut temp[..free * 2];
                synth.fill(slice, cur_mode, gain, on);
                if let Ok(ptr) = unsafe { render.GetBuffer(free as u32) } {
                    unsafe {
                        std::ptr::copy_nonoverlapping(slice.as_ptr(), ptr as *mut f32, free * 2);
                        let _ = render.ReleaseBuffer(free as u32, 0);
                    }
                }
            }
        }
        if !on && synth.fade < 0.001 {
            idle_ticks += 1;
            if idle_ticks > 40 {
                break;
            }
        } else {
            idle_ticks = 0;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = unsafe { client.Stop() };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rain_brown_wind_finite_and_fade_smooth() {
        let mut s = Synth::new(48_000);
        let mut buf = vec![0.0f32; 2048];
        for mode in [1, 2, 3] {
            s.fill(&mut buf, mode, 0.4, true);
            assert!(buf.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            assert!(buf.iter().any(|x| x.abs() > 0.0001));
        }
        // Fade out reaches silence cleanly
        for _ in 0..40 {
            s.fill(&mut buf, 1, 0.4, false);
        }
        assert!(s.fade < 0.01);
        assert!(buf.iter().all(|x| x.abs() < 0.01));
    }
}
