use std::time::{Duration, Instant};

pub struct Focus {
    pub minutes: i32,
    pub break_minutes: i32,
    pub rest: bool,
    pub task_id: i32,
    pub task_title: String,
    remaining: Duration,
    since: Option<Instant>,
}
impl Focus {
    pub fn new(minutes: i32) -> Self {
        if minutes == 0 {
            Self::new_break(5)
        } else {
            Self::new_focus(minutes.clamp(1, 120))
        }
    }
    pub fn new_focus(minutes: i32) -> Self {
        let minutes = minutes.clamp(1, 120);
        Self {
            minutes,
            break_minutes: 5,
            rest: false,
            task_id: 0,
            task_title: String::new(),
            remaining: Duration::from_secs(minutes as u64 * 60),
            since: None,
        }
    }
    pub fn new_break(break_minutes: i32) -> Self {
        let break_minutes = break_minutes.clamp(1, 60);
        Self {
            minutes: 0,
            break_minutes,
            rest: true,
            task_id: 0,
            task_title: String::new(),
            remaining: Duration::from_secs(break_minutes as u64 * 60),
            since: None,
        }
    }
    pub fn with_task(mut self, id: i32, title: String) -> Self {
        self.task_id = id;
        self.task_title = if id > 0 { title } else { String::new() };
        self
    }
    pub fn running(&self) -> bool {
        self.since.is_some()
    }
    pub fn left(&self, now: Instant) -> Duration {
        self.remaining.saturating_sub(
            self.since
                .map_or(Duration::ZERO, |t| now.saturating_duration_since(t)),
        )
    }
    pub fn toggle(&mut self, now: Instant) {
        if self.running() {
            self.remaining = self.left(now);
            self.since = None;
        } else {
            self.since = Some(now);
        }
    }
    pub fn display(&self, now: Instant) -> (String, f32) {
        let left = self.left(now).as_secs_f32();
        let s = left.ceil() as i32;
        let total = if self.rest {
            self.break_minutes as f32 * 60.0
        } else {
            self.minutes as f32 * 60.0
        }
        .max(1.0);
        (
            format!("{:02}:{:02}", s / 60, s % 60),
            (1.0 - left / total).clamp(0.0, 1.0),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pause_resume_and_break() {
        let now = Instant::now();
        let mut f = Focus::new(25);
        f.toggle(now);
        assert_eq!(f.display(now + Duration::from_millis(900)).0, "25:00");
        f.toggle(now + Duration::from_secs(30));
        assert_eq!(f.display(now + Duration::from_secs(60)).0, "24:30");
        f.toggle(now + Duration::from_secs(60));
        assert!(f.left(now + Duration::from_secs(1530)).is_zero());
        assert_eq!(Focus::new(0).display(now).0, "05:00");
        let long_b = Focus::new_break(15);
        assert_eq!(long_b.display(now).0, "15:00");
        assert!(long_b.rest);
        assert_eq!(long_b.display(now).1, 0.0);
    }
}
