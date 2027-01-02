// Unified persistent notification thread grouping, filtering, and hover sizing helpers.
use crate::store::NotifRow;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifMsg {
    pub id: i32,
    pub body: String,
    pub time_label: String,
    pub action_payload: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotifThread {
    pub source: String,
    pub thread_key: String,
    pub title: String,
    pub latest_body: String,
    pub latest_time: String,
    pub latest_id: i32,
    pub latest_ts: i64,
    pub count: usize,
    pub action_kind: String,
    pub action_payload: String,
    /// Chronological order (oldest -> newest) so chat bubbles read naturally top-to-bottom.
    pub messages: Vec<NotifMsg>,
}

pub fn wa_thread_key(preview_mode: &str, sanitized_title: &str) -> String {
    if preview_mode == "private" {
        "wa:private".to_string()
    } else {
        let k = sanitized_title.trim().to_lowercase();
        if k.is_empty() {
            "wa:whatsapp".to_string()
        } else {
            format!("wa:{k}")
        }
    }
}

/// Group newest-first DB rows into newest-first threads while preserving chronological chat bubbles inside each thread.
pub fn group_threads(rows: &[NotifRow]) -> Vec<NotifThread> {
    let mut map: HashMap<(String, String), usize> = HashMap::new();
    let mut threads: Vec<NotifThread> = Vec::new();
    for r in rows {
        let key = (r.source.clone(), r.thread_key.clone());
        if let Some(&idx) = map.get(&key) {
            let t = &mut threads[idx];
            t.count += 1;
            t.messages.push(NotifMsg {
                id: r.id,
                body: r.body.clone(),
                time_label: r.time_label.clone(),
                action_payload: r.action_payload.clone(),
            });
            // Keep the newest non-empty live action payload (e.g. a live WA notice id).
            if t.action_payload.is_empty() && !r.action_payload.is_empty() {
                t.action_payload = r.action_payload.clone();
                t.action_kind = r.action_kind.clone();
            }
        } else {
            let idx = threads.len();
            map.insert(key, idx);
            threads.push(NotifThread {
                source: r.source.clone(),
                thread_key: r.thread_key.clone(),
                title: r.title.clone(),
                latest_body: r.body.clone(),
                latest_time: r.time_label.clone(),
                latest_id: r.id,
                latest_ts: r.created_at,
                count: 1,
                action_kind: r.action_kind.clone(),
                action_payload: r.action_payload.clone(),
                messages: vec![NotifMsg {
                    id: r.id,
                    body: r.body.clone(),
                    time_label: r.time_label.clone(),
                    action_payload: r.action_payload.clone(),
                }],
            });
        }
    }
    for t in &mut threads {
        t.messages.reverse();
    }
    threads.sort_by(|a, b| (b.latest_ts, b.latest_id).cmp(&(a.latest_ts, a.latest_id)));
    threads
}

/// Filter threads for Mode 3 tabs: 0=Semua, 1=WhatsApp, 2=Pengingat (+Fokus), 3=Sistem.
pub fn filter_threads<'a>(threads: &'a [NotifThread], filter: i32) -> Vec<&'a NotifThread> {
    threads
        .iter()
        .filter(|t| match filter {
            1 => t.source == "whatsapp",
            2 => matches!(t.source.as_str(), "reminder" | "focus"),
            3 => !matches!(t.source.as_str(), "whatsapp" | "reminder" | "focus"),
            _ => true,
        })
        .collect()
}

pub fn thread_inline_text(t: &NotifThread) -> (String, String) {
    let title = if t.count > 1 && t.source == "whatsapp" {
        format!("({}) {}", t.count, t.title)
    } else {
        t.title.clone()
    };
    let single_body = t.latest_body.split_whitespace().collect::<Vec<_>>().join(" ");
    (title, single_body)
}

/// Compute `(count, badge_kind)` for the fixed right-wing notification pill.
/// `badge_kind`: 0=muted/none, 1=whatsapp, 2=reminder, 3=other/system.
pub fn badge_state(threads: &[NotifThread], wa_unread: i32) -> (i32, i32) {
    let mut active_wa = 0i32;
    let mut active_rem = 0i32;
    let mut active_other = 0i32;
    for t in threads {
        let c = t.count as i32;
        match t.source.as_str() {
            "whatsapp" => active_wa += c,
            "reminder" => active_rem += c,
            _ => active_other += c,
        }
    }
    let total = wa_unread.max(active_wa) + active_rem + active_other;
    let kind = if active_rem > 0 {
        2
    } else if wa_unread > 0 || active_wa > 0 {
        1
    } else if active_other > 0 {
        3
    } else {
        0
    };
    (total, kind)
}

pub fn source_display_name(source: &str) -> &'static str {
    match source {
        "whatsapp" => "WhatsApp",
        "reminder" => "Pengingat",
        "focus" => "Fokus",
        "window" => "Jendela",
        "update" => "Pembaruan",
        "disk" => "Disk",
        "ai" => "Sorela AI",
        _ => "Sistem",
    }
}

/// Estimate hover preview card height `(height, scrollable)` matching the compact phone-style layout.
pub fn estimate_hover_height(bubbles: &[String], pop_w: f32) -> (f32, bool) {
    let count = bubbles.len().max(1);
    let chars_per_line = if count > 1 {
        ((pop_w - 104.0) / 5.2).floor().max(22.0) as usize
    } else {
        ((pop_w - 56.0) / 5.2).floor().max(26.0) as usize
    };
    let mut content_h = 0.0f32;
    for (i, b) in bubbles.iter().enumerate() {
        let mut lines = 0usize;
        for raw in b.split('\n') {
            let len = raw.chars().count();
            lines += if len == 0 {
                1
            } else {
                len.div_ceil(chars_per_line)
            };
        }
        lines = lines.max(1);
        if count > 1 {
            content_h += (lines as f32) * 14.5 + 8.0;
            if i + 1 < count {
                content_h += 1.0;
            }
        } else {
            content_h += (lines as f32) * 14.5 + 4.0;
        }
    }
    if bubbles.is_empty() {
        content_h = 20.0;
    }
    // Actual chrome: 36 hdr + 8 body pad + 1 footer div + 33 footer bar + 2 bottom margin = 80px.
    let raw_h = 80.0 + content_h;
    let min_h = 98.0;
    let max_h = 268.0;
    (raw_h.clamp(min_h, max_h), raw_h > max_h)
}

pub fn thread_key_id(source: &str, thread_key: &str) -> String {
    format!("{source}|{thread_key}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i32, source: &str, key: &str, title: &str, body: &str, ts: i64) -> NotifRow {
        NotifRow {
            id,
            source: source.into(),
            thread_key: key.into(),
            title: title.into(),
            body: body.into(),
            created_at: ts,
            time_label: format!("12:00:{:02}", id % 60),
            action_kind: if source == "whatsapp" { "wa-open" } else { "" }.into(),
            action_payload: format!("{id}"),
        }
    }

    #[test]
    fn groups_wa_threads_chronologically_and_orders_latest_first() {
        let rows = vec![
            row(3, "whatsapp", "wa:budi", "Budi", "Chat 2", 30),
            row(2, "reminder", "alarm:1", "Rapat", "Siapkan slide", 20),
            row(1, "whatsapp", "wa:budi", "Budi", "Chat 1", 10),
        ];
        let threads = group_threads(&rows);
        assert_eq!(threads.len(), 2);
        assert_eq!(threads[0].thread_key, "wa:budi");
        assert_eq!(threads[0].count, 2);
        assert_eq!(threads[0].latest_body, "Chat 2");
        assert_eq!(threads[0].messages[0].body, "Chat 1");
        assert_eq!(threads[0].messages[1].body, "Chat 2");
        assert_eq!(thread_inline_text(&threads[0]).0, "(2) Budi");
        assert_eq!(filter_threads(&threads, 1).len(), 1);
        assert_eq!(filter_threads(&threads, 2).len(), 1);
        assert_eq!(filter_threads(&threads, 3).len(), 0);
        // 93 WA unread + 1 reminder = 94; kind=2 (reminder highlight)
        assert_eq!(badge_state(&threads, 93), (94, 2));
        // Privacy key never leaks raw sender name in private mode
        assert_eq!(wa_thread_key("private", "Budi"), "wa:private");
        assert_eq!(wa_thread_key("full", "  Budi Santoso "), "wa:budi santoso");
        let (h1, s1) = estimate_hover_height(&["Halo".into()], 344.0);
        assert!(!s1 && h1 >= 98.0);
        let five_short: Vec<String> = vec![
            "Sticker".into(),
            "sayangloo".into(),
            "ndak sayang gapapa".into(),
            "kamuloo kok malas potong".into(),
            "besok yaa".into(),
        ];
        let (h5, s5) = estimate_hover_height(&five_short, 344.0);
        assert!(!s5 && h5 < 230.0);
        let many: Vec<String> = (0..12).map(|i| format!("Pesan panjang ke-{i} dari pengirim")).collect();
        let (h2, s2) = estimate_hover_height(&many, 344.0);
        assert!(s2 && h2 == 268.0);
    }
}
