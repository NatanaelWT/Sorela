// Windows Global System Media Transport Controls (SMTC) reader/controller.
// Runs on a dedicated MTA worker thread so WinRT never blocks the Slint UI thread.
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{self, Sender},
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaState {
    pub has_session: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub source: String,
    pub has_timeline: bool,
    pub progress: f32,
    pub elapsed: String,
    pub duration: String,
}

pub fn format_media_time(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

pub fn compute_media_progress(
    start_ticks: i64,
    pos_ticks: i64,
    end_ticks: i64,
) -> (bool, f32, String, String) {
    let dur_secs = (end_ticks.saturating_sub(start_ticks)) / 10_000_000;
    if dur_secs <= 0 || dur_secs > 86_400 {
        return (false, 0.0, String::new(), String::new());
    }
    let pos_secs = ((pos_ticks.saturating_sub(start_ticks)) / 10_000_000).clamp(0, dur_secs);
    let ratio = (pos_secs as f32 / dur_secs as f32).clamp(0.0, 1.0);
    (
        true,
        ratio,
        format_media_time(pos_secs),
        format_media_time(dur_secs),
    )
}

#[derive(Clone, Copy, Debug)]
pub enum MediaCmd {
    Toggle,
    Next,
    Prev,
    ToggleSorela,
    NextSorela,
    PrevSorela,
    Shutdown,
}

pub fn friendly_media_source(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return String::new();
    }
    if lower.contains("sorela") {
        "Sorela".into()
    } else if lower.contains("spotify") {
        "Spotify".into()
    } else if lower.contains("chrome") {
        "Chrome".into()
    } else if lower.contains("msedge") || lower.contains("edge") {
        "Edge".into()
    } else if lower.contains("firefox") {
        "Firefox".into()
    } else if lower.contains("brave") {
        "Brave".into()
    } else if lower.contains("vlc") {
        "VLC".into()
    } else if lower.contains("music") || lower.contains("zune") {
        "Media Player".into()
    } else {
        let tail = raw.rsplit(['\\', '/', '!']).next().unwrap_or(raw);
        let clean = tail.trim_end_matches(".exe").trim();
        if clean.is_empty() {
            "Media".into()
        } else {
            clean.chars().take(18).collect()
        }
    }
}

pub struct MediaEngine {
    tx: Option<Sender<MediaCmd>>,
    state: Arc<Mutex<MediaState>>,
    enabled: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
}

#[cfg(feature = "ui-test")]
impl MediaEngine {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(MediaState {
            has_session: true,
            playing: true,
            title: "Sleep Instantly Within 3 Minutes ♥ Sleep Music".into(),
            artist: "Sleep Sounds 4k - HDR".into(),
            source: "Chrome".into(),
            has_timeline: true,
            progress: 0.42,
            elapsed: "01:16".into(),
            duration: "03:00".into(),
        }));
        Self {
            tx: None,
            state,
            enabled: Arc::new(AtomicBool::new(true)),
            generation: Arc::new(AtomicU64::new(1)),
        }
    }
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
    pub fn snapshot(&self) -> MediaState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn send(&self, cmd: MediaCmd) {
        if let Ok(mut s) = self.state.lock() {
            match cmd {
                MediaCmd::Toggle | MediaCmd::ToggleSorela => s.playing = !s.playing,
                MediaCmd::Next | MediaCmd::NextSorela => {
                    s.title = "Senja Tenang".into();
                    s.artist = "Sorela Studio".into();
                }
                MediaCmd::Prev | MediaCmd::PrevSorela => {
                    s.title = "Lofi Sore".into();
                    s.artist = "Sorela Studio".into();
                }
                MediaCmd::Shutdown => {}
            }
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(not(feature = "ui-test"))]
impl MediaEngine {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(MediaState::default()));
        let enabled = Arc::new(AtomicBool::new(true));
        let generation = Arc::new(AtomicU64::new(0));
        let shared = Arc::clone(&state);
        let en = Arc::clone(&enabled);
        let gen_ref = Arc::clone(&generation);
        let _ = std::thread::Builder::new()
            .name("sorela-media".into())
            .spawn(move || worker(rx, shared, en, gen_ref));
        Self {
            tx: Some(tx),
            state,
            enabled,
            generation,
        }
    }
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }
    pub fn snapshot(&self) -> MediaState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }
    pub fn send(&self, cmd: MediaCmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }
}

impl Drop for MediaEngine {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(MediaCmd::Shutdown);
        }
    }
}

#[cfg(not(feature = "ui-test"))]
fn worker(
    rx: mpsc::Receiver<MediaCmd>,
    shared: Arc<Mutex<MediaState>>,
    enabled: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
) {
    use std::time::{Duration, Instant};
    use windows::{
        Media::Control::{
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        },
        Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    };

    let init_ok = unsafe { RoInitialize(RO_INIT_MULTITHREADED).is_ok() };
    let mut manager: Option<windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager> = None;
    let mut retry_delay = Duration::from_secs(1);
    let mut next_retry = Instant::now();

    loop {
        let is_on = enabled.load(Ordering::Relaxed);
        if is_on {
            if manager.is_none() && Instant::now() >= next_retry {
                manager = Manager::RequestAsync().ok().and_then(|op| op.join().ok());
                if manager.is_none() {
                    next_retry = Instant::now() + retry_delay;
                    retry_delay = (retry_delay * 2).min(Duration::from_secs(15));
                } else {
                    retry_delay = Duration::from_secs(1);
                }
            }
            let next = read_media_state(&manager);
            if let Ok(mut guard) = shared.lock()
                && *guard != next
            {
                *guard = next;
                generation.fetch_add(1, Ordering::Relaxed);
            }
        } else if let Ok(mut guard) = shared.lock()
            && guard.has_session
        {
            *guard = MediaState::default();
            generation.fetch_add(1, Ordering::Relaxed);
        }
        let wait = if is_on {
            Duration::from_millis(1200)
        } else {
            Duration::from_millis(2000)
        };
        match rx.recv_timeout(wait) {
            Ok(MediaCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(cmd) => {
                if let Some(session) = manager.as_ref().and_then(|m| m.GetCurrentSession().ok()) {
                    let targeted_sorela = matches!(cmd, MediaCmd::ToggleSorela | MediaCmd::NextSorela | MediaCmd::PrevSorela);
                    let source_is_sorela = session.SourceAppUserModelId()
                        .is_ok_and(|s| s.to_string_lossy().to_ascii_lowercase().contains("sorela"));
                    if targeted_sorela && !source_is_sorela { continue; }
                    let _ = match cmd {
                        MediaCmd::Toggle => session.TryTogglePlayPauseAsync().ok().and_then(|op| op.join().ok()),
                        MediaCmd::Next => session.TrySkipNextAsync().ok().and_then(|op| op.join().ok()),
                        MediaCmd::Prev => session.TrySkipPreviousAsync().ok().and_then(|op| op.join().ok()),
                        MediaCmd::ToggleSorela => session.TryTogglePlayPauseAsync().ok().and_then(|op| op.join().ok()),
                        MediaCmd::NextSorela => session.TrySkipNextAsync().ok().and_then(|op| op.join().ok()),
                        MediaCmd::PrevSorela => session.TrySkipPreviousAsync().ok().and_then(|op| op.join().ok()),
                        MediaCmd::Shutdown => None,
                    };
                    std::thread::sleep(Duration::from_millis(140));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    if init_ok {
        unsafe { RoUninitialize() };
    }

    fn read_media_state(
        manager: &Option<windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager>,
    ) -> MediaState {
        let Some(mgr) = manager else {
            return MediaState::default();
        };
        let Ok(session) = mgr.GetCurrentSession() else {
            return MediaState::default();
        };
        let playing = session
            .GetPlaybackInfo()
            .and_then(|i| i.PlaybackStatus())
            .is_ok_and(|s| s == Status::Playing);
        let source = session
            .SourceAppUserModelId()
            .map(|s| friendly_media_source(&s.to_string_lossy()))
            .unwrap_or_default();
        let (title, artist) = match session.TryGetMediaPropertiesAsync().ok().and_then(|op| op.join().ok()) {
            Some(props) => (
                props.Title().map(|s| s.to_string_lossy().trim().to_string()).unwrap_or_default(),
                props.Artist().map(|s| s.to_string_lossy().trim().to_string()).unwrap_or_default(),
            ),
            None => (String::new(), String::new()),
        };
        if title.is_empty() && artist.is_empty() && !playing {
            return MediaState::default();
        }
        let (has_timeline, progress, elapsed, duration) = session
            .GetTimelineProperties()
            .ok()
            .and_then(|tl| {
                let s = tl.StartTime().ok()?.Duration;
                let p = tl.Position().ok()?.Duration;
                let e = tl.EndTime().ok()?.Duration;
                Some(compute_media_progress(s, p, e))
            })
            .unwrap_or((false, 0.0, String::new(), String::new()));
        MediaState {
            has_session: true,
            playing,
            title: if title.is_empty() { "Media aktif".into() } else { title },
            artist,
            source,
            has_timeline,
            progress,
            elapsed,
            duration,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn friendly_source_names() {
        assert_eq!(friendly_media_source("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
        assert_eq!(friendly_media_source("Chrome"), "Chrome");
        assert_eq!(friendly_media_source("Microsoft.MicrosoftEdge.Stable"), "Edge");
        assert_eq!(friendly_media_source("Sorela"), "Sorela");
        assert_eq!(friendly_media_source(r"C:\Tools\vlc.exe"), "VLC");
        assert_eq!(friendly_media_source(""), "");
    }

    #[test]
    fn timeline_formatting_and_bounds() {
        assert_eq!(format_media_time(76), "01:16");
        assert_eq!(format_media_time(3725), "1:02:05");
        assert_eq!(format_media_time(-4), "00:00");
        let (ok, ratio, el, dur) = compute_media_progress(0, 90 * 10_000_000, 180 * 10_000_000);
        assert!(ok);
        assert!((ratio - 0.5).abs() < 0.001);
        assert_eq!(el, "01:30");
        assert_eq!(dur, "03:00");
        assert!(!compute_media_progress(0, 50, 0).0);
        assert!(!compute_media_progress(0, 50, 90_000 * 10_000_000).0);
    }
}
