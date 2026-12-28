use std::time::{Duration, Instant};

/// Cumulative daily work stopwatch (persisted per calendar day in SQLite).
pub struct Focus {
    pub task_id: i32,
    pub task_title: String,
    pub target_notified: bool,
    accumulated: Duration,
    since: Option<Instant>,
}
impl Focus {
    pub fn new(initial_seconds: i64, target_minutes: i32) -> Self {
        let secs = initial_seconds.max(0) as u64;
        Self {
            task_id: 0,
            task_title: String::new(),
            target_notified: target_minutes > 0 && secs >= target_minutes as u64 * 60,
            accumulated: Duration::from_secs(secs),
            since: None,
        }
    }
    pub fn running(&self) -> bool {
        self.since.is_some()
    }
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.accumulated.saturating_add(
            self.since
                .map_or(Duration::ZERO, |t| now.saturating_duration_since(t)),
        )
    }
    pub fn elapsed_secs(&self, now: Instant) -> i64 {
        self.elapsed(now).as_secs() as i64
    }
    pub fn toggle(&mut self, now: Instant) {
        if self.running() {
            self.accumulated = self.elapsed(now);
            self.since = None;
        } else {
            self.since = Some(now);
        }
    }
    pub fn adjust_secs(&mut self, now: Instant, delta_secs: i64, target_minutes: i32) {
        let next = (self.elapsed(now).as_secs_f64() + delta_secs as f64).max(0.0);
        self.accumulated = Duration::from_secs_f64(next);
        if self.since.is_some() {
            self.since = Some(now);
        }
        if target_minutes <= 0 || (self.accumulated.as_secs() as i64) < target_minutes as i64 * 60 {
            self.target_notified = false;
        }
    }
    pub fn reset(&mut self) {
        self.accumulated = Duration::ZERO;
        self.since = None;
        self.target_notified = false;
    }
    pub fn target_reached(&self, now: Instant, target_minutes: i32) -> bool {
        target_minutes > 0 && self.elapsed_secs(now) >= target_minutes as i64 * 60
    }
    pub fn progress(&self, now: Instant, target_minutes: i32) -> f32 {
        if target_minutes <= 0 {
            return 0.0;
        }
        (self.elapsed(now).as_secs_f32() / (target_minutes as f32 * 60.0)).clamp(0.0, 1.0)
    }
    pub fn display(&self, now: Instant, target_minutes: i32) -> (String, f32) {
        let secs = self.elapsed_secs(now);
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        (format!("{h:02}:{m:02}:{s:02}"), self.progress(now, target_minutes))
    }
}

pub fn format_duration_short(minutes: i32) -> String {
    let m = minutes.max(0);
    if m == 0 {
        "0 mnt".into()
    } else if m < 60 {
        format!("{m} mnt")
    } else if m % 60 == 0 {
        format!("{}j", m / 60)
    } else {
        format!("{}j {}m", m / 60, m % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stopwatch_pause_adjust_target_and_reset() {
        let now = Instant::now();
        let mut f = Focus::new(0, 480);
        assert!(!f.running());
        assert_eq!(f.display(now, 480), ("00:00:00".into(), 0.0));
        f.toggle(now);
        assert_eq!(f.display(now + Duration::from_secs(3661), 480).0, "01:01:01");
        f.toggle(now + Duration::from_secs(90));
        assert_eq!(f.elapsed_secs(now + Duration::from_secs(300)), 90);
        f.adjust_secs(now + Duration::from_secs(300), 900, 480);
        assert_eq!(f.display(now + Duration::from_secs(300), 480).0, "00:16:30");
        f.adjust_secs(now + Duration::from_secs(300), -9999, 480);
        assert_eq!(f.elapsed_secs(now + Duration::from_secs(300)), 0);
        let mut done = Focus::new(480 * 60, 480);
        assert!(done.target_notified);
        assert!(done.target_reached(now, 480));
        assert_eq!(done.progress(now, 480), 1.0);
        done.reset();
        assert_eq!(done.elapsed_secs(now), 0);
        assert!(!done.target_notified);
        assert_eq!(format_duration_short(0), "0 mnt");
        assert_eq!(format_duration_short(45), "45 mnt");
        assert_eq!(format_duration_short(90), "1j 30m");
        assert_eq!(format_duration_short(480), "8j");
    }
}
