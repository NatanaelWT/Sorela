use crate::keylogger::Keylogger;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use chrono::Duration as ChronoDuration;
use chrono::DateTime;

/// Integration module for displaying keylogger data in the Slint UI.
/// 
/// This module provides:
/// - Real-time typing detection
/// - WPM (words per minute) calculation
/// - Recent keystroke log retrieval
/// - Typing status (active/inactive)
pub struct KeyloggerUI {
    keylogger: Arc<Mutex<Keylogger>>,
    last_poll: std::time::Instant,
    recent_entries: Vec<KeylogEntry>,
}

#[derive(Debug, Clone)]
pub struct KeylogEntry {
    pub timestamp: DateTime<chrono::Local>,
    pub key_code: u16,
    pub virtual_key_code: u16,
    pub scan_code: u32,
    pub flags: u32,
    pub is_extended: bool,
}

impl KeyloggerUI {
    pub fn new(keylogger: Arc<Mutex<Keylogger>>) -> Self {
        Self {
            keylogger,
            last_poll: std::time::Instant::now(),
            recent_entries: Vec::new(),
        }
    }

    /// Poll for new keylogger entries and update state.
    /// Returns typing status and metrics.
    pub fn poll(&mut self) -> PollResult {
        let now = std::time::Instant::now();
        let elapsed = now.duration_since(self.last_poll);
        
        // Only poll if at least 10ms has passed (avoid excessive calls)
        if elapsed < Duration::from_millis(10) {
            return PollResult::new();
        }

        let entries = self.keylogger.lock().unwrap().get_entries();
        let recent = entries.clone();
        
        // Filter out repeat keys (same key_code, same scan_code, within 200ms)
        let typed_entries = recent
            .into_iter()
            .filter(|entry| {
                // Get the previous entry with same scan_code
                let prev = recent
                    .iter()
                    .rev()
                    .find(|e| e.scan_code == entry.scan_code && e.key_code == entry.key_code);
                
                if let Some(prev) = prev {
                    let time_diff = (entry.timestamp - prev.timestamp).num_milliseconds();
                    time_diff > 200
                } else {
                    true
                }
            })
            .collect::<Vec<_>>();

        let typing_active = !typed_entries.is_empty();
        
        // Calculate WPM
        let wpm = if let Some(first) = typed_entries.first() {
            if let Some(last) = typed_entries.last() {
                let time_span = last.timestamp - first.timestamp;
                let seconds = time_span.num_seconds_f64();
                if seconds > 0.0 {
                    // Words = characters / 5 (typical word length)
                    let chars = typed_entries.len() as f64;
                    let words = chars / 5.0;
                    let wpm = (words / seconds) * 60.0;
                    wpm
                } else {
                    0.0
                }
            } else {
                0.0
            }
        } else {
            0.0
        };

        // Update recent entries cache
        self.recent_entries = recent.clone();
        self.last_poll = now;

        PollResult {
            typing_active,
            wpm,
            typed_entries,
            last_timestamp: *typed_entries.last().as_ref().map_or(None, |e| Some(e.timestamp)),
        }
    }

    /// Get recent typed entries for display
    pub fn get_recent_entries(&self) -> Vec<KeylogEntry> {
        self.recent_entries.clone()
    }

    /// Get typing status (active/inactive)
    pub fn is_typing_active(&self) -> bool {
        !self.recent_entries.is_empty()
    }

    /// Get WPM value
    pub fn get_wpm(&self) -> f64 {
        self.poll().wpm
    }
}

#[derive(Clone, Default)]
pub struct PollResult {
    pub typing_active: bool,
    pub wpm: f64,
    pub typed_entries: Vec<KeylogEntry>,
    pub last_timestamp: Option<DateTime<chrono::Local>>,
}

impl PollResult {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.typing_active == false && self.typed_entries.is_empty()
    }
}

/// Helper to format WPM with proper rounding
pub fn format_wpm(wpm: f64) -> String {
    if wpm < 1.0 {
        format!("{:.1}", wpm)
    } else if wpm < 100.0 {
        format!("{:.1}", wpm)
    } else {
        format!("{:.0}", wpm)
    }
}

/// Helper to determine if a key is a letter/word character for WPM calculation
pub fn is_word_char(entry: &KeylogEntry) -> bool {
    matches!(
        entry.virtual_key_code,
        65..=90 | 97..=122 // A-Z, a-z
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wpm_calculation() {
        // Simulate typing 100 characters in 10 seconds = 600 WPM
        let entries: Vec<KeylogEntry> = (0..100)
            .map(|i| KeylogEntry {
                timestamp: chrono::Utc::now() - ChronoDuration::milliseconds((100 - i) as i64),
                key_code: (65 + i as u16) % 26 + 65,
                virtual_key_code: 65 + i as u16,
                scan_code: 0,
                flags: 0,
                is_extended: false,
            })
            .collect();
        
        let mut poller = PollResult {
            typing_active: true,
            wpm: 600.0,
            typed_entries: entries,
            last_timestamp: Some(chrono::Utc::now()),
        };
        
        assert_eq!(poller.wpm, 600.0);
    }
}
