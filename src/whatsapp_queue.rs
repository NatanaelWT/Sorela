use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

pub const MAX_WAITING: usize = 64;
pub const MAX_AGE: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct Card {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub received: Instant,
}

#[derive(Default)]
pub struct Queue {
    waiting: VecDeque<Card>,
    pub active: Option<Card>,
    pub dropped: u64,
    pub expired: u64,
    pub cancelled: u64,
}

fn clean(s: &str, limit: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(limit)
        .collect()
}

pub fn preview(card: &Card, mode: &str) -> (String, String) {
    let title = clean(&card.title, 48);
    let body = clean(&card.body, 100);
    let generic = title.is_empty() || title.eq_ignore_ascii_case("WhatsApp");
    match mode {
        "full" => (
            if generic { "WhatsApp".into() } else { title },
            if body.is_empty() {
                "Pesan baru".into()
            } else {
                body
            },
        ),
        "sender" => (
            if generic { "WhatsApp".into() } else { title },
            "Pesan baru".into(),
        ),
        _ => ("WhatsApp".into(), "Pesan baru".into()),
    }
}

impl Queue {
    pub fn is_empty(&self) -> bool {
        self.active.is_none() && self.waiting.is_empty()
    }
    pub fn push(&mut self, card: Card) -> bool {
        if self.waiting.len() >= MAX_WAITING {
            self.dropped += 1;
            return false;
        }
        self.waiting.push_back(card);
        true
    }
    pub fn next(&mut self) -> Option<&Card> {
        if self.active.is_none() {
            self.active = self.waiting.pop_front();
        }
        self.active.as_ref()
    }
    pub fn pause(&mut self) {
        if let Some(card) = self.active.take() {
            self.waiting.push_front(card);
        }
    }
    pub fn finish(&mut self, id: u64) -> Option<Card> {
        if self.active.as_ref().is_some_and(|c| c.id == id) {
            self.active.take()
        } else {
            None
        }
    }
    pub fn prune(&mut self, now: Instant, mut valid: impl FnMut(u64) -> bool) -> Vec<u64> {
        let mut removed = Vec::new();
        self.waiting.retain(|c| {
            let alive = valid(c.id);
            let fresh = now.saturating_duration_since(c.received) <= MAX_AGE;
            let keep = alive && fresh;
            if !keep {
                if !alive {
                    self.cancelled = self.cancelled.saturating_add(1);
                } else {
                    self.expired = self.expired.saturating_add(1);
                }
                removed.push(c.id);
            }
            keep
        });
        if self.active.as_ref().is_some_and(|c| !valid(c.id)) {
            self.cancelled = self.cancelled.saturating_add(1);
            removed.push(self.active.take().unwrap().id);
        }
        removed
    }
    pub fn clear(&mut self) -> Vec<u64> {
        self.active
            .take()
            .into_iter()
            .chain(self.waiting.drain(..))
            .map(|c| c.id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn card(id: u64, received: Instant) -> Card {
        Card {
            id,
            title: format!("Andi {id}"),
            body: "Pesan rahasia".into(),
            received,
        }
    }
    #[test]
    fn fifo_and_click_id_are_stable() {
        let t = Instant::now();
        let mut q = Queue::default();
        for id in 1..=3 {
            assert!(q.push(card(id, t)));
        }
        assert_eq!(q.next().unwrap().id, 1);
        assert!(q.finish(2).is_none());
        q.pause();
        assert_eq!(q.next().unwrap().id, 1);
        assert_eq!(q.finish(1).unwrap().id, 1);
        assert!(q.finish(1).is_none());
        assert_eq!(q.next().unwrap().id, 2);
    }
    #[test]
    fn privacy_and_invalid_modes() {
        let c = card(1, Instant::now());
        assert_eq!(
            preview(&c, "private"),
            ("WhatsApp".into(), "Pesan baru".into())
        );
        assert_eq!(preview(&c, "unknown"), preview(&c, "private"));
        assert_eq!(preview(&c, "sender").1, "Pesan baru");
        assert_eq!(preview(&c, "full").1, "Pesan rahasia");
        assert!(!clean("abc\u{202e}def\nxyz", 40).contains('\u{202e}'));
    }
    #[test]
    fn capacity_expiry_and_site_close() {
        let t = Instant::now();
        let mut q = Queue::default();
        for id in 0..MAX_WAITING as u64 {
            assert!(q.push(card(id, t)));
        }
        assert!(!q.push(card(100, t)));
        assert_eq!(q.dropped, 1);
        assert_eq!(q.next().unwrap().id, 0);
        assert_eq!(q.prune(t, |id| id != 0).len(), 1);
        assert_eq!(q.cancelled, 1);
        assert_eq!(
            q.prune(t + MAX_AGE + Duration::from_secs(1), |_| true)
                .len(),
            63
        );
        assert_eq!(q.expired, 63);
    }
}
