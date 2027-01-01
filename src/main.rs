#![windows_subsystem = "windows"]
mod ambient;
mod attach;
mod audio;
mod disk;
mod disk_extra;
mod disk_models;
mod disk_sys;
mod doc;
mod focus;
mod island;
mod layout;
mod media;
mod native;
mod network;
mod store;
mod sysmon;
mod updater;
mod vault;
mod windows;
mod keylogger;
mod ai;

use chrono::{Datelike, Local, Timelike};
use focus::Focus;
use slint::{ComponentHandle, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};
use store::{ALARM, Entry, LINK, NOTE, Result, Settings, Store, TASK};
slint::include_modules!();

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    Rc::new(VecModel::from(v)).into()
}
fn note_excerpt(body: &str) -> String {
    let (mut total, mut done) = (0usize, 0usize);
    let mut parts = Vec::new();
    for raw in body.lines() {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let clean = if let Some(rest) = t.strip_prefix("- [x] ").or_else(|| t.strip_prefix("- [X] ")) {
            total += 1;
            done += 1;
            rest.trim()
        } else if let Some(rest) = t.strip_prefix("- [ ] ") {
            total += 1;
            rest.trim()
        } else if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            rest.trim()
        } else {
            t.trim_start_matches('#').trim()
        };
        if !clean.is_empty() && parts.len() < 3 {
            parts.push(clean);
        }
    }
    let summary = parts.join(" · ");
    let clipped: String = summary.chars().take(120).collect();
    if total > 0 {
        format!("{done}/{total} selesai  ·  {clipped}")
    } else {
        clipped
    }
}
fn line(s: &str) -> SharedString {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(180)
        .collect::<String>()
        .into()
}
fn strip_md_prefix(line: &str) -> &str {
    let t = line.trim_start();
    for p in ["- [x] ", "- [X] ", "- [ ] ", "### ", "## ", "# ", "- ", "* "] {
        if let Some(rest) = t.strip_prefix(p) {
            return rest;
        }
    }
    t
}
fn count_words(s: &str) -> i32 {
    s.lines()
        .map(strip_md_prefix)
        .flat_map(str::split_whitespace)
        .count() as i32
}
fn parse_note_lines(body: &str) -> Vec<NoteLine> {
    body.lines()
        .enumerate()
        .filter_map(|(i, raw)| {
            let trimmed = raw.trim_start();
            if let Some(rest) = trimmed
                .strip_prefix("# ")
                .or_else(|| trimmed.strip_prefix("## "))
                .or_else(|| trimmed.strip_prefix("### "))
            {
                Some(NoteLine {
                    index: i as i32,
                    kind: 1,
                    text: rest.into(),
                    checked: false,
                })
            } else if let Some(rest) = trimmed
                .strip_prefix("- [x] ")
                .or_else(|| trimmed.strip_prefix("- [X] "))
            {
                (!rest.trim().is_empty()).then(|| NoteLine {
                    index: i as i32,
                    kind: 3,
                    text: rest.into(),
                    checked: true,
                })
            } else if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
                (!rest.trim().is_empty()).then(|| NoteLine {
                    index: i as i32,
                    kind: 3,
                    text: rest.into(),
                    checked: false,
                })
            } else if let Some(rest) = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "))
            {
                Some(NoteLine {
                    index: i as i32,
                    kind: 2,
                    text: rest.into(),
                    checked: false,
                })
            } else {
                Some(NoteLine {
                    index: i as i32,
                    kind: 0,
                    text: raw.into(),
                    checked: false,
                })
            }
        })
        .collect()
}
fn toggle_note_checkbox(body: &str, line_idx: usize) -> String {
    let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
    if let Some(l) = lines.get_mut(line_idx) {
        let indent_len = l.len() - l.trim_start().len();
        let (indent, trimmed) = l.split_at(indent_len);
        if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
            *l = format!("{indent}- [x] {rest}");
        } else if let Some(rest) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
        {
            *l = format!("{indent}- [ ] {rest}");
        }
    }
    lines.join("\n")
}
fn should_hide_on_close(tray: bool, tray_ok: bool, _island_enabled: bool) -> bool {
    tray && tray_ok
}
fn rgba_to_slint_image(img: attach::DecodedImage) -> slint::Image {
    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        &img.rgba,
        img.width,
        img.height,
    );
    slint::Image::from_rgba8(buf)
}
fn split_due_for_editor(due_text: &str, remind: bool) -> (String, String) {
    let trimmed = due_text.trim();
    if remind {
        if let Some((d, t)) = trimmed.split_once(' ') {
            let t_short: String = t.trim().chars().take(5).collect();
            return (d.trim().to_string(), if t_short.is_empty() { "09:00".into() } else { t_short });
        }
        return (trimmed.to_string(), "09:00".to_string());
    }
    (trimmed.chars().take(10).collect(), "09:00".to_string())
}
fn merge_due_from_editor(date_txt: &str, time_txt: &str, remind: bool) -> String {
    let d = date_txt.trim();
    if d.is_empty() {
        return String::new();
    }
    if !remind || d.contains(':') {
        return d.to_string();
    }
    let t = time_txt.trim();
    let t_eff = if t.is_empty() { "09:00" } else { t };
    format!("{d} {t_eff}")
}
fn note_checklist_counts(body: &str) -> (i32, i32) {
    let (mut done, mut total) = (0i32, 0i32);
    for raw in body.lines() {
        let t = raw.trim_start();
        if let Some(rest) = t.strip_prefix("- [x] ").or_else(|| t.strip_prefix("- [X] ")) {
            if !rest.trim().is_empty() {
                done += 1;
                total += 1;
            }
        } else if let Some(rest) = t.strip_prefix("- [ ] ") {
            if !rest.trim().is_empty() {
                total += 1;
            }
        }
    }
    (done, total)
}
fn insert_note_snippet(body: &str, kind: &str) -> String {
    let prefix = match kind {
        "task" => "- [ ] ",
        "bullet" => "- ",
        "heading" => "# ",
        _ => return body.to_string(),
    };
    if body.is_empty() || body.ends_with('\n') {
        format!("{body}{prefix}")
    } else {
        format!("{body}\n{prefix}")
    }
}
fn item(e: Entry, today_iso: &str) -> Item {
    let checkable = e.kind == TASK;
    let is_agenda = matches!(e.kind, TASK | NOTE | ALARM);
    let remind = e.remind || e.kind == ALARM;
    let due_text = if is_agenda && e.due > 0 {
        if remind {
            store::local_time(e.due, "%Y-%m-%d %H:%M")
        } else {
            store::local_time(e.due, "%Y-%m-%d")
        }
    } else {
        String::new()
    };
    let detail = if is_agenda {
        let mut parts = Vec::new();
        if e.done && e.kind == ALARM {
            parts.push("Selesai".to_string());
        }
        if remind && e.due > 0 {
            let d = store::local_time(e.due, "%Y-%m-%d");
            let when = if d == today_iso {
                format!("Hari ini {}", store::local_time(e.due, "%H:%M"))
            } else if d == store::shift_day_iso(today_iso, 1) {
                format!("Besok {}", store::local_time(e.due, "%H:%M"))
            } else {
                store::local_time(e.due, "%d/%m • %H:%M")
            };
            parts.push(when);
            let rep = store::repeat_label(e.repeat);
            if !rep.is_empty() {
                parts.push(rep.to_string());
            }
        } else if e.due > 0 {
            let d = store::local_time(e.due, "%Y-%m-%d");
            let label = if d == today_iso {
                "Hari ini".to_string()
            } else if d == store::shift_day_iso(today_iso, 1) {
                "Besok".to_string()
            } else {
                store::local_time(e.due, "%d/%m/%Y")
            };
            parts.push(label);
        }
        let snippet = note_excerpt(&e.body);
        if !snippet.is_empty() {
            parts.push(snippet);
        } else if e.kind == NOTE && e.due == 0 {
            parts.push(store::local_time(e.changed / 1000, "%d/%m/%Y • %H:%M"));
        }
        parts.join("  ·  ").into()
    } else if e.kind == LINK {
        let mut parts = Vec::new();
        if e.launch_monitor > 0 || e.launch_zone > 0 {
            let mon = if e.launch_monitor > 0 {
                format!("Monitor {}", e.launch_monitor)
            } else {
                "Utama".to_string()
            };
            if e.launch_zone > 0 {
                parts.push(format!("{mon} · {}", store::launch_zone_label(e.launch_zone)));
            } else {
                parts.push(mon);
            }
        }
        if !e.launch_profile.trim().is_empty() {
            parts.push(format!("Chrome: {}", e.launch_profile.trim()));
        }
        parts.push(line(&e.body).to_string());
        parts.join("  ·  ").into()
    } else {
        line(&e.body)
    };
    Item {
        id: e.id,
        kind: e.kind,
        title: e.title.into(),
        body: e.body.into(),
        detail,
        done: e.done,
        star: e.star,
        amount: 0.0,
        tag: e.tag.into(),
        repeat: e.repeat,
        due_text: due_text.into(),
        sessions: e.sessions,
        remind,
        checkable,
        launch_monitor: e.launch_monitor,
        launch_zone: e.launch_zone,
        launch_profile: e.launch_profile.into(),
        selected: false,
        icon: slint::Image::default(),
    }
}
fn matches_query(row: &Item, page: i32, filter: i32, q: &str, tag_filter: &str) -> bool {
    let filter_ok = if page == 1 || page == 3 || page == 4 {
        match filter {
            1 => row.checkable && !row.done,
            2 => row.remind && !row.done,
            3 => true, // Vault rows are pre-filtered separately in refresh()
            4 => row.checkable && row.done,
            _ => true,
        }
    } else {
        true
    };
    let tag_ok = tag_filter.is_empty() || row.tag.as_str() == tag_filter;
    let query_ok = q.is_empty()
        || row.title.to_lowercase().contains(q)
        || row.body.to_lowercase().contains(q)
        || row.tag.to_lowercase().contains(q);
    filter_ok && tag_ok && query_ok
}
enum ConfirmAction {
    RemoveItem(Item),
    ClearDoneTasks,
    ResetWorkToday,
    TrashDiskPath(String),
    ClearKeylogs { day_filter: Option<String> },
}
enum ToastAction {
    Restore(Entry),
    RevertToggle(i32, String),
    SnoozeAlarm(i32),
}

struct PendingAiConfirm {
    name: String,
    args: serde_json::Value,
}

struct PendingAiArchive {
    name: String,
    args: serde_json::Value,
    started: Instant,
    access_generation: u64,
    receiver: std::sync::mpsc::Receiver<std::result::Result<Vec<network::core::IpcResponse>, String>>,
}

enum AppsBgEvent {
    Apps(Vec<native::InstalledApp>),
    Icons(Vec<(String, Option<(u32, u32, Vec<u8>)>)>),
}

struct App {
    db: Store,
    dir: PathBuf,
    prefs: Settings,
    native: native::Native,
    audio: audio::AudioEngine,
    ambient: ambient::AmbientEngine,
    media: media::MediaEngine,
    sysmon: sysmon::SysMon,
    disk_scanner: disk::DiskScanner,
    disk_watcher: disk_sys::FsWatcher,
    disk_drives: Vec<disk::DriveInfo>,
    disk_custom_root: Option<String>,
    disk_models: Rc<RefCell<disk_models::DiskModelState>>,
    disk_tree_model: disk_models::DiskTreeModel,
    disk_file_model: disk_models::DiskFileModel,
    disk_ext_model: disk_models::DiskExtModel,
    disk_tm_buf: Option<disk::TreemapBuffer>,
    disk_zoom_idx: usize,
    disk_zoom_history: Vec<usize>,
    disk_tm_size: (f32, f32),
    disk_sort_tree: (i32, bool),
    disk_sort_file: (i32, bool),
    disk_sort_ext: (i32, bool),
    disk_max_files_mode: i32,
    disk_dup_method: i32,
    disk_dup_only: bool,
    disk_group_min_mode: i32,
    disk_multi_roots: Vec<String>,
    disk_selected_idx: Option<usize>,
    disk_active_ext: String,
    island_ui: slint::Weak<IslandWindow>,
    island_leave_at: Option<Instant>,
    island_alert_until: Option<Instant>,
    island_alert_total_secs: f32,
    island_alert_alarm_id: Option<i32>,
    island_alert_kind: i32,
    island_eq_step: u32,
    keylogger: keylogger::Keylogger,
    island_pulse_step: u32,
    island_topmost_step: u32,
    island_open_fg: usize,
    island_next_reminder: Option<String>,
    island_pinned_count: usize,
    island_anim_from: (f32, f32),
    island_anim_cur: (f32, f32),
    island_anim_target: (f32, f32),
    island_anim_start: Option<Instant>,
    island_allow_focus: bool,
    island_ai_had_focus: bool,
    island_ai_opened_at: Option<Instant>,
    island_morph_kick: Option<Rc<dyn Fn()>>,
    island_last_geom: (i32, i32, i32, bool, bool),
    last_sys_gen: u64,
    last_media_gen: u64,
    last_keylog_gen: u64,
    last_clock_min: u32,
    last_hour_refresh: (u32, u32),
    last_keylog_ui_sync: Instant,
    autostart_cached: bool,
    audio_sources: Vec<String>,
    audio_devices: Vec<audio::DeviceInfo>,
    installed_apps: Vec<native::InstalledApp>,
    installed_apps_loaded: bool,
    rack_dirty: bool,
    apps_loading: bool,
    icon_cache: HashMap<String, Option<slint::Image>>,
    pending_icon_keys: std::collections::HashSet<String>,
    bg_tx: std::sync::mpsc::Sender<AppsBgEvent>,
    bg_rx: std::sync::mpsc::Receiver<AppsBgEvent>,
    launcher_select_mode: bool,
    selected_link_ids: std::collections::HashSet<i32>,
    focus: Focus,
    last_focus_save: Instant,
    day: String,
    next_alarm: Option<i64>,
    last_tick: Instant,
    toast_until: Instant,
    toast_action: Option<ToastAction>,
    confirm: Option<ConfirmAction>,
    update_rx: Option<std::sync::mpsc::Receiver<updater::UpdateEvent>>,
    pending_update: Option<updater::UpdateInfo>,
    auto_update_at: Option<Instant>,
    ai_worker: Option<ai::AiWorkerHandle>,
    ai_archive: Option<PendingAiArchive>,
    ai_turn_external: bool,
    ai_actions: Vec<String>,
    ai_trace: Vec<ai::TraceStep>,
    ai_turn_started: Option<Instant>,
    ai_turn_session: i32,
    ai_turn_mode: i32,
    ai_compact_rx: Option<std::sync::mpsc::Receiver<ai::AiEvent>>,
    ai_compact_cutoff_id: i32,
    ai_compact_session: i32,
    ai_expanded_msgs: std::collections::HashSet<i32>,
    ai_mode: i32,
    ai_session_query: String,
    ai_active_session: i32,
    ai_pending_confirm: Option<PendingAiConfirm>,
    ai_test_rx: Option<std::sync::mpsc::Receiver<ai::AiEvent>>,
    ai_from_island: bool,
    vault_key: Option<[u8; 32]>,
    vault_pending_save: bool,
    vault_pending_toggle: bool,
    note_doc: doc::NoteDoc,
    note_active_block: usize,
    note_pending_atts: Vec<i32>,
    note_thumb_cache: HashMap<i32, Option<slint::Image>>,
    att_preview_id: Option<i32>,
    net: network::NetworkManager,
    last_net_poll: Instant,
    net_pending_ai_prompt: String,
    net_selected_protos: Vec<String>,
    net_flow_key: String,
    net_session_filter: String,
    net_expanded_layers: std::collections::HashSet<String>,
    net_active_detail: Option<network::core::PacketDetail>,
    net_selected_sessions: std::collections::HashSet<String>,
    net_flows_cache: Vec<network::core::FlowView>,
    net_flows_total: u64,
    net_flows_has_more: bool,
    net_flows_cursor: Option<(i64, String)>,
    net_domains_cache: Vec<network::core::DomainView>,
    net_domains_total: u64,
    net_domains_has_more: bool,
    net_domains_cursor: Option<(i64, i64)>,
    net_packets_cache: Vec<network::core::PacketView>,
    net_packets_total: u64,
    net_packets_has_more: bool,
    net_packets_cursor: Option<(i64, i64)>,
    net_history_cache: Vec<network::core::SessionView>,
    net_history_total: u64,
    net_history_has_more: bool,
    net_req_seq: u64,
    net_drawer_kind: i32,
    net_drawer_sid: String,
    net_drawer_target: String,
    net_svc_update_rx: Option<std::sync::mpsc::Receiver<std::result::Result<String, String>>>,
}
impl App {
    fn info(&mut self, ui: &MainWindow, msg: &str, error: bool) {
        self.toast_action = None;
        ui.set_toast_action_label("".into());
        ui.set_error(error);
        ui.set_toast(msg.into());
        self.toast_until = Instant::now() + Duration::from_secs(if error { 6 } else { 4 });
    }
    fn info_with_action(
        &mut self,
        ui: &MainWindow,
        msg: &str,
        label: &str,
        action: ToastAction,
        secs: u64,
    ) {
        self.toast_action = Some(action);
        ui.set_error(false);
        ui.set_toast(msg.into());
        ui.set_toast_action_label(label.into());
        self.toast_until = Instant::now() + Duration::from_secs(secs);
    }
    fn sync_awake(&self) {
        native::set_awake(self.focus.running() && self.prefs.focus_awake);
    }
    fn sync_ambient(&mut self) {
        let should_play = if self.prefs.ambient_follow_focus {
            self.focus.running()
        } else {
            self.prefs.ambient_mode > 0
        };
        self.ambient
            .update(self.prefs.ambient_mode, self.prefs.ambient_volume, should_play);
    }
    fn is_quiet_now(&self) -> bool {
        let now = Local::now();
        self.prefs.quiet_hours
            && native::is_quiet_hours(now.hour(), self.prefs.quiet_start, self.prefs.quiet_end)
    }
    fn sync_suasana(&self, ui: &MainWindow) {
        let now = Local::now();
        let dark = match self.prefs.theme_mode {
            1 => true,
            2 => native::is_sore_time(now.hour(), now.minute()),
            _ => false,
        };
        ui.set_theme_mode(self.prefs.theme_mode);
        ui.set_dark_theme(dark);
        native::tint_titlebar(dark);
        ui.set_clock(format!("{:02}:{:02}", now.hour(), now.minute()).into());
        ui.set_quiet_hours(self.prefs.quiet_hours);
        ui.set_quiet_start(self.prefs.quiet_start);
        ui.set_quiet_end(self.prefs.quiet_end);
        ui.set_quiet_active(self.is_quiet_now());
        ui.set_ambient_mode(self.prefs.ambient_mode);
        ui.set_ambient_volume(self.prefs.ambient_volume);
        ui.set_ambient_follow(self.prefs.ambient_follow_focus);
        ui.set_autostart(self.autostart_cached);
        ui.set_auto_check_updates(self.prefs.auto_check_updates);
        ui.set_update_repo(self.prefs.update_repo.as_str().into());
        ui.set_island_enabled(self.prefs.island_enabled);
        ui.set_island_hide_fullscreen(self.prefs.island_hide_fullscreen);
        ui.set_island_show_media(self.prefs.island_show_media);
        ui.set_island_monitor(self.prefs.island_monitor);
        ui.set_island_bar_mode(1);
        ui.set_keylog_enabled(self.prefs.keylogger_enabled);
        ui.set_sidebar_collapsed(self.prefs.sidebar_collapsed);
        self.sync_ai_settings(ui);
        if ui.get_page() == 8 && ui.get_monitor_choices().row_count() == 0 {
            let mons: Vec<MonitorChoice> = windows::list_monitors()
                .into_iter()
                .map(|m| MonitorChoice {
                    index: m.index,
                    label: m.label.into(),
                })
                .collect();
            ui.set_monitor_choices(model(mons));
        }
    }
    fn set_island_alert(&mut self, kind: i32, text: &str, alarm_id: Option<i32>, secs: u64) {
        let now = Instant::now();
        self.island_alert_kind = kind;
        self.island_alert_alarm_id = alarm_id;
        self.island_alert_total_secs = secs.max(1) as f32;
        self.island_alert_until = Some(now + Duration::from_secs(secs));
        if let Some(isl) = self.island_ui.upgrade() {
            isl.set_alert_active(true);
            isl.set_alert_kind(kind);
            isl.set_alert_text(text.into());
            isl.set_alert_progress(1.0);
            if self.prefs.island_enabled && isl.get_mode() == 0 {
                isl.set_mode(1);
            }
        }
    }
    fn clear_island_alert(&mut self) {
        self.island_alert_kind = 0;
        self.island_alert_alarm_id = None;
        self.island_alert_total_secs = 1.0;
        self.island_alert_until = None;
        if let Some(isl) = self.island_ui.upgrade() {
            isl.set_alert_active(false);
            isl.set_alert_kind(0);
            isl.set_alert_text("".into());
            isl.set_alert_progress(0.0);
            if isl.get_mode() == 1
                && !island::is_cursor_inside_island(
                    0,
                    1,
                    false,
                    island::bar_height_for_mode(self.prefs.island_bar_mode),
                )
            {
                isl.set_mode(0);
            }
        }
    }
    fn sync_island(&mut self, ui: &MainWindow, force_geom: bool) {
        let island_on = self.prefs.island_enabled;
        self.media.set_enabled(island_on && self.prefs.island_show_media);
        self.sysmon.set_active(island_on || ui.window().is_visible());
        if !island_on {
            island::remove_appbar();
            if self.island_last_geom.3 || force_geom {
                self.island_last_geom = (0, 0, -1, false, false);
                self.island_anim_start = None;
                self.island_allow_focus = false;
                let _ = island::sync_island_window(0, 468.0, 28.0, 28.0, 0, false, false, false);
            }
            return;
        }
        let Some(isl) = self.island_ui.upgrade() else {
            return;
        };
        let now = Instant::now();
        if self.island_alert_until.is_some_and(|t| now >= t) {
            self.clear_island_alert();
        } else if let Some(until) = self.island_alert_until {
            let rem = until.saturating_duration_since(now).as_secs_f32();
            let total = self.island_alert_total_secs.max(1.0);
            isl.set_alert_progress((rem / total).clamp(0.0, 1.0));
        }
        let alert_active = isl.get_alert_active();
        let focus_running = self.focus.running();

        let media_gen = self.media.generation();
        if force_geom || media_gen != self.last_media_gen {
            self.last_media_gen = media_gen;
            let media_snap = self.media.snapshot();
            isl.set_media_has_session(media_snap.has_session);
            isl.set_media_playing(media_snap.playing);
            isl.set_media_title(media_snap.title.as_str().into());
            isl.set_media_artist(media_snap.artist.as_str().into());
            isl.set_media_source(media_snap.source.as_str().into());
            isl.set_media_has_timeline(media_snap.has_timeline);
            isl.set_media_progress(media_snap.progress);
            isl.set_media_elapsed(media_snap.elapsed.as_str().into());
            isl.set_media_duration(media_snap.duration.as_str().into());
        }
        let media_playing = isl.get_media_playing();

        let mut active_outputs = 0i32;
        let mut all_muted = true;
        let mut audio_main_vol: Option<i32> = None;
        let mut first_vol: Option<i32> = None;
        for o in &self.prefs.audio.outputs {
            if o.enabled && o.id != self.prefs.audio.source_id {
                active_outputs += 1;
                if first_vol.is_none() {
                    first_vol = Some(o.volume);
                }
                if !o.muted {
                    all_muted = false;
                    if audio_main_vol.is_none() {
                        audio_main_vol = Some(o.volume);
                    }
                }
            }
        }
        let all_muted = active_outputs > 0 && all_muted;
        let audio_main_vol = audio_main_vol.or(first_vol).unwrap_or(100);

        let sys_gen = self.sysmon.generation();
        if force_geom || sys_gen != self.last_sys_gen {
            self.last_sys_gen = sys_gen;
            let sys = self.sysmon.snapshot();
            isl.set_cpu_pct(sys.cpu_pct);
            isl.set_ram_pct(sys.ram_pct);
            isl.set_disk_pct(sys.disk_pct);
            isl.set_gpu_pct(sys.gpu_pct);
            isl.set_net_label(sys.net_label.as_str().into());
            isl.set_net_speed(sys.net_speed.as_str().into());
            isl.set_net_kbps(sys.net_kbps);
            isl.set_net_ratio(sysmon::net_bar_ratio(sys.net_kbps));
        }

        let target_m = self.prefs.focus_target_minutes;
        let target_label = if target_m > 0 {
            focus::format_duration_short(target_m)
        } else {
            String::new()
        };
        isl.set_timer(ui.get_timer());
        isl.set_focus_running(focus_running);
        isl.set_focus_elapsed_secs(self.focus.elapsed_secs(now) as i32);
        isl.set_focus_target_reached(self.focus.target_reached(now, target_m));
        isl.set_focus_progress(self.focus.progress(now, target_m));
        isl.set_focus_target_label(target_label.as_str().into());
        isl.set_ambient_mode(self.prefs.ambient_mode);
        isl.set_audio_on(self.prefs.audio.enabled);
        isl.set_audio_all_muted(all_muted);
        isl.set_show_media(self.prefs.island_show_media);

        self.island_pulse_step = self.island_pulse_step.wrapping_add(1);
        isl.set_pulse_on((self.island_pulse_step / 4).is_multiple_of(2));

        let animate_eq = (self.prefs.island_show_media && media_playing)
            || (focus_running && self.prefs.ambient_mode > 0);
        if animate_eq {
            self.island_eq_step = self.island_eq_step.wrapping_add(1);
            let t = self.island_eq_step as f32 * 0.85;
            let bar = |phase: f32| 0.28 + 0.68 * (0.5 + 0.5 * (t + phase).sin());
            isl.set_eq_0(bar(0.0));
            isl.set_eq_1(bar(1.35));
            isl.set_eq_2(bar(2.7));
            isl.set_eq_3(bar(4.1));
        } else {
            isl.set_eq_0(0.24);
            isl.set_eq_1(0.42);
            isl.set_eq_2(0.32);
            isl.set_eq_3(0.22);
        }

        let lt = chrono::Local::now();
        let date_label = {
            use chrono::{Datelike, TimeZone, Timelike};
            if force_geom || lt.minute() != self.last_clock_min {
                self.last_clock_min = lt.minute();
                isl.set_clock_text(lt.format("%H:%M").to_string().into());
            }
            if force_geom || self.island_pulse_step == 1 || self.island_pulse_step.is_multiple_of(16) {
                let end_ts = lt
                    .date_naive()
                    .and_hms_opt(23, 59, 59)
                    .and_then(|dt| chrono::Local.from_local_datetime(&dt).earliest())
                    .map(|dt| dt.timestamp())
                    .unwrap_or_else(|| lt.timestamp() + 86_400);
                self.island_next_reminder = self
                    .db
                    .next_alarm_before(end_ts)
                    .ok()
                    .flatten()
                    .map(|(title, due)| format!("{} {}", store::local_time(due, "%H:%M"), title.trim()));
                self.island_pinned_count = windows::status().pinned.max(0) as usize;
            }
            island::format_id_short_date(lt.weekday().num_days_from_monday(), lt.day(), lt.month())
        };
        let slot = island::resolve_right_slot(
            self.island_next_reminder.as_deref(),
            self.prefs.audio.enabled,
            active_outputs,
            all_muted,
            audio_main_vol,
            self.prefs.ambient_mode,
            self.island_pinned_count,
            &date_label,
        );
        isl.set_right_slot_kind(slot.kind);
        isl.set_right_slot_text(slot.text.into());
        let island_mon = 0; // Locked to Monitor 1 (primary) Full-Width Edge Bar.
        let bar_mode = 1; // Always full 28px bar (thin mode removed).
        let bar_h = island::bar_height_for_mode(bar_mode);
        isl.set_bar_mode(bar_mode);
        island::sync_appbar(island_mon, true, bar_h);
        let edge_w = island::monitor_logical_width(island_mon);
        isl.set_edge_w(edge_w);
        let kl_gen = self.keylogger.generation();
        if force_geom || kl_gen != self.last_keylog_gen {
            self.last_keylog_gen = kl_gen;
            self.poll_keylogger(&isl);
        }
        let visible = !(self.prefs.island_hide_fullscreen && island::is_monitor_fullscreen(island_mon));
        let mode_now = isl.get_mode();
        let mut allow_focus = mode_now == 2 && isl.get_ai_quick_open();
        if !allow_focus {
            self.island_ai_had_focus = false;
            self.island_ai_opened_at = None;
        } else if !self.island_allow_focus {
            self.island_ai_had_focus = false;
            self.island_ai_opened_at = Some(now);
        }
        self.island_allow_focus = allow_focus;
        #[cfg(not(feature = "ui-test"))]
        if visible && !alert_active {
            let cur_mode = isl.get_mode();
            let inside = island::is_cursor_inside_island(island_mon, cur_mode, alert_active, bar_h);
            let fg_now = island::foreground_hwnd();
            if allow_focus && island::is_island_foreground() {
                self.island_ai_had_focus = true;
            }
            let fg_changed = if allow_focus {
                self.island_ai_had_focus && !island::is_island_foreground()
            } else {
                cur_mode == 2 && self.island_open_fg != 0 && fg_now != self.island_open_fg
            };
            let just_opened = allow_focus
                && self
                    .island_ai_opened_at
                    .is_some_and(|t| now.duration_since(t) < Duration::from_millis(250));
            let clicked_outside =
                cur_mode == 2 && !inside && !just_opened && island::is_mouse_button_down();
            // Keep Quick AI chat open even when the mouse cursor isn't hovering over the Island.
            let keep_open = inside || allow_focus;
            if keep_open {
                self.island_leave_at = None;
            }
            let leave_ms = if !keep_open && cur_mode > 0 && self.island_anim_start.is_none() {
                let leave = self.island_leave_at.get_or_insert(now);
                now.duration_since(*leave).as_millis()
            } else {
                0
            };
            if island::should_collapse_island(
                cur_mode,
                alert_active,
                keep_open,
                clicked_outside,
                fg_changed,
                self.island_anim_start.is_some(),
                leave_ms,
            ) {
                self.island_leave_at = None;
                self.island_open_fg = 0;
                self.island_ai_had_focus = false;
                self.island_ai_opened_at = None;
                isl.set_ai_quick_open(false);
                isl.set_mode(0);
                allow_focus = false;
                self.island_allow_focus = false;
            }
        }

        let mode = isl.get_mode();
        let alert_sz = if isl.get_alert_kind() == 3 {
            (332.0, 36.0)
        } else {
            (416.0, 44.0)
        };
        let (lw, lh) = match mode {
            2 => (island::EXPANDED_W, island::EXPANDED_H),
            _ if alert_active => alert_sz,
            _ => (468.0, bar_h),
        };
        let key = (
            lw as i32,
            lh as i32,
            island_mon + bar_mode * 16 + if allow_focus { 256 } else { 0 },
            visible,
            alert_active,
        );
        if force_geom || self.island_last_geom != key {
            let prev_visible = self.island_last_geom.3;
            let same_vis = visible && prev_visible;
            let target = (lw, lh);
            // Skip morph when allow_focus is true (e.g. Alt+Q Quick AI) so WS_EX_NOACTIVATE drops immediately.
            if !allow_focus
                && same_vis
                && !cfg!(feature = "ui-test")
                && (self.island_anim_cur.0 - lw).abs() + (self.island_anim_cur.1 - lh).abs() > 1.5
            {
                self.island_anim_from = self.island_anim_cur;
                self.island_anim_target = target;
                self.island_anim_start = Some(now);
                self.island_last_geom = key;
                self.island_topmost_step = 0;
                if let Some(kick) = &self.island_morph_kick {
                    kick();
                }
            } else if island::sync_island_window(island_mon, lw, lh, bar_h, 0, visible, allow_focus, alert_active) {
                self.island_anim_from = target;
                self.island_anim_cur = target;
                self.island_anim_target = target;
                self.island_anim_start = None;
                self.island_last_geom = key;
                self.island_topmost_step = 0;
                isl.window().request_redraw();
            }
        } else if visible && self.island_anim_start.is_none() {
            self.island_topmost_step = self.island_topmost_step.wrapping_add(1);
            if (self.island_topmost_step <= 4 || self.island_topmost_step.is_multiple_of(8))
                && island::verify_island_window(island_mon, lw, lh, bar_h, 0, allow_focus, alert_active)
            {
                isl.window().request_redraw();
            }
        }
    }
    fn step_island_anim(&mut self) -> bool {
        let Some(started) = self.island_anim_start else {
            return false;
        };
        let Some(isl) = self.island_ui.upgrade() else {
            self.island_anim_start = None;
            return false;
        };
        let t = (started.elapsed().as_secs_f32() / 0.22).clamp(0.0, 1.0);
        let (cw, ch) = island::lerp_size(self.island_anim_from, self.island_anim_target, t);
        self.island_anim_cur = (cw, ch);
        let alert_active = isl.get_alert_active();
        let bar_h = island::bar_height_for_mode(1);
        let _ = island::sync_island_window(0, cw, ch, bar_h, 0, true, self.island_allow_focus, alert_active);
        isl.window().request_redraw();
        if t >= 1.0 {
            self.island_anim_start = None;
            self.island_anim_cur = self.island_anim_target;
            false
        } else {
            true
        }
    }
    fn sync_island_lists(&self) {
        let Some(isl) = self.island_ui.upgrade() else {
            return;
        };
        if let Ok(agenda) = self.db.agenda_entries() {
            let tasks: Vec<IslandTask> = agenda
                .into_iter()
                .filter(|e| !e.vaulted && e.kind == TASK && !e.done)
                .take(2)
                .map(|e| IslandTask {
                    id: e.id,
                    title: e.title.into(),
                    done: e.done,
                })
                .collect();
            isl.set_top_tasks(model(tasks));
        }
        if let Ok(ws_list) = self.db.workspaces() {
            let top_ws: Vec<IslandWorkspace> = ws_list
                .into_iter()
                .take(3)
                .map(|w| IslandWorkspace {
                    id: w.id,
                    name: w.name.into(),
                })
                .collect();
            isl.set_workspaces(model(top_ws));
        }
    }
    fn start_update_check(&mut self, ui: &MainWindow, manual: bool) {
        if self.update_rx.is_some() {
            return;
        }
        ui.set_update_busy(true);
        ui.set_update_installing(false);
        ui.set_update_progress(0.0);
        if manual {
            ui.set_update_status("Memeriksa rilis terbaru di GitHub…".into());
        }
        let repo = self.prefs.update_repo.clone();
        self.update_rx = Some(updater::spawn_check(repo));
    }
    fn start_update_install(&mut self, ui: &MainWindow) {
        if self.update_rx.is_some() {
            return;
        }
        let Some(info) = self.pending_update.clone() else {
            return;
        };
        ui.set_update_busy(true);
        ui.set_update_installing(true);
        ui.set_update_progress(0.0);
        let (_, label) = updater::format_download_progress(0, info.exe_size);
        ui.set_update_status(label.into());
        self.info(ui, &format!("Mengunduh pembaruan v{}…", info.version), false);
        self.update_rx = Some(updater::spawn_install(info, self.dir.clone()));
    }
    fn notice(&mut self, ui: &MainWindow, title: &str, msg: &str) {
        if !self.is_quiet_now() && !self.native.notify(title, msg) && !ui.window().is_visible() {
            let _ = ui.show();
            native::front();
        }
        self.info(ui, &format!("{title}  •  {msg}"), false);
        self.toast_until = Instant::now() + Duration::from_secs(20);
    }
    fn date(&mut self, ui: &MainWindow) {
        let now = Local::now();
        let new_day = now.date_naive().to_string();
        self.day = new_day;
        let days = [
            "Senin", "Selasa", "Rabu", "Kamis", "Jumat", "Sabtu", "Minggu",
        ];
        let months = [
            "Januari",
            "Februari",
            "Maret",
            "April",
            "Mei",
            "Juni",
            "Juli",
            "Agustus",
            "September",
            "Oktober",
            "November",
            "Desember",
        ];
        let date = format!(
            "{}, {} {} {}",
            days[now.weekday().num_days_from_monday() as usize],
            now.day(),
            months[now.month0() as usize],
            now.year()
        );
        ui.set_today(date.into());
        ui.set_clock(format!("{:02}:{:02}", now.hour(), now.minute()).into());
        ui.set_greeting(
            match now.hour() {
                4..=10 => "Selamat pagi",
                11..=14 => "Selamat siang",
                15..=17 => "Selamat sore",
                _ => "Selamat malam",
            }
            .into(),
        );
    }
    fn sync_windows(&self, ui: &MainWindow) {
        let options = self.prefs.windows;
        let status = windows::status();
        ui.set_pin_on(options.pin);
        ui.set_zones_on(options.zones);
        ui.set_use_shift(options.shift);
        ui.set_pin_key(status.shortcut.into());
        ui.set_pin_count(status.pinned);
        ui.set_drag_ok(status.drag);
        ui.set_keys_ok(status.keys);
        ui.set_active_layout(options.layout);
        ui.set_layout_gap(options.gap);
        ui.set_layout_split(options.split);
        let pinned: Vec<PinnedItem> = windows::pinned_list()
            .into_iter()
            .map(|p| PinnedItem {
                hwnd: p.hwnd.into(),
                title: p.title.into(),
            })
            .collect();
        ui.set_pinned_items(model(pinned));
        let presets: Vec<PresetItem> = self
            .prefs
            .layout_presets
            .iter()
            .enumerate()
            .map(|(i, p)| PresetItem {
                index: i as i32,
                name: p.name.as_str().into(),
                summary: format!("{} • {} px", layout::layout_name(p.layout), p.gap).into(),
                active: p.layout == options.layout
                    && p.gap == options.gap
                    && p.split == options.split,
            })
            .collect();
        ui.set_layout_presets(model(presets));
    }
    fn app_icon(&mut self, target: &str) -> slint::Image {
        let key = target.trim().to_lowercase();
        if key.is_empty() {
            return slint::Image::default();
        }
        self.icon_cache
            .entry(key)
            .or_insert_with(|| {
                native::extract_icon_rgba(target).map(|(w, h, rgba)| {
                    let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                        &rgba, w, h,
                    );
                    slint::Image::from_rgba8(buf)
                })
            })
            .clone()
            .unwrap_or_default()
    }
    fn cached_icon(&mut self, target: &str, missing: &mut Vec<String>) -> slint::Image {
        let key = target.trim().to_lowercase();
        if key.is_empty() {
            return slint::Image::default();
        }
        if cfg!(feature = "ui-test") {
            return self.app_icon(target);
        }
        if let Some(cached) = self.icon_cache.get(&key) {
            return cached.clone().unwrap_or_default();
        }
        if !self.pending_icon_keys.contains(&key) {
            missing.push(target.trim().to_string());
        }
        slint::Image::default()
    }
    fn ensure_apps_loaded(&mut self, force: bool) {
        if cfg!(feature = "ui-test") {
            if force || !self.installed_apps_loaded {
                self.installed_apps = native::installed_apps();
                self.installed_apps_loaded = true;
                self.rack_dirty = true;
            }
            return;
        }
        if (!force && self.installed_apps_loaded) || self.apps_loading {
            return;
        }
        self.apps_loading = true;
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let apps = native::installed_apps();
            let icon_paths: Vec<String> = apps.iter().take(60).map(|a| a.target.clone()).collect();
            let _ = tx.send(AppsBgEvent::Apps(apps));
            if !icon_paths.is_empty() {
                let icons = native::extract_icons_batch(&icon_paths);
                let _ = tx.send(AppsBgEvent::Icons(icons));
            }
        });
    }
    fn queue_missing_icons(&mut self, paths: Vec<String>) {
        if cfg!(feature = "ui-test") || paths.is_empty() {
            return;
        }
        let mut todo = Vec::new();
        for p in paths {
            let trimmed = p.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
            {
                continue;
            }
            let key = trimmed.to_lowercase();
            if !self.icon_cache.contains_key(&key) && self.pending_icon_keys.insert(key) {
                todo.push(trimmed.to_string());
            }
        }
        if todo.is_empty() {
            return;
        }
        let tx = self.bg_tx.clone();
        std::thread::spawn(move || {
            let icons = native::extract_icons_batch(&todo);
            let _ = tx.send(AppsBgEvent::Icons(icons));
        });
    }
    fn poll_bg_apps(&mut self, ui: &MainWindow) {
        let mut got_apps = false;
        let mut got_icons = false;
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                AppsBgEvent::Apps(list) => {
                    self.installed_apps = list;
                    self.installed_apps_loaded = true;
                    self.apps_loading = false;
                    self.rack_dirty = true;
                    got_apps = true;
                }
                AppsBgEvent::Icons(batch) => {
                    for (key, img) in batch {
                        self.pending_icon_keys.remove(&key);
                        let slint_img = img.map(|(w, h, rgba)| {
                            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                &rgba, w, h,
                            );
                            slint::Image::from_rgba8(buf)
                        });
                        self.icon_cache.insert(key, slint_img);
                    }
                    self.rack_dirty = true;
                    got_icons = true;
                }
            }
        }
        if !got_apps && !got_icons {
            return;
        }
        if ui.get_popup() == 3 {
            self.filter_apps(ui);
        }
        if ui.get_page() == LINK {
            if ui.get_ws_tab() == 0 {
                let _ = self.sync_workspace(ui);
            } else if ui.get_ws_tab() == 1 {
                let _ = self.refresh(ui);
            }
        }
    }
    fn filter_apps(&mut self, ui: &MainWindow) {
        let q = ui.get_app_query().trim().to_lowercase();
        let matches: Vec<(String, String)> = self
            .installed_apps
            .iter()
            .filter(|a| q.is_empty() || a.name.to_lowercase().contains(&q))
            .map(|a| (a.name.clone(), a.target.clone()))
            .collect();
        let mut missing = Vec::new();
        let picks: Vec<AppPick> = matches
            .into_iter()
            .map(|(name, target)| {
                let icon = self.cached_icon(&target, &mut missing);
                AppPick {
                    name: name.into(),
                    target: target.into(),
                    icon,
                }
            })
            .collect();
        self.queue_missing_icons(missing);
        ui.set_app_picks(model(picks));
    }
    fn change_windows(&mut self, ui: &MainWindow, what: &str, value: i32) -> Result<()> {
        let mut next = self.prefs.clone();
        let opts = &mut next.windows;
        match what {
            "pin" => opts.pin = !opts.pin,
            "zones" => opts.zones = !opts.zones,
            "shift" => opts.shift = true,
            "layout" => opts.layout = value,
            "gap" => opts.gap = value,
            "split" => opts.split = value,
            "clear" => {
                windows::clear();
                self.sync_windows(ui);
                return Ok(());
            }
            _ => return Ok(()),
        }
        opts.normalize();
        next.write(&self.dir)?;
        windows::configure(next.windows);
        self.prefs = next;
        self.sync_windows(ui);
        Ok(())
    }
    fn refresh_audio_devices(&mut self, ui: &MainWindow) {
        self.audio_devices = audio::enumerate_outputs();
        self.sync_audio(ui);
    }
    fn sync_audio(&mut self, ui: &MainWindow) {
        let snap = self.audio.snapshot(&self.prefs.audio, &self.audio_devices);
        let mut names = vec![SharedString::from("Default Windows (otomatis)")];
        let mut source_ids = vec![String::new()];
        let mut selected = 0i32;
        for d in &self.audio_devices {
            if !self.prefs.audio.source_id.is_empty() && d.id == self.prefs.audio.source_id {
                selected = source_ids.len() as i32;
            }
            let label = if d.is_default {
                format!("{} (Default)", d.name)
            } else {
                d.name.clone()
            };
            names.push(label.into());
            source_ids.push(d.id.clone());
        }
        self.audio_sources = source_ids;
        ui.set_audio_on(self.prefs.audio.enabled);
        ui.set_audio_status(snap.summary.into());
        ui.set_audio_error(snap.error);
        ui.set_audio_level(snap.level);
        ui.set_audio_source_names(model(names));
        ui.set_audio_source_index(selected);
        let mut active_count = 0;
        let mut muted_active = 0;
        let rows: Vec<AudioOutput> = snap
            .rows
            .into_iter()
            .map(|r| {
                if r.enabled && !r.is_source && r.connected {
                    active_count += 1;
                    if r.muted {
                        muted_active += 1;
                    }
                }
                AudioOutput {
                    id: r.id.into(),
                    name: r.name.into(),
                    enabled: r.enabled,
                    volume: r.volume,
                    muted: r.muted,
                    delay_ms: r.delay_ms,
                    connected: r.connected,
                    is_default: r.is_default,
                    is_source: r.is_source,
                    status: r.status.into(),
                    error: r.error,
                }
            })
            .collect();
        let presets: Vec<AudioPresetItem> = self
            .prefs
            .audio
            .presets
            .iter()
            .enumerate()
            .map(|(i, p)| AudioPresetItem {
                index: i as i32,
                name: p.name.as_str().into(),
            })
            .collect();
        ui.set_audio_active_count(active_count);
        ui.set_audio_all_muted(active_count > 0 && muted_active == active_count);
        ui.set_audio_outputs(model(rows));
        ui.set_audio_presets(model(presets));
    }
    fn sync_audio_sessions(&mut self, ui: &MainWindow) {
        let raw = audio::list_app_sessions();
        let sessions: Vec<AppSessionItem> = raw
            .into_iter()
            .map(|s| {
                let icon = self.app_icon(&s.exe_path);
                AppSessionItem {
                    pid: s.pid as i32,
                    name: s.name.into(),
                    volume: s.volume,
                    muted: s.muted,
                    icon,
                }
            })
            .collect();
        ui.set_audio_sessions(model(sessions));
    }
    fn toggle_audio_mute_all(&mut self, ui: &MainWindow) -> Result<()> {
        let mut next = self.prefs.audio.clone();
        let active_ids: Vec<String> = next
            .outputs
            .iter()
            .filter(|o| o.enabled && o.id != self.prefs.audio.source_id)
            .map(|o| o.id.clone())
            .collect();
        let all_muted = !active_ids.is_empty()
            && active_ids.iter().all(|id| {
                next.outputs
                    .iter()
                    .find(|o| &o.id == id)
                    .is_some_and(|o| o.muted)
            });
        for o in &mut next.outputs {
            if active_ids.contains(&o.id) {
                o.muted = !all_muted;
            }
        }
        self.save_audio(ui, next)
    }
    fn save_audio(&mut self, ui: &MainWindow, mut next: audio::AudioOptions) -> Result<()> {
        next.normalize();
        let mut prefs = self.prefs.clone();
        prefs.audio = next;
        prefs.write(&self.dir)?;
        self.prefs = prefs;
        self.audio.configure(self.prefs.audio.clone());
        self.sync_audio(ui);
        Ok(())
    }
    fn audio_ensure_output<'a>(
        opts: &'a mut audio::AudioOptions,
        devices: &[audio::DeviceInfo],
        id: &str,
    ) -> &'a mut audio::AudioOutputConfig {
        if let Some(pos) = opts.outputs.iter().position(|o| o.id == id) {
            if let Some(d) = devices.iter().find(|d| d.id == id) {
                opts.outputs[pos].name = d.name.clone();
            }
            return &mut opts.outputs[pos];
        }
        let name = devices
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| id.to_string());
        opts.outputs.push(audio::AudioOutputConfig {
            id: id.to_string(),
            name,
            enabled: false,
            volume: 100,
            muted: false,
            delay_ms: 0,
        });
        opts.outputs.last_mut().unwrap()
    }
    fn sync_vault_status(&self, ui: &MainWindow) {
        let configured = self.db.vault_config().ok().flatten().is_some();
        let count = self.db.vault_note_count().unwrap_or(0);
        ui.set_vault_configured(configured);
        ui.set_vault_unlocked(self.vault_key.is_some());
        ui.set_vault_count(count);
    }
    fn sync_active_fmt_ui(&self, ui: &MainWindow) {
        let idx = self
            .note_active_block
            .min(self.note_doc.blocks.len().saturating_sub(1));
        ui.set_note_active_block(idx as i32);
        if let Some(b) = self.note_doc.blocks.get(idx) {
            ui.set_note_active_font(doc::NoteDoc::font_short_name(&b.font_family).into());
            ui.set_note_active_size(b.font_size);
            ui.set_note_active_bold(b.bold);
            ui.set_note_active_italic(b.italic);
            ui.set_note_active_underline(b.underline);
            ui.set_note_active_strike(b.strike);
            ui.set_note_active_align(b.align);
        }
        let (words, done, total, atts) = self.note_doc.counts();
        ui.set_note_word_count(words);
        ui.set_note_check_done(done);
        ui.set_note_check_total(total);
        ui.set_note_att_count(atts);
    }
    fn sync_doc_ui(&mut self, ui: &MainWindow) {
        self.note_doc.ensure_non_empty();
        if self.note_active_block >= self.note_doc.blocks.len() {
            self.note_active_block = self.note_doc.blocks.len().saturating_sub(1);
        }
        let key_copy = self.vault_key;
        let mut out = Vec::with_capacity(self.note_doc.blocks.len());
        for (i, b) in self.note_doc.blocks.iter().enumerate() {
            let mut ext_badge = String::new();
            let mut size_label = String::new();
            let mut encrypted = false;
            let mut thumb = slint::Image::default();
            if (b.kind == doc::KIND_IMAGE || b.kind == doc::KIND_FILE) && b.att_id > 0 {
                if let Ok(Some(att)) = self.db.get_attachment(b.att_id) {
                    ext_badge = if att.ext.is_empty() {
                        "FILE".into()
                    } else {
                        att.ext.to_ascii_uppercase()
                    };
                    size_label = attach::format_size(att.size_bytes);
                    encrypted = att.encrypted;
                    if b.kind == doc::KIND_IMAGE {
                        if let Some(cached) = self.note_thumb_cache.get(&att.id) {
                            if let Some(img) = cached {
                                thumb = img.clone();
                            }
                        } else {
                            let loaded = attach::read_bytes(
                                &self.dir,
                                &att.stored_name,
                                att.encrypted,
                                key_copy.as_ref(),
                                32 * 1024 * 1024,
                            )
                            .ok()
                            .and_then(|bytes| attach::decode_image_rgba(&bytes, 480))
                            .map(rgba_to_slint_image);
                            if let Some(ref img) = loaded {
                                thumb = img.clone();
                            }
                            self.note_thumb_cache.insert(att.id, loaded);
                        }
                    }
                } else {
                    ext_badge = "HILANG".into();
                    size_label = "File tidak ditemukan".into();
                }
            }
            out.push(DocBlockItem {
                index: i as i32,
                kind: b.kind,
                text: b.text.as_str().into(),
                checked: b.checked,
                bold: b.bold,
                italic: b.italic,
                underline: b.underline,
                strike: b.strike,
                font_family: b.font_family.as_str().into(),
                font_size: b.font_size,
                align: b.align,
                att_id: b.att_id,
                caption: b.caption.as_str().into(),
                ext_badge: ext_badge.into(),
                size_label: size_label.into(),
                encrypted,
                thumb,
            });
        }
        ui.set_note_blocks(model(out));
        self.sync_active_fmt_ui(ui);
    }
    fn cleanup_pending_atts(&mut self) {
        for aid in self.note_pending_atts.drain(..) {
            if let Ok(Some(stored)) = self.db.delete_attachment(aid) {
                attach::remove_stored_file(&self.dir, &stored);
            }
            self.note_thumb_cache.remove(&aid);
        }
    }
    fn close_rich_note(&mut self, ui: &MainWindow, discard_pending: bool) {
        if discard_pending {
            self.cleanup_pending_atts();
        }
        self.note_thumb_cache.clear();
        self.vault_pending_save = false;
        self.vault_pending_toggle = false;
        ui.set_rich_note_open(false);
        ui.set_popup(0);
        ui.set_draft_dirty(false);
        ui.set_confirm_discard(false);
        ui.set_note_form_error("".into());
    }
    fn reencrypt_single_att(
        &mut self,
        att: &store::AttachmentRow,
        encrypt: bool,
        key: &[u8; 32],
    ) -> Result<()> {
        if att.encrypted == encrypt {
            return Ok(());
        }
        let dir = attach::attachments_dir(&self.dir);
        let src = dir.join(&att.stored_name);
        if !src.exists() {
            return Ok(());
        }
        let ext_s = if att.ext.is_empty() { "bin" } else { att.ext.as_str() };
        let new_name = if encrypt {
            format!("att-{}-{}.svf", att.id, Local::now().timestamp_millis())
        } else {
            format!("att-{}-{}.{ext_s}", att.id, Local::now().timestamp_millis())
        };
        let dst = dir.join(&new_name);
        if encrypt {
            vault::seal_file(key, &src, &dst)?;
        } else {
            vault::open_file_to_path(key, &src, &dst)?;
        }
        self.db.set_attachment_encryption(att.id, &new_name, encrypt)?;
        attach::remove_stored_file(&self.dir, &att.stored_name);
        self.note_thumb_cache.remove(&att.id);
        Ok(())
    }
    fn reencrypt_note_attachments(
        &mut self,
        note_id: i32,
        pending_ids: &[i32],
        encrypt: bool,
        key: &[u8; 32],
    ) -> Result<()> {
        let mut to_update = if note_id > 0 {
            self.db.list_attachments(note_id)?
        } else {
            Vec::new()
        };
        for &aid in pending_ids {
            if let Some(a) = self.db.get_attachment(aid)?
                && !to_update.iter().any(|x| x.id == a.id)
            {
                to_update.push(a);
            }
        }
        for att in to_update {
            self.reencrypt_single_att(&att, encrypt, key)?;
        }
        Ok(())
    }
    fn open_vault_modal(&self, ui: &MainWindow, mode: i32) {
        ui.set_vault_old_pw("".into());
        ui.set_vault_pw("".into());
        ui.set_vault_pw_confirm("".into());
        ui.set_vault_error("".into());
        ui.set_vault_modal_mode(mode);
    }
    fn lock_vault(&mut self, ui: &MainWindow) -> Result<()> {
        self.vault_key = None;
        self.vault_pending_save = false;
        self.vault_pending_toggle = false;
        attach::clear_vault_temp(&self.dir);
        if ui.get_att_preview_open() {
            ui.set_att_preview_open(false);
            ui.set_att_preview_image(slint::Image::default());
            ui.set_att_preview_text("".into());
            self.att_preview_id = None;
        }
        if ui.get_rich_note_open() && ui.get_draft_vaulted() {
            self.close_rich_note(ui, true);
        }
        self.note_thumb_cache.clear();
        self.sync_vault_status(ui);
        self.refresh(ui)
    }
    fn submit_vault_modal(&mut self, ui: &MainWindow) -> Result<()> {
        let mode = ui.get_vault_modal_mode();
        let old_pw = ui.get_vault_old_pw().to_string();
        let pw = ui.get_vault_pw().to_string();
        let confirm = ui.get_vault_pw_confirm().to_string();
        match mode {
            1 => {
                if pw.chars().count() < 4 {
                    ui.set_vault_error("Password minimal 4 karakter.".into());
                    return Ok(());
                }
                if pw != confirm {
                    ui.set_vault_error("Konfirmasi password tidak cocok.".into());
                    return Ok(());
                }
                let (cfg, key) = vault::create_config(&pw)?;
                self.db.set_vault_config(&cfg)?;
                self.vault_key = Some(key);
                self.info(ui, "Password Vault berhasil diatur.", false);
            }
            2 => {
                let Some(cfg) = self.db.vault_config()? else {
                    ui.set_vault_modal_mode(1);
                    ui.set_vault_error("Vault belum diatur. Buat password terlebih dahulu.".into());
                    return Ok(());
                };
                match vault::verify_password(&cfg, &pw) {
                    Ok(key) => {
                        self.vault_key = Some(key);
                        self.info(ui, "Vault terbuka.", false);
                    }
                    Err(_) => {
                        ui.set_vault_error("Password Vault salah.".into());
                        return Ok(());
                    }
                }
            }
            3 => {
                let Some(old_cfg) = self.db.vault_config()? else {
                    ui.set_vault_error("Vault belum diatur.".into());
                    return Ok(());
                };
                let old_key = match vault::verify_password(&old_cfg, &old_pw) {
                    Ok(k) => k,
                    Err(_) => {
                        ui.set_vault_error("Password lama salah.".into());
                        return Ok(());
                    }
                };
                if pw.chars().count() < 4 {
                    ui.set_vault_error("Password baru minimal 4 karakter.".into());
                    return Ok(());
                }
                if pw != confirm {
                    ui.set_vault_error("Konfirmasi password baru tidak cocok.".into());
                    return Ok(());
                }
                let (new_cfg, new_key) = vault::create_config(&pw)?;
                // 1) Prepare all re-encrypted text entries in memory before committing
                let vaulted_entries: Vec<Entry> = self
                    .db
                    .agenda_entries()?
                    .into_iter()
                    .filter(|e| e.vaulted)
                    .collect();
                let mut re_entries = Vec::with_capacity(vaulted_entries.len());
                for e in vaulted_entries {
                    let t = vault::open_text(&old_key, &e.title)?;
                    let b = vault::open_text(&old_key, &e.body)?;
                    let d = if e.doc_json.is_empty() {
                        String::new()
                    } else {
                        vault::open_text(&old_key, &e.doc_json)?
                    };
                    re_entries.push((
                        e.id,
                        vault::seal_text(&new_key, &t)?,
                        vault::seal_text(&new_key, &b)?,
                        if d.is_empty() {
                            String::new()
                        } else {
                            vault::seal_text(&new_key, &d)?
                        },
                    ));
                }
                // 2) Re-encrypt all encrypted attachment files via temp files
                let enc_atts = self.db.list_all_encrypted_attachments()?;
                let dir = attach::attachments_dir(&self.dir);
                let mut re_atts: Vec<(i32, String, String)> = Vec::new();
                for att in &enc_atts {
                    let src = dir.join(&att.stored_name);
                    if !src.exists() {
                        continue;
                    }
                    let new_name = format!("att-{}-{}.svf", att.id, Local::now().timestamp_millis());
                    let dst = dir.join(&new_name);
                    let plain_tmp = attach::vault_temp_dir(&self.dir)
                        .join(format!("rekey-{}-{}.tmp", std::process::id(), att.id));
                    if let Err(e) = vault::open_file_to_path(&old_key, &src, &plain_tmp)
                        .and_then(|_| vault::seal_file(&new_key, &plain_tmp, &dst))
                    {
                        let _ = std::fs::remove_file(&plain_tmp);
                        let _ = std::fs::remove_file(&dst);
                        for (_, _, created) in &re_atts {
                            attach::remove_stored_file(&self.dir, created);
                        }
                        return Err(e);
                    }
                    let _ = std::fs::remove_file(&plain_tmp);
                    re_atts.push((att.id, att.stored_name.clone(), new_name));
                }
                // 3) Commit DB updates + delete old ciphertext files
                for (id, t, b, d) in re_entries {
                    self.db.update_vault_entry_cipher(id, &t, &b, &d)?;
                }
                for (aid, old_name, new_name) in re_atts {
                    self.db.set_attachment_encryption(aid, &new_name, true)?;
                    attach::remove_stored_file(&self.dir, &old_name);
                }
                self.db.set_vault_config(&new_cfg)?;
                self.vault_key = Some(new_key);
                self.note_thumb_cache.clear();
                self.info(ui, "Password Vault berhasil diganti.", false);
            }
            _ => return Ok(()),
        }
        ui.set_vault_old_pw("".into());
        ui.set_vault_pw("".into());
        ui.set_vault_pw_confirm("".into());
        ui.set_vault_error("".into());
        ui.set_vault_modal_mode(0);
        self.sync_vault_status(ui);
        if self.vault_pending_toggle {
            self.vault_pending_toggle = false;
            ui.set_draft_vaulted(true);
            ui.set_draft_dirty(true);
            ui.set_note_form_error("".into());
        }
        if self.vault_pending_save {
            self.vault_pending_save = false;
            self.save_rich_note(ui)?;
            return Ok(());
        }
        self.refresh(ui)
    }
    fn save_rich_note(&mut self, ui: &MainWindow) -> Result<()> {
        let title_raw = ui.get_draft_title().to_string();
        if title_raw.trim().is_empty() {
            let msg = "Judul catatan belum diisi.";
            ui.set_note_form_error(msg.into());
            return Err(msg.into());
        }
        let remind = ui.get_draft_remind();
        let merged_due = merge_due_from_editor(
            ui.get_draft_due_text().as_str(),
            ui.get_draft_time_text().as_str(),
            remind,
        );
        let due = if remind {
            match store::parse_due(&merged_due) {
                Ok(ts) => ts,
                Err(e) => {
                    ui.set_note_form_error(e.to_string().into());
                    return Err(e);
                }
            }
        } else {
            match store::parse_date_optional(&merged_due) {
                Ok(ts) => ts,
                Err(e) => {
                    ui.set_note_form_error(e.to_string().into());
                    return Err(e);
                }
            }
        };
        if remind && due <= Local::now().timestamp() {
            let msg = "Pilih waktu pengingat yang akan datang.";
            ui.set_note_form_error(msg.into());
            return Err(msg.into());
        }
        let vaulted = ui.get_draft_vaulted();
        let edit_id = ui.get_edit_id();
        let was_vaulted = if edit_id > 0 {
            self.db.entry(edit_id)?.is_some_and(|e| e.vaulted)
        } else {
            false
        };
        let plain_body = self.note_doc.to_plain_body();
        let doc_json = self.note_doc.to_json();
        let (store_title, store_body, store_doc, vault_key_opt) = if vaulted {
            if self.db.vault_config()?.is_none() {
                self.vault_pending_save = true;
                ui.set_note_form_error("".into());
                self.open_vault_modal(ui, 1);
                return Ok(());
            }
            let Some(key) = self.vault_key else {
                self.vault_pending_save = true;
                ui.set_note_form_error("".into());
                self.open_vault_modal(ui, 2);
                return Ok(());
            };
            (
                vault::seal_text(&key, title_raw.trim())?,
                vault::seal_text(&key, &plain_body)?,
                vault::seal_text(&key, &doc_json)?,
                Some(key),
            )
        } else {
            (title_raw.trim().to_string(), plain_body, doc_json, self.vault_key)
        };
        let effective_checkable = ui.get_draft_checkable();
        let saved_id = self.db.save_agenda_ex(
            edit_id,
            effective_checkable,
            &store_title,
            &store_body,
            false,
            due,
            remind,
            &ui.get_draft_tag(),
            ui.get_draft_repeat(),
            vaulted,
            &store_doc,
        )?;
        let pending = std::mem::take(&mut self.note_pending_atts);
        if !pending.is_empty() {
            self.db.assign_attachments(saved_id, &pending)?;
        }
        if vaulted {
            if let Some(key) = vault_key_opt {
                self.reencrypt_note_attachments(saved_id, &pending, true, &key)?;
            }
        } else if was_vaulted {
            if let Some(key) = self.vault_key {
                self.reencrypt_note_attachments(saved_id, &pending, false, &key)?;
            }
        }
        self.close_rich_note(ui, false);
        ui.set_query("".into());
        ui.set_tag_filter("".into());
        ui.set_filter(if vaulted { 3 } else { 0 });
        self.refresh(ui)?;
        self.info(
            ui,
            if vaulted {
                "Catatan terenkripsi disimpan ke Vault."
            } else {
                "Berhasil disimpan."
            },
            false,
        );
        Ok(())
    }
    fn open_attachment_preview(&mut self, ui: &MainWindow, att_id: i32) -> Result<()> {
        let Some(att) = self.db.get_attachment(att_id)? else {
            return Err("Lampiran tidak ditemukan.".into());
        };
        let prev = attach::build_preview(
            &self.dir,
            &att.name,
            &att.ext,
            &att.stored_name,
            att.size_bytes,
            att.encrypted,
            self.vault_key.as_ref(),
        )?;
        self.att_preview_id = Some(att.id);
        ui.set_att_preview_title(att.name.into());
        ui.set_att_preview_subtitle(prev.subtitle.into());
        ui.set_att_preview_badge(prev.badge.into());
        ui.set_att_preview_is_image(prev.is_image);
        ui.set_att_preview_image(
            prev.image
                .map(rgba_to_slint_image)
                .unwrap_or_default(),
        );
        ui.set_att_preview_text(prev.text.into());
        ui.set_att_preview_open(true);
        Ok(())
    }
    fn open_attachment_external(&self, att_id: i32) -> Result<()> {
        let Some(att) = self.db.get_attachment(att_id)? else {
            return Err("Lampiran tidak ditemukan.".into());
        };
        let path = attach::materialize_for_open(
            &self.dir,
            &att.stored_name,
            &att.name,
            att.encrypted,
            self.vault_key.as_ref(),
        )?;
        native::open(&path.to_string_lossy())
    }
    fn save_attachment_as(&mut self, ui: &MainWindow, att_id: i32) -> Result<()> {
        let Some(att) = self.db.get_attachment(att_id)? else {
            return Err("Lampiran tidak ditemukan.".into());
        };
        if let Some(dest) = native::pick_any_file_save_path(&att.name, &att.ext)? {
            let src = attach::attachments_dir(&self.dir).join(&att.stored_name);
            if att.encrypted {
                let key = self.vault_key.ok_or("Vault terkunci.")?;
                vault::open_file_to_path(&key, &src, std::path::Path::new(&dest))?;
            } else {
                std::fs::copy(&src, &dest)?;
            }
            self.info(ui, &format!("Disimpan ke {dest}"), false);
        }
        Ok(())
    }
    fn copy_attachment_image(&mut self, ui: &MainWindow, att_id: i32) -> Result<()> {
        let Some(att) = self.db.get_attachment(att_id)? else {
            return Err("Lampiran tidak ditemukan.".into());
        };
        let bytes = attach::read_bytes(
            &self.dir,
            &att.stored_name,
            att.encrypted,
            self.vault_key.as_ref(),
            32 * 1024 * 1024,
        )?;
        let png = if att.ext.eq_ignore_ascii_case("png") {
            bytes
        } else {
            let img = attach::decode_image_rgba(&bytes, 2048)
                .ok_or("Format gambar tidak dapat disalin.")?;
            attach::encode_rgba_png(img.width, img.height, &img.rgba)?
        };
        attach::write_clipboard_image_png(&png)?;
        self.info(ui, "Gambar disalin ke clipboard.", false);
        Ok(())
    }
    fn attach_local_file(&mut self, ui: &MainWindow, path: &str, as_image: bool) -> Result<()> {
        let vaulted = ui.get_draft_vaulted();
        let key_opt = if vaulted { self.vault_key.as_ref() } else { None };
        if vaulted && key_opt.is_none() {
            ui.set_note_form_error("Buka atau atur password Vault terlebih dahulu sebelum melampirkan file terenkripsi.".into());
            return Err("Vault belum terbuka.".into());
        }
        let (name, ext, stored, size, enc) =
            attach::store_file(&self.dir, std::path::Path::new(path), key_opt)?;
        let att_id = self.db.add_attachment(0, &name, &ext, size, &stored, enc)?;
        self.note_pending_atts.push(att_id);
        let blk = if as_image || attach::is_image_ext(&ext) {
            doc::DocBlock::image(att_id, &name)
        } else {
            doc::DocBlock::file(att_id, &name)
        };
        let insert_at = (self.note_active_block + 1).min(self.note_doc.blocks.len());
        self.note_doc.blocks.insert(insert_at, blk);
        self.note_active_block = insert_at;
        ui.set_draft_dirty(true);
        ui.set_confirm_discard(false);
        ui.set_note_form_error("".into());
        self.sync_doc_ui(ui);
        self.info(
            ui,
            &format!("Lampiran ditambahkan ({}).", attach::format_size(size)),
            false,
        );
        Ok(())
    }
    fn sync_note_meta(&self, ui: &MainWindow) {
        if ui.get_rich_note_open() {
            self.sync_active_fmt_ui(ui);
            return;
        }
        let body = ui.get_draft_body();
        let (done, total) = note_checklist_counts(&body);
        ui.set_note_word_count(count_words(&body));
        ui.set_note_check_done(done);
        ui.set_note_check_total(total);
        if ui.get_note_preview() {
            ui.set_note_lines(model(parse_note_lines(&body)));
        }
    }
    fn refresh(&mut self, ui: &MainWindow) -> Result<()> {
        self.sync_windows(ui);
        self.sync_suasana(ui);
        if ui.get_page() == 10 {
            self.refresh_audio_devices(ui);
            self.sync_audio_sessions(ui);
        }
        if ui.get_page() == 11 && self.disk_drives.is_empty() {
            self.refresh_disk_drives(ui);
        }
        self.next_alarm = self.db.next_alarm()?;
        self.sync_vault_status(ui);
        ui.set_tray(self.prefs.tray);
        ui.set_tray_available(self.native.tray_ok);
        let target_m = self.prefs.focus_target_minutes;
        ui.set_focus_target_minutes(target_m);
        ui.set_focus_target_label(
            if target_m > 0 {
                focus::format_duration_short(target_m)
            } else {
                String::new()
            }
            .into(),
        );
        ui.set_focus_sound(self.prefs.focus_sound);
        ui.set_focus_awake(self.prefs.focus_awake);
        let (done, min, _) = self.db.totals(&self.day)?;
        let elapsed_m = (self.focus.elapsed_secs(Instant::now()) / 60) as i32;
        ui.set_completed(done);
        ui.set_minutes(min.max(elapsed_m));
        ui.set_today_work_label(focus::format_duration_short(min.max(elapsed_m)).into());
        let agenda_all = self.db.agenda_entries()?;
        let (vault_raw, public_raw): (Vec<Entry>, Vec<Entry>) =
            agenda_all.into_iter().partition(|e| e.vaulted);
        let done_count = public_raw
            .iter()
            .filter(|t| t.kind == TASK && t.done)
            .count() as i32;
        ui.set_done_task_count(done_count);
        let agenda: Vec<_> = public_raw
            .into_iter()
            .map(|e| item(e, &self.day))
            .collect();
        let pending: Vec<_> = agenda
            .iter()
            .filter(|r| r.checkable && !r.done)
            .cloned()
            .collect();
        ui.set_task_count(pending.len() as i32);
        ui.set_pending(model(pending.clone()));

        // Weekly focus data (Ringkasan)
        let page = ui.get_page();
        if page == 0 {
            let week = self.db.focus_week(&self.day)?;
            let max_m = week.iter().map(|r| r.1).max().unwrap_or(1).max(1);
            let sum_m: i32 = week.iter().map(|r| r.1).sum();
            let bars: Vec<DayBar> = week
                .into_iter()
                .map(|(d, m, _)| {
                    let is_today = d == self.day;
                    let eff_m = if is_today { m.max(elapsed_m) } else { m };
                    DayBar {
                        today: is_today,
                        label: store::short_day_label(&d).into(),
                        value: eff_m,
                        detail: if eff_m > 0 {
                            focus::format_duration_short(eff_m).into()
                        } else {
                            "".into()
                        },
                        fraction: eff_m as f32 / max_m.max(elapsed_m).max(1) as f32,
                    }
                })
                .collect();
            let total_week = sum_m.saturating_add((elapsed_m - min).max(0));
            ui.set_week_focus_label(focus::format_duration_short(total_week).into());
            ui.set_week_tasks_done(self.db.done_tasks_week(&self.day)?);
            ui.set_focus_week(model(bars));
            let next_up: Vec<Item> = agenda
                .iter()
                .filter(|e| e.remind && !e.done)
                .cloned()
                .collect();
            ui.set_next_up(model(next_up));
            let note_items: Vec<&Item> = agenda
                .iter()
                .filter(|n| !n.checkable)
                .collect();
            ui.set_note_count(note_items.len() as i32);
            let pinned: Vec<Item> = agenda
                .iter()
                .filter(|n| n.star && !n.checkable)
                .take(2)
                .cloned()
                .collect();
            ui.set_pinned_notes(model(pinned));
        }

        // Dynamic tag/group chips for Agenda / Peluncur
        if matches!(page, TASK | NOTE | ALARM) {
            let tags: BTreeSet<String> = agenda
                .iter()
                .map(|e| e.tag.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            let tag_list: Vec<SharedString> = tags.into_iter().map(Into::into).collect();
            ui.set_tag_options(model(tag_list));
        } else if page == LINK {
            let all = self.db.entries(LINK)?;
            let tags: BTreeSet<String> = all
                .iter()
                .map(|e| e.tag.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            let tag_list: Vec<SharedString> = tags.into_iter().map(Into::into).collect();
            ui.set_tag_options(model(tag_list));
        } else {
            ui.set_tag_options(model(Vec::new()));
        }

        if page != LINK {
            self.launcher_select_mode = false;
            self.selected_link_ids.clear();
        }
        ui.set_launcher_select_mode(self.launcher_select_mode);
        let mut rows = match page {
            TASK | NOTE | ALARM => {
                if ui.get_filter() == 3 {
                    if let Some(key) = self.vault_key {
                        vault_raw
                            .into_iter()
                            .map(|mut e| {
                                e.title = vault::open_text(&key, &e.title)
                                    .unwrap_or_else(|_| "(Gagal dekripsi)".into());
                                e.body = vault::open_text(&key, &e.body).unwrap_or_default();
                                item(e, &self.day)
                            })
                            .collect()
                    } else {
                        Vec::new()
                    }
                } else {
                    agenda
                }
            }
            LINK => {
                let raw_links = self.db.entries(LINK)?;
                let mut counts: std::collections::BTreeMap<String, i32> =
                    std::collections::BTreeMap::new();
                for e in &raw_links {
                    let g = e.tag.trim();
                    if !g.is_empty() {
                        *counts.entry(g.to_string()).or_insert(0) += 1;
                    }
                }
                let groups: Vec<GroupLaunch> = counts
                    .into_iter()
                    .map(|(name, count)| GroupLaunch {
                        name: name.into(),
                        count,
                    })
                    .collect();
                ui.set_group_launches(model(groups));
                let valid_ids: std::collections::HashSet<i32> =
                    raw_links.iter().map(|e| e.id).collect();
                self.selected_link_ids.retain(|id| valid_ids.contains(id));
                let mut list: Vec<Item> = raw_links
                    .into_iter()
                    .map(|e| {
                        let mut it = item(e, &self.day);
                        it.selected = self.selected_link_ids.contains(&it.id);
                        it
                    })
                    .collect();
                let mut missing = Vec::new();
                for row in &mut list {
                    row.icon = self.cached_icon(row.body.as_str(), &mut missing);
                }
                self.queue_missing_icons(missing);
                self.rack_dirty = true;
                ui.set_launcher_selected_count(self.selected_link_ids.len() as i32);
                list
            }
            _ => Vec::new(),
        };
        let q = ui.get_query().trim().to_lowercase();
        let tf = ui.get_tag_filter();
        rows.retain(|r| matches_query(r, page, ui.get_filter(), &q, tf.as_str()));
        ui.set_items(model(rows));
        if page == LINK && ui.get_ws_tab() == 0 {
            self.sync_workspace(ui)?;
        }
        if page == 12 {
            self.flush_keylogs(ui)?;
            self.sync_keylog_view(ui)?;
        }
        if page == 13 {
            self.sync_ai_settings(ui);
            self.sync_ai_view(ui)?;
        }
        if page == 16 {
            self.request_network_sample();
            self.sync_network_ui(ui);
        }
        self.sync_island_lists();
        Ok(())
    }
    fn ensure_active_ws(&self, ui: &MainWindow) -> Result<i32> {
        let list = self.db.workspaces()?;
        if list.is_empty() {
            let id = self.db.create_workspace("Kerja")?;
            ui.set_ws_active_id(id);
            return Ok(id);
        }
        let cur = ui.get_ws_active_id();
        if list.iter().any(|w| w.id == cur) {
            Ok(cur)
        } else {
            let id = list[0].id;
            ui.set_ws_active_id(id);
            Ok(id)
        }
    }
    fn sync_ws_chrome_profiles(&self, ui: &MainWindow, current_profile: &str) {
        let profs_raw = native::chrome_profiles();
        let mut names: Vec<SharedString> = Vec::with_capacity(profs_raw.len() + 1);
        names.push("Otomatis (profil terakhir)".into());
        let mut selected_idx = 0i32;
        for (i, p) in profs_raw.iter().enumerate() {
            names.push(p.label.as_str().into());
            if !current_profile.is_empty() && p.dir == current_profile {
                selected_idx = i as i32 + 1;
            }
        }
        let profs: Vec<ChromeProfileChoice> = profs_raw
            .into_iter()
            .map(|p| ChromeProfileChoice {
                dir: p.dir.into(),
                label: p.label.into(),
            })
            .collect();
        ui.set_chrome_profiles(model(profs));
        ui.set_chrome_profile_names(model(names));
        ui.set_ws_chrome_profile_index(selected_idx);
    }
    fn sync_workspace(&mut self, ui: &MainWindow) -> Result<()> {
        let ws_id = self.ensure_active_ws(ui)?;
        let ws_raw = self.db.workspaces()?;
        let slot_counts = self.db.workspace_slot_counts().unwrap_or_default();
        let mut active_name = String::new();
        let ws_items: Vec<WsItem> = ws_raw
            .into_iter()
            .map(|w| {
                let active = w.id == ws_id;
                if active {
                    active_name = w.name.clone();
                }
                WsItem {
                    slot_count: slot_counts.get(&w.id).copied().unwrap_or(0),
                    id: w.id,
                    name: w.name.into(),
                    active,
                }
            })
            .collect();
        ui.set_ws_list(model(ws_items));
        ui.set_ws_active_id(ws_id);
        ui.set_ws_active_name(active_name.into());

        let all_slots = self.db.workspace_slots(ws_id)?;
        ui.set_ws_total_slots(all_slots.len() as i32);

        let mut mons_raw = windows::list_monitors();
        if mons_raw.is_empty() {
            mons_raw.push(windows::MonitorInfo {
                index: 1,
                label: "Monitor 1 (Utama)".into(),
                work: layout::Area::new(0, 0, 1920, 1040),
                primary: true,
            });
        }
        let mut active_mon = ui.get_ws_active_monitor().max(1);
        if !mons_raw.iter().any(|m| m.index == active_mon) {
            active_mon = mons_raw[0].index;
            ui.set_ws_active_monitor(active_mon);
        }
        let mon_items: Vec<WsMonitorItem> = mons_raw
            .iter()
            .map(|m| WsMonitorItem {
                index: m.index,
                label: m.label.as_str().into(),
                res_label: format!("{}×{}", m.work.w.max(0), m.work.h.max(0)).into(),
                portrait: m.work.h > m.work.w,
                primary: m.primary,
                slot_count: all_slots.iter().filter(|s| s.monitor_index == m.index).count() as i32,
                active: m.index == active_mon,
            })
            .collect();
        ui.set_ws_monitors(model(mon_items));

        let mon_cfg = self.db.workspace_monitor(ws_id, active_mon)?;
        ui.set_ws_layout(mon_cfg.layout);
        ui.set_ws_gap(mon_cfg.gap);
        ui.set_ws_split(mon_cfg.split);

        let canvas_w = 1000i32;
        let canvas_h = 562i32;
        let areas = layout::Options {
            layout: mon_cfg.layout,
            gap: mon_cfg.gap,
            split: mon_cfg.split,
            ..Default::default()
        }
        .areas(layout::Area::new(0, 0, canvas_w, canvas_h));

        let mut missing = Vec::new();
        let zones: Vec<WsZone> = areas
            .into_iter()
            .enumerate()
            .map(|(i, r)| {
                let slot = all_slots
                    .iter()
                    .find(|s| s.monitor_index == active_mon && s.zone_index == i as i32);
                if let Some(s) = slot {
                    let subtitle = if !s.chrome_profile.is_empty() {
                        format!("Chrome · {}", s.chrome_profile)
                    } else {
                        s.target
                            .rsplit(['\\', '/'])
                            .next()
                            .unwrap_or(&s.target)
                            .to_string()
                    };
                    WsZone {
                        index: i as i32,
                        fx: r.x as f32 / canvas_w as f32,
                        fy: r.y as f32 / canvas_h as f32,
                        fw: r.w as f32 / canvas_w as f32,
                        fh: r.h as f32 / canvas_h as f32,
                        filled: true,
                        title: s.title.as_str().into(),
                        target: s.target.as_str().into(),
                        chrome_profile: s.chrome_profile.as_str().into(),
                        subtitle: subtitle.into(),
                        icon: self.cached_icon(&s.target, &mut missing),
                    }
                } else {
                    WsZone {
                        index: i as i32,
                        fx: r.x as f32 / canvas_w as f32,
                        fy: r.y as f32 / canvas_h as f32,
                        fw: r.w as f32 / canvas_w as f32,
                        fh: r.h as f32 / canvas_h as f32,
                        filled: false,
                        title: "".into(),
                        target: "".into(),
                        chrome_profile: "".into(),
                        subtitle: "".into(),
                        icon: slint::Image::default(),
                    }
                }
            })
            .collect();
        self.queue_missing_icons(missing);
        ui.set_ws_zones(model(zones));
        if self.rack_dirty || ui.get_ws_rack_apps().row_count() == 0 {
            self.sync_rack(ui)?;
        }
        Ok(())
    }
    fn sync_rack(&mut self, ui: &MainWindow) -> Result<()> {
        self.ensure_apps_loaded(false);
        let q = ui.get_ws_rack_query().trim().to_lowercase();
        let mut combined: Vec<(String, String, String)> = Vec::new();
        // Saved custom shortcuts (including URLs & Chrome profiles) appear first in rack.
        for e in self.db.entries(LINK)? {
            if q.is_empty()
                || e.title.to_lowercase().contains(&q)
                || e.launch_profile.to_lowercase().contains(&q)
            {
                combined.push((e.title, e.body, e.launch_profile));
            }
        }
        for a in &self.installed_apps {
            if q.is_empty() || a.name.to_lowercase().contains(&q) {
                if !combined
                    .iter()
                    .any(|(_, t, p)| t.eq_ignore_ascii_case(&a.target) && p.is_empty())
                {
                    combined.push((a.name.clone(), a.target.clone(), String::new()));
                }
            }
        }
        let mut missing = Vec::new();
        let rack: Vec<RackApp> = combined
            .into_iter()
            .take(60)
            .map(|(title, target, chrome_profile)| {
                let icon = self.cached_icon(&target, &mut missing);
                RackApp {
                    title: title.into(),
                    target: target.into(),
                    chrome_profile: chrome_profile.into(),
                    icon,
                }
            })
            .collect();
        self.queue_missing_icons(missing);
        self.rack_dirty = false;
        ui.set_ws_rack_apps(model(rack));
        Ok(())
    }
    fn launch_workspace_id(&mut self, ui: &MainWindow, ws_id: i32, ws_name: &str) -> Result<()> {
        let slots = self.db.workspace_slots(ws_id)?;
        if slots.is_empty() {
            self.info(ui, "Ruang kerja ini masih kosong.", true);
            return Ok(());
        }
        let monitors = windows::list_monitors();
        let mut specs = Vec::new();
        for s in slots {
            if store::validate_link(&s.target).is_err() {
                continue;
            }
            let cfg = self.db.workspace_monitor(ws_id, s.monitor_index)?;
            let mon = monitors
                .iter()
                .find(|m| m.index == s.monitor_index)
                .or_else(|| monitors.iter().find(|m| m.primary))
                .or_else(|| monitors.first());
            let (exact_area, maximize) = if let Some(m) = mon {
                if cfg.layout == 6 {
                    (Some(m.work), true)
                } else {
                    let areas = layout::Options {
                        layout: cfg.layout,
                        gap: cfg.gap,
                        split: cfg.split,
                        ..Default::default()
                    }
                    .areas(m.work);
                    (areas.get(s.zone_index as usize).copied(), false)
                }
            } else {
                (None, false)
            };
            specs.push(windows::LaunchSpec {
                exe_hint: native::exe_name_hint(&s.target),
                target: s.target,
                chrome_profile: s.chrome_profile,
                monitor: s.monitor_index,
                zone: 0,
                exact_area,
                maximize,
            });
        }
        let count = specs.len();
        windows::spawn_launch_sequence(specs);
        self.info(
            ui,
            &format!("Meluncurkan {count} aplikasi di ruang “{ws_name}”…"),
            false,
        );
        Ok(())
    }
    fn sync_launcher_choices(&self, ui: &MainWindow) {
        let mons: Vec<MonitorChoice> = windows::list_monitors()
            .into_iter()
            .map(|m| MonitorChoice {
                index: m.index,
                label: m.label.into(),
            })
            .collect();
        ui.set_monitor_choices(model(mons));
        let profs_raw = native::chrome_profiles();
        let current_prof = ui.get_draft_launch_profile();
        let mut names: Vec<SharedString> = Vec::with_capacity(profs_raw.len() + 1);
        names.push("Otomatis (profil terakhir)".into());
        let mut selected_idx = 0i32;
        for (i, p) in profs_raw.iter().enumerate() {
            names.push(p.label.as_str().into());
            if !current_prof.is_empty() && p.dir == current_prof.as_str() {
                selected_idx = i as i32 + 1;
            }
        }
        let profs: Vec<ChromeProfileChoice> = profs_raw
            .into_iter()
            .map(|p| ChromeProfileChoice {
                dir: p.dir.into(),
                label: p.label.into(),
            })
            .collect();
        ui.set_chrome_profiles(model(profs));
        ui.set_chrome_profile_names(model(names));
        ui.set_chrome_profile_index(selected_idx);
        ui.set_draft_is_chrome(native::is_chrome_target(ui.get_draft_body().as_str()));
    }
    fn launch_entries(&mut self, ui: &MainWindow, entries: Vec<Entry>, label: &str) {
        if entries.is_empty() {
            return;
        }
        let mut specs = Vec::new();
        let mut failed = 0;
        for e in entries {
            if store::validate_link(&e.body).is_ok()
                && store::valid_chrome_profile(&e.launch_profile)
            {
                specs.push(windows::LaunchSpec {
                    exe_hint: native::exe_name_hint(&e.body),
                    target: e.body,
                    chrome_profile: e.launch_profile,
                    monitor: e.launch_monitor,
                    zone: e.launch_zone,
                    exact_area: None,
                    maximize: e.launch_zone == 1,
                });
            } else {
                failed += 1;
            }
        }
        let opened = specs.len();
        if opened > 0 {
            windows::spawn_launch_sequence(specs);
        }
        if failed > 0 {
            self.info(
                ui,
                &format!("{label}: {opened} dibuka, {failed} tidak valid."),
                true,
            );
        } else if opened == 1 {
            self.info(ui, &format!("Membuka {label}."), false);
        } else {
            self.info(ui, &format!("Membuka {opened} aplikasi ({label})."), false);
        }
    }
    fn create(&mut self, ui: &MainWindow, kind: i32) {
        self.cleanup_pending_atts();
        self.note_thumb_cache.clear();
        self.vault_pending_save = false;
        self.vault_pending_toggle = false;
        ui.set_edit_id(0);
        ui.set_edit_kind(kind);
        ui.set_draft_title("".into());
        ui.set_draft_body("".into());
        ui.set_draft_tag("".into());
        ui.set_draft_due_text("".into());
        ui.set_draft_time_text("09:00".into());
        ui.set_draft_repeat(0);
        ui.set_draft_star(false);
        ui.set_draft_checkable(kind != NOTE);
        ui.set_draft_remind(kind == ALARM);
        ui.set_draft_vaulted(false);
        ui.set_draft_launch_monitor(0);
        ui.set_draft_launch_zone(0);
        ui.set_draft_launch_profile("".into());
        ui.set_draft_dirty(false);
        ui.set_confirm_discard(false);
        ui.set_note_preview(false);
        ui.set_note_form_error("".into());
        ui.set_toast("".into());
        ui.set_toast_action_label("".into());
        if matches!(kind, TASK | NOTE | ALARM) {
            if kind == ALARM {
                let preset = store::preset_alarm_str("15");
                let (d, t) = split_due_for_editor(&preset, true);
                ui.set_draft_due_text(d.into());
                ui.set_draft_time_text(t.into());
            }
            if ui.get_filter() == 3 && self.vault_key.is_some() {
                ui.set_draft_vaulted(true);
            }
            self.note_doc = doc::NoteDoc::empty();
            self.note_active_block = 0;
            self.sync_doc_ui(ui);
            ui.set_popup(0);
            ui.set_rich_note_open(true);
            return;
        }
        if kind == LINK {
            self.sync_launcher_choices(ui);
        }
        self.sync_note_meta(ui);
        ui.set_rich_note_open(false);
        ui.set_popup(1);
    }
    fn action(&mut self, ui: &MainWindow, action: &str, row: Item) -> Result<()> {
        match action {
            "check" => {
                self.db.toggle(row.id, &self.day)?;
                self.refresh(ui)?;
                if !row.done {
                    self.info_with_action(
                        ui,
                        "Tugas ditandai selesai.",
                        "Urungkan",
                        ToastAction::RevertToggle(row.id, self.day.clone()),
                        6,
                    );
                }
            }
            "snooze5" | "snooze15" => {
                let mins = if action == "snooze5" { 5 } else { 15 };
                self.db.snooze_alarm(row.id, mins, Local::now().timestamp())?;
                self.refresh(ui)?;
                self.info(ui, &format!("Pengingat ditunda {mins} menit."), false);
            }
            "edit" => {
                if matches!(row.kind, TASK | NOTE | ALARM) {
                    let Some(entry) = self.db.entry(row.id)? else {
                        return Err("Catatan tidak ditemukan.".into());
                    };
                    let (title, body, doc_json) = if entry.vaulted {
                        let Some(key) = self.vault_key else {
                            self.open_vault_modal(ui, 2);
                            return Ok(());
                        };
                        (
                            vault::open_text(&key, &entry.title)?,
                            vault::open_text(&key, &entry.body)?,
                            if entry.doc_json.is_empty() {
                                String::new()
                            } else {
                                vault::open_text(&key, &entry.doc_json)?
                            },
                        )
                    } else {
                        (entry.title.clone(), entry.body.clone(), entry.doc_json.clone())
                    };
                    self.cleanup_pending_atts();
                    self.note_thumb_cache.clear();
                    self.vault_pending_save = false;
                    self.vault_pending_toggle = false;
                    let remind = entry.remind || entry.kind == ALARM;
                    let due_full = if entry.due > 0 {
                        if remind {
                            store::local_time(entry.due, "%Y-%m-%d %H:%M")
                        } else {
                            store::local_time(entry.due, "%Y-%m-%d")
                        }
                    } else {
                        String::new()
                    };
                    let (d, t) = split_due_for_editor(&due_full, remind);
                    ui.set_edit_kind(entry.kind);
                    ui.set_edit_id(entry.id);
                    ui.set_draft_title(title.into());
                    ui.set_draft_body(body.as_str().into());
                    ui.set_draft_tag(entry.tag.into());
                    ui.set_draft_due_text(d.into());
                    ui.set_draft_time_text(t.into());
                    ui.set_draft_repeat(entry.repeat);
                    ui.set_draft_star(false);
                    ui.set_draft_checkable(entry.kind == TASK);
                    ui.set_draft_remind(remind);
                    ui.set_draft_vaulted(entry.vaulted);
                    ui.set_draft_dirty(false);
                    ui.set_confirm_discard(false);
                    ui.set_note_preview(false);
                    ui.set_note_form_error("".into());
                    ui.set_toast("".into());
                    ui.set_toast_action_label("".into());
                    self.note_doc = doc::NoteDoc::from_json_or_body(&doc_json, &body);
                    self.note_active_block = 0;
                    self.sync_doc_ui(ui);
                    ui.set_popup(0);
                    ui.set_rich_note_open(true);
                    return Ok(());
                }
                ui.set_edit_kind(row.kind);
                ui.set_edit_id(row.id);
                ui.set_draft_title(row.title);
                ui.set_draft_body(row.body);
                ui.set_draft_tag(row.tag);
                ui.set_draft_due_text(row.due_text);
                ui.set_draft_repeat(row.repeat);
                ui.set_draft_star(row.star);
                ui.set_draft_checkable(row.checkable);
                ui.set_draft_remind(row.remind);
                ui.set_draft_launch_monitor(row.launch_monitor);
                ui.set_draft_launch_zone(row.launch_zone);
                ui.set_draft_launch_profile(row.launch_profile);
                ui.set_draft_dirty(false);
                ui.set_confirm_discard(false);
                ui.set_note_preview(false);
                if row.kind == LINK {
                    self.sync_launcher_choices(ui);
                }
                self.sync_note_meta(ui);
                ui.set_toast("".into());
                ui.set_toast_action_label("".into());
                ui.set_rich_note_open(false);
                ui.set_popup(1);
            }
            "select" => {
                if !self.selected_link_ids.insert(row.id) {
                    self.selected_link_ids.remove(&row.id);
                }
                self.refresh(ui)?;
            }
            "remove" => {
                ui.set_warning(
                    format!(
                        "Hapus “{}” dari daftar? Tindakan ini dapat diurungkan singkat setelah dihapus.",
                        row.title.chars().take(70).collect::<String>()
                    )
                    .into(),
                );
                self.confirm = Some(ConfirmAction::RemoveItem(row));
                ui.set_popup(2);
            }
            "open" => {
                let entry = Entry {
                    title: row.title.to_string(),
                    body: row.body.to_string(),
                    launch_monitor: row.launch_monitor,
                    launch_zone: row.launch_zone,
                    launch_profile: row.launch_profile.to_string(),
                    ..Default::default()
                };
                if entry.launch_monitor == 0 && entry.launch_zone == 0 && entry.launch_profile.is_empty() {
                    native::open(&entry.body)?;
                } else {
                    self.launch_entries(ui, vec![entry.clone()], &entry.title);
                }
            }
            "copy" => {
                self.native.copy(&row.body)?;
                self.info(ui, "Teks disalin.", false);
            }
            _ => {}
        }
        Ok(())
    }
    fn change_setting(&mut self, ui: &MainWindow, cmd: &str) -> Result<()> {
        let mut next = self.prefs.clone();
        match cmd {
            "tray" => next.tray = !next.tray,
            "focus-sound" => next.focus_sound = !next.focus_sound,
            "focus-awake" => next.focus_awake = !next.focus_awake,
            "ambient-follow" => next.ambient_follow_focus = !next.ambient_follow_focus,
            "quiet-hours" => next.quiet_hours = !next.quiet_hours,
            "auto-update" => next.auto_check_updates = !next.auto_check_updates,
            "island-enabled" => next.island_enabled = !next.island_enabled,
            "island-hide-fullscreen" => next.island_hide_fullscreen = !next.island_hide_fullscreen,
            "island-show-media" => next.island_show_media = !next.island_show_media,
            "autostart" => {
                let target = !native::is_autostart();
                native::set_autostart(target)?;
                self.autostart_cached = target;
                next.autostart_asked = true;
                next.write(&self.dir)?;
                self.prefs = next;
                self.sync_suasana(ui);
                self.info(
                    ui,
                    if target {
                        "Sorela akan mulai otomatis bersama Windows."
                    } else {
                        "Mulai otomatis Windows dinonaktifkan."
                    },
                    false,
                );
                return Ok(());
            }
            _ => return Ok(()),
        }
        next.write(&self.dir)?;
        self.prefs = next;
        if cmd == "island-enabled"
            && self.prefs.island_enabled
            && let Some(isl) = self.island_ui.upgrade()
        {
            let _ = isl.show();
        }
        self.sync_awake();
        self.sync_ambient();
        self.sync_island(ui, true);
        self.refresh(ui)
    }
    fn command(&mut self, ui: &MainWindow, cmd: &str) -> Result<()> {
        match cmd {
            "quick" => {
                self.db
                    .save_entry(0, TASK, &ui.get_quick(), "", false, 0, "", 0)?;
                ui.set_quick("".into());
                self.refresh(ui)?;
            }
            "save" => {
                let kind = ui.get_edit_kind();
                if ui.get_rich_note_open() || matches!(kind, TASK | NOTE | ALARM) {
                    self.save_rich_note(ui)?;
                    return Ok(());
                }
                let body = ui.get_draft_body();
                if kind == LINK {
                    let profile = if native::is_chrome_target(&body) {
                        ui.get_draft_launch_profile().to_string()
                    } else {
                        String::new()
                    };
                    self.db.save_link(
                        ui.get_edit_id(),
                        &ui.get_draft_title(),
                        &body,
                        ui.get_draft_star(),
                        &ui.get_draft_tag(),
                        ui.get_draft_launch_monitor(),
                        ui.get_draft_launch_zone(),
                        &profile,
                    )?;
                } else {
                    self.db.save_entry(
                        ui.get_edit_id(),
                        kind,
                        &ui.get_draft_title(),
                        &body,
                        ui.get_draft_star(),
                        0,
                        &ui.get_draft_tag(),
                        0,
                    )?;
                }
                ui.set_popup(0);
                ui.set_draft_dirty(false);
                ui.set_confirm_discard(false);
                ui.set_query("".into());
                ui.set_filter(0);
                ui.set_tag_filter("".into());
                self.refresh(ui)?;
                self.info(ui, "Berhasil disimpan.", false);
            }
            "discard-note" => {
                self.close_rich_note(ui, true);
            }
            "copy-note" => {
                let plain = if ui.get_rich_note_open() {
                    self.note_doc.to_plain_body()
                } else {
                    ui.get_draft_body().to_string()
                };
                let text = format!("{}\n\n{}", ui.get_draft_title(), plain);
                self.native.copy(text.trim())?;
                self.info(ui, "Isi catatan disalin.", false);
            }
            "export-note" => {
                let title = ui.get_draft_title();
                let plain = if ui.get_rich_note_open() {
                    self.note_doc.to_plain_body()
                } else {
                    ui.get_draft_body().to_string()
                };
                let content = format!("# {}\n\n{}\n", title.trim(), plain);
                if let Some(dest) = native::save_note_file(&title, &content)? {
                    self.info(ui, &format!("Diekspor ke {dest}"), false);
                }
            }
            "browse" => {
                if let Some(path) = native::browse() {
                    if ui.get_draft_title().is_empty() {
                        let name = std::path::Path::new(&path)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("");
                        ui.set_draft_title(name.into());
                    }
                    ui.set_draft_body(path.into());
                    self.sync_launcher_choices(ui);
                }
            }
            "play" => {
                let now = Instant::now();
                self.focus.toggle(now);
                self.db.set_focus_seconds(&self.day, self.focus.elapsed_secs(now))?;
                self.last_focus_save = now;
                self.sync_awake();
                self.sync_ambient();
                self.render_clock(ui);
                self.refresh(ui)?;
            }
            "focus-add15" | "focus-sub15" => {
                let now = Instant::now();
                let delta = if cmd == "focus-add15" { 900 } else { -900 };
                self.focus
                    .adjust_secs(now, delta, self.prefs.focus_target_minutes);
                self.db
                    .set_focus_seconds(&self.day, self.focus.elapsed_secs(now))?;
                self.last_focus_save = now;
                self.render_clock(ui);
                self.refresh(ui)?;
            }
            "reset" => {
                self.confirm = Some(ConfirmAction::ResetWorkToday);
                ui.set_warning(
                    "Reset waktu kerja hari ini ke 00:00:00? Riwayat hari sebelumnya tidak terpengaruh."
                        .into(),
                );
                ui.set_popup(2);
            }
            "tray" | "focus-sound" | "focus-awake" | "ambient-follow" | "quiet-hours"
            | "autostart" | "auto-update" | "island-enabled" | "island-hide-fullscreen"
            | "island-show-media" => self.change_setting(ui, cmd)?,
            "check-update" => self.start_update_check(ui, true),
            "install-update" => self.start_update_install(ui),
            "data" => native::open(&self.dir.to_string_lossy())?,
            "copy-bca" => {
                self.native.copy("8221422554")?;
                self.info(ui, "Nomor rekening BCA disalin.", false);
            }
            "open-github" => {
                disk::open_local_path("https://github.com/NatanaelWT/Sorela");
            }
            "exit" => slint::quit_event_loop()?,
            "clear-done" => {
                self.confirm = Some(ConfirmAction::ClearDoneTasks);
                ui.set_warning(
                    "Hapus semua tugas yang sudah selesai? Tindakan ini tidak dapat dibatalkan."
                        .into(),
                );
                ui.set_popup(2);
            }
            "confirm" => {
                let mut undo = None;
                match self.confirm.take() {
                    Some(ConfirmAction::RemoveItem(row)) => {
                        let removed_atts = self.db.take_attachments_for_note(row.id)?;
                        for stored in &removed_atts {
                            attach::remove_stored_file(&self.dir, stored);
                        }
                        if let Some(removed) = self.db.remove(row.id)? {
                            if removed_atts.is_empty() && !removed.vaulted {
                                undo = Some(ToastAction::Restore(removed));
                            }
                        }
                    }
                    Some(ConfirmAction::ClearDoneTasks) => {
                        let n = self.db.clear_done_tasks()?;
                        ui.set_popup(0);
                        self.refresh(ui)?;
                        self.info(ui, &format!("{n} tugas selesai dihapus."), false);
                        return Ok(());
                    }
                    Some(ConfirmAction::ResetWorkToday) => {
                        self.focus.reset();
                        self.db.set_focus_seconds(&self.day, 0)?;
                        self.last_focus_save = Instant::now();
                        ui.set_popup(0);
                        self.sync_awake();
                        self.sync_ambient();
                        self.render_clock(ui);
                        self.refresh(ui)?;
                        self.info(ui, "Waktu kerja hari ini direset.", false);
                        return Ok(());
                    }
                    Some(ConfirmAction::TrashDiskPath(target)) => {
                        ui.set_popup(0);
                        disk::move_to_recycle_bin(&target)?;
                        {
                            let mut st = self.disk_models.borrow_mut();
                            let st_ref = &mut *st;
                            if let Some(ref mut scan) = st_ref.scan {
                                disk::remove_path_from_scan(scan, &target);
                                if !scan.is_valid(self.disk_zoom_idx) {
                                    self.disk_zoom_idx = 0;
                                }
                                st_ref.expanded.retain(|&i| scan.is_valid(i));
                            }
                        }
                        if ui.get_disk_selected_path().as_str().eq_ignore_ascii_case(&target) {
                            ui.set_disk_selected_path("".into());
                            self.disk_selected_idx = None;
                        }
                        self.sync_disk_views(ui);
                        self.refresh_disk_drives(ui);
                        self.info(ui, "Dipindahkan ke Recycle Bin.", false);
                        return Ok(());
                    }
                    Some(ConfirmAction::ClearKeylogs { day_filter }) => {
                        ui.set_popup(0);
                        let removed = self.db.clear_keylogs(day_filter.as_deref())?;
                        if day_filter.is_none() {
                            self.keylogger.clear_entries();
                        } else {
                            self.keylogger.clear_ram_display();
                        }
                        self.sync_keylog_view(ui)?;
                        self.sync_island(ui, false);
                        self.info(ui, &format!("{removed} riwayat ketikan dihapus."), false);
                        return Ok(());
                    }
                    None => {}
                }
                ui.set_popup(0);
                self.refresh(ui)?;
                if let Some(act) = undo {
                    self.info_with_action(ui, "Data dihapus.", "Urungkan", act, 7);
                } else {
                    self.info(ui, "Data dihapus.", false);
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn run_toast_action(&mut self, ui: &MainWindow) -> Result<()> {
        let Some(action) = self.toast_action.take() else {
            return Ok(());
        };
        ui.set_toast("".into());
        ui.set_toast_action_label("".into());
        match action {
            ToastAction::Restore(entry) => {
                self.db.restore_entry(&entry)?;
                self.refresh(ui)?;
                self.info(ui, "Data dikembalikan.", false);
            }
            ToastAction::RevertToggle(id, day) => {
                self.db.toggle(id, &day)?;
                self.refresh(ui)?;
            }
            ToastAction::SnoozeAlarm(id) => {
                self.db.snooze_alarm(id, 15, Local::now().timestamp())?;
                self.refresh(ui)?;
                self.info(ui, "Pengingat ditunda 15 menit.", false);
            }
        }
        Ok(())
    }
    fn render_clock(&self, ui: &MainWindow) {
        let now = Instant::now();
        let target_m = self.prefs.focus_target_minutes;
        let (txt, fraction) = self.focus.display(now, target_m);
        if ui.get_timer().as_str() != txt {
            ui.set_timer(txt.into());
        }
        let secs = self.focus.elapsed_secs(now);
        let mins = (secs / 60) as i32;
        ui.set_progress(fraction);
        ui.set_running(self.focus.running());
        ui.set_focus_elapsed_secs(secs as i32);
        ui.set_focus_target_reached(self.focus.target_reached(now, target_m));
        ui.set_minutes(mins);
        ui.set_today_work_label(focus::format_duration_short(mins).into());
    }
    fn set_focus_target(&mut self, ui: &MainWindow, minutes: i32) -> Result<()> {
        let mut next = self.prefs.clone();
        next.focus_target_minutes = minutes.clamp(0, 960);
        next.write(&self.dir)?;
        self.prefs = next;
        let target_m = self.prefs.focus_target_minutes;
        if target_m <= 0 || self.focus.elapsed_secs(Instant::now()) < target_m as i64 * 60 {
            self.focus.target_notified = false;
        }
        ui.set_focus_target_minutes(target_m);
        ui.set_focus_target_label(
            if target_m > 0 {
                focus::format_duration_short(target_m)
            } else {
                String::new()
            }
            .into(),
        );
        self.render_clock(ui);
        Ok(())
    }

    fn refresh_disk_drives(&mut self, ui: &MainWindow) {
        self.disk_drives = disk::list_drives();
        let mut labels: Vec<SharedString> = self
            .disk_drives
            .iter()
            .map(|d| d.display_label().into())
            .collect();
        if let Some(ref custom) = self.disk_custom_root {
            labels.push(format!("Folder: {custom}").into());
        }
        let max_idx = labels.len().saturating_sub(1) as i32;
        let idx = ui.get_disk_drive_index().clamp(0, max_idx);
        ui.set_disk_drive_labels(model(labels));
        ui.set_disk_drive_index(idx);
        self.sync_disk_drive_header(ui, idx);
    }
    fn sync_disk_drive_header(&self, ui: &MainWindow, idx: i32) {
        if let Some(d) = self.disk_drives.get(idx.max(0) as usize) {
            ui.set_disk_drive_used_ratio(d.used_ratio());
            let reserved = self
                .disk_models
                .borrow()
                .scan
                .as_ref()
                .filter(|s| s.root_path.eq_ignore_ascii_case(&d.path))
                .map(|s| s.reserved_bytes())
                .unwrap_or(0);
            let res_str = if reserved > 1024 * 1024 {
                format!(" · Cadangan {}", disk::format_bytes(reserved))
            } else {
                String::new()
            };
            ui.set_disk_drive_summary(
                format!(
                    "Total {} · Pakai {} · Bebas {}{res_str}",
                    disk::format_bytes(d.total_bytes),
                    disk::format_bytes(d.used_bytes()),
                    disk::format_bytes(d.free_bytes)
                )
                .into(),
            );
        } else {
            ui.set_disk_drive_used_ratio(0.0);
            ui.set_disk_drive_summary("".into());
        }
    }
    fn selected_disk_target(&self, ui: &MainWindow) -> Option<String> {
        let idx = ui.get_disk_drive_index().max(0) as usize;
        if let Some(d) = self.disk_drives.get(idx) {
            Some(d.path.clone())
        } else {
            self.disk_custom_root.clone()
        }
    }
    fn sync_disk_ram(&self, ui: &MainWindow) {
        let mb = disk::process_ram_mb();
        ui.set_disk_ram_label(format!("RAM {:.0} MB", mb).into());
    }
    fn disk_max_files_cap(&self) -> usize {
        match self.disk_max_files_mode {
            0 => 100,
            1 => 1000,
            2 => 10_000,
            _ => 0,
        }
    }
    fn disk_global_filter(&self, ui: &MainWindow) -> disk::DiskFilter {
        disk::DiskFilter::compile(
            ui.get_disk_include_filter().as_str(),
            ui.get_disk_exclude_filter().as_str(),
            ui.get_disk_match_path(),
        )
    }
    fn clear_disk_memory(&mut self, ui: &MainWindow) {
        self.disk_scanner.cancel();
        self.disk_watcher.stop();
        ui.set_disk_watch_badge("".into());
        ui.set_disk_scanning(false);
        {
            let mut st = self.disk_models.borrow_mut();
            st.scan = None;
            st.tree_entries.clear();
            st.tree_entries.shrink_to_fit();
            st.file_indices.clear();
            st.file_indices.shrink_to_fit();
            st.ext_rows.clear();
            st.ext_rows.shrink_to_fit();
            st.expanded.clear();
            st.expanded.shrink_to_fit();
            st.dup_map.clear();
            st.dup_map.shrink_to_fit();
        }
        self.disk_tm_buf = None;
        self.disk_zoom_idx = 0;
        self.disk_zoom_history.clear();
        self.disk_zoom_history.shrink_to_fit();
        self.disk_selected_idx = None;
        self.disk_active_ext.clear();
        ui.set_disk_selected_path("".into());
        ui.set_disk_selected_alloc("".into());
        ui.set_disk_selected_ext("".into());
        ui.set_disk_active_ext("".into());
        ui.set_disk_has_scan(false);
        ui.set_disk_can_up(false);
        ui.set_disk_can_child(false);
        ui.set_disk_file_count_label("".into());
        ui.set_disk_treemap_labels(model(Vec::new()));
        ui.set_disk_treemap_tooltip("".into());
        ui.set_disk_treemap_image(slint::Image::default());
        self.disk_tree_model.reset();
        self.disk_file_model.reset();
        self.disk_ext_model.reset();
        let (before, after) = disk::trim_working_set();
        self.sync_disk_ram(ui);
        ui.set_disk_scan_status("Riwayat pindai & RAM dibersihkan.".into());
        self.info(
            ui,
            &format!("RAM dibersihkan: {:.0} MB → {:.0} MB", before, after),
            false,
        );
    }
    fn sync_disk_options_ui(&self, ui: &MainWindow) {
        let opts = &self.disk_models.borrow().opts;
        ui.set_disk_unit_mode(opts.unit as i32);
        ui.set_disk_decimals(opts.decimals as i32);
        ui.set_disk_palette_mode(opts.palette as i32);
        ui.set_disk_classic_theme(opts.classic_theme);
        ui.set_disk_use_allocated(opts.use_allocated);
        ui.set_disk_show_free_space(opts.show_free_space);
        ui.set_disk_show_tm_names(opts.show_treemap_names);
        ui.set_disk_gradient(opts.gradient);
        ui.set_disk_alt_rows(opts.alt_rows);
        ui.set_disk_horz_lines(opts.horz_lines);
        ui.set_disk_max_mod_date(opts.max_modified_date);
        ui.set_disk_show_treemap(opts.show_treemap);
        ui.set_disk_show_file_types(opts.show_file_types);
        ui.set_disk_tree_sort_col(self.disk_sort_tree.0);
        ui.set_disk_tree_sort_desc(self.disk_sort_tree.1);
        ui.set_disk_file_sort_col(self.disk_sort_file.0);
        ui.set_disk_file_sort_desc(self.disk_sort_file.1);
        ui.set_disk_ext_sort_col(self.disk_sort_ext.0);
        ui.set_disk_ext_sort_desc(self.disk_sort_ext.1);
        ui.set_disk_max_files_mode(self.disk_max_files_mode);
        ui.set_disk_dup_method(self.disk_dup_method);
        ui.set_disk_dup_only(self.disk_dup_only);
        ui.set_disk_group_min_mode(self.disk_group_min_mode);
        ui.set_disk_active_ext(self.disk_active_ext.as_str().into());
        ui.set_disk_watch_enabled(self.disk_watcher.is_enabled());
        ui.set_disk_explorer_menu(disk_sys::is_explorer_context_installed());
    }
    fn sync_disk_views(&mut self, ui: &MainWindow) {
        self.sync_disk_ram(ui);
        self.sync_disk_options_ui(ui);
        let filter = self.disk_global_filter(ui);
        let (has, root_path, zoom_path, can_up, status, ext_total_files) = {
            let mut st = self.disk_models.borrow_mut();
            let Some(ref res) = st.scan else {
                st.tree_entries.clear();
                st.file_indices.clear();
                st.ext_rows.clear();
                drop(st);
                self.disk_tree_model.reset();
                self.disk_file_model.reset();
                self.disk_ext_model.reset();
                ui.set_disk_has_scan(false);
                ui.set_disk_treemap_labels(model(Vec::new()));
                ui.set_disk_treemap_image(slint::Image::default());
                return;
            };
            let zoom_idx = if res.is_valid(self.disk_zoom_idx) {
                self.disk_zoom_idx
            } else {
                0
            };
            let can_up = zoom_idx > 0
                && res
                    .nodes
                    .get(zoom_idx)
                    .is_some_and(|n| n.parent != disk::NONE_IDX);
            let secs = res.elapsed_ms as f64 / 1000.0;
            let tag = if res.cancelled { "Dibatalkan" } else { "Selesai" };
            let status = format!(
                "{tag} · {} (alok {}) · {} file · {} folder · {:.2} dtk",
                disk::format_size_unit(res.root_size, st.opts.unit, st.opts.decimals),
                disk::format_size_unit(res.root_allocated, st.opts.unit, st.opts.decimals),
                disk::format_count(res.total_files),
                disk::format_count(res.total_folders),
                secs
            );
            let root_p = res.root_path.clone();
            let zoom_p = res.node_path(zoom_idx);
            let tree = disk::build_tree_index(
                res,
                zoom_idx,
                &st.expanded,
                self.disk_sort_tree.0,
                self.disk_sort_tree.1,
                &filter,
                &st.opts,
            );
            let exts = res.ext_rows_sorted(
                self.disk_sort_ext.0,
                self.disk_sort_ext.1,
                st.opts.use_allocated,
                st.opts.palette,
            );
            let total_f = res.total_files;
            st.tree_entries = tree;
            st.ext_rows = exts;
            (true, root_p, zoom_p, can_up, status, total_f)
        };
        ui.set_disk_has_scan(has);
        ui.set_disk_root_path(root_path.into());
        ui.set_disk_zoom_path(zoom_path.into());
        ui.set_disk_can_up(can_up);
        ui.set_disk_can_child(!self.disk_zoom_history.is_empty());
        ui.set_disk_scan_status(status.into());
        self.disk_tree_model.reset();
        self.disk_ext_model.reset();
        self.sync_disk_treemap(ui);
        self.sync_disk_files(ui, ui.get_disk_file_filter().as_str());
        self.sync_disk_drive_header(ui, ui.get_disk_drive_index());
        let _ = ext_total_files;
    }

    fn poll_keylogger(&self, isl: &IslandWindow) {
        let snap = self.keylogger.snapshot();
        isl.set_keylogger_enabled(snap.enabled);
        isl.set_keylogger_actively_typing(snap.typing_active);
        isl.set_keylogger_wpm_short(snap.wpm_short.into());
        isl.set_keylogger_status(snap.status_text.into());
        isl.set_keylogger_recent(snap.recent_text.into());
        isl.set_keylogger_last_time(snap.last_time.into());
    }
    fn flush_keylogs(&mut self, ui: &MainWindow) -> Result<()> {
        let batch = self.keylogger.drain_pending();
        if !batch.is_empty() {
            self.db.insert_keylogs(&batch)?;
            if ui.get_page() == 12
                && ui.window().is_visible()
                && self.last_keylog_ui_sync.elapsed() >= Duration::from_secs(2)
            {
                self.last_keylog_ui_sync = Instant::now();
                self.sync_keylog_view(ui)?;
            }
        }
        Ok(())
    }
    fn toggle_keylogger(&mut self, ui: &MainWindow) -> Result<()> {
        let next = self.keylogger.toggle_enabled();
        let mut prefs = self.prefs.clone();
        prefs.keylogger_enabled = next;
        prefs.write(&self.dir)?;
        self.prefs = prefs;
        ui.set_keylog_enabled(next);
        self.sync_island(ui, false);
        Ok(())
    }
    fn sync_keylog_view(&self, ui: &MainWindow) -> Result<()> {
        let day_str = self.day.clone();
        let stats = self.db.keylog_stats(&day_str)?;
        let snap = self.keylogger.snapshot();
        ui.set_keylog_enabled(self.prefs.keylogger_enabled);
        ui.set_keylog_today_count(stats.today_count);
        ui.set_keylog_total_count(stats.total_count);
        ui.set_keylog_app_count(stats.app_count);
        ui.set_keylog_wpm_label(snap.status_text.into());
        ui.set_keylog_wpm_active(snap.typing_active);

        let day_filter = if ui.get_keylog_range() == 0 {
            Some(day_str.as_str())
        } else {
            None
        };
        let q = ui.get_keylog_filter();
        let mut rows = self.db.query_keylogs(day_filter, q.as_str(), 1200)?;

        // Per-app breakdown computed from current date/search scope before applying single-app filter.
        let app_stats = store::build_keylog_apps(&rows);
        if let Some(top) = app_stats.first() {
            ui.set_keylog_top_app(top.name.as_str().into());
            ui.set_keylog_top_share(
                format!("{} tombol · {:.0}%", top.count, top.ratio * 100.0).into(),
            );
        } else {
            ui.set_keylog_top_app("-".into());
            ui.set_keylog_top_share("Belum ada aktivitas".into());
        }
        let app_rows: Vec<KeylogAppRow> = app_stats
            .into_iter()
            .map(|a| KeylogAppRow {
                name: a.name.into(),
                count_label: a.count.to_string().into(),
                ratio: a.ratio,
                pct_label: format!("{:.0}%", a.ratio * 100.0).into(),
            })
            .collect();
        ui.set_keylog_apps(model(app_rows));

        let picked_app = ui.get_keylog_app_filter().to_string();
        if !picked_app.is_empty() {
            rows.retain(|r| store::format_app_display(&r.app) == picked_app);
        }

        let sessions: Vec<KeylogSessionItem> = store::build_keylog_sessions(&rows, 180_000)
            .into_iter()
            .map(|s| KeylogSessionItem {
                app: s.app.into(),
                title: s.title.into(),
                time_label: s.time_label.into(),
                keys_label: format!("{} tombol", s.key_count).into(),
                text: s.text.into(),
            })
            .collect();
        ui.set_keylog_session_count(sessions.len() as i32);

        let raw_items: Vec<KeylogRawItem> = rows
            .into_iter()
            .take(500)
            .map(|r| KeylogRawItem {
                id: r.id,
                time_label: store::local_time(r.ts_ms / 1000, "%H:%M:%S").into(),
                app: store::format_app_display(&r.app).into(),
                title: r.title.into(),
                key_label: r.label.into(),
                is_typing: r.typing,
            })
            .collect();
        ui.set_keylog_sessions(model(sessions));
        ui.set_keylog_rows(model(raw_items));
        Ok(())
    }
    fn sync_disk_treemap(&mut self, ui: &MainWindow) {
        let sel_path = ui.get_disk_selected_path().to_string();
        let (pw, ph) = self.disk_tm_size;
        let w = (pw.round() as u32).clamp(240, 2200);
        let h = (ph.round() as u32).clamp(140, 1200);
        let buf_opt = {
            let st = self.disk_models.borrow();
            st.scan.as_ref().map(|res| {
                let z = if res.is_valid(self.disk_zoom_idx) {
                    self.disk_zoom_idx
                } else {
                    0
                };
                disk::render_treemap_rgba(
                    res,
                    z,
                    w,
                    h,
                    &st.opts,
                    &self.disk_active_ext,
                    &sel_path,
                )
            })
        };
        let Some(mut buf) = buf_opt else {
            self.disk_tm_buf = None;
            ui.set_disk_treemap_labels(model(Vec::new()));
            ui.set_disk_treemap_image(slint::Image::default());
            return;
        };
        let pb = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
            &buf.rgba,
            buf.width,
            buf.height,
        );
        ui.set_disk_treemap_image(slint::Image::from_rgba8(pb));
        let labels: Vec<DiskTmLabel> = buf
            .labels
            .iter()
            .map(|l| DiskTmLabel {
                text: l.text.as_str().into(),
                sub: l.sub.as_str().into(),
                nx: l.nx,
                ny: l.ny,
                nw: l.nw,
                nh: l.nh,
                is_frame: l.is_frame,
                light_text: l.light_text,
            })
            .collect();
        ui.set_disk_treemap_labels(model(labels));
        // Free duplicate pixel/label buffers immediately; only hit-test rects are needed afterwards.
        buf.rgba = Vec::new();
        buf.labels = Vec::new();
        self.disk_tm_buf = Some(buf);
    }
    fn sync_disk_files(&mut self, ui: &MainWindow, filter: &str) {
        let gfilter = self.disk_global_filter(ui);
        let max_cap = self.disk_max_files_cap();
        let show_folders = ui.get_disk_show_folders();
        let match_path = ui.get_disk_match_path();
        let (count, capped) = {
            let mut st = self.disk_models.borrow_mut();
            let Some(ref res) = st.scan else {
                st.file_indices.clear();
                drop(st);
                self.disk_file_model.reset();
                ui.set_disk_file_count_label("".into());
                return;
            };
            let mut idx = disk::build_file_index(
                res,
                filter,
                match_path,
                show_folders,
                &gfilter,
                self.disk_sort_file.0,
                self.disk_sort_file.1,
                if self.disk_dup_only || self.disk_sort_file.0 >= 7 { 0 } else { max_cap },
                &st.opts,
            );
            if self.disk_dup_only {
                idx.retain(|i| st.dup_map.contains_key(i));
            }
            if self.disk_sort_file.0 == 7 || self.disk_sort_file.0 == 8 {
                let dmap = &st.dup_map;
                let desc = self.disk_sort_file.1;
                let col = self.disk_sort_file.0;
                idx.sort_unstable_by(|a, b| {
                    let da = dmap.get(a).copied().unwrap_or((0, 0));
                    let db = dmap.get(b).copied().unwrap_or((0, 0));
                    let o = if col == 7 { da.0.cmp(&db.0).then_with(|| da.1.cmp(&db.1)) } else { da.1.cmp(&db.1).then_with(|| da.0.cmp(&db.0)) };
                    if desc { o.reverse() } else { o }
                });
            }
            if max_cap > 0 && idx.len() > max_cap {
                idx.truncate(max_cap);
            }
            let n = idx.len();
            let is_cap = max_cap > 0 && n == max_cap;
            st.file_indices = idx;
            (n, is_cap)
        };
        ui.set_disk_file_count_label(
            if capped {
                format!("{}+ item", disk::format_count(count as u64))
            } else {
                format!("{} item", disk::format_count(count as u64))
            }
            .into(),
        );
        self.disk_file_model.reset();
    }
    fn select_disk_node(&mut self, ui: &MainWindow, idx: usize, redraw_tm: bool) {
        let info = {
            let st = self.disk_models.borrow();
            let Some(ref res) = st.scan else { return };
            if !res.is_valid(idx) {
                return;
            }
            let n = res.nodes[idx];
            let name = res.node_name(idx);
            let ext = if n.is_dir() {
                String::new()
            } else {
                disk::ext_of_name(name)
            };
            let col = if n.is_dir() {
                (97, 187, 167)
            } else {
                disk::ext_color_with_palette(&ext, st.opts.palette)
            };
            Some((
                res.node_path(idx),
                disk::format_size_unit(n.size, st.opts.unit, st.opts.decimals),
                disk::format_size_unit(res.node_alloc(idx), st.opts.unit, st.opts.decimals),
                col,
                n.is_dir(),
                ext,
            ))
        };
        if let Some((path, sz, al, (r, g, b), is_dir, ext)) = info {
            self.disk_selected_idx = Some(idx);
            ui.set_disk_selected_path(path.into());
            ui.set_disk_selected_size(sz.into());
            ui.set_disk_selected_alloc(al.into());
            ui.set_disk_selected_color(slint::Color::from_rgb_u8(r, g, b));
            ui.set_disk_selected_is_dir(is_dir);
            ui.set_disk_selected_ext(ext.into());
            if redraw_tm {
                self.sync_disk_treemap(ui);
            }
        }
    }

    fn ai_slash_catalog() -> &'static [(&'static str, &'static str, &'static str)] {
        &[
            ("/compact", "Ringkas konteks", "Kompres riwayat lama ke memori ringkas"),
            ("/ringkas", "Ringkas hari ini", "Tugas, pengingat & waktu kerja"),
            ("/tugas", "Buat tugas baru", "Tambah tugas baru ke Agenda Sorela"),
            ("/fokus", "Mode kerja fokus", "Mulai timer kerja & suara latar hujan"),
            ("/audio", "Audit audio & app", "Cek Router Audio & volume aplikasi"),
            ("/disk", "Performa & disk", "CPU/RAM/GPU & ringkasan Ruang Disk"),
            ("/ketikan", "Statistik ketikan", "Ringkas catatan ketikan hari ini"),
            ("/baru", "Obrolan baru", "Buka sesi percakapan kosong"),
        ]
    }
    fn sync_ai_slash(&self, ui: &MainWindow, text: &str) {
        let trimmed = text.trim_start();
        if trimmed.starts_with('/') && !trimmed.contains(' ') {
            let needle = trimmed.to_lowercase();
            let list: Vec<AiSlashCmd> = Self::ai_slash_catalog()
                .iter()
                .filter(|(cmd, _, _)| cmd.starts_with(&needle))
                .map(|(cmd, label, detail)| AiSlashCmd {
                    cmd: (*cmd).into(),
                    label: (*label).into(),
                    detail: (*detail).into(),
                })
                .collect();
            let open = !list.is_empty();
            ui.set_ai_slash_cmds(model(list));
            ui.set_ai_slash_open(open);
        } else {
            ui.set_ai_slash_open(false);
        }
    }
    fn clear_network_evidence(&mut self, ui: &MainWindow) {
        self.net.pending_disclosure = None;
        self.net_pending_ai_prompt.clear();
        self.net_active_detail = None;
        self.net_expanded_layers.clear();
        self.net_flows_cache.clear();
        self.net_domains_cache.clear();
        self.net_packets_cache.clear();
        self.net_history_cache.clear();
        self.net_flows_cursor = None;
        self.net_domains_cursor = None;
        self.net_packets_cursor = None;
        self.net_selected_sessions.clear();
        ui.set_net_disclosure_open(false);
        ui.set_net_pkt_modal_open(false);
        ui.set_net_disc_snippet("".into());
        ui.set_net_selected_pkt_id(-1);
        ui.set_net_selected_pkt_title("".into());
        ui.set_net_selected_pkt_plain("".into());
        ui.set_net_selected_pkt_src("".into());
        ui.set_net_selected_pkt_dst("".into());
        ui.set_net_selected_pkt_proto("".into());
        ui.set_net_selected_pkt_time("".into());
        ui.set_net_selected_pkt_hex("".into());
        ui.set_net_activity_drawer_open(false);
        ui.set_net_drawer_domain_id(-1);
        ui.set_net_drawer_flow_id("".into());
        ui.set_net_history_menu_sid("".into());
        ui.set_net_selected_pkt_notes("".into());
        ui.set_net_selected_pkt_range("".into());
        ui.set_net_selected_pkt_len_label("".into());
        ui.set_net_selected_pkt_trunc(false);
        ui.set_net_selected_pkt_encrypted(false);
        ui.set_net_selected_pkt_hex_trunc(false);
        ui.set_net_dissect_rows(Default::default());
        ui.set_net_flows(Default::default());
        ui.set_net_packets(Default::default());
        ui.set_net_history(Default::default());
        ui.set_net_domains(Default::default());
        ui.set_net_history_selected_count(0);
        ui.set_net_measured_label("—".into());
    }

    fn request_network_sample(&mut self) {
        self.last_net_poll = Instant::now();
        let sys = self.sysmon.snapshot();
        self.net.request_live(sys.rx_bps, sys.tx_bps);
    }

    fn sync_net_proto_chips(&self, ui: &MainWindow) {
        let all_chips: Vec<NetProtoChip> = network::dissect::KNOWN_APP_PROTOS
            .iter()
            .map(|&p| NetProtoChip {
                label: p.into(),
                key: p.into(),
                active: self
                    .net_selected_protos
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case(p)),
            })
            .chain(std::iter::once(NetProtoChip {
                label: "Lainnya".into(),
                key: "Lainnya".into(),
                active: self
                    .net_selected_protos
                    .iter()
                    .any(|x| x.eq_ignore_ascii_case("Lainnya")),
            }))
            .collect();
        let mid = 12.min(all_chips.len());
        let (ca, cb) = all_chips.split_at(mid);
        ui.set_net_proto_chips_a(model(ca.to_vec()));
        ui.set_net_proto_chips_b(model(cb.to_vec()));
        let summary = if self.net_selected_protos.is_empty() {
            "Semua protokol".to_string()
        } else if self.net_selected_protos.len() == 1 {
            self.net_selected_protos[0].clone()
        } else {
            format!("{} dipilih", self.net_selected_protos.len())
        };
        ui.set_net_selected_protos_summary(summary.into());
        ui.set_net_proto(
            if self.net_selected_protos.len() == 1 {
                self.net_selected_protos[0].clone()
            } else {
                String::new()
            }
            .into(),
        );
    }

    fn effective_backend_tab(&self, ui: &MainWindow) -> i32 {
        match ui.get_net_tab() {
            0 => 0,
            1 => 2,
            2 => if ui.get_net_activity_mode() == 1 { 1 } else { 4 },
            3 => if ui.get_net_archive_mode() == 1 { 5 } else { 6 },
            _ => 0,
        }
    }

    fn packet_plain_summary(d: &network::core::PacketDetail) -> String {
        let s = &d.summary;
        let proto = if s.app_proto.is_empty() {
            s.proto.as_str()
        } else {
            s.app_proto.as_str()
        };
        let dst = if !s.host_hint.is_empty() {
            s.host_hint.clone()
        } else if s.dst_port > 0 {
            format!("{}:{}", s.dst_ip, s.dst_port)
        } else if !s.dst_ip.is_empty() {
            s.dst_ip.clone()
        } else {
            s.dst_mac.clone()
        };
        let scrub = |txt: &str| {
            let low = txt.to_ascii_lowercase();
            if low.contains("cookie") || low.contains("authorization") || low.contains("bearer ") {
                "header sensitif disembunyikan".to_string()
            } else {
                txt.to_string()
            }
        };
        let body = match proto.to_ascii_uppercase().as_str() {
            "HTTPS" | "TLS" => format!(
                "{} membuka atau melanjutkan koneksi terenkripsi {proto} ke {dst}. Isi halaman/pesan tetap terenkripsi dan tidak pernah dibuka.",
                s.source_label
            ),
            "QUIC" => format!(
                "{} berkomunikasi lewat koneksi terenkripsi cepat (QUIC/UDP) ke {dst}. Isi muatan tetap terenkripsi.",
                s.source_label
            ),
            "HTTP" => {
                let info = if s.info.is_empty() { String::new() } else { format!(" ({})", scrub(&s.info)) };
                format!(
                    "{} mengirim lalu lintas HTTP tidak terenkripsi ke {dst}{info}. Header sensitif seperti Cookie dan Authorization tetap disembunyikan.",
                    s.source_label
                )
            }
            "DNS" | "MDNS" => format!(
                "{} meminta atau menerima jawaban nama domain ({proto}): {}.",
                s.source_label,
                if s.info.is_empty() { dst } else { scrub(&s.info) }
            ),
            "ARP" => format!(
                "Pertukaran alamat fisik jaringan lokal (ARP) antara {} dan {}.",
                s.src_mac, s.dst_mac
            ),
            "DHCP" => format!("{} meminta atau memperbarui alamat IP otomatis di jaringan lokal (DHCP).", s.source_label),
            "ICMP" | "ICMPV6" => format!("Pesan diagnostik/kendali jaringan ({proto}) dari {} ke {}.", s.src_ip, s.dst_ip),
            _ => {
                let info = if s.info.is_empty() { String::new() } else { format!(" · {}", scrub(&s.info)) };
                format!("{} mengirim paket {proto} ke {dst}{info}.", s.source_label)
            }
        };
        if s.truncated {
            format!("{body} (Paket terpotong saat direkam: {} dari {} byte.)", s.cap_len, s.orig_len)
        } else {
            body
        }
    }

    fn network_selection_with(&mut self, ui: &MainWindow, append: bool, tab_override: Option<i32>) -> network::worker::Selection {
        self.net_req_seq = self.net_req_seq.wrapping_add(1);
        let tab = tab_override.unwrap_or_else(|| self.effective_backend_tab(ui));
        let (cursor_ts, cursor_id, cursor_num, offset) = if append {
            match tab {
                1 => (
                    self.net_flows_cursor.as_ref().map(|c| c.0),
                    self.net_flows_cursor.as_ref().map(|c| c.1.clone()).unwrap_or_default(),
                    0,
                    self.net_flows_cache.len() as u32,
                ),
                4 => (
                    self.net_domains_cursor.as_ref().map(|c| c.0),
                    String::new(),
                    self.net_domains_cursor.as_ref().map(|c| c.1).unwrap_or(0),
                    self.net_domains_cache.len() as u32,
                ),
                5 => (
                    self.net_packets_cursor.as_ref().map(|c| c.0),
                    String::new(),
                    self.net_packets_cursor.as_ref().map(|c| c.1).unwrap_or(0),
                    self.net_packets_cache.len() as u32,
                ),
                6 => (None, String::new(), 0, self.net_history_cache.len() as u32),
                _ => (None, String::new(), 0, 0),
            }
        } else {
            (None, String::new(), 0, 0)
        };
        let session_id = if tab == 5 && !self.net_session_filter.is_empty() {
            Some(self.net_session_filter.clone())
        } else {
            None
        };
        network::worker::Selection {
            tab,
            query: ui.get_net_query().to_string(),
            proto: String::new(),
            protos: self.net_selected_protos.clone(),
            evidence: ui.get_net_domain_evidence_filter().to_string(),
            confidence: ui.get_net_domain_conf_filter().to_string(),
            flow_key: if tab == 5 { self.net_flow_key.clone() } else { String::new() },
            state_filter: ui.get_net_flow_state_filter().to_string(),
            source_filter: if tab == 6 {
                ui.get_net_history_source_filter().to_string()
            } else {
                ui.get_net_flow_source_filter().to_string()
            },
            session_id,
            cursor_ts,
            cursor_id,
            cursor_num,
            offset,
            limit: 50,
            append,
            request_seq: self.net_req_seq,
            access: self.net.access_gen,
            generation: self.net.sessions.generation,
            service_pipe: (!self.net.simulated
                && self.net.caps.service_connected
                && !self.net.pipe_name.is_empty())
            .then(|| self.net.pipe_name.clone()),
            guest_count: self.net.guest_count(),
        }
    }

    fn sync_network_ui(&mut self, ui: &MainWindow) {
        self.sync_network_header(ui);
        self.sync_net_proto_chips(ui);
        ui.set_net_active_flow_key(self.net_flow_key.as_str().into());
        ui.set_net_active_session_filter(self.net_session_filter.as_str().into());
        let selected = self.network_selection_with(ui, false, None);
        if let Some(panel) = self.net.request_panel(selected) {
            self.render_network_panel(ui, panel);
        }
    }

    fn sync_network_ui_load_more(&mut self, ui: &MainWindow, tab: i32) {
        let selected = self.network_selection_with(ui, true, Some(tab));
        if let Some(panel) = self.net.request_panel(selected) {
            self.render_network_panel(ui, panel);
        }
    }

    fn sync_network_header(&self, ui: &MainWindow) {
        let caps = &self.net.caps;
        let active_cnt = self.net.sessions.active_count() as i32;
        self.native.set_network_indicator(active_cnt.max(0) as u32);
        ui.set_net_service_connected(caps.service_connected);
        let svc_mismatch = self.net.service_error.to_ascii_lowercase().contains("protokol");
        let svc_installed = updater::service_binary_installed();
        let svc_bundled = updater::find_bundled_service().is_some();
        let needs_svc_btn = !self.net.simulated
            && self.net.service_checked
            && !caps.service_connected
            && ((svc_installed && !svc_mismatch) || svc_bundled);
        ui.set_net_service_needs_update(needs_svc_btn);
        ui.set_net_service_action_label(
            if svc_installed {
                if svc_mismatch {
                    "Perbarui Layanan"
                } else {
                    "Aktifkan Layanan"
                }
            } else {
                "Pasang Layanan"
            }
            .into(),
        );
        ui.set_net_service_label(
            if caps.service_connected {
                if self.net.service_session_active {
                    format!("Layanan: v{} · {} aktif", caps.service_version, active_cnt)
                } else {
                    format!("Layanan: v{}", caps.service_version)
                }
            } else if !self.net.service_checked {
                "Layanan: menghubungkan…".into()
            } else {
                "Layanan: belum terhubung".into()
            }
            .into(),
        );
        let recording = self.net.recording_count();
        let label = if active_cnt == 0 {
            "Tidak merekam".to_owned()
        } else if recording > 0 {
            format!("Merekam · {recording} sesi")
        } else if self.net.capture_health.state == "laptop_paused_hs"
            || self.net.capture_health.state == "error"
        {
            "Paket dijeda".to_owned()
        } else {
            format!("Terbatas · {active_cnt} sesi")
        };
        ui.set_net_recording_label(label.into());
        ui.set_net_active_count(active_cnt);
        let hs_on = self.net.hotspot.state == Some(network::core::HotspotState::On);
        let hs_lbl = self
            .net
            .hotspot
            .state
            .map(|s| s.label_id())
            .unwrap_or("Belum terverifikasi");
        ui.set_net_hotspot_on(hs_on);
        ui.set_net_hotspot_label(format!("Hotspot: {hs_lbl}").into());
        let hs_sub = if hs_on {
            match self.net.hotspot.client_count {
                Some(n) => format!("Hotspot nyala · {n} perangkat terhubung"),
                None => "Hotspot nyala".into(),
            }
        } else {
            "Hotspot mati".into()
        };
        let svc_sub = if caps.service_connected {
            format!("Layanan v{}", caps.service_version)
        } else if !self.net.service_checked {
            "Menghubungkan ke layanan…".into()
        } else {
            "Layanan perekam belum terhubung (tabel lokal tetap aktif)".into()
        };
        ui.set_net_header_subtitle(format!("{hs_sub} · {svc_sub}").into());
        ui.set_net_hotspot_supported(self.net.hotspot.control_supported && !self.net.toggling);
        ui.set_net_hotspot_reason(self.net.hotspot.reason.as_str().into());
        ui.set_net_hotspot_clients(self.net.hotspot.client_count.map_or(-1, |n| n as i32));
        ui.set_net_hotspot_max(self.net.hotspot.max_clients.map_or(-1, |n| n as i32));
        let meter = &self.net.hotspot_meter;
        let (from, to, since) = match meter.totals {
            Some((incoming, outgoing)) if hs_on => (
                network::core::format_bytes_dec(incoming),
                network::core::format_bytes_dec(outgoing),
                format!("Sejak {}", store::local_time(meter.since, "%H:%M:%S")),
            ),
            _ => ("—".into(), "—".into(), "Belum terukur".into()),
        };
        ui.set_net_hotspot_from(from.into());
        ui.set_net_hotspot_to(to.into());
        ui.set_net_hotspot_since(since.into());
        ui.set_net_laptop_monitor(self.prefs.network_monitor_enabled);

        let last_rate = self.net.rates.back();
        ui.set_net_rx_label(
            last_rate
                .map(|r| network::core::format_rate_mbps(r.rx_mbps))
                .unwrap_or_else(|| "—".into())
                .into(),
        );
        ui.set_net_tx_label(
            last_rate
                .map(|r| network::core::format_rate_mbps(r.tx_mbps))
                .unwrap_or_else(|| "—".into())
                .into(),
        );
        let now = chrono::Utc::now().timestamp();
        ui.set_net_status_note(self.net.last_status_msg.as_str().into());
        ui.set_net_limitations(caps.limitations.join(" ").into());

        let max_r = self
            .net
            .rates
            .iter()
            .map(|r| r.rx_mbps.max(r.tx_mbps))
            .fold(10.0f64, f64::max);
        ui.set_net_chart_max_label(network::core::format_rate_mbps(max_r).into());
        ui.set_net_chart_mid_label(network::core::format_rate_mbps(max_r * 0.5).into());
        ui.set_net_chart_start_label(
            self.net
                .rates
                .front()
                .map(|r| store::local_time(r.ts, "%H:%M:%S"))
                .unwrap_or_default()
                .into(),
        );
        ui.set_net_chart_end_label(
            self.net
                .rates
                .back()
                .map(|r| store::local_time(r.ts, "%H:%M:%S"))
                .unwrap_or_else(|| "Sekarang".into())
                .into(),
        );
        let bars: Vec<NetRateBar> = self
            .net
            .rates
            .iter()
            .map(|r| NetRateBar {
                rx_frac: (r.rx_mbps / max_r).clamp(0.0, 1.0) as f32,
                tx_frac: (r.tx_mbps / max_r).clamp(0.0, 1.0) as f32,
            })
            .collect();
        ui.set_net_rate_bars(model(bars));

        let clients: Vec<NetClientItem> = self
            .net
            .clients
            .iter()
            .map(|c| {
                let dur = network::core::format_duration_id((now - c.connected_since).max(0));
                let vol = if !c.authorized {
                    "Belum direkam (butuh izin untuk ukur per perangkat)".into()
                } else {
                    match (c.rx_bytes, c.tx_bytes) {
                        (Some(rx), Some(tx)) => format!(
                            "Unduh {} · Unggah {}",
                            network::core::format_bytes_dec(rx),
                            network::core::format_bytes_dec(tx)
                        ),
                        _ => "Menunggu paket…".into(),
                    }
                };
                NetClientItem {
                    connection_id: c.connection_id.as_str().into(),
                    display_name: c.display_name.as_str().into(),
                    ip_label: c.ip.as_deref().unwrap_or("IP tidak tersedia").into(),
                    mac_label: c.mac.as_deref().unwrap_or("MAC tidak tersedia").into(),
                    duration_label: dur.into(),
                    volume_label: vol.into(),
                    authorized: c.authorized,
                    needs_reconfirm: c.needs_reconfirm,
                    recording: c
                        .active_session_id
                        .as_deref()
                        .is_some_and(|id| self.net.is_recording(id)),
                }
            })
            .collect();
        ui.set_net_clients(model(clients));

        if self.net.pending_consent.is_none() && ui.get_net_consent_open() {
            ui.set_net_consent_open(false);
        }
    }

    fn net_proto_color(proto: &str) -> slint::Color {
        match proto.to_ascii_uppercase().as_str() {
            "HTTPS" | "TLS" => slint::Color::from_rgb_u8(16, 185, 129),
            "HTTP" | "WEBSOCKET" => slint::Color::from_rgb_u8(245, 158, 11),
            "QUIC" | "STUN" => slint::Color::from_rgb_u8(139, 92, 246),
            "DNS" | "MDNS" | "DHCP" | "SSDP" | "NTP" => slint::Color::from_rgb_u8(14, 165, 233),
            "ARP" => slint::Color::from_rgb_u8(249, 115, 22),
            "ICMP" | "ICMPV6" => slint::Color::from_rgb_u8(244, 63, 94),
            _ => slint::Color::from_rgb_u8(100, 116, 139),
        }
    }

    fn render_dissect_tree(&self, ui: &MainWindow) {
        let Some(ref d) = self.net_active_detail else {
            ui.set_net_dissect_rows(Default::default());
            return;
        };
        let mut rows = Vec::new();
        for layer in &d.layers {
            let expanded = self.net_expanded_layers.contains(&layer.id);
            rows.push(NetDissectRow {
                id: layer.id.as_str().into(),
                is_layer: true,
                expanded,
                name: layer.title.as_str().into(),
                value: layer.summary.as_str().into(),
                byte_offset: layer.byte_offset as i32,
                byte_len: layer.byte_len as i32,
            });
            if expanded {
                for f in &layer.fields {
                    rows.push(NetDissectRow {
                        id: layer.id.as_str().into(),
                        is_layer: false,
                        expanded: false,
                        name: f.name.as_str().into(),
                        value: f.value.as_str().into(),
                        byte_offset: f.byte_offset as i32,
                        byte_len: f.byte_len as i32,
                    });
                }
            }
        }
        ui.set_net_dissect_rows(model(rows));
    }

    fn show_packet_detail(&mut self, ui: &MainWindow, pkt_id: i32, max_hex: usize) {
        if let Some(d) = self
            .net
            .packet_detail_with_max(pkt_id as i64, max_hex)
            .filter(|d| d.raw_bytes_len > 0)
        {
            if self.net_active_detail.as_ref().map(|x| x.summary.id) != Some(d.summary.id) {
                self.net_expanded_layers.clear();
                for l in &d.layers {
                    if matches!(
                        l.id.as_str(),
                        "arp" | "http" | "tls" | "dns" | "dhcp" | "quic" | "icmp" | "icmpv6"
                    ) {
                        self.net_expanded_layers.insert(l.id.clone());
                    }
                }
            }
            let ap = if d.summary.app_proto.is_empty() {
                d.summary.proto.as_str()
            } else {
                d.summary.app_proto.as_str()
            };
            ui.set_net_selected_pkt_id(pkt_id);
            ui.set_net_selected_pkt_plain(Self::packet_plain_summary(&d).into());
            ui.set_net_selected_pkt_src(
                if d.summary.src_port > 0 {
                    format!("{}:{}", d.summary.src_ip, d.summary.src_port)
                } else if !d.summary.src_ip.is_empty() {
                    d.summary.src_ip.clone()
                } else {
                    d.summary.src_mac.clone()
                }
                .into(),
            );
            ui.set_net_selected_pkt_dst(
                if !d.summary.host_hint.is_empty() {
                    d.summary.host_hint.clone()
                } else if d.summary.dst_port > 0 {
                    format!("{}:{}", d.summary.dst_ip, d.summary.dst_port)
                } else if !d.summary.dst_ip.is_empty() {
                    d.summary.dst_ip.clone()
                } else {
                    d.summary.dst_mac.clone()
                }
                .into(),
            );
            ui.set_net_selected_pkt_proto(
                if !d.summary.app_proto.is_empty() && d.summary.app_proto != d.summary.proto {
                    format!("{} ({})", d.summary.app_proto, d.summary.proto)
                } else {
                    ap.to_string()
                }
                .into(),
            );
            let ptime = chrono::DateTime::from_timestamp(
                d.summary.ts_us.div_euclid(1_000_000),
                d.summary.ts_us.rem_euclid(1_000_000) as u32 * 1_000,
            )
            .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string())
            .unwrap_or_default();
            ui.set_net_selected_pkt_time(ptime.into());
            ui.set_net_selected_pkt_title(
                format!(
                    "#{} · {} · {}:{} → {}:{}",
                    d.summary.pkt_no,
                    ap,
                    d.summary.src_ip,
                    d.summary.src_port,
                    d.summary.dst_ip,
                    d.summary.dst_port
                )
                .into(),
            );
            ui.set_net_selected_pkt_len_label(
                format!(
                    "Tercatat {} B · Asli {} B · Sumber: {}",
                    d.full_len, d.summary.orig_len, d.summary.source_label
                )
                .into(),
            );
            ui.set_net_selected_pkt_notes(d.protocol_notes.join(" · ").into());
            ui.set_net_selected_pkt_hex(d.hex_dump.as_str().into());
            ui.set_net_selected_pkt_range("".into());
            ui.set_net_selected_pkt_trunc(d.summary.truncated);
            ui.set_net_selected_pkt_encrypted(d.summary.encrypted);
            ui.set_net_selected_pkt_hex_trunc(d.hex_truncated);
            self.net_active_detail = Some(d);
            self.render_dissect_tree(ui);
        } else {
            self.net_active_detail = None;
            ui.set_net_selected_pkt_id(-1);
            ui.set_net_selected_pkt_plain("".into());
            ui.set_net_selected_pkt_src("".into());
            ui.set_net_selected_pkt_dst("".into());
            ui.set_net_selected_pkt_proto("".into());
            ui.set_net_selected_pkt_time("".into());
            ui.set_net_selected_pkt_title("Paket sudah tertimpa kuota 10 GB, dihapus, atau hak baca dicabut.".into());
            ui.set_net_selected_pkt_notes("".into());
            ui.set_net_selected_pkt_hex("".into());
            ui.set_net_selected_pkt_range("".into());
            ui.set_net_selected_pkt_len_label("".into());
            ui.set_net_selected_pkt_trunc(false);
            ui.set_net_selected_pkt_encrypted(false);
            ui.set_net_selected_pkt_hex_trunc(false);
            ui.set_net_dissect_rows(Default::default());
        }
    }

    fn render_net_flows_ui(&self, ui: &MainWindow) {
        let flows: Vec<NetFlowItem> = self
            .net_flows_cache
            .iter()
            .map(|f| {
                let rx_l = f
                    .rx_bytes
                    .map(network::core::format_bytes_dec)
                    .unwrap_or_else(|| "—".into());
                let tx_l = f
                    .tx_bytes
                    .map(network::core::format_bytes_dec)
                    .unwrap_or_else(|| "—".into());
                let ap = if f.app_proto.is_empty() {
                    network::dissect::infer_app_proto_from_ports(&f.proto, f.local_port, f.remote_port).to_string()
                } else {
                    f.app_proto.clone()
                };
                let remote_label = if f.remote_ip.contains(':') {
                    format!("[{}]:{}", f.remote_ip, f.remote_port)
                } else if f.remote_port == 0 && f.remote_ip == "*" {
                    "Tujuan UDP belum diketahui".to_owned()
                } else {
                    format!("{}:{}", f.remote_ip, f.remote_port)
                };
                let fk = if f.remote_ip == "*" {
                    String::new()
                } else {
                    format!("{}:{}|{}:{}", f.local_ip, f.local_port, f.remote_ip, f.remote_port)
                };
                NetFlowItem {
                    flow_id: f.flow_id.as_str().into(),
                    session_id: f.session_id.as_str().into(),
                    source_label: f.source_label.as_str().into(),
                    app_label: f
                        .app_name
                        .clone()
                        .unwrap_or_else(|| {
                            if f.source_kind == "hotspot_client" {
                                "Aplikasi tidak diketahui".into()
                            } else {
                                "Tidak dikenali".into()
                            }
                        })
                        .into(),
                    remote_label: remote_label.into(),
                    domain_hint: f.domain_hint.as_str().into(),
                    proto: f.proto.as_str().into(),
                    app_proto: ap.into(),
                    rx_label: rx_l.clone().into(),
                    tx_label: tx_l.clone().into(),
                    volume_label: format!("{rx_l} / {tx_l}").into(),
                    time_label: store::local_time(f.ended_at, "%d/%m %H:%M").into(),
                    flow_key: fk.into(),
                    quality: f.quality.as_str().into(),
                    active: f.quality == "live_table"
                        || self.net.sessions.active_sessions.contains_key(&f.session_id),
                }
            })
            .collect();
        ui.set_net_flows(model(flows));
        ui.set_net_flows_total(self.net_flows_total as i32);
        ui.set_net_flows_has_more(self.net_flows_has_more);
    }

    fn render_net_domains_ui(&self, ui: &MainWindow) {
        let domains: Vec<NetDomainItem> = self
            .net_domains_cache
            .iter()
            .map(|d| {
                let ev = network::core::EvidenceKind::from_raw(&d.evidence_kind);
                NetDomainItem {
                    id: d.id as i32,
                    session_id: d.session_id.as_str().into(),
                    source_label: d.source_label.as_str().into(),
                    time_label: store::local_time(d.observed_at, "%d/%m %H:%M:%S").into(),
                    domain: d.domain.as_str().into(),
                    evidence_kind: ev.as_str().into(),
                    evidence_label: ev.label_id().into(),
                    confidence: d.confidence.as_str().into(),
                }
            })
            .collect();
        ui.set_net_domains(model(domains));
        ui.set_net_domains_total(self.net_domains_total as i32);
        ui.set_net_domains_has_more(self.net_domains_has_more);
    }

    fn render_net_packets_ui(&self, ui: &MainWindow) {
        let packets: Vec<NetPacketItem> = self
            .net_packets_cache
            .iter()
            .map(|p| {
                let time_label = chrono::DateTime::from_timestamp(
                    p.ts_us.div_euclid(1_000_000),
                    p.ts_us.rem_euclid(1_000_000) as u32 * 1_000,
                )
                .map(|dt| dt.with_timezone(&chrono::Local).format("%H:%M:%S%.3f").to_string())
                .unwrap_or_else(|| store::local_time(p.ts_us / 1_000_000, "%H:%M:%S"));
                let src_label = if p.src_port > 0 {
                    format!("{}:{}", p.src_ip, p.src_port)
                } else if !p.src_ip.is_empty() {
                    p.src_ip.clone()
                } else {
                    p.src_mac.clone()
                };
                let dst_label = if p.dst_port > 0 {
                    format!("{}:{}", p.dst_ip, p.dst_port)
                } else if !p.dst_ip.is_empty() {
                    p.dst_ip.clone()
                } else {
                    p.dst_mac.clone()
                };
                let fk = if !p.src_ip.is_empty() && !p.dst_ip.is_empty() && p.src_port > 0 && p.dst_port > 0 {
                    format!("{}:{}|{}:{}", p.src_ip, p.src_port, p.dst_ip, p.dst_port)
                } else {
                    String::new()
                };
                let ap = if p.app_proto.is_empty() {
                    p.proto.clone()
                } else {
                    p.app_proto.clone()
                };
                NetPacketItem {
                    id: p.id as i32,
                    session_id: p.session_id.as_str().into(),
                    pkt_no: p.pkt_no as i32,
                    time_label: time_label.into(),
                    src_label: src_label.into(),
                    dst_label: dst_label.into(),
                    proto: p.proto.as_str().into(),
                    app_proto: ap.into(),
                    info: p.info.as_str().into(),
                    src_mac: p.src_mac.as_str().into(),
                    dst_mac: p.dst_mac.as_str().into(),
                    host_hint: p.host_hint.as_str().into(),
                    orig_len: p.orig_len as i32,
                    cap_len: p.cap_len as i32,
                    truncated: p.truncated,
                    encrypted: p.encrypted,
                    source_label: p.source_label.as_str().into(),
                    flow_key: fk.into(),
                }
            })
            .collect();
        ui.set_net_packets(model(packets));
        ui.set_net_packets_total(self.net_packets_total as i32);
        ui.set_net_packets_has_more(self.net_packets_has_more);
    }

    fn render_net_history_ui(&self, ui: &MainWindow) {
        let sel_count = self.net_selected_sessions.len() as i32;
        ui.set_net_history_selected_count(sel_count);
        let history: Vec<NetSessionItem> = self
            .net_history_cache
            .iter()
            .map(|s| {
                let t0 = store::local_time(s.started_at, "%d/%m %H:%M");
                let t1 = s
                    .ended_at
                    .map(|e| store::local_time(e, "%H:%M"))
                    .unwrap_or_else(|| "sekarang".into());
                let vol = match (s.rx_bytes, s.tx_bytes) {
                    (Some(rx), Some(tx)) => format!(
                        "{} / {}",
                        network::core::format_bytes_dec(rx),
                        network::core::format_bytes_dec(tx)
                    ),
                    _ => "—".into(),
                };
                NetSessionItem {
                    session_id: s.session_id.as_str().into(),
                    source_label: s.display_label.as_str().into(),
                    source_kind: s.source_kind.as_str().into(),
                    time_label: format!("{t0}–{t1}").into(),
                    state_label: s.state.label_id().into(),
                    packet_status: if s.pkts_captured > 0 && s.packet_status != "tersedia" {
                        "hanya ringkasan".into()
                    } else {
                        s.packet_status.as_str().into()
                    },
                    packet_count_label: format!("{} paket", s.pkts_captured).into(),
                    volume_label: vol.into(),
                    read_revoked: s.read_revoked,
                    selected: self.net_selected_sessions.contains(&s.session_id),
                    has_packets: s.pkts_captured > 0 && s.packet_status == "tersedia",
                }
            })
            .collect();
        ui.set_net_history(model(history));
        ui.set_net_history_total(self.net_history_total as i32);
        ui.set_net_history_has_more(self.net_history_has_more);
    }

    fn render_network_panel(&mut self, ui: &MainWindow, panel: network::worker::Panel) {
        let tab = panel.selection.tab;
        let all = self.net.simulated && !panel.selection.append;
        let append = panel.selection.append;
        if tab == 0 || all {
            let usage = panel.usage;
            let arch = panel.archive;
            let total_rx = usage.measured_rx_total.max(arch.total_measured_rx);
            let total_tx = usage.measured_tx_total.max(arch.total_measured_tx);
            ui.set_net_measured_label(if total_rx == 0 && usage.items.is_empty() {
                "—".into()
            } else {
                network::core::format_bytes_dec(total_rx).into()
            });
            ui.set_net_measured_tx_label(if total_tx == 0 {
                "—".into()
            } else {
                network::core::format_bytes_dec(total_tx).into()
            });
            ui.set_net_archive_packets_label(format!("{} paket", arch.total_packets).into());
            ui.set_net_archive_meta_label(
                format!("{} koneksi · {} domain", arch.total_flows, arch.total_domains).into(),
            );
            let max_proto = arch
                .protocols
                .iter()
                .map(|p| p.packet_count)
                .max()
                .unwrap_or(1)
                .max(1) as f64;
            let pstats: Vec<NetProtoStat> = arch
                .protocols
                .into_iter()
                .take(7)
                .map(|p| NetProtoStat {
                    tone_color: Self::net_proto_color(&p.proto),
                    label: p.proto.into(),
                    count_label: format!("{} pkt", p.packet_count).into(),
                    bytes_label: network::core::format_bytes_dec(p.bytes).into(),
                    frac: (p.packet_count as f64 / max_proto).clamp(0.02, 1.0) as f32,
                })
                .collect();
            ui.set_net_proto_stats(model(pstats));
            let tdoms: Vec<NetTopDomain> = arch
                .top_domains
                .into_iter()
                .take(7)
                .map(|(dom, cnt)| NetTopDomain {
                    domain: dom.into(),
                    count_label: format!("{cnt} akses").into(),
                })
                .collect();
            ui.set_net_top_domains(model(tdoms));
            let st = panel.storage;
            let q_frac = if st.quota_bytes > 0 {
                (st.used_bytes as f64 / st.quota_bytes as f64).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            ui.set_net_quota_label(
                format!(
                    "{} / {}",
                    network::core::format_bytes_dec(st.used_bytes),
                    network::core::format_bytes_dec(st.quota_bytes)
                )
                .into(),
            );
            ui.set_net_quota_segments_label(
                format!("{} segmen · {} tertimpa", st.segment_count, st.overwritten_count).into(),
            );
            ui.set_net_quota_fraction(q_frac);
        }
        if tab == 1 || all {
            if !append {
                self.net_flows_cache = panel.flows;
                let q = panel.selection.query.to_ascii_lowercase();
                for f in &self.net.live_flows {
                    if (q.is_empty()
                        || f.remote_ip.to_ascii_lowercase().contains(&q)
                        || f.proto.to_ascii_lowercase().contains(&q)
                        || f.app_name
                            .as_deref()
                            .unwrap_or_default()
                            .to_ascii_lowercase()
                            .contains(&q))
                        && !self.net_flows_cache.iter().any(|row| row.flow_id == f.flow_id)
                    {
                        self.net_flows_cache.push(f.clone());
                    }
                }
            } else {
                for f in panel.flows {
                    if !self.net_flows_cache.iter().any(|x| x.flow_id == f.flow_id) {
                        self.net_flows_cache.push(f);
                    }
                }
            }
            self.net_flows_total = panel.flows_total.max(self.net_flows_cache.len() as u64);
            self.net_flows_has_more = panel.flows_has_more;
            self.net_flows_cursor = panel.flows_next_cursor;
            self.render_net_flows_ui(ui);
        }
        if tab == 4 || all {
            if !append {
                self.net_domains_cache = panel.domains;
            } else {
                for d in panel.domains {
                    if !self.net_domains_cache.iter().any(|x| x.id == d.id) {
                        self.net_domains_cache.push(d);
                    }
                }
            }
            self.net_domains_total = panel.domains_total.max(self.net_domains_cache.len() as u64);
            self.net_domains_has_more = panel.domains_has_more;
            self.net_domains_cursor = panel.domains_next_cursor;
            self.render_net_domains_ui(ui);
        }
        if tab == 5 || all {
            if !append {
                self.net_packets_cache = panel.packets;
            } else {
                for p in panel.packets {
                    if !self.net_packets_cache.iter().any(|x| x.id == p.id) {
                        self.net_packets_cache.push(p);
                    }
                }
            }
            self.net_packets_total = panel.packets_total.max(self.net_packets_cache.len() as u64);
            self.net_packets_has_more = panel.packets_has_more;
            self.net_packets_cursor = panel.packets_next_cursor;
            self.render_net_packets_ui(ui);
        }
        if tab == 6 || all {
            if !append {
                self.net_history_cache = panel.history;
            } else {
                for s in panel.history {
                    if !self.net_history_cache.iter().any(|x| x.session_id == s.session_id) {
                        self.net_history_cache.push(s);
                    }
                }
            }
            self.net_history_total = panel.history_total.max(self.net_history_cache.len() as u64);
            self.net_history_has_more = panel.history_has_more;
            self.render_net_history_ui(ui);
        }
    }
    fn open_net_ai_disclosure(&mut self, ui: &MainWindow, prompt: &str) {
        if !self.prefs.ai.allow_network {
            self.info(ui,"Akses Jaringan dimatikan di Privasi AI.",true);
            return;
        }
        let snippet_raw = if let Some(pkt_id) = Some(ui.get_net_selected_pkt_id()).filter(|&x| x > 0 && prompt.contains("paket #")) {
            if let Some(detail) = self.net.packet_detail(pkt_id as i64).filter(|d| d.raw_bytes_len > 0) {
                format!(
                    "Paket #{} · {} {}:{} -> {}:{} ({}/{}) · {}",
                    detail.summary.pkt_no,
                    detail.summary.proto,
                    detail.summary.src_ip,
                    detail.summary.src_port,
                    detail.summary.dst_ip,
                    detail.summary.dst_port,
                    detail.summary.cap_len,
                    detail.summary.orig_len,
                    detail.protocol_notes.join(" ")
                )
            } else {
                String::new()
            }
        } else {
            // A usage question needs only the automatic masked summary.
            String::new()
        };
        if snippet_raw.is_empty() || self.prefs.ai.is_localhost() {
            let _ = self.start_ai_turn(ui, prompt, false);
            ui.invoke_navigate(13);
            return;
        }
        let disc = network::disclosure::PendingDisclosure::new(
            self.prefs.ai.provider_label(),
            &self.prefs.ai.model,
            &self.prefs.ai.endpoint,
            "Menjawab pertanyaan tentang rincian jaringan dengan konteks tambahan yang Anda pilih.",
            "Alias sumber (Laptop / HP A), interval relatif, protokol, port, dan volume agregat.",
            &snippet_raw,
            "Nama asli perangkat, MAC, isi HEX mentah, dan seluruh arsip lainnya.",
            "",
            self.net.access_gen,
        );
        ui.set_net_disc_provider(format!("{} · {} · {}", disc.provider, disc.model, disc.endpoint).into());
        ui.set_net_disc_purpose(disc.purpose.as_str().into());
        ui.set_net_disc_summary(disc.summary_line.as_str().into());
        ui.set_net_disc_snippet(disc.requested_snippet.as_str().into());
        ui.set_net_disc_local(disc.stays_local.as_str().into());
        self.net.pending_disclosure = Some(disc);
        self.net_pending_ai_prompt = prompt.to_string();
        ui.set_net_disclosure_open(true);
    }
    fn sync_ai_settings(&self, ui: &MainWindow) {
        ui.set_ai_provider_label(self.prefs.ai.provider_label().into());
        ui.set_ai_needs_key(self.prefs.ai.api_key.is_empty() && !self.prefs.ai.is_localhost());
        let auto_win = ai::infer_context_window(&self.prefs.ai.model) as i64;
        ui.set_ai_cfg_context_auto_label(format!("Auto: {}", ai::format_tokens(auto_win)).into());
        if !ui.get_ai_config_open() {
            ui.set_ai_provider(self.prefs.ai.provider);
            ui.set_ai_endpoint(self.prefs.ai.endpoint.as_str().into());
            ui.set_ai_model(self.prefs.ai.model.as_str().into());
            ui.set_ai_api_key(self.prefs.ai.api_key.as_str().into());
            ui.set_ai_system_prompt(self.prefs.ai.system_prompt.as_str().into());
            ui.set_ai_cfg_context_window(self.prefs.ai.context_window.to_string().into());
            ui.set_ai_cfg_temperature(format!("{:.1}", self.prefs.ai.temperature).into());
            ui.set_ai_cfg_max_steps(self.prefs.ai.max_steps.to_string().into());
            ui.set_ai_allow_notes(self.prefs.ai.allow_notes);
            ui.set_ai_allow_keylogs(self.prefs.ai.allow_keylogs);
            ui.set_ai_allow_network(self.prefs.ai.allow_network);
            ui.set_ai_confirm_destructive(self.prefs.ai.confirm_destructive);
        }
    }
    fn sync_ai_view(&mut self, ui: &MainWindow) -> Result<()> {
        let mut sessions = self.db.ai_sessions()?;
        if sessions.is_empty() {
            let sid = self.db.create_ai_session("Obrolan Baru")?;
            self.ai_active_session = sid;
            sessions = self.db.ai_sessions()?;
        } else if !sessions.iter().any(|s| s.id == self.ai_active_session) {
            self.ai_active_session = sessions[0].id;
        }
        let sid = self.ai_active_session;
        let active_ses = sessions
            .iter()
            .find(|s| s.id == sid)
            .cloned()
            .unwrap_or_default();
        self.ai_mode = active_ses.mode.clamp(0, 2);
        ui.set_ai_session_id(sid);
        ui.set_ai_mode(self.ai_mode);
        ui.set_ai_active_tool_count(ai::sorela_tools_for_mode(self.ai_mode).len() as i32);

        let q = self.ai_session_query.trim().to_lowercase();
        let ses_ui: Vec<AiChatSession> = sessions
            .into_iter()
            .filter(|s| {
                q.is_empty()
                    || s.title.to_lowercase().contains(&q)
                    || s.preview.to_lowercase().contains(&q)
            })
            .map(|s| {
                let ts = store::local_time(s.updated, "%d/%m %H:%M");
                let clean_prev: String = s.preview.split_whitespace().collect::<Vec<_>>().join(" ");
                let short_prev: String = if clean_prev.chars().count() > 68 {
                    let mut p: String = clean_prev.chars().take(67).collect();
                    p.push('…');
                    p
                } else {
                    clean_prev
                };
                let meta = if s.msg_count == 0 {
                    ts
                } else {
                    format!("{} pesan · {}", s.msg_count, ts)
                };
                AiChatSession {
                    id: s.id,
                    title: s.title.into(),
                    preview: short_prev.into(),
                    meta: meta.into(),
                    pinned: s.pinned,
                }
            })
            .collect();
        ui.set_ai_sessions(model(ses_ui));

        let msgs = self.db.ai_messages(sid)?;
        let last_assistant_id = msgs
            .iter()
            .rev()
            .find(|m| m.role == "assistant")
            .map(|m| m.id)
            .unwrap_or(0);

        let mut compacted_count = 0usize;
        let mut active_msg_tokens = 0i64;
        for m in &msgs {
            if m.id <= active_ses.compacted_before_id {
                compacted_count += 1;
            } else {
                active_msg_tokens += ai::estimate_tokens(&m.content);
                if !m.actions.is_empty() {
                    active_msg_tokens += ai::estimate_tokens(&m.actions) + 8;
                }
            }
        }

        let msg_ui: Vec<AiChatMessage> = msgs
            .iter()
            .map(|m| {
                let is_user = m.role == "user";
                let parsed_trace: Vec<ai::TraceStep> = if !m.trace_json.trim().is_empty() {
                    serde_json::from_str(&m.trace_json).unwrap_or_default()
                } else {
                    Vec::new()
                };
                let (trace_count, trace_summary, trace_detail) = if !parsed_trace.is_empty() {
                    let ok_count = parsed_trace.iter().filter(|t| t.ok).count();
                    let total_ms: i64 = parsed_trace.iter().map(|t| t.ms).sum();
                    let sum = if ok_count == parsed_trace.len() {
                        format!("{} langkah tool · {:.1}s", parsed_trace.len(), (total_ms as f64) / 1000.0)
                    } else {
                        format!("{ok_count}/{} langkah berhasil · {:.1}s", parsed_trace.len(), (total_ms as f64) / 1000.0)
                    };
                    let detail = parsed_trace
                        .iter()
                        .map(|t| {
                            let mark = if t.ok { "✓" } else { "✗" };
                            let args_part = if t.args.is_empty() || t.args == "{}" {
                                String::new()
                            } else {
                                format!(" {}", t.args)
                            };
                            format!("{mark} {}{}  ({} ms)\n   ↳ {}", t.name, args_part, t.ms, t.result)
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    (parsed_trace.len() as i32, sum, detail)
                } else if !m.actions.trim().is_empty() {
                    let lines: Vec<&str> = m.actions.lines().filter(|l| !l.trim().is_empty()).collect();
                    let sum = if lines.len() == 1 {
                        lines[0].to_string()
                    } else {
                        format!("{} langkah tool dijalankan", lines.len())
                    };
                    (lines.len() as i32, sum, lines.join("\n"))
                } else {
                    (0, String::new(), String::new())
                };
                let mut meta_parts = Vec::new();
                if m.duration_ms > 0 {
                    meta_parts.push(format!("{:.1}s", (m.duration_ms as f64) / 1000.0));
                }
                let msg_tok = m.tokens_in + m.tokens_out;
                if msg_tok > 0 {
                    meta_parts.push(format!("{} tok", ai::format_tokens(msg_tok)));
                }
                AiChatMessage {
                    id: m.id,
                    is_user,
                    text: m.content.clone().into(),
                    trace_summary: trace_summary.into(),
                    trace_detail: trace_detail.into(),
                    trace_count,
                    expanded: self.ai_expanded_msgs.contains(&m.id),
                    time_label: store::local_time(m.ts, "%H:%M").into(),
                    meta_label: meta_parts.join(" · ").into(),
                    model_label: if is_user {
                        "".into()
                    } else if !m.model.is_empty() {
                        m.model.clone().into()
                    } else {
                        self.prefs.ai.model.clone().into()
                    },
                    is_last_assistant: !is_user && m.id == last_assistant_id,
                }
            })
            .collect();
        ui.set_ai_messages(model(msg_ui));

        // Real context window budget & breakdown
        let live_ctx = self.build_ai_context();
        let sys_plain = ai::build_system_instruction(&self.prefs.ai, self.ai_mode, &live_ctx, "");
        let sys_tok = ai::estimate_tokens(&sys_plain) + ai::estimate_tool_schema_tokens(self.ai_mode);
        let mem_tok = ai::estimate_tokens(&active_ses.summary);
        let est_total = sys_tok + mem_tok + active_msg_tokens;
        let limit = self.prefs.ai.effective_context_window() as i64;
        let use_exact = active_ses.usage_exact && active_ses.last_prompt_tokens > 0;
        let used = if use_exact {
            active_ses.last_prompt_tokens.max(sys_tok + mem_tok)
        } else {
            est_total
        };
        let pct = ((used as f64 / limit.max(1) as f64) * 100.0).round().clamp(0.0, 100.0) as i32;
        let scale = if est_total > 0 && use_exact {
            used as f64 / est_total as f64
        } else {
            1.0
        };
        let frac_sys = ((sys_tok as f64 * scale) / limit.max(1) as f64).clamp(0.0, 1.0) as f32;
        let frac_mem = ((mem_tok as f64 * scale) / limit.max(1) as f64).clamp(0.0, 1.0) as f32;
        let frac_msg = ((active_msg_tokens as f64 * scale) / limit.max(1) as f64).clamp(0.0, 1.0) as f32;
        let prefix = if use_exact { "" } else { "~" };
        let used_lbl = format!(
            "{prefix}{} / {}",
            ai::format_tokens(used),
            ai::format_tokens(limit)
        );
        ui.set_ai_ctx_short_label(format!("{used_lbl} · {pct}%").into());
        ui.set_ai_ctx_used_label(used_lbl.into());
        ui.set_ai_ctx_pct(pct);
        ui.set_ai_ctx_frac_sys(frac_sys);
        ui.set_ai_ctx_frac_mem(frac_mem);
        ui.set_ai_ctx_frac_msg(frac_msg);
        ui.set_ai_ctx_sys_label(format!("~{} tok", ai::format_tokens(sys_tok)).into());
        ui.set_ai_ctx_mem_label(format!("~{} tok", ai::format_tokens(mem_tok)).into());
        ui.set_ai_ctx_msg_label(format!("~{} tok", ai::format_tokens(active_msg_tokens)).into());
        ui.set_ai_ctx_total_io_label(
            format!(
                "{} / {}",
                ai::format_tokens(active_ses.tokens_in),
                ai::format_tokens(active_ses.tokens_out)
            )
            .into(),
        );
        ui.set_ai_ctx_cache_label(ai::format_tokens(active_ses.tokens_cached).into());
        ui.set_ai_ctx_tool_label(format!("{}x", active_ses.tool_calls).into());
        ui.set_ai_ctx_exact(use_exact);
        ui.set_ai_ctx_source_label(if use_exact { "API" } else { "est. ~" }.into());
        ui.set_ai_ctx_msg_count(msgs.len() as i32);
        ui.set_ai_has_summary(!active_ses.summary.trim().is_empty());
        ui.set_ai_session_summary(active_ses.summary.into());
        ui.set_ai_summary_saved_label(
            if compacted_count > 0 {
                format!("{compacted_count} pesan diringkas")
            } else {
                "aktif".into()
            }
            .into(),
        );
        Ok(())
    }
    fn build_ai_context(&self) -> String {
        let now = Local::now();
        let sys = self.sysmon.snapshot();
        let secs = self.focus.elapsed_secs(Instant::now());
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let ambient = match self.prefs.ambient_mode {
            1 => "Hujan",
            2 => "Brown",
            3 => "Angin",
            _ => "Mati",
        };
        let theme = match self.prefs.theme_mode {
            1 => "Gelap",
            2 => "Otomatis",
            _ => "Terang",
        };
        let allow_notes = self.prefs.ai.allow_notes;
        let agenda_snap = if !allow_notes {
            "(disembunyikan oleh izin privasi Catatan & Agenda)".into()
        } else {
            match self.db.agenda_entries() {
                Ok(list) => {
                    let list: Vec<_> = list.into_iter().filter(|e| !e.vaulted).collect();
                    let pending_tasks: Vec<_> = list
                        .iter()
                        .filter(|e| e.kind != NOTE && !e.done)
                        .collect();
                    let done_count = list.iter().filter(|e| e.kind != NOTE && e.done).count();
                    let note_titles: Vec<String> = list
                        .iter()
                        .filter(|e| e.kind == NOTE)
                        .take(5)
                        .map(|e| e.title.clone())
                        .collect();
                    let mut s = format!(
                        "{} belum selesai, {} selesai, {} catatan",
                        pending_tasks.len(),
                        done_count,
                        list.iter().filter(|e| e.kind == NOTE).count()
                    );
                    if !pending_tasks.is_empty() {
                        // Show both newest modified tasks (incl. no-due items) and upcoming dated items.
                        let mut newest = pending_tasks.clone();
                        newest.sort_by(|a, b| b.changed.cmp(&a.changed));
                        let mut chosen: Vec<_> = newest.into_iter().take(6).collect();
                        for e in &pending_tasks {
                            if chosen.len() >= 14 {
                                break;
                            }
                            if !chosen.iter().any(|x| x.id == e.id) {
                                chosen.push(*e);
                            }
                        }
                        let preview: Vec<String> = chosen
                            .into_iter()
                            .map(|e| {
                                let star = if e.star { "★" } else { "" };
                                let due = if e.due > 0 {
                                    format!(" [{}]", store::local_time(e.due, "%d/%m %H:%M"))
                                } else {
                                    String::new()
                                };
                                format!("#{} {}{}{}", e.id, star, e.title, due)
                            })
                            .collect();
                        s.push_str(&format!(" | Aktif: {}", preview.join("; ")));
                    }
                    if !note_titles.is_empty() {
                        s.push_str(&format!(" | Judul catatan: {}", note_titles.join(", ")));
                    }
                    s
                }
                Err(_) => "gagal dibaca".into(),
            }
        };
        let ws_names: String = self
            .db
            .workspaces()
            .map(|ws| {
                if ws.is_empty() {
                    "belum ada".into()
                } else {
                    ws.iter().take(6).map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")
                }
            })
            .unwrap_or_else(|_| "tidak tersedia".into());
        let pins = windows::status().pinned;
        format!(
            "- Waktu lokal: {}\n\
             - Waktu kerja hari ini: {:02}j {:02}m (status: {}, target {} mnt)\n\
             - Agenda live SQLite: {agenda_snap}\n\
             - Ruang Kerja: {ws_names} · Pin jendela aktif: {pins}\n\
             - Suara latar: {} ({}%), Tema: {}\n\
             - Router Audio: {} (sumber: {})\n\
             - Performa PC: CPU {}%, RAM {}%, Disk {}%, GPU {}%, {} {}\n\
             - Pencatatan ketikan: {}",
            now.format("%Y-%m-%d %H:%M (%A)"),
            h,
            m,
            if self.focus.running() { "berjalan" } else { "dijeda" },
            self.prefs.focus_target_minutes,
            ambient,
            self.prefs.ambient_volume,
            theme,
            if self.prefs.audio.enabled { "aktif" } else { "nonaktif" },
            if self.prefs.audio.source_id.is_empty() { "Default Windows" } else { &self.prefs.audio.source_id },
            sys.cpu_pct,
            sys.ram_pct,
            sys.disk_pct,
            sys.gpu_pct,
            sys.net_label,
            sys.net_speed,
            if self.prefs.keylogger_enabled { "aktif" } else { "dijeda" }
        )
    }
    fn start_ai_compact(&mut self, ui: &MainWindow) -> Result<()> {
        if self.ai_worker.is_some() || self.ai_compact_rx.is_some() {
            return Ok(());
        }
        self.sync_ai_view(ui)?;
        let sid = self.ai_active_session;
        let Some(ses) = self.db.ai_session(sid)? else {
            return Ok(());
        };
        let msgs = self.db.ai_messages(sid)?;
        let active: Vec<_> = msgs
            .iter()
            .filter(|m| m.id > ses.compacted_before_id)
            .collect();
        if active.len() < 2 {
            self.info(ui, "Minimal 2 pesan aktif untuk diringkas.", false);
            return Ok(());
        }
        let keep = if active.len() > 4 { 4 } else { 1 };
        let to_compact = &active[..active.len() - keep];
        let cutoff_id = to_compact.last().map(|m| m.id).unwrap_or(ses.compacted_before_id);
        let raw_transcript = to_compact
            .iter()
            .map(|m| {
                let who = if m.role == "user" { "User" } else { "Asisten" };
                if m.actions.trim().is_empty() {
                    format!("{who}: {}", m.content)
                } else {
                    format!("{who}: {}\n  [Tool: {}]", m.content, m.actions.replace('\n', " | "))
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut summary=ses.summary;
        let transcript = if !self.prefs.ai.is_localhost() {
            let aliases = self.net.known_device_aliases();
            summary=network::disclosure::redact_sensitive_text(&summary,&aliases).0;
            network::disclosure::redact_sensitive_text(&raw_transcript, &aliases).0
        } else {
            raw_transcript
        };
        self.ai_compact_cutoff_id = cutoff_id;
        self.ai_compact_session = self.ai_active_session;
        ui.set_ai_busy(true);
        ui.set_ai_status("Meringkas konteks percakapan…".into());
        self.ai_turn_started = Some(Instant::now());
        self.ai_compact_rx = Some(ai::spawn_compact_turn(
            self.prefs.ai.clone(),
            summary,
            transcript,
        ));
        Ok(())
    }
    fn start_ai_turn(&mut self, ui: &MainWindow, raw_prompt: &str, from_island: bool) -> Result<()> {
        self.start_ai_request(ui,raw_prompt,from_island,None)
    }

    fn start_ai_request(&mut self, ui: &MainWindow, raw_prompt: &str, from_island: bool, one_time:Option<String>) -> Result<()> {
        if self.ai_worker.is_some() || self.ai_compact_rx.is_some() {
            return Ok(());
        }
        let prompt = raw_prompt.trim();
        if prompt.is_empty() {
            return Ok(());
        }
        ui.set_ai_slash_open(false);
        if prompt == "/compact" {
            if !from_island {
                ui.set_ai_draft("".into());
            }
            return self.start_ai_compact(ui);
        }
        if prompt == "/baru" {
            if !from_island {
                ui.set_ai_draft("".into());
            }
            let sid = self.db.create_ai_session("Obrolan Baru")?;
            self.ai_active_session = sid;
            return self.sync_ai_view(ui);
        }
        if self.ai_active_session <= 0 {
            let sid = self.db.create_ai_session("Obrolan Baru")?;
            self.ai_active_session = sid;
        }
        let sid = self.ai_active_session;
        let ses = self.db.ai_session(sid)?.unwrap_or_default();
        let existing = self.db.ai_messages(sid)?;
        if existing.is_empty() {
            let title: String = prompt.chars().take(38).collect();
            self.db.rename_ai_session(sid, &title)?;
        }
        self.db.append_ai_message_ex(
            sid,
            "user",
            prompt,
            "",
            "",
            ai::estimate_tokens(prompt),
            0,
            0,
            "",
            self.ai_mode,
        )?;
        if from_island {
            if let Some(isl) = self.island_ui.upgrade() {
                isl.set_ai_quick_input("".into());
                isl.set_ai_busy(true);
            }
        } else {
            ui.set_ai_draft("".into());
        }
        self.sync_ai_view(ui)?;

        let all_msgs = self.db.ai_messages(sid)?;
        let ctx_budget = ((self.prefs.ai.effective_context_window() as f64) * 0.65) as i64;
        let is_ext = !self.prefs.ai.is_localhost();
        let known_aliases = if is_ext {
            self.net.known_device_aliases()
        } else {
            Vec::new()
        };
        let mut selected: Vec<ai::HistoryTurn> = Vec::new();
        let mut used_budget = 0i64;
        for m in all_msgs.iter().rev() {
            if m.id <= ses.compacted_before_id {
                break;
            }
            // Keep tool execution history embedded so the model never doubts prior completed actions!
            let raw_content = if m.role == "assistant" && !m.actions.trim().is_empty() {
                format!(
                    "{}\n[Riwayat tool dijalankan: {}]",
                    m.content,
                    m.actions.replace('\n', " | ")
                )
            } else {
                m.content.clone()
            };
            // K11: Redact sensitive network fields before sending to external providers!
            let content = if is_ext {
                network::disclosure::redact_sensitive_text(&raw_content, &known_aliases).0
            } else {
                raw_content
            };
            let t = ai::estimate_tokens(&content) + 8;
            if !selected.is_empty() && (used_budget + t > ctx_budget || selected.len() >= 40) {
                break;
            }
            used_budget += t;
            selected.push(ai::HistoryTurn {
                role: m.role.clone(),
                content,
            });
        }
        selected.reverse();

        let mut ctx = self.build_ai_context();
        let mut summary=ses.summary;
        if is_ext {
            ctx=network::disclosure::redact_sensitive_text(&ctx,&known_aliases).0;
            summary=network::disclosure::redact_sensitive_text(&summary,&known_aliases).0;
        }
        let sys_prompt =
            ai::build_system_instruction(&self.prefs.ai, self.ai_mode, &ctx, &summary);
        self.ai_actions.clear();
        self.ai_trace.clear();
        self.ai_turn_started = Some(Instant::now());
        self.ai_turn_session = sid;
        self.ai_turn_mode = self.ai_mode;
        self.ai_pending_confirm = None;
        self.ai_from_island = from_island;
        ui.set_ai_has_confirm(false);
        ui.set_ai_confirm_text("".into());
        ui.set_ai_busy(true);
        ui.set_ai_busy_elapsed("0.0s".into());
        ui.set_ai_status(
            format!("Menghubungi {} ({})…", self.prefs.ai.model, ai::mode_label(self.ai_mode)).into(),
        );

        self.ai_archive = None;
        self.ai_turn_external = is_ext;
        self.ai_worker = Some(ai::spawn_chat_turn(
            self.prefs.ai.clone(),
            self.ai_mode,
            sys_prompt,
            selected,
            one_time,
        ));
        Ok(())
    }
    fn poll_ai(&mut self, ui: &MainWindow) -> Result<()> {
        if let Some(started) = self.ai_turn_started
            && (self.ai_worker.is_some() || self.ai_compact_rx.is_some())
        {
            ui.set_ai_busy_elapsed(format!("{:.1}s", started.elapsed().as_secs_f32()).into());
        }
        if let Some(ref rx) = self.ai_compact_rx {
            match rx.try_recv() {
                Ok(ai::AiEvent::CompactDone {
                    summary,
                    exact,
                    tokens_in,
                    tokens_out,
                }) => {
                    let sid = if self.ai_compact_session > 0 {
                        self.ai_compact_session
                    } else {
                        self.ai_active_session
                    };
                    let cutoff = self.ai_compact_cutoff_id;
                    self.ai_compact_rx = None;
                    self.ai_compact_session = 0;
                    self.ai_turn_started = None;
                    ui.set_ai_busy(false);
                    ui.set_ai_busy_elapsed("".into());
                    ui.set_ai_status("".into());
                    if sid > 0 {
                        self.db.set_ai_session_compaction(sid, &summary, cutoff)?;
                        self.db
                            .update_ai_session_usage(sid, tokens_in, tokens_out, 0, 0, exact, 0)?;
                    }
                    self.sync_ai_view(ui)?;
                    self.info(ui, "Konteks diringkas ke memori sesi.", false);
                }
                Ok(_) | Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.ai_compact_rx = None;
                    self.ai_turn_started = None;
                    ui.set_ai_busy(false);
                    ui.set_ai_busy_elapsed("".into());
                    ui.set_ai_status("".into());
                }
            }
        }
        if let Some(ref rx) = self.ai_test_rx {
            match rx.try_recv() {
                Ok(ai::AiEvent::TestOk(msg)) => {
                    ui.set_ai_cfg_busy(false);
                    ui.set_ai_cfg_error(false);
                    ui.set_ai_cfg_status(msg.into());
                    self.ai_test_rx = None;
                }
                Ok(ai::AiEvent::Error(err)) => {
                    ui.set_ai_cfg_busy(false);
                    ui.set_ai_cfg_error(true);
                    ui.set_ai_cfg_status(err.into());
                    self.ai_test_rx = None;
                }
                Ok(_) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    ui.set_ai_cfg_busy(false);
                    self.ai_test_rx = None;
                }
            }
        }
        if self.ai_pending_confirm.is_some() {
            return Ok(());
        }
        if let Some(pending) = self.ai_archive.take() {
            let result = match pending.receiver.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty)
                    if pending.started.elapsed() < Duration::from_secs(5) =>
                {
                    self.ai_archive = Some(pending);
                    return Ok(());
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    Err("Layanan Jaringan terlalu lama menjawab permintaan arsip.".into())
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err("Pembacaan arsip Jaringan terhenti. Coba lagi.".into())
                }
            };
            if self.ai_worker.is_some() {
                let output = if pending.access_generation != self.net.access_gen || !self.prefs.ai.allow_network {
                    (serde_json::json!({ "blocked": true, "error": "Izin Jaringan berubah saat membaca arsip." }).to_string(), None)
                } else {
                    match result {
                        Ok(replies) => self.execute_ai_tool(ui, &pending.name, &pending.args, Some(&replies)),
                        Err(error) => (serde_json::json!({ "error": error }).to_string(), None),
                    }
                };
                self.reply_ai_tool(&pending.name, &pending.args, pending.started, output);
            }
        }
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(ref handle) = self.ai_worker {
            loop {
                match handle.rx.try_recv() {
                    Ok(ev) => events.push(ev),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for ev in events {
            match ev {
                ai::AiEvent::Status(s) => ui.set_ai_status(s.into()),
                ai::AiEvent::ToolRequest {
                    call_id,
                    name,
                    args,
                } => {
                    if self.ai_mode == ai::MODE_AGENT
                        && self.prefs.ai.confirm_destructive
                        && let Some(warn) = ai::is_destructive_tool(&name, &args)
                    {
                        let _ = call_id;
                        self.ai_pending_confirm = Some(PendingAiConfirm {
                            name,
                            args,
                        });
                        ui.set_ai_has_confirm(true);
                        ui.set_ai_confirm_text(warn.into());
                        if self.ai_from_island {
                            ui.invoke_navigate(13);
                            let _ = ui.show();
                            ui.window().set_minimized(false);
                            native::front();
                        }
                        break;
                    }
                    let started = Instant::now();
                    if self.prefs.ai.allow_network
                        && self.net.caps.service_connected
                        && !self.net.simulated
                        && let Some(requests) = network::worker::ai_archive_requests(
                            &name, &args, chrono::Utc::now().timestamp(), self.net.guest_count(),
                        )
                    {
                        let pipe = self.net.pipe_name.clone();
                        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                        if std::thread::Builder::new()
                            .name("sorela-ai-network-reader".into())
                            .spawn(move || {
                                let _ = sender.send(network::worker::read_ai_archive(&pipe, &requests));
                            })
                            .is_ok()
                        {
                            self.ai_archive = Some(PendingAiArchive {
                                name,
                                args,
                                started,
                                access_generation: self.net.access_gen,
                                receiver,
                            });
                            continue;
                        }
                        let output = (serde_json::json!({"error": "Pembaca arsip Jaringan belum dapat dimulai."}).to_string(), None);
                        self.reply_ai_tool(&name, &args, started, output);
                    } else {
                        let output = self.execute_ai_tool(ui, &name, &args, None);
                        self.reply_ai_tool(&name, &args, started, output);
                    }
                }
                ai::AiEvent::Done {
                    reply,
                    actions,
                    usage,
                    last_prompt_tokens,
                } => {
                    let combined = if actions.is_empty() {
                        std::mem::take(&mut self.ai_actions)
                    } else {
                        actions
                    };
                    self.finish_ai_turn(ui, &reply, combined, usage, last_prompt_tokens)?;
                    return Ok(());
                }
                ai::AiEvent::Error(err) => {
                    let msg = format!("⚠ {err}");
                    let acts = std::mem::take(&mut self.ai_actions);
                    self.finish_ai_turn(ui, &msg, acts, ai::TokenUsage::default(), 0)?;
                    self.info(ui, &err, true);
                    return Ok(());
                }
                ai::AiEvent::TestOk(_) | ai::AiEvent::CompactDone { .. } => {}
            }
        }
        if disconnected && self.ai_worker.is_some() {
            let acts = std::mem::take(&mut self.ai_actions);
            self.finish_ai_turn(ui, "Selesai.", acts, ai::TokenUsage::default(), 0)?;
        }
        Ok(())
    }
    fn reply_ai_tool(
        &mut self,
        name: &str,
        args: &serde_json::Value,
        started: Instant,
        (output_json, summary_pill): (String, Option<String>),
    ) {
        let ms = started.elapsed().as_millis() as i64;
        let ok = serde_json::from_str::<serde_json::Value>(&output_json)
            .map(|v| {
                v.get("error").is_none()
                    && v.get("blocked").is_none()
                    && v.get("ok") != Some(&serde_json::json!(false))
            })
            .unwrap_or(true);
        let args_s: String = {
            let raw: String = args.to_string().chars().take(120).collect();
            if self.ai_turn_external {
                let aliases = self.net.known_device_aliases();
                network::disclosure::redact_sensitive_text(&raw, &aliases).0
            } else {
                raw
            }
        };
        let res_s: String = summary_pill
            .clone()
            .unwrap_or_else(|| output_json.chars().take(140).collect());
        self.ai_trace.push(ai::TraceStep {
            name: name.to_owned(),
            args: args_s,
            result: res_s,
            ok,
            ms,
        });
        if let Some(ref p) = summary_pill {
            self.ai_actions.push(p.clone());
        }
        if let Some(ref handle) = self.ai_worker {
            let _ = handle.tx.send(ai::AiToolReply::Result {
                output_json,
                summary_pill,
            });
        }
    }

    fn finish_ai_turn(
        &mut self,
        ui: &MainWindow,
        reply: &str,
        actions: Vec<String>,
        usage: ai::TokenUsage,
        last_prompt_tokens: i64,
    ) -> Result<()> {
        self.ai_archive = None;
        let act_text = actions.join("\n");
        let trace_vec = std::mem::take(&mut self.ai_trace);
        let trace_json = if trace_vec.is_empty() {
            String::new()
        } else {
            serde_json::to_string(&trace_vec).unwrap_or_default()
        };
        let duration_ms = self
            .ai_turn_started
            .take()
            .map(|t| t.elapsed().as_millis() as i64)
            .unwrap_or(0);
        let sid = if self.ai_turn_session > 0 {
            self.ai_turn_session
        } else {
            self.ai_active_session
        };
        let turn_mode = self.ai_turn_mode;
        self.ai_turn_session = 0;
        if sid > 0 {
            let tok_in = usage.prompt_tokens;
            let tok_out = usage.completion_tokens;
            self.db.append_ai_message_ex(
                sid,
                "assistant",
                reply,
                &act_text,
                &trace_json,
                tok_in,
                tok_out,
                duration_ms,
                &self.prefs.ai.model,
                turn_mode,
            )?;
            let last_p = if last_prompt_tokens > 0 {
                last_prompt_tokens
            } else {
                tok_in
            };
            self.db.update_ai_session_usage(
                sid,
                tok_in,
                tok_out,
                usage.cached_tokens,
                last_p,
                usage.exact,
                trace_vec.len() as i32,
            )?;
        }
        self.ai_worker = None;
        self.ai_pending_confirm = None;
        ui.set_ai_busy(false);
        ui.set_ai_busy_elapsed("".into());
        ui.set_ai_status("".into());
        ui.set_ai_has_confirm(false);
        ui.set_ai_confirm_text("".into());
        self.sync_ai_view(ui)?;
        if self.ai_from_island
            && let Some(isl) = self.island_ui.upgrade()
        {
            isl.set_ai_busy(false);
            isl.set_ai_quick_reply(reply.into());
        }
        self.ai_from_island = false;
        self.sync_island(ui, false);
        Ok(())
    }
    fn resolve_pending_ai_tool(&mut self, ui: &MainWindow, approved: bool) -> Result<()> {
        let Some(pending) = self.ai_pending_confirm.take() else {
            return Ok(());
        };
        ui.set_ai_has_confirm(false);
        ui.set_ai_confirm_text("".into());
        let t0 = Instant::now();
        let (output_json, summary_pill) = if approved {
            self.execute_ai_tool(ui, &pending.name, &pending.args, None)
        } else {
            (
                serde_json::json!({ "cancelled": true, "message": "Ditolak oleh pengguna." }).to_string(),
                Some(format!("✗ {} dibatalkan pengguna", pending.name)),
            )
        };
        let ms = t0.elapsed().as_millis() as i64;
        self.ai_trace.push(ai::TraceStep {
            name: pending.name.clone(),
            args: pending.args.to_string().chars().take(120).collect(),
            result: summary_pill.clone().unwrap_or_default(),
            ok: approved && !output_json.contains("\"error\""),
            ms,
        });
        if let Some(ref p) = summary_pill {
            self.ai_actions.push(p.clone());
        }
        if let Some(ref handle) = self.ai_worker {
            let _ = handle.tx.send(ai::AiToolReply::Result {
                output_json,
                summary_pill,
            });
        }
        Ok(())
    }
    fn regenerate_last_ai(&mut self, ui: &MainWindow) -> Result<()> {
        if self.ai_worker.is_some() || self.ai_compact_rx.is_some() {
            return Ok(());
        }
        let sid = self.ai_active_session;
        let msgs = self.db.ai_messages(sid)?;
        if let Some(last) = msgs.last()
            && last.role == "assistant"
            && let Some(prev) = msgs.iter().rev().nth(1)
            && prev.role == "user"
        {
            let prompt = prev.content.clone();
            self.db.delete_ai_message(last.id)?;
            self.db.delete_ai_message(prev.id)?;
            return self.start_ai_turn(ui, &prompt, false);
        }
        Ok(())
    }
    fn execute_ai_tool(
        &mut self,
        ui: &MainWindow,
        name: &str,
        args: &serde_json::Value,
        archive: Option<&[network::core::IpcResponse]>,
    ) -> (String, Option<String>) {
        use network::core::IpcResponse;
        use serde_json::json;
        let first = archive.and_then(|replies| replies.first());
        if self.ai_mode != ai::MODE_AGENT && !ai::is_read_only_tool(name, args) {
            return (
                json!({
                    "blocked": true,
                    "mode": ai::mode_label(self.ai_mode),
                    "message": format!("Mode {} hanya mengizinkan baca. Minta pengguna beralih ke mode Agent untuk mengubah data.", ai::mode_label(self.ai_mode))
                })
                .to_string(),
                Some(format!("✗ {name} dibatasi mode {}", ai::mode_label(self.ai_mode))),
            );
        }
        match name {
            "get_overview" => {
                let sys = self.sysmon.snapshot();
                let pins = windows::status().pinned;
                let secs = self.focus.elapsed_secs(Instant::now());
                let res = json!({
                    "day": self.day,
                    "focus_seconds": secs,
                    "focus_running": self.focus.running(),
                    "focus_target_minutes": self.prefs.focus_target_minutes,
                    "ambient_mode": self.prefs.ambient_mode,
                    "ambient_volume": self.prefs.ambient_volume,
                    "theme_mode": self.prefs.theme_mode,
                    "audio_enabled": self.prefs.audio.enabled,
                    "pinned_windows": pins,
                    "sysmon": {
                        "cpu_pct": sys.cpu_pct,
                        "ram_pct": sys.ram_pct,
                        "disk_pct": sys.disk_pct,
                        "gpu_pct": sys.gpu_pct,
                        "net": format!("{} {}", sys.net_label, sys.net_speed),
                    }
                });
                (res.to_string(), Some("✓ Cek ringkasan Sorela".into()))
            }
            "list_agenda" => {
                let filter = args.get("filter").and_then(|v| v.as_str()).unwrap_or("all");
                let q = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_lowercase();
                let allow_notes = self.prefs.ai.allow_notes;
                if !allow_notes {
                    return (
                        json!({ "blocked": true, "error": "Izin akses Catatan & Agenda sedang dimatikan di Pengaturan AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Agenda".into()),
                    );
                }
                match self.db.agenda_entries() {
                    Ok(list) => {
                        let matched: Vec<_> = list
                            .into_iter()
                            .filter(|e| !e.vaulted)
                            .filter(|e| match filter {
                                "task" => e.kind == TASK,
                                "note" => e.kind == NOTE,
                                "reminder" => e.kind == ALARM || e.remind,
                                "pending" => !e.done,
                                "done" => e.done,
                                _ => true,
                            })
                            .filter(|e| {
                                q.is_empty()
                                    || e.title.to_lowercase().contains(&q)
                                    || e.tag.to_lowercase().contains(&q)
                                    || e.body.to_lowercase().contains(&q)
                            })
                            .collect();
                        let total = matched.len();
                        let truncated = total > 40;
                        let items: Vec<_> = matched
                            .into_iter()
                            .take(40)
                            .map(|e| {
                                json!({
                                    "id": e.id,
                                    "kind": match e.kind { NOTE => "note", ALARM => "reminder", _ => "task" },
                                    "title": e.title,
                                    "body": e.body,
                                    "done": e.done,
                                    "star": e.star,
                                    "due": if e.due > 0 { store::local_time(e.due, "%Y-%m-%d %H:%M") } else { String::new() },
                                    "remind": e.remind || e.kind == ALARM,
                                    "tag": e.tag,
                                    "repeat": store::repeat_label(e.repeat),
                                })
                            })
                            .collect();
                        (
                            json!({ "count": items.len(), "total": total, "truncated": truncated, "items": items }).to_string(),
                            Some("✓ Baca daftar Agenda".into()),
                        )
                    }
                    Err(e) => (json!({ "error": e.to_string() }).to_string(), None),
                }
            }
            "save_agenda" => {
                if !self.prefs.ai.allow_notes {
                    return (
                        json!({ "blocked": true, "error": "Izin akses Catatan & Agenda sedang dimatikan di Pengaturan AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Agenda".into()),
                    );
                }
                let id = args.get("id").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                if id > 0 && self.db.entry(id).ok().flatten().is_some_and(|e| e.vaulted) {
                    return (
                        json!({ "blocked": true, "error": "Catatan di dalam Vault terkunci dan tidak dapat diubah oleh Asisten AI." }).to_string(),
                        Some("✗ Diblokir: item berada di Vault".into()),
                    );
                }
                let kind_s = args.get("kind").and_then(|v| v.as_str()).unwrap_or("task");
                let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
                let body = args.get("body").and_then(|v| v.as_str()).unwrap_or("");
                let star = args.get("star").and_then(|v| v.as_bool()).unwrap_or(false);
                let due_raw = args.get("due").and_then(|v| v.as_str()).unwrap_or("").trim();
                let remind = args
                    .get("remind")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(kind_s == "reminder");
                let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or("");
                let repeat = args.get("repeat").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let due = if due_raw.is_empty() {
                    0
                } else if let Ok(ts) = store::parse_due(due_raw) {
                    ts
                } else if let Ok(ts) = store::parse_date_optional(due_raw) {
                    ts
                } else {
                    return (
                        json!({ "error": "Format due harus YYYY-MM-DD HH:MM atau YYYY-MM-DD" }).to_string(),
                        None,
                    );
                };
                let is_task = kind_s != "note";
                match self.db.save_agenda(id, is_task, title, body, star, due, remind, tag, repeat) {
                    Ok(saved_id) => {
                        let _ = self.refresh(ui);
                        let lbl = if id > 0 { "Ubah" } else { "Buat" };
                        (
                            json!({ "ok": true, "id": saved_id, "title": title }).to_string(),
                            Some(format!("✓ {lbl} {kind_s} #{saved_id}: {title}")),
                        )
                    }
                    Err(e) => (
                        json!({ "ok": false, "error": e.to_string() }).to_string(),
                        Some(format!("✗ Gagal simpan {kind_s}: {e}")),
                    ),
                }
            }
            "toggle_task" => {
                if !self.prefs.ai.allow_notes {
                    return (
                        json!({ "blocked": true, "error": "Izin akses Catatan & Agenda sedang dimatikan di Pengaturan AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Agenda".into()),
                    );
                }
                let id = args.get("id").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                if self.db.entry(id).ok().flatten().is_some_and(|e| e.vaulted) {
                    return (
                        json!({ "blocked": true, "error": "Item di dalam Vault tidak dapat diakses Asisten AI." }).to_string(),
                        Some("✗ Diblokir: item berada di Vault".into()),
                    );
                }
                let day = self.day.clone();
                match self.db.toggle(id, &day) {
                    Ok(()) => {
                        let _ = self.refresh(ui);
                        (json!({ "ok": true, "id": id }).to_string(), Some(format!("✓ Ubah status tugas #{id}")))
                    }
                    Err(e) => (json!({ "error": e.to_string() }).to_string(), None),
                }
            }
            "delete_agenda" => {
                if !self.prefs.ai.allow_notes {
                    return (
                        json!({ "blocked": true, "error": "Izin akses Catatan & Agenda sedang dimatikan di Pengaturan AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Agenda".into()),
                    );
                }
                let id = args.get("id").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                if self.db.entry(id).ok().flatten().is_some_and(|e| e.vaulted) {
                    return (
                        json!({ "blocked": true, "error": "Item di dalam Vault tidak dapat dihapus Asisten AI." }).to_string(),
                        Some("✗ Diblokir: item berada di Vault".into()),
                    );
                }
                match self.db.remove(id) {
                    Ok(Some(old)) => {
                        let _ = self.refresh(ui);
                        (
                            json!({ "ok": true, "deleted_title": old.title }).to_string(),
                            Some(format!("✓ Hapus agenda: {}", old.title)),
                        )
                    }
                    Ok(None) => (json!({ "error": "Item tidak ditemukan." }).to_string(), None),
                    Err(e) => (json!({ "error": e.to_string() }).to_string(), None),
                }
            }
            "control_focus" => {
                let mut notes = Vec::new();
                let now = Instant::now();
                if let Some(act) = args.get("action").and_then(|v| v.as_str()) {
                    match act {
                        "start" => {
                            if !self.focus.running() {
                                self.focus.toggle(now);
                            }
                            notes.push("Timer fokus dimulai");
                        }
                        "pause" => {
                            if self.focus.running() {
                                self.focus.toggle(now);
                            }
                            notes.push("Timer fokus dijeda");
                        }
                        "toggle" => {
                            self.focus.toggle(now);
                            notes.push("Timer fokus diubah");
                        }
                        "add15" => {
                            self.focus.adjust_secs(now, 900, self.prefs.focus_target_minutes);
                            notes.push("+15 menit waktu kerja");
                        }
                        "sub15" => {
                            self.focus.adjust_secs(now, -900, self.prefs.focus_target_minutes);
                            notes.push("-15 menit waktu kerja");
                        }
                        "reset" => {
                            self.focus.reset();
                            let _ = self.db.set_focus_seconds(&self.day, 0);
                            notes.push("Timer hari ini direset");
                        }
                        _ => {}
                    }
                }
                let mut prefs = self.prefs.clone();
                let mut save_prefs = false;
                if let Some(tm) = args.get("target_minutes").and_then(|v| v.as_i64()) {
                    prefs.focus_target_minutes = (tm as i32).clamp(0, 960);
                    save_prefs = true;
                    notes.push("Target kerja diperbarui");
                }
                if let Some(amb) = args.get("ambient").and_then(|v| v.as_str()) {
                    prefs.ambient_mode = match amb {
                        "rain" => 1,
                        "brown" => 2,
                        "wind" => 3,
                        _ => 0,
                    };
                    save_prefs = true;
                    notes.push("Suara latar diubah");
                }
                if let Some(vol) = args.get("ambient_volume").and_then(|v| v.as_i64()) {
                    prefs.ambient_volume = (vol as i32).clamp(0, 100);
                    save_prefs = true;
                    notes.push("Volume latar diatur");
                }
                if let Some(th) = args.get("theme").and_then(|v| v.as_str()) {
                    prefs.theme_mode = match th {
                        "dark" => 1,
                        "auto" => 2,
                        _ => 0,
                    };
                    save_prefs = true;
                    notes.push("Tema diubah");
                }
                if save_prefs {
                    if let Err(e) = prefs.write(&self.dir) {
                        return (json!({ "ok": false, "error": e.to_string() }).to_string(), None);
                    }
                    self.prefs = prefs;
                }
                self.sync_awake();
                self.sync_ambient();
                self.sync_suasana(ui);
                self.render_clock(ui);
                self.sync_island(ui, false);
                let ok = !notes.is_empty();
                let pill = if ok {
                    Some(format!("✓ {}", notes.join(", ")))
                } else {
                    Some("✗ Tidak ada perintah fokus valid".into())
                };
                (
                    json!({
                        "ok": ok,
                        "error": if ok { serde_json::Value::Null } else { json!("Tidak ada parameter fokus valid yang diberikan.") },
                        "focus_running": self.focus.running(),
                        "elapsed_secs": self.focus.elapsed_secs(now),
                        "ambient_mode": self.prefs.ambient_mode,
                        "theme_mode": self.prefs.theme_mode
                    })
                    .to_string(),
                    pill,
                )
            }
            "get_audio_state" => {
                self.audio_devices = audio::enumerate_outputs();
                let devices: Vec<_> = self
                    .audio_devices
                    .iter()
                    .map(|d| {
                        let cfg = self.prefs.audio.outputs.iter().find(|o| o.id == d.id);
                        json!({
                            "id": d.id,
                            "name": d.name,
                            "is_default": d.is_default,
                            "enabled": cfg.is_some_and(|c| c.enabled),
                            "volume": cfg.map_or(100, |c| c.volume),
                            "muted": cfg.is_some_and(|c| c.muted),
                            "delay_ms": cfg.map_or(0, |c| c.delay_ms),
                        })
                    })
                    .collect();
                let presets: Vec<_> = self
                    .prefs
                    .audio
                    .presets
                    .iter()
                    .map(|p| p.name.clone())
                    .collect();
                let sessions: Vec<_> = audio::list_app_sessions()
                    .into_iter()
                    .map(|s| json!({ "pid": s.pid, "name": s.name, "volume": s.volume, "muted": s.muted }))
                    .collect();
                (
                    json!({
                        "enabled": self.prefs.audio.enabled,
                        "source_id": self.prefs.audio.source_id,
                        "devices": devices,
                        "presets": presets,
                        "app_sessions": sessions,
                    })
                    .to_string(),
                    Some("✓ Baca perangkat & volume audio".into()),
                )
            }
            "control_audio" => {
                if self.audio_devices.is_empty() {
                    self.audio_devices = audio::enumerate_outputs();
                }
                let mut next = self.prefs.audio.clone();
                let mut summary = Vec::new();
                let mut not_found = Vec::new();
                if let Some(en) = args.get("enabled").and_then(|v| v.as_bool()) {
                    next.enabled = en;
                    summary.push(if en { "Router Audio nyala".into() } else { "Router Audio mati".into() });
                }
                if let Some(pn) = args.get("preset_name").and_then(|v| v.as_str()) {
                    let ql = pn.to_lowercase();
                    if let Some(preset) = next.presets.iter().find(|p| p.name.to_lowercase().contains(&ql)).cloned() {
                        for o in &mut next.outputs {
                            o.enabled = false;
                        }
                        for saved in preset.outputs {
                            let row = App::audio_ensure_output(&mut next, &self.audio_devices, &saved.id);
                            row.enabled = true;
                            row.volume = saved.volume;
                            row.muted = saved.muted;
                            row.delay_ms = saved.delay_ms;
                        }
                        next.enabled = true;
                        summary.push(format!("Preset '{}'", preset.name));
                    } else {
                        not_found.push(format!("Preset '{pn}' tidak ditemukan"));
                    }
                }
                if let Some(oq) = args.get("output_query").and_then(|v| v.as_str()) {
                    let ql = oq.to_lowercase();
                    let found_id = self
                        .audio_devices
                        .iter()
                        .find(|d| d.id == oq || d.name.to_lowercase().contains(&ql))
                        .map(|d| (d.id.clone(), d.name.clone()));
                    if let Some((oid, oname)) = found_id {
                        let row = App::audio_ensure_output(&mut next, &self.audio_devices, &oid);
                        if let Some(en) = args.get("output_enabled").and_then(|v| v.as_bool()) {
                            row.enabled = en;
                        }
                        if let Some(vol) = args.get("output_volume").and_then(|v| v.as_i64()) {
                            row.volume = (vol as i32).clamp(0, 100);
                            self.audio.set_volume(&oid, row.volume);
                        }
                        if let Some(mu) = args.get("output_muted").and_then(|v| v.as_bool()) {
                            row.muted = mu;
                        }
                        if let Some(dl) = args.get("output_delay_ms").and_then(|v| v.as_i64()) {
                            row.delay_ms = (dl as i32).clamp(0, 300);
                            self.audio.set_delay(&oid, row.delay_ms);
                        }
                        summary.push(format!("Speaker '{oname}' diatur"));
                    } else {
                        not_found.push(format!("Speaker '{oq}' tidak ditemukan"));
                    }
                }
                if let Some(ma) = args.get("mute_all").and_then(|v| v.as_bool()) {
                    for o in &mut next.outputs {
                        if o.enabled && o.id != next.source_id {
                            o.muted = ma;
                        }
                    }
                    summary.push(if ma { "Semua output bisu".into() } else { "Suara output dibuka".into() });
                }
                if !summary.is_empty()
                    && let Err(e) = self.save_audio(ui, next)
                {
                    return (json!({ "ok": false, "error": e.to_string() }).to_string(), None);
                }

                if let Some(aq) = args.get("app_query").and_then(|v| v.as_str()) {
                    let ql = aq.to_lowercase();
                    let sessions = audio::list_app_sessions();
                    let matched: Vec<_> = sessions
                        .into_iter()
                        .filter(|s| s.pid.to_string() == aq || s.name.to_lowercase().contains(&ql))
                        .collect();
                    for s in &matched {
                        if let Some(v) = args.get("app_volume").and_then(|x| x.as_i64()) {
                            audio::set_app_session_volume(s.pid, (v as i32).clamp(0, 100));
                        }
                        if let Some(m) = args.get("app_muted").and_then(|x| x.as_bool()) {
                            audio::set_app_session_mute(s.pid, m);
                        }
                    }
                    if !matched.is_empty() {
                        summary.push(format!("Volume app '{}'", matched[0].name));
                    } else {
                        not_found.push(format!("Aplikasi '{aq}' tidak sedang memutar suara"));
                    }
                    self.sync_audio_sessions(ui);
                }
                let ok = not_found.is_empty() && !summary.is_empty();
                let pill = if !summary.is_empty() && not_found.is_empty() {
                    Some(format!("✓ {}", summary.join(" · ")))
                } else if !not_found.is_empty() {
                    Some(format!("✗ {}", not_found.join(" · ")))
                } else {
                    None
                };
                (
                    json!({ "ok": ok, "summary": summary, "not_found": not_found }).to_string(),
                    pill,
                )
            }
            "list_workspaces_and_windows" => {
                let ws = self.db.workspaces().unwrap_or_default();
                let pins = windows::pinned_list();
                let ws_json: Vec<_> = ws.into_iter().map(|w| json!({ "id": w.id, "name": w.name })).collect();
                let pin_json: Vec<_> = pins
                    .into_iter()
                    .map(|p| json!({ "hwnd": p.hwnd, "title": p.title }))
                    .collect();
                (
                    json!({
                        "workspaces": ws_json,
                        "pinned_windows": pin_json,
                        "window_options": {
                            "pin_shortcut": self.prefs.windows.pin,
                            "zones": self.prefs.windows.zones,
                            "layout": self.prefs.windows.layout,
                            "gap": self.prefs.windows.gap,
                            "split": self.prefs.windows.split
                        }
                    })
                    .to_string(),
                    Some("✓ Baca Ruang Kerja & jendela".into()),
                )
            }
            "control_workspace_and_windows" => {
                let mut notes = Vec::new();
                let mut not_found = Vec::new();
                if let Some(wname) = args.get("launch_workspace").and_then(|v| v.as_str()) {
                    let ql = wname.to_lowercase();
                    if let Ok(list) = self.db.workspaces()
                        && let Some(ws) = list.into_iter().find(|w| w.name.to_lowercase().contains(&ql))
                    {
                        let _ = self.launch_workspace_id(ui, ws.id, &ws.name);
                        notes.push(format!("Buka Ruang Kerja '{}'", ws.name));
                    } else {
                        not_found.push(format!("Ruang Kerja '{wname}' tidak ditemukan"));
                    }
                }
                let mut prefs = self.prefs.clone();
                let mut opt_changed = false;
                if let Some(p) = args.get("pin_shortcut").and_then(|v| v.as_bool()) {
                    prefs.windows.pin = p;
                    opt_changed = true;
                }
                if let Some(z) = args.get("zones_enabled").and_then(|v| v.as_bool()) {
                    prefs.windows.zones = z;
                    opt_changed = true;
                }
                if let Some(l) = args.get("layout").and_then(|v| v.as_i64()) {
                    prefs.windows.layout = l as i32;
                    opt_changed = true;
                }
                if let Some(g) = args.get("gap").and_then(|v| v.as_i64()) {
                    prefs.windows.gap = g as i32;
                    opt_changed = true;
                }
                if opt_changed {
                    prefs.windows.normalize();
                    windows::configure(prefs.windows);
                    if let Err(e) = prefs.write(&self.dir) {
                        return (json!({ "ok": false, "error": e.to_string() }).to_string(), None);
                    }
                    self.prefs = prefs;
                    notes.push("Opsi jendela diterapkan".into());
                }
                if args.get("unpin_all").and_then(|v| v.as_bool()) == Some(true) {
                    windows::clear();
                    self.island_pinned_count = 0;
                    notes.push("Semua sematan dilepas".into());
                } else if let Some(ut) = args.get("unpin_title").and_then(|v| v.as_str()) {
                    let ql = ut.to_lowercase();
                    let mut hit = false;
                    for p in windows::pinned_list() {
                        if p.title.to_lowercase().contains(&ql) {
                            windows::unpin_one(&p.hwnd);
                            notes.push(format!("Lepas pin '{}'", p.title));
                            hit = true;
                        }
                    }
                    if !hit {
                        not_found.push(format!("Jendela tersemat '{ut}' tidak ditemukan"));
                    }
                    self.island_pinned_count = windows::status().pinned.max(0) as usize;
                }
                self.sync_windows(ui);
                let ok = not_found.is_empty() && !notes.is_empty();
                let pill = if !not_found.is_empty() {
                    Some(format!("✗ {}", not_found.join(" · ")))
                } else if !notes.is_empty() {
                    Some(format!("✓ {}", notes.join(" · ")))
                } else {
                    None
                };
                (
                    json!({ "ok": ok, "notes": notes, "not_found": not_found }).to_string(),
                    pill,
                )
            }
            "control_disk" => {
                let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("summary");
                match act {
                    "clear_ram" => {
                        self.clear_disk_memory(ui);
                        (json!({ "ok": true, "ram_mb": disk::process_ram_mb() }).to_string(), Some("✓ Bersihkan RAM Sorela".into()))
                    }
                    "scan" => {
                        if self.disk_drives.is_empty() {
                            self.refresh_disk_drives(ui);
                        }
                        let target = args
                            .get("path")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .or_else(|| self.selected_disk_target(ui));
                        if let Some(p) = target {
                            self.disk_models.borrow_mut().scan = None;
                            self.sync_disk_views(ui);
                            let _ = disk::trim_working_set();
                            self.disk_scanner.start(p.clone());
                            ui.set_disk_scanning(true);
                            (
                                json!({ "ok": true, "scanning": p }).to_string(),
                                Some(format!("✓ Pindai disk: {p}")),
                            )
                        } else {
                            (json!({ "error": "Drive atau folder tidak ditemukan." }).to_string(), None)
                        }
                    }
                    _ => {
                        if self.disk_drives.is_empty() {
                            self.refresh_disk_drives(ui);
                        }
                        let drives: Vec<_> = self
                            .disk_drives
                            .iter()
                            .map(|d| json!({ "path": d.path, "label": d.label, "free": disk::format_bytes(d.free_bytes), "total": disk::format_bytes(d.total_bytes) }))
                            .collect();
                        let scan_summary = self.disk_models.borrow().scan.as_ref().map(|s| {
                            let top_files: Vec<_> = s
                                .all_files
                                .iter()
                                .filter(|&&i_u32| !network::disclosure::is_network_archive_path(&s.node_path(i_u32 as usize)))
                                .take(8)
                                .map(|&i_u32| {
                                    let i = i_u32 as usize;
                                    json!({
                                        "path": s.node_path(i),
                                        "size": disk::format_bytes(s.nodes[i].size)
                                    })
                                })
                                .collect();
                            let exts: Vec<_> = s
                                .exts
                                .iter()
                                .take(8)
                                .map(|e| json!({ "ext": e.ext, "size": disk::format_bytes(e.size), "files": e.count }))
                                .collect();
                            json!({
                                "root": s.root_path,
                                "total_bytes": disk::format_bytes(s.root_size),
                                "files": s.total_files,
                                "top_files": top_files,
                                "top_extensions": exts,
                            })
                        });
                        (
                            json!({ "drives": drives, "last_scan": scan_summary, "ram_mb": disk::process_ram_mb() }).to_string(),
                            Some("✓ Baca info Ruang Disk".into()),
                        )
                    }
                }
            }
            "get_keylogs" => {
                if !self.prefs.ai.allow_keylogs {
                    return (
                        json!({ "error": "Akses riwayat Ketikan sedang dimatikan di Kontrol & Privasi AI." }).to_string(),
                        None,
                    );
                }
                let _ = self.flush_keylogs(ui);
                let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("sessions");
                let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("today");
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let lim = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(15).clamp(1, 50) as usize;
                let day_filter = if scope == "all" { None } else { Some(self.day.as_str()) };
                let stats = self.db.keylog_stats(&self.day).unwrap_or_default();
                let net_q = self.net.last_search_query.trim().to_ascii_lowercase();
                let rows: Vec<_> = self
                    .db
                    .query_keylogs(day_filter, q, 600)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|r| {
                        let txt = format!("{} {} {}", r.title, r.label, r.ch).to_ascii_lowercase();
                        !network::disclosure::is_network_archive_path(&txt)
                            && (net_q.len() < 3 || !txt.contains(&net_q))
                    })
                    .collect();
                let apps = store::build_keylog_apps(&rows);
                let payload = match mode {
                    "stats" => json!({ "stats": { "today": stats.today_count, "total": stats.total_count, "apps": stats.app_count }, "top_apps": apps.iter().take(6).map(|a| json!({"app": a.name, "count": a.count})).collect::<Vec<_>>() }),
                    "raw" => json!({ "rows": rows.iter().take(lim).map(|r| json!({"time": store::local_time(r.ts_ms / 1000, "%H:%M:%S"), "app": store::format_app_display(&r.app), "title": r.title, "key": r.label})).collect::<Vec<_>>() }),
                    _ => {
                        let ses = store::build_keylog_sessions(&rows, 180_000);
                        json!({ "stats": { "today": stats.today_count, "total": stats.total_count }, "sessions": ses.into_iter().take(lim).map(|s| json!({"app": s.app, "title": s.title, "time": s.time_label, "text": s.text})).collect::<Vec<_>>() })
                    }
                };
                (payload.to_string(), Some("✓ Baca data Ketikan".into()))
            }
            "control_keylogger" => {
                let act = args.get("action").and_then(|v| v.as_str()).unwrap_or("enable");
                if act != "pause" && !self.prefs.ai.allow_keylogs {
                    return (
                        json!({ "blocked": true, "error": "Izin akses Ketikan sedang dimatikan di Pengaturan AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Ketikan".into()),
                    );
                }
                match act {
                    "pause" => {
                        self.keylogger.set_enabled(false);
                        let mut p = self.prefs.clone();
                        p.keylogger_enabled = false;
                        if let Err(e) = p.write(&self.dir) {
                            return (json!({ "ok": false, "error": e.to_string() }).to_string(), None);
                        }
                        self.prefs = p;
                        ui.set_keylog_enabled(false);
                        let _ = self.sync_keylog_view(ui);
                        (json!({ "ok": true, "enabled": false }).to_string(), Some("✓ Pencatatan ketikan dijeda".into()))
                    }
                    "clear_today" | "clear_all" => {
                        let df = if act == "clear_today" { Some(self.day.clone()) } else { None };
                        let n = self.db.clear_keylogs(df.as_deref()).unwrap_or(0);
                        if df.is_none() {
                            self.keylogger.clear_entries();
                        } else {
                            self.keylogger.clear_ram_display();
                        }
                        let _ = self.sync_keylog_view(ui);
                        (json!({ "ok": true, "deleted": n }).to_string(), Some(format!("✓ Hapus {n} log ketikan")))
                    }
                    _ => {
                        self.keylogger.set_enabled(true);
                        let mut p = self.prefs.clone();
                        p.keylogger_enabled = true;
                        if let Err(e) = p.write(&self.dir) {
                            return (json!({ "ok": false, "error": e.to_string() }).to_string(), None);
                        }
                        self.prefs = p;
                        ui.set_keylog_enabled(true);
                        let _ = self.sync_keylog_view(ui);
                        (json!({ "ok": true, "enabled": true }).to_string(), Some("✓ Pencatatan ketikan diaktifkan".into()))
                    }
                }
            }
            "navigate_and_settings" => {
                let mut notes = Vec::new();
                if let Some(pg) = args.get("open_page").and_then(|v| v.as_str()) {
                    let target = match pg {
                        "ringkasan" => Some(0),
                        "agenda" => Some(1),
                        "ruang_kerja" => Some(5),
                        "jendela" => Some(9),
                        "audio" => Some(10),
                        "disk" => Some(11),
                        "ketikan" => Some(12),
                        "jaringan" => Some(16),
                        "pengaturan" => Some(8),
                        "ai" => Some(13),
                        _ => None,
                    };
                    if let Some(n) = target {
                        ui.invoke_navigate(n);
                        notes.push(format!("Buka halaman {pg}"));
                    }
                }
                let mut prefs = self.prefs.clone();
                let mut save = false;
                if let Some(ie) = args.get("island_enabled").and_then(|v| v.as_bool()) {
                    prefs.island_enabled = ie;
                    save = true;
                    notes.push("Sorela Island diubah".into());
                }
                if args.get("island_mode").is_some() {
                    prefs.island_bar_mode = 1;
                    save = true;
                    notes.push("Bilah Island: lengkap (mode tipis dihapus)".into());
                }
                if let Some(tr) = args.get("tray").and_then(|v| v.as_bool()) {
                    prefs.tray = tr;
                    save = true;
                    notes.push("Pengaturan tray diubah".into());
                }
                if save {
                    let _ = prefs.write(&self.dir);
                    self.prefs = prefs;
                    self.sync_suasana(ui);
                    self.sync_island(ui, true);
                }
                let pill = if notes.is_empty() {
                    None
                } else {
                    Some(format!("✓ {}", notes.join(" · ")))
                };
                (json!({ "ok": true, "notes": notes }).to_string(), pill)
            }
            "network_overview" => {
                if !self.prefs.ai.allow_network {
                    return (
                        json!({ "blocked": true, "error": "Akses Jaringan sedang dimatikan di Privasi AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Jaringan".into()),
                    );
                }
                let st = match first {
                    Some(IpcResponse::Status { storage, .. }) => storage.clone(),
                    _ => self.net.storage_state(),
                };
                let active: Vec<_> = match first {
                    Some(IpcResponse::Status { sessions, .. }) => sessions.iter().collect(),
                    _ => self.net.sessions.active_sessions.values().collect(),
                };
                let active_s: Vec<_> = active.into_iter()
                    .filter(|s| !s.read_revoked)
                    .map(|s| json!({
                        "session_id": s.session_id,
                        "source": if s.source_kind == network::core::SourceKind::Laptop { "Laptop".into() } else { self.net.aliases.alias_for(&s.display_label, false) },
                        "state": s.state.label_id(),
                        "quality": s.quality,
                        "pkts_captured": s.pkts_captured,
                        "pkts_truncated": s.pkts_truncated
                    }))
                    .collect();
                (
                    json!({
                        "service_connected": self.net.caps.service_connected,
                        "recording_count": self.net.recording_count(),
                        "packet_monitor_state": self.net.capture_health.state,
                        "service_laptop_session": self.net.service_session_active,
                        "hotspot_state": self.net.hotspot.state.map(|s| s.label_id()).unwrap_or("Belum terverifikasi"),
                        "hotspot_clients_count": self.net.hotspot.client_count,
                        "hotspot_aggregate": self.net.hotspot_meter.totals.map(|(incoming,outgoing)| json!({
                            "bytes_from_devices":incoming,"bytes_to_devices":outgoing,
                            "observed_seconds":chrono::Utc::now().timestamp().saturating_sub(self.net.hotspot_meter.since).max(0),
                            "scope":"Semua perangkat pada adaptor hotspot. Tidak dapat dikaitkan dengan satu HP atau dijumlahkan lagi dengan trafik laptop."
                        })),
                        "guest_count_unmeasured": self.net.guest_count(),
                        "active_sessions": active_s,
                        "storage_used": network::core::format_bytes_dec(st.used_bytes),
                        "storage_quota": network::core::format_bytes_dec(st.quota_bytes),
                        "overwritten_segments": st.overwritten_count,
                        "expired_segments": st.expired_count,
                        "limitations": self.net.caps.limitations,
                    }).to_string(),
                    Some("✓ Baca status Jaringan (tersamarkan)".into()),
                )
            }
            "network_usage" => {
                if !self.prefs.ai.allow_network {
                    return (
                        json!({ "blocked": true, "error": "Akses Jaringan sedang dimatikan di Privasi AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Jaringan".into()),
                    );
                }
                let mins = args.get("minutes").and_then(|v| v.as_i64()).unwrap_or(1440).clamp(1, 43_200);
                let now = chrono::Utc::now().timestamp();
                let u = match first {
                    Some(IpcResponse::Usage { summary, .. }) => summary.clone(),
                    _ => self.net.usage_summary(now - mins * 60, now + 60),
                };
                let items: Vec<_> = u.items.into_iter().map(|it| {
                    let alias = if it.source_kind == "laptop" { "Laptop".into() } else { self.net.aliases.alias_for(&it.label, false) };
                    json!({
                        "session_id": it.session_id,
                        "alias": alias,
                        "rx_bytes": it.rx_bytes,
                        "tx_bytes": it.tx_bytes,
                        "share_pct_of_measured": it.share_pct.map(|p| (p * 10.0).round() / 10.0),
                    })
                }).collect();
                (
                    json!({
                        "window_minutes": mins,
                        "measured_rx_total_bytes": u.measured_rx_total,
                        "measured_rx_total_label": network::core::format_bytes_dec(u.measured_rx_total),
                        "unmeasured_guests": u.unmeasured_sources,
                        "note": u.guest_unmeasured_note,
                        "items": items
                    }).to_string(),
                    Some("✓ Hitung pemakaian Jaringan lokal".into()),
                )
            }
            "network_search" => {
                if !self.prefs.ai.allow_network {
                    return (
                        json!({ "blocked": true, "error": "Akses Jaringan sedang dimatikan di Privasi AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Jaringan".into()),
                    );
                }
                let kind = args.get("kind").and_then(|v| v.as_str()).unwrap_or("flows");
                let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                let lim = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20).clamp(1, 50) as usize;
                let res = match kind {
                    "sessions" => {
                        let sessions = match first {
                            Some(IpcResponse::History { sessions, .. }) => sessions.clone(),
                            _ => self.net.list_history(),
                        };
                        let list: Vec<_> = sessions.into_iter()
                            .filter(|s| !s.read_revoked)
                            .filter(|s| q.is_empty() || s.session_id == q
                                || s.display_label.to_lowercase().contains(&q.to_lowercase()))
                            .take(lim).map(|s| {
                            let alias = if s.source_kind == network::core::SourceKind::Laptop { "Laptop".into() } else { self.net.aliases.alias_for(&s.display_label, false) };
                            json!({ "session_id": s.session_id, "alias": alias, "state": s.state.label_id(), "packet_status": s.packet_status, "rx_bytes": s.rx_bytes, "tx_bytes": s.tx_bytes })
                        }).collect();
                        json!({ "kind": "sessions", "count": list.len(), "items": list })
                    }
                    "domains" => {
                        let rows = match first {
                            Some(IpcResponse::Domains { rows, .. }) => rows.clone(),
                            _ => self.net.list_domains(None, q),
                        };
                        let list: Vec<_> = rows.into_iter().take(lim).map(|d| {
                            let alias = if d.source_label.eq_ignore_ascii_case("laptop") { "Laptop".into() } else { self.net.aliases.alias_for(&d.source_label, false) };
                            // Redact exact domain name before sending externally; user can inspect locally via evidence link!
                            json!({
                                "session_id": d.session_id,
                                "alias": alias,
                                "evidence_kind": d.evidence_kind,
                                "confidence": d.confidence,
                                "domain": if !self.ai_turn_external { network::disclosure::wrap_untrusted_evidence("domain", &d.domain) } else { "[DOMAIN_TERSAMARKAN — minta pratinjau satu kali]".into() }
                            })
                        }).collect();
                        json!({ "kind": "domains", "count": list.len(), "items": list })
                    }
                    "packets" => {
                        let rows = match first {
                            Some(IpcResponse::Packets { rows, .. }) => rows.clone(),
                            _ => self.net.list_packets(None, q, ""),
                        };
                        let packets: Vec<_> = rows.into_iter().take(lim).map(|p| {
                            let alias = self.net.aliases.alias_for(
                                &p.source_label, p.source_label.eq_ignore_ascii_case("laptop"),
                            );
                            json!({
                                "packet_id": p.id, "session_id": p.session_id,
                                "alias": alias, "proto": p.proto, "dst_port": p.dst_port,
                                "cap_len": p.cap_len, "orig_len": p.orig_len,
                                "encrypted": p.encrypted, "truncated": p.truncated,
                            })
                        }).collect();
                        json!({ "kind": "packets", "count": packets.len(), "items": packets })
                    }
                    _ => {
                        let mut rows = match first {
                            Some(IpcResponse::Flows { rows, .. }) => rows.clone(),
                            _ => Vec::new(),
                        };
                        for local in self.net.list_flows_combined(None, q) {
                            if !rows.iter().any(|row| row.flow_id == local.flow_id) {
                                rows.push(local);
                            }
                        }
                        let list: Vec<_> = rows.into_iter().take(lim).map(|f| {
                            let alias = if f.source_kind == "laptop" { "Laptop".into() } else { self.net.aliases.alias_for(&f.source_label, false) };
                            json!({
                                "session_id": f.session_id,
                                "alias": alias,
                                "proto": f.proto,
                                "remote_port": f.remote_port,
                                "rx_bytes": f.rx_bytes,
                                "tx_bytes": f.tx_bytes,
                                "app": f.app_name,
                                "remote_ip": if !self.ai_turn_external { f.remote_ip } else { "[IP_TERSAMARKAN]".into() }
                            })
                        }).collect();
                        json!({ "kind": "flows", "count": list.len(), "items": list })
                    }
                };
                (res.to_string(), Some("✓ Cari bukti Jaringan (tersamarkan)".into()))
            }
            "network_packet" => {
                if !self.prefs.ai.allow_network {
                    return (
                        json!({ "blocked": true, "error": "Akses Jaringan sedang dimatikan di Privasi AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Jaringan".into()),
                    );
                }
                let pkt_id = args.get("packet_id").and_then(|v| v.as_i64()).unwrap_or(0);
                let detail = match first {
                    Some(IpcResponse::Packet { detail, .. }) => detail.clone(),
                    _ => self.net.packet_detail(pkt_id),
                };
                match detail {
                    Some(d) => {
                        let alias = if d.summary.source_label.eq_ignore_ascii_case("laptop") { "Laptop".into() } else { self.net.aliases.alias_for(&d.summary.source_label, false) };
                        let notes=d.protocol_notes.join(" | ");
                        let safe_notes = if !self.ai_turn_external { network::disclosure::wrap_untrusted_evidence("packet_notes",&notes) }
                            else { "Rincian protokol tersedia di panel Jaringan.".to_owned() };
                        (
                            json!({
                                "packet_id": d.summary.id,
                                "session_id": d.summary.session_id,
                                "alias": alias,
                                "proto": d.summary.proto,
                                "dst_port": d.summary.dst_port,
                                "cap_len": d.summary.cap_len,
                                "orig_len": d.summary.orig_len,
                                "truncated": d.summary.truncated,
                                "encrypted": d.summary.encrypted,
                                "status": d.status,
                                "notes": safe_notes,
                                "raw_hex": "disimpan lokal (buka Packet Analyzer untuk inspeksi HEX)",
                            }).to_string(),
                            Some("✓ Baca metadata paket lokal".into()),
                        )
                    }
                    None => (json!({ "error": "Paket tidak ditemukan, tertimpa, kedaluwarsa, atau hak baca dicabut." }).to_string(), None),
                }
            }
            "network_evidence" => {
                if !self.prefs.ai.allow_network {
                    return (
                        json!({ "blocked": true, "error": "Akses Jaringan sedang dimatikan di Privasi AI." }).to_string(),
                        Some("✗ Diblokir izin privasi Jaringan".into()),
                    );
                }
                let sid = args.get("session_id").and_then(|v| v.as_str()).unwrap_or("");
                let pid = args.get("packet_id").and_then(|v| v.as_i64()).unwrap_or(0);
                let ses_ok = sid.is_empty() || match archive {
                    Some(replies) => replies.iter().any(|reply| match reply {
                        IpcResponse::History { sessions, .. } => sessions.iter().any(|s| s.session_id == sid && !s.read_revoked),
                        _ => false,
                    }),
                    None => self.net.list_history().iter().any(|s| s.session_id == sid && !s.read_revoked),
                };
                let pkt_ok = pid <= 0 || match archive {
                    Some(replies) => replies.iter().any(|reply| match reply {
                        IpcResponse::Packet { detail: Some(d), .. } =>
                            d.raw_bytes_len > 0 && (sid.is_empty() || sid == d.summary.session_id),
                        _ => false,
                    }),
                    None => self.net.packet_detail(pid).is_some_and(|d|
                        d.raw_bytes_len > 0 && (sid.is_empty() || sid == d.summary.session_id)),
                };
                (
                    json!({ "valid": ses_ok && pkt_ok, "session_accessible": ses_ok, "packet_accessible": pkt_ok, "panel": "Alat -> Jaringan" }).to_string(),
                    Some("✓ Verifikasi rujukan bukti Jaringan".into()),
                )
            }
            _ => (json!({ "error": format!("Tool '{name}' tidak dikenal.") }).to_string(), None),
        }
    }
    fn tick(&mut self, ui: &MainWindow) -> Result<()> {
        if let Some(text) = windows::take_notice() {
            if !ui.window().is_visible() {
                self.native.notify("Sorela", &text);
            }
            if self.prefs.island_enabled && !matches!(self.island_alert_kind, 1 | 2) {
                self.set_island_alert(3, &text, None, 3);
            }
            self.island_pinned_count = windows::status().pinned.max(0) as usize;
            self.info(ui, &text, false);
            self.sync_windows(ui);
        }
        let flags = native::events();
        if flags & native::EXIT != 0 {
            slint::quit_event_loop()?;
            return Ok(());
        }
        if flags & native::OPEN_NETWORK != 0 {
            ui.invoke_navigate(16);
            ui.show()?;
            ui.window().set_minimized(false);
            native::front();
        }
        if flags & native::STOP_NET != 0 {
            self.net.stop_all_recording("tray_stop");
            self.sync_network_ui(ui);
            self.info(ui, "Perekaman jaringan dihentikan. Internet & hotspot tetap aktif.", false);
        }
        if flags & native::RESTORE != 0 {
            island::reset_appbar_cache();
            self.native.add_icon();
            self.native.set_network_indicator(self.net.sessions.active_count() as u32);
            ui.set_tray_available(self.native.tray_ok);
            if !self.native.tray_ok {
                ui.show()?;
            }
            self.sync_island(ui, true);
        }
        if flags & native::SHOW != 0 {
            ui.show()?;
            ui.window().set_minimized(false);
            native::front();
        }
        if flags & native::AI_CHAT != 0 {
            if let Some(isl) = self.island_ui.upgrade() {
                if isl.get_mode() == 2 && isl.get_ai_quick_open() {
                    isl.set_ai_quick_open(false);
                    isl.set_mode(0);
                    self.island_open_fg = 0;
                    self.island_ai_had_focus = false;
                    self.island_ai_opened_at = None;
                    self.sync_island(ui, true);
                } else if self.prefs.island_enabled {
                    self.clear_island_alert();
                    isl.set_ai_quick_open(true);
                    isl.set_mode(2);
                    self.island_leave_at = None;
                    self.island_ai_had_focus = false;
                    self.island_ai_opened_at = Some(Instant::now());
                    self.island_open_fg = island::foreground_hwnd();
                    self.sync_island(ui, true);
                    island::focus_island_window();
                }
            }
        }
        let now = Instant::now();
        if now >= self.toast_until && !ui.get_toast().is_empty() {
            self.toast_action = None;
            ui.set_toast("".into());
            ui.set_toast_action_label("".into());
        }
        if self.focus.running() {
            let target_m = self.prefs.focus_target_minutes;
            let secs = self.focus.elapsed_secs(now);
            if self.last_focus_save.elapsed() >= Duration::from_secs(15) {
                self.db.set_focus_seconds(&self.day, secs)?;
                self.last_focus_save = now;
            }
            if self.focus.target_reached(now, target_m) && !self.focus.target_notified {
                self.focus.target_notified = true;
                self.db.set_focus_seconds(&self.day, secs)?;
                self.last_focus_save = now;
                if self.prefs.focus_sound && !self.is_quiet_now() {
                    native::play_chime();
                }
                let lbl = focus::format_duration_short(target_m);
                self.set_island_alert(3, &format!("Target {lbl} tercapai"), None, 8);
                self.notice(
                    ui,
                    "Target kerja tercapai",
                    &format!("Target {lbl} hari ini tercapai. Timer tetap berjalan jika lanjut."),
                );
                self.refresh(ui)?;
            }
            self.render_clock(ui);
        }
        if ui.get_page() == 10 && ui.window().is_visible() && self.prefs.audio.enabled {
            ui.set_audio_level(self.audio.level(true));
        }
        self.poll_ai(ui)?;
        self.poll_bg_apps(ui);
        if let Some(result)=self.net.finish_export() {
            match result {
                Ok(rep)=>{
                    let msg=if rep.warning.is_empty() {
                        format!("Diekspor {} paket ke {}",rep.packet_count,rep.path)
                    } else {
                        format!("Diekspor {} paket ({})",rep.packet_count,rep.warning)
                    };
                    self.info(ui,&msg,false);
                }
                Err(e)=>self.info(ui,&e,true),
            }
        }
        let network_visible=ui.get_page()==16 && ui.window().is_visible();
        let network_active=self.net.sessions.active_count()>0;
        if self.net.drain_live() {
            if network_visible {
                if self.effective_backend_tab(ui) != 5 || ui.get_net_follow_latest() {
                    self.sync_network_ui(ui);
                } else {
                    self.sync_network_header(ui);
                }
            } else {
                self.native
                    .set_network_indicator(self.net.sessions.active_count() as u32);
            }
        }
        if let Some(panel) = self.net.take_panel()
            && network_visible
            && panel.selection.access == self.net.access_gen
            && panel.selection.tab == self.effective_backend_tab(ui)
            && (panel.selection.request_seq == self.net_req_seq || panel.selection.append)
        {
            self.render_network_panel(ui, panel);
        }
        // Never await an OS probe, service response or history query in this tick.
        if (network_visible || network_active)
            && self.last_net_poll.elapsed()>=Duration::from_secs(if network_visible && matches!(ui.get_net_tab(),0|1){1}else{2}) {
            self.request_network_sample();
        }
        if ui.get_page() == 11 {
            self.sync_disk_ram(ui);
            let (wc, wn) = self.disk_watcher.snapshot();
            ui.set_disk_watch_badge(
                if wc > 0 {
                    if wn.is_empty() {
                        format!("↻ {wc} berubah · Pindai ulang")
                    } else {
                        format!("↻ {wc} berubah ({wn}) · Pindai ulang")
                    }
                } else {
                    String::new()
                }
                .into(),
            );
        }
        if let Some(done) = self.disk_scanner.take_result() {
            ui.set_disk_scanning(false);
            self.disk_zoom_idx = 0;
            self.disk_zoom_history.clear();
            self.disk_selected_idx = None;
            {
                let mut st = self.disk_models.borrow_mut();
                st.expanded.clear();
                // Auto-expand largest top folder + largest child like WizTree initial tree.
                if let Some(&first_u32) = done.node_children(0).first() {
                    let first = first_u32 as usize;
                    if done.nodes.get(first).is_some_and(|n| n.is_dir()) {
                        st.expanded.insert(first);
                        if let Some(&sub_u32) = done.node_children(first).first() {
                            let sub = sub_u32 as usize;
                            if done.nodes.get(sub).is_some_and(|n| n.is_dir()) {
                                st.expanded.insert(sub);
                            }
                        }
                    }
                }
            }
            let watch_root = done.root_path.clone();
            {
                let mut st = self.disk_models.borrow_mut();
                st.dup_map.clear();
                st.scan = Some(done);
            }
            self.disk_watcher.watch(&watch_root);
            ui.set_disk_watch_badge("".into());
            if self.disk_dup_method != 0 {
                let m = disk_extra::DupMethod::from_i32(self.disk_dup_method);
                let dm = self.disk_models.borrow().scan.as_ref().map(|r| disk_extra::compute_duplicates(r, m)).unwrap_or_default();
                self.disk_models.borrow_mut().dup_map = dm;
            }
            let _ = disk::trim_working_set();
            ui.set_disk_selected_path("".into());
            self.sync_disk_views(ui);
        } else {
            let prog = self.disk_scanner.progress();
            if prog.scanning {
                ui.set_disk_scanning(true);
                ui.set_disk_scan_status(
                    format!(
                        "Memindai {} · {} file · {} folder · {} · {:.1} dtk",
                        prog.root_path,
                        disk::format_count(prog.files),
                        disk::format_count(prog.folders),
                        disk::format_bytes(prog.bytes),
                        prog.elapsed_ms as f64 / 1000.0
                    )
                    .into(),
                );
            }
        }
        if let Some(at) = self.auto_update_at
            && now >= at
        {
            self.auto_update_at = None;
            if self.prefs.auto_check_updates {
                self.start_update_check(ui, false);
            }
        }
        let mut update_done = false;
        let mut update_events = Vec::new();
        if let Some(ref rx) = self.update_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => update_events.push(ev),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        update_done = true;
                        break;
                    }
                }
            }
        }
        for ev in update_events {
            match ev {
                updater::UpdateEvent::UpToDate(v) => {
                    update_done = true;
                    self.pending_update = None;
                    ui.set_update_available(false);
                    ui.set_update_installing(false);
                    ui.set_update_progress(0.0);
                    ui.set_update_status(format!("Sudah versi terbaru (v{v}).").into());
                }
                updater::UpdateEvent::Available(info) => {
                    update_done = true;
                    let ver = info.version.clone();
                    self.pending_update = Some(info);
                    ui.set_update_available(true);
                    ui.set_update_installing(false);
                    ui.set_update_progress(0.0);
                    ui.set_update_status(format!("Versi baru v{ver} tersedia.").into());
                }
                updater::UpdateEvent::Progress { downloaded, total } => {
                    let (ratio, label) = updater::format_download_progress(downloaded, total);
                    ui.set_update_installing(true);
                    ui.set_update_progress(ratio);
                    ui.set_update_status(label.into());
                }
                updater::UpdateEvent::Verifying(ver) => {
                    ui.set_update_installing(true);
                    ui.set_update_progress(1.0);
                    ui.set_update_status(format!("Memverifikasi SHA-256 v{ver}…").into());
                }
                updater::UpdateEvent::Installing(ver) => {
                    update_done = true;
                    ui.set_update_installing(true);
                    ui.set_update_progress(1.0);
                    ui.set_update_status(format!("Memasang v{ver} & membuka ulang…").into());
                    let _ = slint::quit_event_loop();
                }
                updater::UpdateEvent::Error(msg) => {
                    update_done = true;
                    ui.set_update_installing(false);
                    ui.set_update_progress(0.0);
                    ui.set_update_status(msg.as_str().into());
                }
            }
        }
        if update_done {
            self.update_rx = None;
            ui.set_update_busy(false);
        }
        let mut svc_update_res: Option<std::result::Result<String, String>> = None;
        if let Some(ref rx) = self.net_svc_update_rx {
            match rx.try_recv() {
                Ok(res) => svc_update_res = Some(res),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    svc_update_res = Some(Err("Proses pembaruan layanan terhenti.".into()));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(res) = svc_update_res {
            self.net_svc_update_rx = None;
            ui.set_net_service_updating(false);
            match res {
                Ok(msg) => {
                    self.net.sync_service("service_updated");
                    self.sync_network_ui(ui);
                    self.info(ui, &msg, false);
                }
                Err(e) => self.info(ui, &e, true),
            }
        }
        if self.last_tick.elapsed() < Duration::from_secs(1) {
            self.sync_island(ui, false);
            return Ok(());
        }
        self.last_tick = now;
        self.flush_keylogs(ui)?;
        self.sync_island(ui, false);
        if ui.get_page() == 12 && ui.window().is_visible() {
            let snap = self.keylogger.snapshot();
            ui.set_keylog_wpm_label(snap.status_text.into());
            ui.set_keylog_wpm_active(snap.typing_active);
        }
        if ui.get_page() == 9 && ui.window().is_visible() {
            ui.set_pin_count(windows::status().pinned);
        }
        if ui.get_page() == 10 && ui.window().is_visible() {
            let snap = self.audio.snapshot(&self.prefs.audio, &self.audio_devices);
            ui.set_audio_level(snap.level);
            ui.set_audio_status(snap.summary.into());
            ui.set_audio_error(snap.error);
        }
        let local = Local::now();
        if ui.window().is_visible() || local.minute() != self.last_clock_min {
            self.sync_suasana(ui);
        }
        if self.day != local.date_naive().to_string() {
            let secs = self.focus.elapsed_secs(now);
            if secs > 0 {
                self.db.set_focus_seconds(&self.day, secs)?;
            }
            self.focus.reset();
            self.last_focus_save = now;
            self.sync_awake();
            self.sync_ambient();
            self.date(ui);
            self.render_clock(ui);
            self.refresh(ui)?;
        } else if local.minute() == 0 {
            let hk = (chrono::Datelike::day(&local), chrono::Timelike::hour(&local));
            if self.last_hour_refresh != hk {
                self.last_hour_refresh = hk;
                self.date(ui);
                self.refresh(ui)?;
            }
        }
        if self.next_alarm.is_some_and(|t| t <= local.timestamp()) {
            let now_ts = local.timestamp();
            let due = self.db.due(now_ts)?;
            if !due.is_empty() {
                let quiet = self.is_quiet_now();
                if self.prefs.focus_sound && !quiet {
                    native::play_chime();
                }
                let first_id = due[0].0;
                let message = due
                    .iter()
                    .map(|r| r.1.as_str())
                    .collect::<Vec<_>>()
                    .join(" • ");
                for (id, _, _, _) in &due {
                    self.db.fire_alarm(*id, now_ts)?;
                }
                if !quiet && !self.native.notify("Pengingat", &message) && !ui.window().is_visible() {
                    let _ = ui.show();
                    native::front();
                }
                if !quiet {
                    self.set_island_alert(1, &message, Some(first_id), 25);
                }
                self.info_with_action(
                    ui,
                    &format!("Pengingat  •  {message}"),
                    "Tunda 15m",
                    ToastAction::SnoozeAlarm(first_id),
                    25,
                );
                self.refresh(ui)?;
            }
        }
        Ok(())
    }
}

fn with_app(
    state: &Rc<RefCell<App>>,
    window: &slint::Weak<MainWindow>,
    f: impl FnOnce(&mut App, &MainWindow) -> Result<()>,
) {
    if let (Some(ui), Ok(mut app)) = (window.upgrade(), state.try_borrow_mut())
        && let Err(e) = f(&mut app, &ui)
    {
        app.info(&ui, &e.to_string(), true);
    }
}
fn start() -> Result<()> {
    let Some(native) = native::Native::new()? else {
        return Ok(());
    };
    let ui = MainWindow::new()?;
    let island_ui = IslandWindow::new()?;
    #[cfg(not(feature = "ui-test"))]
    let dir = store::data_dir()?;
    #[cfg(feature = "ui-test")]
    let dir =
        PathBuf::from(std::env::var_os("RK_SHOTS").ok_or("Tentukan RK_SHOTS untuk pengujian UI")?)
            .join(format!(
                "test-{}-{}",
                std::process::id(),
                Local::now().timestamp_micros()
            ));
    std::fs::create_dir_all(&dir)?;
    let prefs = Settings::read(&dir)?;
    windows::init(native.hwnd, prefs.windows);
    let mut audio_engine = audio::AudioEngine::new();
    audio_engine.configure(prefs.audio.clone());
    let db = Store::open(&dir.join("sorela.sqlite3"))?;
    let today_key = Local::now().date_naive().to_string();
    let initial_secs = db.focus_seconds(&today_key)?;
    let (bg_tx, bg_rx) = std::sync::mpsc::channel();
    let disk_models_rc = Rc::new(RefCell::new(disk_models::DiskModelState::default()));
    let disk_tree_model = disk_models::DiskTreeModel::new(Rc::clone(&disk_models_rc));
    let disk_file_model = disk_models::DiskFileModel::new(Rc::clone(&disk_models_rc));
    let disk_ext_model = disk_models::DiskExtModel::new(Rc::clone(&disk_models_rc));
    ui.set_disk_tree_rows(ModelRc::from(Rc::new(disk_tree_model.clone())));
    ui.set_disk_file_rows(ModelRc::from(Rc::new(disk_file_model.clone())));
    ui.set_disk_ext_rows(ModelRc::from(Rc::new(disk_ext_model.clone())));
    let net_mgr = network::NetworkManager::new(&dir, cfg!(feature = "ui-test"));
    let mut app = App {
        db,
        dir,
        native,
        audio: audio_engine,
        ambient: ambient::AmbientEngine::new(),
        media: media::MediaEngine::new(),
        sysmon: sysmon::SysMon::new(),
        disk_scanner: disk::DiskScanner::new(),
        disk_watcher: disk_sys::FsWatcher::new(),
        disk_drives: Vec::new(),
        keylogger: keylogger::Keylogger::new(),
        disk_custom_root: None,
        disk_models: disk_models_rc,
        disk_tree_model,
        disk_file_model,
        disk_ext_model,
        disk_tm_buf: None,
        disk_zoom_idx: 0,
        disk_zoom_history: Vec::new(),
        disk_tm_size: (920.0, 340.0),
        disk_sort_tree: (3, true),
        disk_sort_file: (4, true),
        disk_sort_ext: (5, true),
        disk_max_files_mode: 1,
        disk_dup_method: 0,
        disk_dup_only: false,
        disk_group_min_mode: 0,
        disk_multi_roots: Vec::new(),
        disk_selected_idx: None,
        disk_active_ext: String::new(),
        island_ui: island_ui.as_weak(),
        island_leave_at: None,
        island_alert_until: None,
        island_alert_total_secs: 1.0,
        island_alert_alarm_id: None,
        island_alert_kind: 0,
        island_eq_step: 0,
        island_pulse_step: 0,
        island_topmost_step: 0,
        island_open_fg: 0,
        island_next_reminder: None,
        island_pinned_count: 0,
        island_anim_from: (468.0, 28.0),
        island_anim_cur: (468.0, 28.0),
        island_anim_target: (468.0, 28.0),
        island_anim_start: None,
        island_allow_focus: false,
        island_ai_had_focus: false,
        island_ai_opened_at: None,
        island_morph_kick: None,
        island_last_geom: (0, 0, -1, false, false),
        last_sys_gen: 0,
        last_media_gen: 0,
        last_keylog_gen: 0,
        last_clock_min: u32::MAX,
        last_hour_refresh: (u32::MAX, u32::MAX),
        last_keylog_ui_sync: Instant::now(),
        autostart_cached: native::is_autostart(),
        audio_sources: Vec::new(),
        audio_devices: Vec::new(),
        installed_apps: Vec::new(),
        installed_apps_loaded: false,
        rack_dirty: true,
        apps_loading: false,
        icon_cache: HashMap::new(),
        pending_icon_keys: std::collections::HashSet::new(),
        bg_tx,
        bg_rx,
        launcher_select_mode: false,
        selected_link_ids: std::collections::HashSet::new(),
        focus: Focus::new(initial_secs, prefs.focus_target_minutes),
        last_focus_save: Instant::now(),
        prefs,
        day: String::new(),
        next_alarm: None,
        last_tick: Instant::now(),
        toast_until: Instant::now(),
        toast_action: None,
        confirm: None,
        update_rx: None,
        pending_update: None,
        auto_update_at: if cfg!(feature = "ui-test") {
            None
        } else {
            Some(Instant::now() + Duration::from_secs(4))
        },
        ai_worker: None,
        ai_archive: None,
        ai_turn_external: false,
        ai_actions: Vec::new(),
        ai_trace: Vec::new(),
        ai_turn_started: None,
        ai_turn_session: 0,
        ai_turn_mode: ai::MODE_AGENT,
        ai_compact_rx: None,
        ai_compact_cutoff_id: 0,
        ai_compact_session: 0,
        ai_expanded_msgs: std::collections::HashSet::new(),
        ai_mode: ai::MODE_AGENT,
        ai_session_query: String::new(),
        ai_active_session: 0,
        ai_pending_confirm: None,
        ai_test_rx: None,
        ai_from_island: false,
        vault_key: None,
        vault_pending_save: false,
        vault_pending_toggle: false,
        note_doc: doc::NoteDoc::empty(),
        note_active_block: 0,
        note_pending_atts: Vec::new(),
        note_thumb_cache: HashMap::new(),
        att_preview_id: None,
        net: net_mgr,
        last_net_poll: Instant::now(),
        net_pending_ai_prompt: String::new(),
        net_selected_protos: Vec::new(),
        net_flow_key: String::new(),
        net_session_filter: String::new(),
        net_expanded_layers: std::collections::HashSet::new(),
        net_active_detail: None,
        net_selected_sessions: std::collections::HashSet::new(),
        net_flows_cache: Vec::new(),
        net_flows_total: 0,
        net_flows_has_more: false,
        net_flows_cursor: None,
        net_domains_cache: Vec::new(),
        net_domains_total: 0,
        net_domains_has_more: false,
        net_domains_cursor: None,
        net_packets_cache: Vec::new(),
        net_packets_total: 0,
        net_packets_has_more: false,
        net_packets_cursor: None,
        net_history_cache: Vec::new(),
        net_history_total: 0,
        net_history_has_more: false,
        net_req_seq: 0,
        net_drawer_kind: 0,
        net_drawer_sid: String::new(),
        net_drawer_target: String::new(),
        net_svc_update_rx: None,
    };
    ui.set_app_version(updater::APP_VERSION.into());
    ui.set_update_status(format!("Versi terpasang: v{}", updater::APP_VERSION).into());
    if !app.dir.join("pengaturan.toml").exists() {
        let _ = app.prefs.write(&app.dir);
    }
    let _ = app.db.prune_old_keylogs(90);
    app.date(&ui);
    app.sync_suasana(&ui);
    app.sync_ambient();
    if app.prefs.network_monitor_enabled {
        app.net.set_laptop_monitor(true);
    }
    app.refresh(&ui)?;
    app.render_clock(&ui);
    #[cfg(not(feature = "ui-test"))]
    if !app.prefs.autostart_asked && !native::is_autostart() {
        ui.set_popup(4);
    }
    let state = Rc::new(RefCell::new(app));
    macro_rules! bind {
        ($event:ident, || $func:expr)=>{
            {let state=state.clone();let weak=ui.as_weak();
            ui.$event(move ||with_app(&state,&weak,$func));}
        };
        ($event:ident, |$($arg:ident),*| $func:expr)=>{
            {let state=state.clone();let weak=ui.as_weak();
            ui.$event(move |$($arg),*|with_app(&state,&weak,$func));}
        };
    }
    bind!(on_windows_change, |what, value| |app, ui| app
        .change_windows(ui, &what, value));
    bind!(on_windows_unpin_one, |hwnd| |app, ui| {
        if windows::unpin_one(hwnd.as_str()) {
            app.info(ui, "Sematan jendela dilepas.", false);
        } else {
            app.info(ui, "Gagal melepas sematan jendela.", true);
        }
        app.sync_windows(ui);
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_windows_refresh_pins(move || {
            if let (Some(ui), Ok(app)) = (weak.upgrade(), state.try_borrow()) {
                app.sync_windows(&ui);
            }
        });
    }
    bind!(on_windows_save_preset, |raw_name| |app, ui| {
        let cur = app.prefs.windows;
        let name = if raw_name.trim().is_empty() {
            format!("{} {}%", layout::layout_name(cur.layout), cur.split)
        } else {
            raw_name.trim().to_string()
        };
        let mut preset = layout::LayoutPreset {
            name,
            layout: cur.layout,
            gap: cur.gap,
            split: cur.split,
        };
        preset.normalize();
        let mut next = app.prefs.clone();
        if let Some(existing) = next
            .layout_presets
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&preset.name))
        {
            *existing = preset;
        } else {
            if next.layout_presets.len() >= 8 {
                return Err("Maksimal 8 preset tata letak.".into());
            }
            next.layout_presets.push(preset);
        }
        next.write(&app.dir)?;
        app.prefs = next;
        app.sync_windows(ui);
        app.info(ui, "Preset tata letak disimpan.", false);
        Ok(())
    });
    bind!(on_windows_apply_preset, |idx| |app, ui| {
        if let Some(p) = app.prefs.layout_presets.get(idx.max(0) as usize).cloned() {
            let mut next = app.prefs.clone();
            next.windows.layout = p.layout;
            next.windows.gap = p.gap;
            next.windows.split = p.split;
            next.windows.normalize();
            next.write(&app.dir)?;
            windows::configure(next.windows);
            app.prefs = next;
            app.sync_windows(ui);
            app.info(ui, &format!("Preset “{}” diterapkan.", p.name), false);
        }
        Ok(())
    });
    bind!(on_windows_delete_preset, |idx| |app, ui| {
        let i = idx.max(0) as usize;
        if i < app.prefs.layout_presets.len() {
            let mut next = app.prefs.clone();
            next.layout_presets.remove(i);
            next.write(&app.dir)?;
            app.prefs = next;
            app.sync_windows(ui);
            app.info(ui, "Preset dihapus.", false);
        }
        Ok(())
    });
    bind!(on_open_app_picker, |return_popup| |app, ui| {
        app.ensure_apps_loaded(false);
        ui.set_app_query("".into());
        ui.set_app_return_popup(return_popup);
        app.filter_apps(ui);
        ui.set_popup(3);
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_filter_app_picker(move || {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                app.filter_apps(&ui);
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_refresh_app_picker(move || {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                app.icon_cache.clear();
                app.pending_icon_keys.clear();
                app.installed_apps_loaded = false;
                app.rack_dirty = true;
                app.ensure_apps_loaded(true);
                app.filter_apps(&ui);
                if cfg!(feature = "ui-test") {
                    let count = app.installed_apps.len();
                    app.info(&ui, &format!("{count} aplikasi ditemukan."), false);
                } else {
                    app.info(&ui, "Memindai ulang daftar aplikasi…", false);
                }
            }
        });
    }
    bind!(on_pick_installed_app, |pick| |app, ui| {
        if ui.get_app_return_popup() == 2 {
            if ui.get_ws_slot_title().is_empty() {
                ui.set_ws_slot_title(pick.name);
            }
            ui.set_ws_slot_target(pick.target.clone());
            let is_ch = native::is_chrome_target(pick.target.as_str());
            ui.set_ws_slot_is_chrome(is_ch);
            if is_ch {
                app.sync_ws_chrome_profiles(ui, ui.get_ws_slot_profile().as_str());
            } else {
                ui.set_ws_slot_profile("".into());
                ui.set_ws_chrome_profile_index(0);
            }
            ui.set_popup(0);
            return Ok(());
        }
        if ui.get_app_return_popup() == 0 {
            app.create(ui, LINK);
        }
        ui.set_draft_title(pick.name);
        ui.set_draft_body(pick.target);
        app.sync_launcher_choices(ui);
        ui.set_popup(1);
        Ok(())
    });
    bind!(on_select_chrome_profile, |idx| |_app, ui| {
        if idx <= 0 {
            ui.set_draft_launch_profile("".into());
            ui.set_chrome_profile_index(0);
        } else if let Some(cp) = ui.get_chrome_profiles().row_data((idx - 1) as usize) {
            ui.set_draft_launch_profile(cp.dir);
            ui.set_chrome_profile_index(idx);
        }
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_draft_target_changed(move || {
            with_app(&state, &weak, |app, ui| {
                if ui.get_edit_kind() == LINK {
                    app.sync_launcher_choices(ui);
                }
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_toggle_launcher_select(move || {
            with_app(&state, &weak, |app, ui| {
                app.launcher_select_mode = !app.launcher_select_mode;
                if !app.launcher_select_mode {
                    app.selected_link_ids.clear();
                }
                app.refresh(ui)
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_launch_selected(move || {
            with_app(&state, &weak, |app, ui| {
                let selected: Vec<Entry> = app
                    .db
                    .entries(LINK)?
                    .into_iter()
                    .filter(|e| app.selected_link_ids.contains(&e.id))
                    .collect();
                app.launch_entries(ui, selected, "pilihan");
                app.launcher_select_mode = false;
                app.selected_link_ids.clear();
                app.refresh(ui)
            })
        });
    }
    bind!(on_launch_group, |group| |app, ui| {
        let links: Vec<Entry> = app
            .db
            .entries(LINK)?
            .into_iter()
            .filter(|e| e.tag.trim() == group.as_str())
            .collect();
        app.launch_entries(ui, links, &format!("grup “{group}”"));
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_audio_toggle(move || {
            with_app(&state, &weak, |app, ui| {
                let mut next = app.prefs.audio.clone();
                next.enabled = !next.enabled;
                app.save_audio(ui, next)
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_audio_refresh(move || {
            with_app(&state, &weak, |app, ui| {
                app.refresh_audio_devices(ui);
                Ok(())
            })
        });
    }
    bind!(on_audio_select_source, |idx| |app, ui| {
        if let Some(id) = app.audio_sources.get(idx.max(0) as usize).cloned() {
            let mut next = app.prefs.audio.clone();
            next.source_id = id;
            app.save_audio(ui, next)?;
        }
        Ok(())
    });
    bind!(on_audio_output_toggle, |id| |app, ui| {
        let mut next = app.prefs.audio.clone();
        let row = App::audio_ensure_output(&mut next, &app.audio_devices, id.as_str());
        row.enabled = !row.enabled;
        app.save_audio(ui, next)
    });
    bind!(on_audio_output_volume, |id, vol| |app, ui| {
        let id_str = id.to_string();
        let vol = vol.clamp(0, 100);
        let m = ui.get_audio_outputs();
        if let Some(vec_model) = m.as_any().downcast_ref::<VecModel<AudioOutput>>() {
            for i in 0..vec_model.row_count() {
                if let Some(mut it) = vec_model.row_data(i)
                    && it.id.as_str() == id_str
                {
                    if it.is_source {
                        audio::set_endpoint_volume(&id_str, vol);
                        it.volume = vol;
                        vec_model.set_row_data(i, it);
                        return Ok(());
                    }
                    break;
                }
            }
        }
        let mut next = app.prefs.audio.clone();
        let row = App::audio_ensure_output(&mut next, &app.audio_devices, &id_str);
        if row.volume == vol {
            return Ok(());
        }
        row.volume = vol;
        let mut prefs = app.prefs.clone();
        prefs.audio = next;
        prefs.audio.normalize();
        app.audio.set_volume(&id_str, vol);
        prefs.write(&app.dir)?;
        app.prefs = prefs;
        let m = ui.get_audio_outputs();
        if let Some(vec_model) = m.as_any().downcast_ref::<VecModel<AudioOutput>>() {
            for i in 0..vec_model.row_count() {
                if let Some(mut it) = vec_model.row_data(i)
                    && it.id.as_str() == id_str
                {
                    it.volume = vol;
                    vec_model.set_row_data(i, it);
                    break;
                }
            }
        }
        Ok(())
    });
    bind!(on_audio_output_mute, |id| |app, ui| {
        let id_str = id.to_string();
        let m = ui.get_audio_outputs();
        if let Some(vec_model) = m.as_any().downcast_ref::<VecModel<AudioOutput>>() {
            for i in 0..vec_model.row_count() {
                if let Some(mut it) = vec_model.row_data(i)
                    && it.id.as_str() == id_str
                {
                    if it.is_source {
                        let next_muted = !it.muted;
                        audio::set_endpoint_mute(&id_str, next_muted);
                        it.muted = next_muted;
                        vec_model.set_row_data(i, it);
                        return Ok(());
                    }
                    break;
                }
            }
        }
        let mut next = app.prefs.audio.clone();
        let row = App::audio_ensure_output(&mut next, &app.audio_devices, &id_str);
        row.muted = !row.muted;
        app.save_audio(ui, next)
    });
    bind!(on_audio_output_delay, |id, delay_ms| |app, ui| {
        let id_str = id.to_string();
        let d = delay_ms.clamp(0, 300);
        let mut next = app.prefs.audio.clone();
        let row = App::audio_ensure_output(&mut next, &app.audio_devices, &id_str);
        row.delay_ms = d;
        app.audio.set_delay(&id_str, d);
        app.save_audio(ui, next)
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_audio_mute_all(move || {
            with_app(&state, &weak, |app, ui| app.toggle_audio_mute_all(ui))
        });
    }
    bind!(on_audio_test_output, |id| |app, ui| {
        audio::test_output_chime(id.to_string());
        app.info(ui, "Memutar uji bunyi…", false);
        Ok(())
    });
    bind!(on_audio_save_preset, |raw_name| |app, ui| {
        let name = if raw_name.trim().is_empty() {
            format!("Grup {}", app.prefs.audio.presets.len() + 1)
        } else {
            raw_name.trim().to_string()
        };
        let mut next = app.prefs.audio.clone();
        let snapshot: Vec<audio::AudioOutputConfig> = next
            .outputs
            .iter()
            .filter(|o| o.enabled)
            .cloned()
            .collect();
        if snapshot.is_empty() {
            return Err("Aktifkan minimal 1 output sebelum menyimpan grup.".into());
        }
        let preset = audio::AudioPreset {
            name,
            outputs: snapshot,
        };
        if let Some(ex) = next
            .presets
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&preset.name))
        {
            *ex = preset;
        } else {
            if next.presets.len() >= 8 {
                return Err("Maksimal 8 grup audio.".into());
            }
            next.presets.push(preset);
        }
        app.save_audio(ui, next)?;
        app.info(ui, "Grup output audio disimpan.", false);
        Ok(())
    });
    bind!(on_audio_apply_preset, |idx| |app, ui| {
        if let Some(preset) = app.prefs.audio.presets.get(idx.max(0) as usize).cloned() {
            let mut next = app.prefs.audio.clone();
            for o in &mut next.outputs {
                o.enabled = false;
            }
            for saved in preset.outputs {
                let row = App::audio_ensure_output(&mut next, &app.audio_devices, &saved.id);
                row.enabled = true;
                row.volume = saved.volume;
                row.muted = saved.muted;
                row.delay_ms = saved.delay_ms;
            }
            app.save_audio(ui, next)?;
            app.info(ui, &format!("Grup “{}” diterapkan.", preset.name), false);
        }
        Ok(())
    });
    bind!(on_audio_delete_preset, |idx| |app, ui| {
        let i = idx.max(0) as usize;
        if i < app.prefs.audio.presets.len() {
            let mut next = app.prefs.audio.clone();
            next.presets.remove(i);
            app.save_audio(ui, next)?;
            app.info(ui, "Grup audio dihapus.", false);
        }
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_audio_refresh_sessions(move || {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                app.sync_audio_sessions(&ui);
            }
        });
    }
    bind!(on_audio_set_app_volume, |pid, vol| |app, ui| {
        let p = pid.max(0) as u32;
        let v = vol.clamp(0, 100);
        audio::set_app_session_volume(p, v);
        let m = ui.get_audio_sessions();
        if let Some(vm) = m.as_any().downcast_ref::<VecModel<AppSessionItem>>() {
            for i in 0..vm.row_count() {
                if let Some(mut s) = vm.row_data(i)
                    && s.pid == pid
                {
                    s.volume = v;
                    vm.set_row_data(i, s);
                    break;
                }
            }
        }
        let _ = app;
        Ok(())
    });
    bind!(on_audio_set_app_mute, |pid, muted| |app, ui| {
        audio::set_app_session_mute(pid.max(0) as u32, muted);
        app.sync_audio_sessions(ui);
        Ok(())
    });
    bind!(on_set_ambient_mode, |mode| |app, ui| {
        let mut next = app.prefs.clone();
        next.ambient_mode = mode.clamp(0, 3);
        next.write(&app.dir)?;
        app.prefs = next;
        app.sync_ambient();
        app.sync_suasana(ui);
        Ok(())
    });
    bind!(on_set_ambient_volume, |vol| |app, ui| {
        let mut next = app.prefs.clone();
        next.ambient_volume = vol.clamp(0, 100);
        next.write(&app.dir)?;
        app.prefs = next;
        app.sync_ambient();
        app.sync_suasana(ui);
        Ok(())
    });
    bind!(on_set_theme_mode, |mode| |app, ui| {
        let mut next = app.prefs.clone();
        next.theme_mode = mode.clamp(0, 2);
        next.write(&app.dir)?;
        app.prefs = next;
        app.sync_suasana(ui);
        Ok(())
    });
    bind!(on_set_quiet_hour, |is_start, delta| |app, ui| {
        let mut next = app.prefs.clone();
        if is_start {
            next.quiet_start = (next.quiet_start + delta).rem_euclid(24);
        } else {
            next.quiet_end = (next.quiet_end + delta).rem_euclid(24);
        }
        next.write(&app.dir)?;
        app.prefs = next;
        app.sync_suasana(ui);
        Ok(())
    });
    bind!(on_autostart_answer, |accept| |app, ui| {
        let mut next = app.prefs.clone();
        next.autostart_asked = true;
        if accept {
            native::set_autostart(true)?;
        }
        next.write(&app.dir)?;
        app.prefs = next;
        ui.set_popup(0);
        app.sync_suasana(ui);
        app.info(
            ui,
            if accept {
                "Sorela akan mulai otomatis saat Windows login."
            } else {
                "Kamu dapat mengaktifkannya kapan saja di Pengaturan."
            },
            false,
        );
        Ok(())
    });
    bind!(on_audio_output_forget, |id| |app, ui| {
        let mut next = app.prefs.audio.clone();
        next.outputs.retain(|o| o.id != id.as_str());
        app.save_audio(ui, next)
    });
    bind!(on_command, |cmd| |app, ui| app.command(ui, &cmd));
    bind!(on_toggle_sidebar, || |app, ui| {
        let mut prefs = app.prefs.clone();
        prefs.sidebar_collapsed = !prefs.sidebar_collapsed;
        prefs.write(&app.dir)?;
        app.prefs = prefs;
        ui.set_sidebar_collapsed(app.prefs.sidebar_collapsed);
        Ok(())
    });
    bind!(on_action, |act, row| |app, ui| app.action(ui, &act, row));
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_refresh(move || with_app(&state, &weak, App::refresh));
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_toast_action(move || with_app(&state, &weak, App::run_toast_action));
    }
    bind!(on_create, |kind| |app, ui| {
        app.create(ui, kind);
        Ok(())
    });
    bind!(on_set_focus_target, |m| |app, ui| app.set_focus_target(ui, m));
    bind!(on_disk_drive_changed, |idx| |app, ui| {
        app.sync_disk_drive_header(ui, idx);
        Ok(())
    });
    bind!(on_disk_pick_folder, || |app, ui| {
        if let Some(folder) = native::pick_folder() {
            app.disk_scanner.cancel();
            app.disk_watcher.stop();
            ui.set_disk_watch_badge("".into());
            app.disk_custom_root = Some(folder.clone());
            app.refresh_disk_drives(ui);
            let idx = app.disk_drives.len() as i32;
            ui.set_disk_drive_index(idx);
            app.sync_disk_drive_header(ui, idx);
            {
                let mut st = app.disk_models.borrow_mut();
                st.scan = None;
                st.dup_map.clear();
                st.expanded.clear();
            }
            app.disk_tm_buf = None;
            app.disk_selected_idx = None;
            app.sync_disk_views(ui);
            app.disk_scanner.start(folder);
            ui.set_disk_scanning(true);
            ui.set_disk_tab(0);
            app.sync_disk_ram(ui);
        }
        Ok(())
    });
    bind!(on_disk_start_scan, || |app, ui| {
        if app.disk_drives.is_empty() {
            app.refresh_disk_drives(ui);
        }
        if let Some(target) = app.selected_disk_target(ui) {
            app.disk_scanner.cancel();
            app.disk_watcher.stop();
            ui.set_disk_watch_badge("".into());
            {
                let mut st = app.disk_models.borrow_mut();
                st.scan = None;
                st.dup_map.clear();
                st.expanded.clear();
            }
            app.disk_tm_buf = None;
            app.disk_selected_idx = None;
            app.sync_disk_views(ui);
            app.disk_scanner.start(target);
            ui.set_disk_scanning(true);
            ui.set_disk_scan_status("Menyiapkan pemindaian…".into());
            app.sync_disk_ram(ui);
        }
        Ok(())
    });
    bind!(on_disk_cancel_scan, || |app, ui| {
        app.disk_scanner.cancel();
        app.sync_disk_ram(ui);
        ui.set_disk_scan_status("Membatalkan pemindaian…".into());
        Ok(())
    });
    bind!(on_disk_clear_memory, || |app, ui| {
        app.clear_disk_memory(ui);
        Ok(())
    });
    bind!(on_disk_add_multi_folder, || |app, ui| {
        if let Some(folder) = native::pick_folder() {
            let mut next = app.disk_multi_roots.clone();
            next.push(folder);
            match disk_extra::normalize_multi_roots(&next) {
                Ok(clean) => {
                    app.disk_multi_roots = clean.clone();
                    let m: Vec<SharedString> = clean.into_iter().map(Into::into).collect();
                    ui.set_disk_multi_roots(model(m));
                }
                Err(msg) => app.info(ui, &msg, true),
            }
        }
        Ok(())
    });
    bind!(on_disk_remove_multi_folder, |i| |app, ui| {
        let idx = i.max(0) as usize;
        if idx < app.disk_multi_roots.len() {
            app.disk_multi_roots.remove(idx);
            let m: Vec<SharedString> = app.disk_multi_roots.iter().cloned().map(Into::into).collect();
            ui.set_disk_multi_roots(model(m));
        }
        Ok(())
    });
    bind!(on_disk_start_multi_scan, || |app, ui| {
        if app.disk_multi_roots.is_empty() {
            app.info(ui, "Tambahkan minimal 1 folder terlebih dahulu.", true);
            return Ok(());
        }
        let roots = app.disk_multi_roots.clone();
        app.disk_scanner.cancel();
        app.disk_watcher.stop();
        ui.set_disk_watch_badge("".into());
        {
            let mut st = app.disk_models.borrow_mut();
            st.scan = None;
            st.dup_map.clear();
            st.expanded.clear();
        }
        app.disk_tm_buf = None;
        app.disk_selected_idx = None;
        app.sync_disk_views(ui);
        app.disk_scanner.start_multi(roots);
        ui.set_disk_scanning(true);
        ui.set_disk_tab(0);
        ui.set_disk_scan_status("Memindai beberapa folder…".into());
        app.sync_disk_ram(ui);
        Ok(())
    });
    bind!(on_disk_import_csv, || |app, ui| {
        if let Some(src) = native::pick_csv_open_path()? {
            app.disk_scanner.cancel();
            app.disk_watcher.stop();
            ui.set_disk_watch_badge("".into());
            match disk_extra::import_csv(std::path::Path::new(&src)) {
                Ok(scan) => {
                    app.disk_zoom_idx = 0;
                    app.disk_zoom_history.clear();
                    app.disk_selected_idx = None;
                    {
                        let mut st = app.disk_models.borrow_mut();
                        st.expanded.clear();
                        st.dup_map.clear();
                        st.scan = Some(scan);
                    }
                    ui.set_disk_selected_path("".into());
                    app.sync_disk_views(ui);
                    app.info(ui, "File CSV berhasil dimuat.", false);
                }
                Err(e) => app.info(ui, &e.to_string(), true),
            }
        }
        Ok(())
    });
    bind!(on_disk_open_mft, || |app, ui| {
        if let Some(src) = native::pick_mft_open_path()? {
            app.disk_scanner.cancel();
            app.disk_watcher.stop();
            ui.set_disk_watch_badge("".into());
            match disk_sys::load_mft_dump(std::path::Path::new(&src)) {
                Ok(scan) => {
                    app.disk_watcher.stop();
                    ui.set_disk_watch_badge("".into());
                    app.disk_zoom_idx = 0;
                    app.disk_zoom_history.clear();
                    app.disk_selected_idx = None;
                    {
                        let mut st = app.disk_models.borrow_mut();
                        st.expanded.clear();
                        st.dup_map.clear();
                        st.scan = Some(scan);
                    }
                    ui.set_disk_selected_path("".into());
                    app.sync_disk_views(ui);
                    app.info(ui, "Dump MFT berhasil dimuat.", false);
                }
                Err(e) => app.info(ui, &e.to_string(), true),
            }
        }
        Ok(())
    });
    bind!(on_disk_dump_mft, || |app, ui| {
        if app.disk_drives.is_empty() {
            app.refresh_disk_drives(ui);
        }
        let Some(target) = app.selected_disk_target(ui) else {
            return Ok(());
        };
        let letter = target.chars().next().unwrap_or('C');
        let default = format!("mft-drive-{letter}.mft");
        if let Some(dest) = native::pick_mft_save_path(&default)? {
            match disk_sys::dump_mft_file(&target, std::path::Path::new(&dest)) {
                Ok(bytes) => app.info(ui, &format!("MFT di-dump ({}).", disk::format_bytes(bytes)), false),
                Err(e) => app.info(ui, &e.to_string(), true),
            }
        }
        Ok(())
    });
    bind!(on_disk_toggle_watch, || |app, ui| {
        let next = !app.disk_watcher.is_enabled();
        app.disk_watcher.set_enabled(next);
        if next {
            let root = app.disk_models.borrow().scan.as_ref().map(|s| s.root_path.clone());
            if let Some(r) = root {
                app.disk_watcher.watch(&r);
            }
        } else {
            app.disk_watcher.reset_changes();
            ui.set_disk_watch_badge("".into());
        }
        ui.set_disk_watch_enabled(next);
        app.info(
            ui,
            if next { "Pemantauan perubahan file aktif." } else { "Pemantauan file dimatikan." },
            false,
        );
        Ok(())
    });
    bind!(on_disk_toggle_explorer_menu, || |app, ui| {
        let next = !disk_sys::is_explorer_context_installed();
        match disk_sys::set_explorer_context_menu(next) {
            Ok(()) => {
                ui.set_disk_explorer_menu(next);
                app.info(
                    ui,
                    if next {
                        "Menu Explorer “Pindai dengan Sorela” diaktifkan."
                    } else {
                        "Menu Explorer dihapus."
                    },
                    false,
                );
            }
            Err(e) => app.info(ui, &e.to_string(), true),
        }
        Ok(())
    });
    bind!(on_disk_delete_permanent, || |app, ui| {
        let target = ui.get_disk_selected_path().to_string();
        if target.is_empty() {
            return Ok(());
        }
        match disk_sys::delete_permanently(&target) {
            Ok(()) => {
                {
                    let mut st = app.disk_models.borrow_mut();
                    let st_ref = &mut *st;
                    if let Some(ref mut scan) = st_ref.scan {
                        disk::remove_path_from_scan(scan, &target);
                        if !scan.is_valid(app.disk_zoom_idx) {
                            app.disk_zoom_idx = 0;
                        }
                        st_ref.expanded.retain(|&i| scan.is_valid(i));
                    }
                }
                app.disk_selected_idx = None;
                ui.set_disk_selected_path("".into());
                app.sync_disk_views(ui);
                app.refresh_disk_drives(ui);
                app.info(ui, "Item dihapus permanen.", false);
            }
            Err(e) => app.info(ui, &e.to_string(), true),
        }
        Ok(())
    });
    bind!(on_disk_export_csv_run, || |app, ui| {
        let default = {
            let st = app.disk_models.borrow();
            let Some(ref res) = st.scan else { return Ok(()) };
            let label = res.root_path.replace(['\\', ':', '/'], "_").trim_matches('_').to_string();
            format!("sorela-disk-{label}.csv")
        };
        if let Some(dest) = native::pick_csv_save_path(&default)? {
            let opts = disk_extra::CsvExportOptions {
                export_files: ui.get_disk_csv_files(),
                export_folders: ui.get_disk_csv_folders(),
                export_drive_size: ui.get_disk_csv_drive_info(),
                export_dates: ui.get_disk_csv_dates(),
                export_folder_self_size: ui.get_disk_csv_self_size(),
                export_pct_parent: ui.get_disk_csv_pct_parent(),
                export_mft_no: ui.get_disk_csv_mft_no(),
                split_file_names: ui.get_disk_csv_split_names(),
                selected_only: ui.get_disk_csv_selected_only(),
                max_depth: ui.get_disk_csv_max_depth().trim().parse().unwrap_or(0),
            };
            let sel = app.disk_selected_idx;
            let st = app.disk_models.borrow();
            if let Some(ref res) = st.scan {
                disk_extra::export_csv_with_opts(res, std::path::Path::new(&dest), &opts, sel)?;
            }
            drop(st);
            app.info(ui, "Laporan CSV berhasil disimpan.", false);
        }
        Ok(())
    });
    bind!(on_disk_export_ext_csv, || |app, ui| {
        let default = {
            let st = app.disk_models.borrow();
            let Some(ref res) = st.scan else { return Ok(()) };
            let label = res.root_path.replace(['\\', ':', '/'], "_").trim_matches('_').to_string();
            format!("sorela-tipe-file-{label}.csv")
        };
        if let Some(dest) = native::pick_csv_save_path(&default)? {
            let st = app.disk_models.borrow();
            if let Some(ref res) = st.scan {
                disk_extra::export_ext_csv(res, std::path::Path::new(&dest), st.opts.use_allocated)?;
            }
            drop(st);
            app.info(ui, "CSV Tipe File berhasil disimpan.", false);
        }
        Ok(())
    });
    bind!(on_disk_export_png_run, || |app, ui| {
        let default = {
            let st = app.disk_models.borrow();
            let Some(ref res) = st.scan else { return Ok(()) };
            let label = res.root_path.replace(['\\', ':', '/'], "_").trim_matches('_').to_string();
            format!("sorela-treemap-{label}.png")
        };
        if let Some(dest) = native::pick_png_save_path(&default)? {
            let w: u32 = ui.get_disk_png_width().trim().parse().unwrap_or(1280).clamp(320, 4096);
            let h: u32 = ui.get_disk_png_height().trim().parse().unwrap_or(720).clamp(240, 2560);
            let gray = ui.get_disk_png_gray();
            let st = app.disk_models.borrow();
            if let Some(ref res) = st.scan {
                let z = if res.is_valid(app.disk_zoom_idx) { app.disk_zoom_idx } else { 0 };
                disk_extra::export_treemap_png(res, z, w, h, gray, &st.opts, &app.disk_active_ext, std::path::Path::new(&dest))?;
            }
            drop(st);
            app.info(ui, "Gambar Treemap PNG berhasil disimpan.", false);
        }
        Ok(())
    });
    bind!(on_disk_set_dup_method, |m| |app, ui| {
        app.disk_dup_method = m.clamp(0, 3);
        let dm = {
            let st = app.disk_models.borrow();
            st.scan
                .as_ref()
                .map(|r| disk_extra::compute_duplicates(r, disk_extra::DupMethod::from_i32(app.disk_dup_method)))
                .unwrap_or_default()
        };
        app.disk_models.borrow_mut().dup_map = dm;
        if app.disk_dup_method == 0 {
            app.disk_dup_only = false;
        }
        app.sync_disk_options_ui(ui);
        app.sync_disk_files(ui, ui.get_disk_file_filter().as_str());
        Ok(())
    });
    bind!(on_disk_toggle_dup_only, || |app, ui| {
        app.disk_dup_only = !app.disk_dup_only;
        ui.set_disk_dup_only(app.disk_dup_only);
        app.sync_disk_files(ui, ui.get_disk_file_filter().as_str());
        Ok(())
    });
    bind!(on_disk_toggle_dir, |idx| |app, ui| {
        let k = idx.max(0) as usize;
        {
            let mut st = app.disk_models.borrow_mut();
            if !st.expanded.insert(k) {
                st.expanded.remove(&k);
            }
        }
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_expand_all, || |app, ui| {
        {
            let mut st = app.disk_models.borrow_mut();
            let mut to_add = Vec::new();
            if let Some(ref res) = st.scan {
                let z = if res.is_valid(app.disk_zoom_idx) { app.disk_zoom_idx } else { 0 };
                let mut stack = vec![(z, 0u8)];
                while let Some((cur, d)) = stack.pop() {
                    if d >= 3 || to_add.len() >= 1500 {
                        continue;
                    }
                    for &ch in res.node_children(cur).iter().take(60) {
                        let ci = ch as usize;
                        if res.is_valid(ci) && res.nodes[ci].is_dir() && res.has_live_children(ci) {
                            to_add.push(ci);
                            stack.push((ci, d + 1));
                        }
                    }
                }
            }
            st.expanded.extend(to_add);
        }
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_collapse_all, || |app, ui| {
        app.disk_models.borrow_mut().expanded.clear();
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_zoom_dir, |idx| |app, ui| {
        let k = if idx < 0 {
            app.disk_selected_idx.unwrap_or(0)
        } else {
            idx as usize
        };
        let valid = app
            .disk_models
            .borrow()
            .scan
            .as_ref()
            .is_some_and(|s| s.is_valid(k) && s.nodes[k].is_dir());
        if valid && k != app.disk_zoom_idx {
            app.disk_zoom_history.clear();
            app.disk_zoom_idx = k;
            app.sync_disk_views(ui);
        }
        Ok(())
    });
    bind!(on_disk_go_up, || |app, ui| {
        let parent = app
            .disk_models
            .borrow()
            .scan
            .as_ref()
            .and_then(|s| s.nodes.get(app.disk_zoom_idx))
            .map(|n| n.parent)
            .filter(|&p| p != disk::NONE_IDX);
        if let Some(p) = parent {
            app.disk_zoom_history.push(app.disk_zoom_idx);
            app.disk_zoom_idx = p as usize;
            app.sync_disk_views(ui);
        }
        Ok(())
    });
    bind!(on_disk_go_child, || |app, ui| {
        if let Some(c) = app.disk_zoom_history.pop() {
            app.disk_zoom_idx = c;
            app.sync_disk_views(ui);
        }
        Ok(())
    });
    bind!(on_disk_select_item, |idx, p, s, a, c, d, ext| |app, ui| {
        app.disk_selected_idx = (idx >= 0).then_some(idx as usize);
        ui.set_disk_selected_path(p);
        ui.set_disk_selected_size(s);
        ui.set_disk_selected_alloc(a);
        ui.set_disk_selected_color(c);
        ui.set_disk_selected_is_dir(d);
        ui.set_disk_selected_ext(ext);
        app.sync_disk_treemap(ui);
        Ok(())
    });
    bind!(on_disk_sort_tree, |col| |app, ui| {
        if app.disk_sort_tree.0 == col {
            app.disk_sort_tree.1 = !app.disk_sort_tree.1;
        } else {
            app.disk_sort_tree = (col, col != 0 && col != 8);
        }
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_sort_file, |col| |app, ui| {
        if app.disk_sort_file.0 == col {
            app.disk_sort_file.1 = !app.disk_sort_file.1;
        } else {
            app.disk_sort_file = (col, col != 0 && col != 1 && col != 6);
        }
        app.sync_disk_options_ui(ui);
        app.sync_disk_files(ui, ui.get_disk_file_filter().as_str());
        Ok(())
    });
    bind!(on_disk_sort_ext, |col| |app, ui| {
        if app.disk_sort_ext.0 == col {
            app.disk_sort_ext.1 = !app.disk_sort_ext.1;
        } else {
            app.disk_sort_ext = (col, col != 1 && col != 2);
        }
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_apply_global_filter, || |app, ui| {
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_clear_global_filter, || |app, ui| {
        ui.set_disk_include_filter("".into());
        ui.set_disk_exclude_filter("".into());
        app.disk_active_ext.clear();
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_toggle_match_path, || |app, ui| {
        ui.set_disk_match_path(!ui.get_disk_match_path());
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_toggle_show_folders, || |app, ui| {
        ui.set_disk_show_folders(!ui.get_disk_show_folders());
        app.sync_disk_files(ui, ui.get_disk_file_filter().as_str());
        Ok(())
    });
    bind!(on_disk_set_max_files, |m| |app, ui| {
        app.disk_max_files_mode = m.clamp(0, 3);
        ui.set_disk_max_files_mode(app.disk_max_files_mode);
        app.sync_disk_files(ui, ui.get_disk_file_filter().as_str());
        Ok(())
    });
    bind!(on_disk_pick_ext, |ext, jump| |app, ui| {
        let e = ext.to_string();
        if jump {
            let pat = if e == "(tanpa ekstensi)" { String::new() } else { format!("*{e}") };
            ui.set_disk_file_filter(pat.as_str().into());
            ui.set_disk_tab(1);
            app.sync_disk_files(ui, &pat);
        } else {
            app.disk_active_ext = e;
            ui.set_disk_active_ext(app.disk_active_ext.as_str().into());
            app.sync_disk_treemap(ui);
        }
        Ok(())
    });
    bind!(on_disk_set_option, |k, v| |app, ui| {
        {
            let mut st = app.disk_models.borrow_mut();
            match k.as_str() {
                "unit" => st.opts.unit = disk::SizeUnit::from_i32(v),
                "decimals" => st.opts.decimals = v.clamp(0, 3) as u8,
                "palette" => st.opts.palette = disk::PaletteMode::from_i32(v),
                "groupmin" => {
                    app.disk_group_min_mode = v.clamp(0, 3);
                    st.opts.group_min_bytes = match app.disk_group_min_mode {
                        1 => 1024 * 1024,
                        2 => 10 * 1024 * 1024,
                        3 => 100 * 1024 * 1024,
                        _ => 0,
                    };
                }
                "classic" => st.opts.classic_theme = v != 0,
                "alloc" => st.opts.use_allocated = v != 0,
                "free" => st.opts.show_free_space = v != 0,
                "tmnames" => st.opts.show_treemap_names = v != 0,
                "grad" => st.opts.gradient = v != 0,
                "alt" => st.opts.alt_rows = v != 0,
                "hlines" => st.opts.horz_lines = v != 0,
                "maxmod" => st.opts.max_modified_date = v != 0,
                "treemap" => st.opts.show_treemap = v != 0,
                "filetypes" => st.opts.show_file_types = v != 0,
                _ => {}
            }
        }
        app.sync_disk_views(ui);
        Ok(())
    });
    bind!(on_disk_treemap_resized, |w, h| |app, ui| {
        if w >= 200.0 && h >= 100.0 {
            let (lw, lh) = app.disk_tm_size;
            if (w - lw).abs() >= 12.0 || (h - lh).abs() >= 12.0 {
                app.disk_tm_size = (w, h);
                app.sync_disk_treemap(ui);
            }
        }
        Ok(())
    });
    bind!(on_disk_treemap_hover, |nx, ny| |app, ui| {
        let tip = app.disk_tm_buf.as_ref().and_then(|b| b.hit_test(nx, ny)).and_then(|h| {
            let st = app.disk_models.borrow();
            let res = st.scan.as_ref()?;
            if h.is_free {
                return Some(format!("Ruang Bebas · {}", disk::format_size_unit(res.drive_free, st.opts.unit, st.opts.decimals)));
            }
            let idx = h.node_idx as usize;
            if !res.is_valid(idx) { return None; }
            let n = res.nodes[idx];
            Some(format!(
                "{}  ·  {} (alok {})  ·  {}",
                res.node_path(idx),
                disk::format_size_unit(n.size, st.opts.unit, st.opts.decimals),
                disk::format_size_unit(res.node_alloc(idx), st.opts.unit, st.opts.decimals),
                disk::format_attrs(res.node_attrs(idx))
            ))
        });
        ui.set_disk_treemap_tooltip(tip.unwrap_or_default().into());
        Ok(())
    });
    bind!(on_disk_treemap_click, |nx, ny| |app, ui| {
        let hit = app.disk_tm_buf.as_ref().and_then(|b| b.hit_test(nx, ny));
        if let Some(h) = hit
            && !h.is_free
        {
            let idx = h.node_idx as usize;
            // Expand ancestors so Tree View reveals the clicked block immediately
            {
                let mut st = app.disk_models.borrow_mut();
                let st_ref = &mut *st;
                if let Some(ref res) = st_ref.scan {
                    let mut cur = res.nodes.get(idx).map(|n| n.parent).unwrap_or(disk::NONE_IDX);
                    while cur != disk::NONE_IDX && cur != 0 {
                        st_ref.expanded.insert(cur as usize);
                        cur = res.nodes.get(cur as usize).map(|n| n.parent).unwrap_or(disk::NONE_IDX);
                    }
                }
            }
            app.select_disk_node(ui, idx, false);
            app.sync_disk_views(ui);
        }
        Ok(())
    });
    bind!(on_disk_treemap_dblclick, |nx, ny| |app, ui| {
        let hit = app.disk_tm_buf.as_ref().and_then(|b| b.hit_test(nx, ny));
        if let Some(h) = hit
            && !h.is_free
        {
            let idx = h.node_idx as usize;
            if h.is_dir {
                app.disk_zoom_history.clear();
                app.disk_zoom_idx = idx;
                app.sync_disk_views(ui);
            } else {
                app.select_disk_node(ui, idx, false);
                let p = ui.get_disk_selected_path().to_string();
                if !p.is_empty() {
                    disk::open_local_path(&p);
                }
            }
        }
        Ok(())
    });
    bind!(on_disk_treemap_right_click, |nx, ny| |app, ui| {
        if let Some(h) = app.disk_tm_buf.as_ref().and_then(|b| b.hit_test(nx, ny))
            && !h.is_free
        {
            app.select_disk_node(ui, h.node_idx as usize, true);
        }
        Ok(())
    });
    bind!(on_disk_open_selected, || |_app, ui| {
        let p = ui.get_disk_selected_path().to_string();
        if !p.is_empty() {
            disk::open_local_path(&p);
        }
        Ok(())
    });
    bind!(on_disk_reveal_selected, || |_app, ui| {
        let p = ui.get_disk_selected_path().to_string();
        if !p.is_empty() {
            disk::reveal_in_explorer(&p);
        }
        Ok(())
    });
    bind!(on_disk_terminal_selected, || |_app, ui| {
        let p = ui.get_disk_selected_path().to_string();
        if !p.is_empty() {
            disk::open_terminal_at(&p);
        }
        Ok(())
    });
    bind!(on_disk_copy_selected, || |app, ui| {
        let p = ui.get_disk_selected_path().to_string();
        if !p.is_empty() {
            app.native.copy(&p)?;
            app.info(ui, "Alamat disalin.", false);
        }
        Ok(())
    });
    bind!(on_disk_copy_info_selected, || |app, ui| {
        let p = ui.get_disk_selected_path().to_string();
        if !p.is_empty() {
            let txt = format!(
                "{p} | Ukuran: {} | Alokasi: {}",
                ui.get_disk_selected_size(),
                ui.get_disk_selected_alloc()
            );
            app.native.copy(&txt)?;
            app.info(ui, "Info ukuran disalin.", false);
        }
        Ok(())
    });
    bind!(on_keylog_toggle, || |app, ui| app.toggle_keylogger(ui));
    bind!(on_keylog_refresh, || |app, ui| {
        app.flush_keylogs(ui)?;
        app.sync_keylog_view(ui)
    });
    bind!(on_keylog_filter_changed, |_s| |app, ui| app.sync_keylog_view(ui));
    bind!(on_keylog_pick_app, |picked| |app, ui| {
        ui.set_keylog_app_filter(picked);
        app.sync_keylog_view(ui)
    });
    bind!(on_ai_send, |prompt| |app, ui| {
        app.start_ai_turn(ui, &prompt, false)
    });
    bind!(on_ai_stop, || |app, ui| {
        let was_active = app.ai_worker.is_some();
        if let Some(ref handle) = app.ai_worker {
            handle.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let stop_sid = if app.ai_turn_session > 0 {
            app.ai_turn_session
        } else {
            app.ai_active_session
        };
        let stop_actions = std::mem::take(&mut app.ai_actions);
        let stop_trace = std::mem::take(&mut app.ai_trace);
        app.ai_archive = None;
        let turn_mode = app.ai_turn_mode;
        app.ai_worker = None;
        app.ai_compact_rx = None;
        app.ai_turn_started = None;
        app.ai_turn_session = 0;
        app.ai_compact_session = 0;
        app.ai_pending_confirm = None;
        if was_active && stop_sid > 0 {
            let act_text = stop_actions.join("\n");
            let trace_json = serde_json::to_string(&stop_trace).unwrap_or_default();
            let note = if stop_actions.is_empty() {
                "Dihentikan oleh pengguna."
            } else {
                "Dihentikan setelah menjalankan sebagian langkah di atas."
            };
            let _ = app.db.append_ai_message_ex(
                stop_sid,
                "assistant",
                note,
                &act_text,
                &trace_json,
                0,
                0,
                0,
                &app.prefs.ai.model,
                turn_mode,
            );
            let _ = app.sync_ai_view(ui);
        }
        ui.set_ai_busy(false);
        ui.set_ai_busy_elapsed("".into());
        ui.set_ai_status("".into());
        ui.set_ai_has_confirm(false);
        if let Some(isl) = app.island_ui.upgrade() {
            isl.set_ai_busy(false);
        }
        Ok(())
    });
    bind!(on_ai_set_mode, |mode| |app, ui| {
        if app.ai_worker.is_some() {
            app.info(ui, "Tunggu atau hentikan respons AI sebelum mengganti mode.", false);
            return Ok(());
        }
        app.ai_mode = mode.clamp(0, 2);
        if app.ai_active_session > 0 {
            app.db.set_ai_session_mode(app.ai_active_session, app.ai_mode)?;
        }
        app.sync_ai_view(ui)
    });
    bind!(on_ai_draft_changed, |text| |app, ui| {
        app.sync_ai_slash(ui, &text);
        Ok(())
    });
    bind!(on_ai_run_slash, |cmd| |app, ui| {
        ui.set_ai_slash_open(false);
        match cmd.as_str() {
            "/compact" => {
                ui.set_ai_draft("".into());
                app.start_ai_compact(ui)
            }
            "/baru" => {
                ui.set_ai_draft("".into());
                let sid = app.db.create_ai_session("Obrolan Baru")?;
                app.ai_active_session = sid;
                app.sync_ai_view(ui)
            }
            "/ringkas" => {
                ui.set_ai_draft("".into());
                app.start_ai_turn(ui, "Ringkas tugas, pengingat, dan waktu kerja saya hari ini.", false)
            }
            "/fokus" => {
                ui.set_ai_draft("".into());
                app.start_ai_turn(ui, "Mulai waktu kerja fokus dan nyalakan suara latar hujan volume 40%.", false)
            }
            "/audio" => {
                ui.set_ai_draft("".into());
                app.start_ai_turn(ui, "Cek status Router Audio, output aktif, dan aplikasi yang sedang bersuara.", false)
            }
            "/disk" => {
                ui.set_ai_draft("".into());
                app.start_ai_turn(ui, "Periksa performa PC saat ini dan ringkasan Ruang Disk terakhir.", false)
            }
            "/ketikan" => {
                ui.set_ai_draft("".into());
                app.start_ai_turn(ui, "Tampilkan statistik ketikan hari ini dari SQLite.", false)
            }
            "/tugas" => {
                ui.set_ai_draft("Buatkan tugas baru: ".into());
                Ok(())
            }
            _ => Ok(()),
        }
    });
    bind!(on_ai_new_session, || |app, ui| {
        let sid = app.db.create_ai_session("Obrolan Baru")?;
        app.ai_active_session = sid;
        app.sync_ai_view(ui)
    });
    bind!(on_ai_select_session, |sid| |app, ui| {
        app.ai_active_session = sid;
        app.sync_ai_view(ui)
    });
    bind!(on_ai_delete_session, |sid| |app, ui| {
        app.db.delete_ai_session(sid)?;
        if app.ai_active_session == sid {
            app.ai_active_session = 0;
        }
        app.sync_ai_view(ui)
    });
    bind!(on_ai_pin_session, |sid| |app, ui| {
        if let Some(ses) = app.db.ai_session(sid)? {
            app.db.set_ai_session_pinned(sid, !ses.pinned)?;
        }
        app.sync_ai_view(ui)
    });
    bind!(on_ai_rename_session, |sid, title| |app, ui| {
        app.db.rename_ai_session(sid, &title)?;
        app.sync_ai_view(ui)
    });
    bind!(on_ai_session_query_changed, |q| |app, ui| {
        app.ai_session_query = q.to_string();
        app.sync_ai_view(ui)
    });
    bind!(on_ai_copy_message, |txt| |app, ui| {
        if !txt.is_empty() {
            app.native.copy(&txt)?;
            app.info(ui, "Pesan disalin ke clipboard.", false);
        }
        Ok(())
    });
    bind!(on_ai_regenerate_last, || |app, ui| {
        app.regenerate_last_ai(ui)
    });
    bind!(on_ai_toggle_trace, |msg_id| |app, ui| {
        if !app.ai_expanded_msgs.remove(&msg_id) {
            app.ai_expanded_msgs.insert(msg_id);
        }
        app.sync_ai_view(ui)
    });
    bind!(on_ai_compact_session, || |app, ui| {
        app.start_ai_compact(ui)
    });
    bind!(on_ai_reset_summary, || |app, ui| {
        if app.ai_active_session > 0 {
            app.db.set_ai_session_compaction(app.ai_active_session, "", 0)?;
        }
        app.sync_ai_view(ui)?;
        app.info(ui, "Ringkasan memori direset.", false);
        Ok(())
    });
    bind!(on_ai_approve_tool, |ok| |app, ui| {
        app.resolve_pending_ai_tool(ui, ok)
    });
    bind!(on_ai_apply_preset, |preset| |app, ui| {
        let (prov, ep, model) = match preset.as_str() {
            "gemini" => (ai::PROVIDER_GEMINI, ai::default_endpoint(ai::PROVIDER_GEMINI), ai::default_model(ai::PROVIDER_GEMINI)),
            "anthropic" => (ai::PROVIDER_ANTHROPIC, ai::default_endpoint(ai::PROVIDER_ANTHROPIC), ai::default_model(ai::PROVIDER_ANTHROPIC)),
            "openrouter" => (ai::PROVIDER_OPENAI, "https://openrouter.ai/api/v1/chat/completions", "openai/gpt-4o-mini"),
            "groq" => (ai::PROVIDER_OPENAI, "https://api.groq.com/openai/v1/chat/completions", "llama-3.3-70b-versatile"),
            "ollama" => (ai::PROVIDER_OPENAI, "http://localhost:11434/v1/chat/completions", "llama3.2"),
            _ => (ai::PROVIDER_OPENAI, ai::default_endpoint(ai::PROVIDER_OPENAI), ai::default_model(ai::PROVIDER_OPENAI)),
        };
        ui.set_ai_provider(prov);
        ui.set_ai_endpoint(ep.into());
        ui.set_ai_model(model.into());
        ui.set_ai_cfg_context_auto_label(
            format!("Auto: {}", ai::format_tokens(ai::infer_context_window(model) as i64)).into(),
        );
        ui.set_ai_cfg_status("".into());
        let _ = app;
        Ok(())
    });
    bind!(on_ai_save_config, || |app, ui| {
        let mut next_ai = ai::AiOptions {
            provider: ui.get_ai_provider(),
            endpoint: ui.get_ai_endpoint().to_string(),
            model: ui.get_ai_model().to_string(),
            api_key: ui.get_ai_api_key().to_string(),
            system_prompt: ui.get_ai_system_prompt().to_string(),
            allow_notes: ui.get_ai_allow_notes(),
            allow_keylogs: ui.get_ai_allow_keylogs(),
            allow_network: ui.get_ai_allow_network(),
            confirm_destructive: ui.get_ai_confirm_destructive(),
            context_window: ui.get_ai_cfg_context_window().trim().parse::<u32>().unwrap_or(0),
            temperature: ui.get_ai_cfg_temperature().trim().parse::<f32>().unwrap_or(0.4),
            max_steps: ui.get_ai_cfg_max_steps().trim().parse::<u32>().unwrap_or(10),
        };
        next_ai.normalize();
        if let Err(e) = ai::validate_endpoint(&next_ai.endpoint) {
            ui.set_ai_cfg_error(true);
            ui.set_ai_cfg_status(e.into());
            return Ok(());
        }
        let mut prefs = app.prefs.clone();
        prefs.ai = next_ai;
        prefs.write(&app.dir)?;
        app.prefs = prefs;
        ui.set_ai_config_open(false);
        app.sync_ai_settings(ui);
        app.sync_ai_view(ui)?;
        app.info(ui, "Pengaturan Asisten AI disimpan.", false);
        Ok(())
    });
    bind!(on_ai_test_config, || |app, ui| {
        let mut opts = ai::AiOptions {
            provider: ui.get_ai_provider(),
            endpoint: ui.get_ai_endpoint().to_string(),
            model: ui.get_ai_model().to_string(),
            api_key: ui.get_ai_api_key().to_string(),
            system_prompt: ui.get_ai_system_prompt().to_string(),
            allow_notes: ui.get_ai_allow_notes(),
            allow_keylogs: ui.get_ai_allow_keylogs(),
            allow_network: ui.get_ai_allow_network(),
            confirm_destructive: ui.get_ai_confirm_destructive(),
            context_window: ui.get_ai_cfg_context_window().trim().parse::<u32>().unwrap_or(0),
            temperature: ui.get_ai_cfg_temperature().trim().parse::<f32>().unwrap_or(0.4),
            max_steps: ui.get_ai_cfg_max_steps().trim().parse::<u32>().unwrap_or(10),
        };
        opts.normalize();
        if let Err(e) = ai::validate_endpoint(&opts.endpoint) {
            ui.set_ai_cfg_error(true);
            ui.set_ai_cfg_status(e.into());
            return Ok(());
        }
        ui.set_ai_cfg_busy(true);
        ui.set_ai_cfg_error(false);
        ui.set_ai_cfg_status("Menguji koneksi ke endpoint…".into());
        app.ai_test_rx = Some(ai::spawn_test_connection(opts));
        Ok(())
    });
    bind!(on_ai_toggle_privacy, |which| |app, ui| {
        let mut prefs = app.prefs.clone();
        match which.as_str() {
            "notes" => prefs.ai.allow_notes = !prefs.ai.allow_notes,
            "keylogs" => prefs.ai.allow_keylogs = !prefs.ai.allow_keylogs,
            "network" => {
                prefs.ai.allow_network = !prefs.ai.allow_network;
                app.net.access_gen = app.net.access_gen.wrapping_add(1);
                app.net.pending_disclosure = None;
                ui.set_net_disclosure_open(false);
                ui.set_net_disc_snippet("".into());
            }
            "confirm" => prefs.ai.confirm_destructive = !prefs.ai.confirm_destructive,
            _ => {}
        }
        prefs.write(&app.dir)?;
        app.prefs = prefs;
        app.sync_ai_settings(ui);
        Ok(())
    });
    // Network & Hotspot callbacks (Page 16)
    bind!(on_net_refresh, || |app, ui| {
        if app.net.sessions.active_count() == 0 {
            app.net.sync_service("manual_refresh");
        }
        app.request_network_sample();
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_update_service, || |app, ui| {
        if app.net_svc_update_rx.is_some() {
            return Ok(());
        }
        let sid = network::windows_net::current_user_sid_string();
        if !updater::valid_owner_sid(&sid) {
            app.info(ui, "SID pengguna Windows tidak valid.", true);
            return Ok(());
        }
        let update_required = app.net.service_error.to_ascii_lowercase().contains("protokol");
        if (update_required || !updater::service_binary_installed())
            && updater::find_bundled_service().is_none()
        {
            app.info(
                ui,
                "Biner layanan belum tersedia di folder aplikasi. Perbarui Sorela lewat Pengaturan atau install-shortcut.ps1.",
                true,
            );
            return Ok(());
        }
        ui.set_net_service_updating(true);
        app.info(
            ui,
            "Memeriksa layanan jaringan Windows…",
            false,
        );
        app.net_svc_update_rx = Some(updater::spawn_service_update(
            app.dir.clone(),
            sid,
            update_required,
        ));
        Ok(())
    });
    bind!(on_net_tab_changed, |_tab| |app, ui| {
        ui.set_net_proto_popover_open(false);
        ui.set_net_activity_drawer_open(false);
        ui.set_net_drawer_domain_id(-1);
        ui.set_net_drawer_flow_id("".into());
        ui.set_net_history_menu_sid("".into());
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_toggle_laptop, || |app, ui| {
        let mut prefs = app.prefs.clone();
        prefs.network_monitor_enabled = !prefs.network_monitor_enabled;
        prefs.write(&app.dir)?;
        app.prefs = prefs;
        app.net.set_laptop_monitor(app.prefs.network_monitor_enabled);
        app.request_network_sample();
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_toggle_hotspot, || |app, ui| {
        let target = app.net.hotspot.state != Some(network::core::HotspotState::On);
        match app.net.toggle_hotspot(target) {
            Ok(()) => {
                app.sync_network_ui(ui);
            }
            Err(e) => {
                app.sync_network_ui(ui);
                app.info(ui, &e, true);
            }
        }
        Ok(())
    });
    bind!(on_net_open_win_hotspot, || |_app, _ui| {
        network::windows_net::open_windows_hotspot_settings();
        Ok(())
    });
    bind!(on_net_stop_recording, || |app, ui| {
        app.net.stop_all_recording("user_stop");
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_request_consent, |cid| |app, ui| {
        match app.net.open_consent_for_client(cid.as_str()) {
            Ok(pend) => {
                ui.set_net_consent_name(pend.display_name.into());
                ui.set_net_consent_meta(
                    format!(
                        "{} · {}",
                        pend.ip.as_deref().unwrap_or("IP tidak tersedia"),
                        pend.mac.as_deref().unwrap_or("MAC tidak tersedia")
                    )
                    .into(),
                );
                ui.set_net_consent_open(true);
            }
            Err(e) => app.info(ui, &e, true),
        }
        Ok(())
    });
    bind!(on_net_confirm_consent, || |app, ui| {
        ui.set_net_consent_open(false);
        match app.net.confirm_pending_consent() {
            Ok(_) => {
                app.sync_network_ui(ui);
                app.info(ui, &app.net.last_status_msg.clone(), false);
            }
            Err(e) => app.info(ui, &e, true),
        }
        Ok(())
    });
    bind!(on_net_cancel_consent, || |app, ui| {
        app.net.pending_consent = None;
        ui.set_net_consent_open(false);
        app.info(ui, "Izin dibatalkan. Tidak ada data terperinci yang direkam.", false);
        Ok(())
    });
    bind!(on_net_revoke_client, |cid| |app, ui| {
        app.net.revoke_client_consent(cid.as_str());
        app.sync_network_ui(ui);
        app.info(ui, &app.net.last_status_msg.clone(), false);
        Ok(())
    });
    bind!(on_net_select_packet, |pkt_id| |app, ui| {
        app.show_packet_detail(ui, pkt_id, 4096);
        Ok(())
    });
    bind!(on_net_toggle_dissect_layer, |lid| |app, ui| {
        let s = lid.to_string();
        if !app.net_expanded_layers.remove(&s) {
            app.net_expanded_layers.insert(s);
        }
        app.render_dissect_tree(ui);
        Ok(())
    });
    bind!(on_net_select_dissect_row, |off, len| |_app, ui| {
        if len > 0 {
            ui.set_net_selected_pkt_range(format!("Offset 0x{off:04X} · {len} byte").into());
        } else {
            ui.set_net_selected_pkt_range("".into());
        }
        Ok(())
    });
    bind!(on_net_open_packet_modal, |pkt_id| |app, ui| {
        if pkt_id > 0 {
            app.show_packet_detail(ui, pkt_id, 16_384);
            if app.net_active_detail.is_some() {
                ui.set_net_pkt_modal_open(true);
            }
        }
        Ok(())
    });
    bind!(on_net_close_packet_modal, || |_app, ui| {
        ui.set_net_pkt_modal_open(false);
        Ok(())
    });
    bind!(on_net_load_full_hex, || |app, ui| {
        let pid = ui.get_net_selected_pkt_id();
        if pid > 0 {
            app.show_packet_detail(ui, pid, 65_536);
        }
        Ok(())
    });
    bind!(on_net_copy_packet_hex, || |app, ui| {
        let hex = ui.get_net_selected_pkt_hex().to_string();
        if !hex.is_empty() {
            app.native.copy(&hex)?;
            app.info(ui, "HEX/ASCII paket disalin.", false);
        }
        Ok(())
    });
    bind!(on_net_copy_packet_summary, || |app, ui| {
        let txt = format!(
            "{}\n{}\n{}",
            ui.get_net_selected_pkt_title(),
            ui.get_net_selected_pkt_len_label(),
            ui.get_net_selected_pkt_notes()
        );
        app.native.copy(txt.trim())?;
        app.info(ui, "Ringkasan paket disalin.", false);
        Ok(())
    });
    bind!(on_net_filter_packet_flow, |fk| |app, ui| {
        app.net_flow_key = fk.to_string();
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_clear_flow_filter, || |app, ui| {
        app.net_flow_key.clear();
        app.net_session_filter.clear();
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_toggle_proto_filter, |proto| |app, ui| {
        let p = proto.trim().to_string();
        if p.eq_ignore_ascii_case("Semua") || p.is_empty() {
            app.net_selected_protos.clear();
        } else if let Some(pos) = app
            .net_selected_protos
            .iter()
            .position(|x| x.eq_ignore_ascii_case(&p))
        {
            app.net_selected_protos.remove(pos);
        } else {
            app.net_selected_protos.push(p);
        }
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_reset_filters, || |app, ui| {
        app.net_selected_protos.clear();
        app.net_flow_key.clear();
        app.net_session_filter.clear();
        app.net.last_search_query.clear();
        ui.set_net_query("".into());
        ui.set_net_proto("".into());
        ui.set_net_flow_state_filter("".into());
        ui.set_net_flow_source_filter("".into());
        ui.set_net_domain_evidence_filter("".into());
        ui.set_net_domain_conf_filter("".into());
        ui.set_net_history_source_filter("".into());
        ui.set_net_proto_popover_open(false);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_open_domain_detail, |dom_id| |app, ui| {
        if let Some(d) = app.net_domains_cache.iter().find(|x| x.id == dom_id as i64).cloned() {
            let ev = network::core::EvidenceKind::from_raw(&d.evidence_kind);
            let tone = match ev.as_str() {
                "sni" => 1,
                "http_host" => 2,
                "dns" => 4,
                _ => 0,
            };
            let explain = match ev.as_str() {
                "sni" => "Nama server TLS (SNI) terlihat langsung saat perangkat memulai koneksi terenkripsi. Isi halaman dan pesan HTTPS tetap terenkripsi penuh.",
                "http_host" => "Header HTTP Host terlihat langsung karena HTTP tidak terenkripsi. Cookie dan Authorization otomatis disamarkan di tampilan terstruktur.",
                "dns" => "Pertanyaan DNS adalah perkiraan situs yang diminta sebelum koneksi dibuat. Satu alamat IP bisa dipakai oleh banyak layanan sekaligus.",
                _ => "Tidak ada nama domain yang terlihat (mis. akses langsung ke IP atau DNS terenkripsi).",
            };
            app.net_drawer_kind = 0;
            app.net_drawer_sid.clear();
            app.net_drawer_target = d.domain.clone();
            let conf_label = match d.confidence.to_ascii_lowercase().as_str() {
                "terlihat" => "Terlihat pasti",
                "perkiraan" => "Perkiraan dari DNS",
                "tidak terlihat" => "Domain tidak terlihat",
                _ => d.confidence.as_str(),
            };
            ui.set_net_drawer_domain_id(d.id as i32);
            ui.set_net_drawer_flow_id("".into());
            ui.set_net_drawer_title(d.domain.as_str().into());
            ui.set_net_drawer_badge(ev.label_id().into());
            ui.set_net_drawer_badge_tone(tone);
            ui.set_net_drawer_k1("PERANGKAT".into());
            ui.set_net_drawer_v1(d.source_label.as_str().into());
            ui.set_net_drawer_k2("WAKTU TERAMATI".into());
            ui.set_net_drawer_v2(store::local_time(d.observed_at, "%d/%m/%Y %H:%M:%S").into());
            ui.set_net_drawer_k3("TINGKAT KEPASTIAN".into());
            ui.set_net_drawer_v3(conf_label.into());
            ui.set_net_drawer_k4("SUMBER BUKTI".into());
            ui.set_net_drawer_v4(ev.label_id().into());
            ui.set_net_drawer_explain(explain.into());
            ui.set_net_drawer_action_label("Lihat paket terkait →".into());
            ui.set_net_activity_drawer_open(true);
        }
        Ok(())
    });
    bind!(on_net_open_flow_detail, |fid| |app, ui| {
        if let Some(f) = app.net_flows_cache.iter().find(|x| x.flow_id == fid.as_str()).cloned() {
            let ap = if f.app_proto.is_empty() {
                network::dissect::infer_app_proto_from_ports(&f.proto, f.local_port, f.remote_port).to_string()
            } else {
                f.app_proto.clone()
            };
            let remote = if f.remote_ip.contains(':') {
                format!("[{}]:{}", f.remote_ip, f.remote_port)
            } else if f.remote_port == 0 && f.remote_ip == "*" {
                "Tujuan UDP belum diketahui".to_owned()
            } else {
                format!("{}:{}", f.remote_ip, f.remote_port)
            };
            let fk = if f.remote_ip == "*" {
                String::new()
            } else {
                format!("{}:{}|{}:{}", f.local_ip, f.local_port, f.remote_ip, f.remote_port)
            };
            let rx_l = f.rx_bytes.map(network::core::format_bytes_dec).unwrap_or_else(|| "—".into());
            let tx_l = f.tx_bytes.map(network::core::format_bytes_dec).unwrap_or_else(|| "—".into());
            let active = f.quality == "live_table" || app.net.sessions.active_sessions.contains_key(&f.session_id);
            app.net_drawer_kind = 1;
            app.net_drawer_sid = f.session_id.clone();
            app.net_drawer_target = fk;
            ui.set_net_drawer_domain_id(-1);
            ui.set_net_drawer_flow_id(f.flow_id.as_str().into());
            ui.set_net_drawer_title(
                if !f.domain_hint.is_empty() { f.domain_hint.as_str() } else { remote.as_str() }.into(),
            );
            ui.set_net_drawer_badge(if active { "Aktif" } else { "Selesai" }.into());
            ui.set_net_drawer_badge_tone(if active { 1 } else { 0 });
            ui.set_net_drawer_k1("PERANGKAT & APLIKASI".into());
            ui.set_net_drawer_v1(
                format!(
                    "{} · {}",
                    f.source_label,
                    f.app_name.as_deref().unwrap_or(if f.source_kind == "hotspot_client" { "Aplikasi tidak diketahui" } else { "Tidak dikenali" })
                )
                .into(),
            );
            ui.set_net_drawer_k2("ALAMAT TUJUAN".into());
            ui.set_net_drawer_v2(remote.into());
            ui.set_net_drawer_k3("PROTOKOL".into());
            ui.set_net_drawer_v3(if ap != f.proto { format!("{ap} (via {})", f.proto) } else { f.proto.clone() }.into());
            ui.set_net_drawer_k4("DATA & WAKTU".into());
            ui.set_net_drawer_v4(format!("↓ {rx_l} · ↑ {tx_l} · {}", store::local_time(f.ended_at, "%d/%m %H:%M:%S")).into());
            ui.set_net_drawer_explain(
                "Menampilkan metadata koneksi langsung dari adaptor lokal atau sesi yang diizinkan. Konten terenkripsi tidak pernah dibuka.".into(),
            );
            ui.set_net_drawer_action_label("Lihat paket aliran ini →".into());
            ui.set_net_activity_drawer_open(true);
        }
        Ok(())
    });
    bind!(on_net_open_drawer_packets, || |app, ui| {
        ui.set_net_activity_drawer_open(false);
        app.net_selected_protos.clear();
        if app.net_drawer_kind == 1 && !app.net_drawer_target.is_empty() {
            app.net_session_filter = app.net_drawer_sid.clone();
            app.net_flow_key = app.net_drawer_target.clone();
            ui.set_net_query("".into());
        } else {
            app.net_session_filter.clear();
            app.net_flow_key.clear();
            ui.set_net_query(app.net_drawer_target.clone().into());
        }
        ui.set_net_inspector_tab(0);
        ui.set_net_archive_mode(1);
        ui.set_net_tab(3);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_open_flow_packets, |sid, fk| |app, ui| {
        app.net_session_filter = sid.to_string();
        app.net_flow_key = fk.to_string();
        app.net_selected_protos.clear();
        ui.set_net_query("".into());
        ui.set_net_inspector_tab(0);
        ui.set_net_archive_mode(1);
        ui.set_net_tab(3);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_open_domain_packets, |dom| |app, ui| {
        let s = dom.trim().to_string();
        app.net_flow_key.clear();
        app.net_session_filter.clear();
        let is_proto = network::dissect::KNOWN_APP_PROTOS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(&s))
            || s.eq_ignore_ascii_case("Lainnya");
        if is_proto {
            app.net_selected_protos = vec![s];
            ui.set_net_query("".into());
        } else {
            app.net_selected_protos.clear();
            ui.set_net_query(s.into());
        }
        ui.set_net_inspector_tab(0);
        ui.set_net_archive_mode(1);
        ui.set_net_tab(3);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_open_session_packets, |sid| |app, ui| {
        app.net_flow_key.clear();
        app.net_selected_protos.clear();
        app.net_session_filter = sid.to_string();
        ui.set_net_query("".into());
        ui.set_net_inspector_tab(0);
        ui.set_net_archive_mode(1);
        ui.set_net_tab(3);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_open_device_packets, |dev| |app, ui| {
        app.net_flow_key.clear();
        app.net_session_filter.clear();
        app.net_selected_protos.clear();
        ui.set_net_query(dev);
        ui.set_net_inspector_tab(0);
        ui.set_net_archive_mode(1);
        ui.set_net_tab(3);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_open_device_activity, |src| |app, ui| {
        ui.set_net_flow_source_filter(src);
        ui.set_net_query("".into());
        ui.set_net_activity_drawer_open(false);
        ui.set_net_activity_mode(1);
        ui.set_net_tab(2);
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_toggle_session_select, |sid| |app, ui| {
        let s = sid.to_string();
        if !app.net_selected_sessions.remove(&s) {
            app.net_selected_sessions.insert(s);
        }
        app.render_net_history_ui(ui);
        Ok(())
    });
    bind!(on_net_clear_session_select, || |app, ui| {
        app.net_selected_sessions.clear();
        app.render_net_history_ui(ui);
        Ok(())
    });
    bind!(on_net_load_more, |tab| |app, ui| {
        app.sync_network_ui_load_more(ui, tab);
        Ok(())
    });
    bind!(on_net_revoke_read, |sid| |app, ui| {
        app.net.revoke_session_read_access(sid.as_str());
        app.clear_network_evidence(ui);
        app.sync_network_ui(ui);
        app.info(ui, "Akses file sesi dikunci.", false);
        Ok(())
    });
    bind!(on_net_delete_single_session, |sid| |app, ui| {
        match app.net.delete_data(Some(sid.as_str()), true, true) {
            Ok(_) => {
                app.clear_network_evidence(ui);
                app.sync_network_ui(ui);
                app.info(ui, "Sesi dihapus dari penyimpanan lokal.", false);
            }
            Err(e) => app.info(ui, &e, true),
        }
        Ok(())
    });
    bind!(on_net_export_pcapng, || |app, ui| {
        let name = format!("sorela-capture-{}.pcapng", Local::now().format("%Y%m%d-%H%M%S"));
        if let Some(dest) = native::pick_any_file_save_path(&name, "pcapng")? {
            let selected: Vec<String> = app.net_selected_sessions.iter().cloned().collect();
            match app.net.start_export_sessions(selected, std::path::PathBuf::from(dest)) {
                Ok(()) => app.info(ui, "Menyiapkan ekspor PCAPNG…", false),
                Err(e) => app.info(ui, &e, true),
            }
        }
        Ok(())
    });
    bind!(on_net_open_delete, || |_app, ui| {
        ui.set_net_delete_open(true);
        Ok(())
    });
    bind!(on_net_delete_exec, |pkts, meta| |app, ui| {
        ui.set_net_delete_open(false);
        match app.net.delete_data(None, pkts, meta) {
            Ok(rep) => {
                app.clear_network_evidence(ui);
                app.sync_network_ui(ui);
                app.info(
                    ui,
                    &format!("Dihapus: {} file paket, {} sesi.", rep.files_removed, rep.sessions_affected),
                    false,
                );
            }
            Err(e) => app.info(ui, &e, true),
        }
        Ok(())
    });
    bind!(on_net_delete_cancel, || |_app, ui| {
        ui.set_net_delete_open(false);
        Ok(())
    });
    bind!(on_net_filter_changed, || |app, ui| {
        app.net.last_search_query = ui.get_net_query().to_string();
        if app.effective_backend_tab(ui) == 1 {
            let single = ui.get_net_proto().to_string();
            app.net_selected_protos = if single.trim().is_empty() {
                Vec::new()
            } else {
                vec![single]
            };
        }
        app.sync_network_ui(ui);
        Ok(())
    });
    bind!(on_net_ask_ai, |prompt| |app, ui| {
        app.open_net_ai_disclosure(ui, prompt.as_str());
        Ok(())
    });
    bind!(on_net_disc_summary_only, || |app, ui| {
        app.net.pending_disclosure = None;
        ui.set_net_disclosure_open(false);
        ui.set_net_disc_snippet("".into());
        let p = std::mem::take(&mut app.net_pending_ai_prompt);
        if !p.is_empty() {
            ui.invoke_navigate(13);
            let _ = app.start_ai_turn(ui, &p, false);
        }
        Ok(())
    });
    bind!(on_net_disc_cancel, || |app, ui| {
        app.net.pending_disclosure = None;
        app.net_pending_ai_prompt.clear();
        ui.set_net_disclosure_open(false);
        ui.set_net_disc_snippet("".into());
        Ok(())
    });
    bind!(on_net_disc_send_once, || |app, ui| {
        ui.set_net_disclosure_open(false);
        ui.set_net_disc_snippet("".into());
        let base_p = std::mem::take(&mut app.net_pending_ai_prompt);
        if let Some(mut disc) = app.net.pending_disclosure.take() {
            match disc.consume_once(
                app.prefs.ai.provider_label(),
                &app.prefs.ai.model,
                &app.prefs.ai.endpoint,
                app.net.access_gen,
            ) {
                Ok(snippet) => {
                    let id=ui.get_net_selected_pkt_id();
                    if !app.prefs.ai.allow_network || id<=0 ||
                        app.net.packet_detail(id as i64).is_none_or(|d|d.raw_bytes_len==0) {
                        app.info(ui,"Akses berubah atau paket sudah tidak tersedia.",true);
                    } else {
                        ui.invoke_navigate(13);
                        app.start_ai_request(ui,&base_p,false,Some(snippet))?;
                    }
                }
                Err(e) => app.info(ui, &e, true),
            }
        }
        Ok(())
    });
    bind!(on_keylog_copy_text, |txt| |app, ui| {
        if !txt.is_empty() {
            app.native.copy(&txt)?;
            app.info(ui, "Teks ketikan disalin.", false);
        }
        Ok(())
    });
    bind!(on_keylog_export_csv, || |app, ui| {
        app.flush_keylogs(ui)?;
        let day_str = app.day.clone();
        let day_filter = if ui.get_keylog_range() == 0 {
            Some(day_str.as_str())
        } else {
            None
        };
        let rows = app
            .db
            .query_keylogs(day_filter, ui.get_keylog_filter().as_str(), 5000)?;
        let csv = store::keylogs_to_csv(&rows);
        let name = format!("sorela-ketikan-{day_str}.csv");
        if let Some(dest) = native::pick_csv_save_path(&name)? {
            std::fs::write(&dest, csv)?;
            app.info(ui, "Log ketikan CSV berhasil disimpan.", false);
        }
        Ok(())
    });
    bind!(on_keylog_clear, || |app, ui| {
        app.flush_keylogs(ui)?;
        let stats = app.db.keylog_stats(&app.day)?;
        let all_scope = ui.get_keylog_range() == 1;
        let count = if all_scope { stats.total_count } else { stats.today_count };
        if count == 0 {
            app.info(ui, "Belum ada riwayat ketikan untuk dihapus.", false);
            return Ok(());
        }
        let msg = if all_scope {
            format!(
                "Hapus SEMUA ({count}) riwayat ketikan yang tersimpan di SQLite?\nTindakan ini tidak bisa dibatalkan."
            )
        } else {
            format!(
                "Hapus semua {count} catatan ketikan hari ini dari SQLite?\nTindakan ini tidak bisa dibatalkan."
            )
        };
        ui.set_warning(msg.into());
        app.confirm = Some(ConfirmAction::ClearKeylogs {
            day_filter: if all_scope { None } else { Some(app.day.clone()) },
        });
        ui.set_popup(2);
        Ok(())
    });
    bind!(on_disk_trash_selected, || |app, ui| {
        let p = ui.get_disk_selected_path().to_string();
        if !p.is_empty() {
            let short: String = p.chars().take(90).collect();
            ui.set_warning(
                format!("Pindahkan “{short}” ke Recycle Bin? Anda tetap bisa memulihkannya dari Recycle Bin.").into(),
            );
            app.confirm = Some(ConfirmAction::TrashDiskPath(p));
            ui.set_popup(2);
        }
        Ok(())
    });
    bind!(on_disk_filter_changed, |s| |app, ui| {
        app.sync_disk_files(ui, s.as_str());
        Ok(())
    });
    let weak = ui.as_weak();
    ui.on_reminder_preset(move |p| {
        if let Some(ui) = weak.upgrade() {
            ui.set_draft_due_text(store::preset_alarm_str(p.as_str()).into());
            ui.set_draft_dirty(true);
        }
    });
    let weak = ui.as_weak();
    ui.on_reminder_shift(move |days, mins| {
        if let Some(ui) = weak.upgrade() {
            let next = store::shift_alarm_str(ui.get_draft_due_text().as_str(), i64::from(days), i64::from(mins));
            ui.set_draft_due_text(next.into());
            ui.set_draft_dirty(true);
        }
    });
    let weak = ui.as_weak();
    ui.on_toggle_draft_remind(move || {
        if let Some(ui) = weak.upgrade() {
            let next = !ui.get_draft_remind();
            ui.set_draft_remind(next);
            if next && !ui.get_draft_due_text().contains(':') {
                ui.set_draft_due_text(store::preset_alarm_str("15").into());
            } else if !next && ui.get_draft_due_text().contains(':') {
                let d: String = ui.get_draft_due_text().chars().take(10).collect();
                ui.set_draft_due_text(d.into());
            }
            ui.set_draft_dirty(true);
        }
    });
    let weak = ui.as_weak();
    let st_due = state.clone();
    ui.on_task_due_preset(move |p| {
        if let (Some(ui), Ok(app)) = (weak.upgrade(), st_due.try_borrow()) {
            let val = match p.as_str() {
                "today" => app.day.clone(),
                "tomorrow" => store::shift_day_iso(&app.day, 1),
                "+3" | "+3h" => store::shift_day_iso(&app.day, 3),
                _ => {
                    ui.set_draft_remind(false);
                    String::new()
                }
            };
            ui.set_draft_due_text(val.into());
            ui.set_draft_dirty(true);
        }
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_draft_edited(move || {
            if let (Some(ui), Ok(app)) = (weak.upgrade(), state.try_borrow()) {
                if matches!(ui.get_edit_kind(), TASK | NOTE | ALARM) {
                    ui.set_draft_dirty(true);
                    ui.set_confirm_discard(false);
                    app.sync_note_meta(&ui);
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_note_preview_toggle(move || {
            if let (Some(ui), Ok(app)) = (weak.upgrade(), state.try_borrow()) {
                let next = !ui.get_note_preview();
                ui.set_note_preview(next);
                app.sync_note_meta(&ui);
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_note_insert(move |kind| {
            if let (Some(ui), Ok(app)) = (weak.upgrade(), state.try_borrow()) {
                let updated = insert_note_snippet(ui.get_draft_body().as_str(), kind.as_str());
                ui.set_draft_body(updated.into());
                ui.set_note_preview(false);
                ui.set_draft_dirty(true);
                ui.set_confirm_discard(false);
                app.sync_note_meta(&ui);
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_note_toggle_check(move |idx| {
            if let (Some(ui), Ok(app)) = (weak.upgrade(), state.try_borrow()) {
                let updated = toggle_note_checkbox(ui.get_draft_body().as_str(), idx.max(0) as usize);
                ui.set_draft_body(updated.into());
                ui.set_draft_dirty(true);
                app.sync_note_meta(&ui);
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_note_attempt_close(move || {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                let in_note = ui.get_rich_note_open()
                    || (ui.get_popup() == 1 && matches!(ui.get_edit_kind(), TASK | NOTE | ALARM));
                if in_note && ui.get_draft_dirty() {
                    ui.set_confirm_discard(true);
                } else {
                    app.close_rich_note(&ui, true);
                }
            }
        });
    }
    // Rich Note Editor callbacks
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_doc_select_block(move |idx| {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                let target = idx.max(0) as usize;
                if target < app.note_doc.blocks.len() && app.note_active_block != target {
                    app.note_active_block = target;
                    app.sync_active_fmt_ui(&ui);
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_doc_text_edited(move |idx, text| {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                let target = idx.max(0) as usize;
                if let Some(b) = app.note_doc.blocks.get_mut(target) {
                    b.text = text.to_string();
                    ui.set_draft_dirty(true);
                    ui.set_confirm_discard(false);
                    app.sync_active_fmt_ui(&ui);
                }
            }
        });
    }
    bind!(on_doc_toggle_check, |idx| |app, ui| {
        if let Some(b) = app.note_doc.blocks.get_mut(idx.max(0) as usize) {
            b.checked = !b.checked;
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_block_enter, |idx| |app, ui| {
        let cur = idx.max(0) as usize;
        if let Some(b) = app.note_doc.blocks.get(cur).cloned() {
            let next_blk = match b.kind {
                doc::KIND_BULLET => doc::DocBlock::bullet(""),
                doc::KIND_CHECK => doc::DocBlock::check("", false),
                _ => doc::DocBlock {
                    font_family: b.font_family,
                    font_size: if matches!(b.kind, doc::KIND_HEADING | doc::KIND_SUBHEADING) {
                        13
                    } else {
                        b.font_size
                    },
                    align: b.align,
                    ..doc::DocBlock::paragraph("")
                },
            };
            let pos = (cur + 1).min(app.note_doc.blocks.len());
            app.note_doc.blocks.insert(pos, next_blk);
            app.note_active_block = pos;
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_add_block, |kind| |app, ui| {
        let blk = match kind {
            doc::KIND_HEADING => doc::DocBlock::heading(""),
            doc::KIND_SUBHEADING => doc::DocBlock::subheading(""),
            doc::KIND_BULLET => doc::DocBlock::bullet(""),
            doc::KIND_CHECK => doc::DocBlock::check("", false),
            _ => doc::DocBlock::paragraph(""),
        };
        let pos = (app.note_active_block + 1).min(app.note_doc.blocks.len());
        app.note_doc.blocks.insert(pos, blk);
        app.note_active_block = pos;
        ui.set_draft_dirty(true);
        ui.set_confirm_discard(false);
        app.sync_doc_ui(ui);
        Ok(())
    });
    bind!(on_doc_move_block, |idx, delta| |app, ui| {
        let cur = idx.max(0) as usize;
        let len = app.note_doc.blocks.len();
        let dst = cur as i32 + delta;
        if cur < len && dst >= 0 && (dst as usize) < len {
            let dst_u = dst as usize;
            app.note_doc.blocks.swap(cur, dst_u);
            app.note_active_block = dst_u;
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_remove_block, |idx| |app, ui| {
        let cur = idx.max(0) as usize;
        if cur < app.note_doc.blocks.len() {
            let removed = app.note_doc.blocks.remove(cur);
            if removed.att_id > 0 && app.note_pending_atts.contains(&removed.att_id) {
                app.note_pending_atts.retain(|&id| id != removed.att_id);
                if let Ok(Some(stored)) = app.db.delete_attachment(removed.att_id) {
                    attach::remove_stored_file(&app.dir, &stored);
                }
                app.note_thumb_cache.remove(&removed.att_id);
            }
            app.note_doc.ensure_non_empty();
            app.note_active_block = cur.min(app.note_doc.blocks.len().saturating_sub(1));
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_cycle_font, || |app, ui| {
        if let Some(b) = app.note_doc.blocks.get_mut(app.note_active_block) {
            b.font_family = doc::NoteDoc::next_font(&b.font_family);
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_step_size, |delta| |app, ui| {
        if let Some(b) = app.note_doc.blocks.get_mut(app.note_active_block) {
            b.font_size = doc::NoteDoc::step_size(b.font_size, delta);
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_toggle_fmt, |flag| |app, ui| {
        if let Some(b) = app.note_doc.blocks.get_mut(app.note_active_block) {
            match flag.as_str() {
                "b" => b.bold = !b.bold,
                "i" => b.italic = !b.italic,
                "u" => b.underline = !b.underline,
                "s" => b.strike = !b.strike,
                _ => return Ok(()),
            }
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_set_align, |align| |app, ui| {
        if let Some(b) = app.note_doc.blocks.get_mut(app.note_active_block) {
            b.align = align.clamp(0, 2);
            ui.set_draft_dirty(true);
            app.sync_doc_ui(ui);
        }
        Ok(())
    });
    bind!(on_doc_add_image, || |app, ui| {
        if let Some(path) = native::pick_image_open_path()? {
            app.attach_local_file(ui, &path, true)?;
        }
        Ok(())
    });
    bind!(on_doc_paste_image, || |app, ui| {
        let vaulted = ui.get_draft_vaulted();
        let key_opt = if vaulted { app.vault_key.as_ref() } else { None };
        if vaulted && key_opt.is_none() {
            ui.set_note_form_error("Buka atau atur password Vault terlebih dahulu.".into());
            return Err("Vault belum terbuka.".into());
        }
        let Some(png) = attach::read_clipboard_image_png()? else {
            return Err("Tidak ada gambar di clipboard Windows.".into());
        };
        let name = format!("clipboard-{}.png", Local::now().format("%Y%m%d-%H%M%S"));
        let (name, ext, stored, size, enc) = attach::store_bytes(&app.dir, &name, &png, key_opt)?;
        let att_id = app.db.add_attachment(0, &name, &ext, size, &stored, enc)?;
        app.note_pending_atts.push(att_id);
        let pos = (app.note_active_block + 1).min(app.note_doc.blocks.len());
        app.note_doc.blocks.insert(pos, doc::DocBlock::image(att_id, &name));
        app.note_active_block = pos;
        ui.set_draft_dirty(true);
        ui.set_note_form_error("".into());
        app.sync_doc_ui(ui);
        app.info(ui, "Gambar ditempel dari clipboard.", false);
        Ok(())
    });
    bind!(on_doc_add_file, || |app, ui| {
        if let Some(path) = native::pick_any_file_open_path()? {
            app.attach_local_file(ui, &path, false)?;
        }
        Ok(())
    });
    bind!(on_doc_preview_att, |att_id| |app, ui| app.open_attachment_preview(ui, att_id));
    bind!(on_doc_open_att, |att_id| |app, _ui| app.open_attachment_external(att_id));
    bind!(on_doc_copy_att_image, |att_id| |app, ui| app.copy_attachment_image(ui, att_id));
    bind!(on_doc_save_att_as, |att_id| |app, ui| app.save_attachment_as(ui, att_id));
    bind!(on_att_preview_copy_image, || |app, ui| {
        if let Some(id) = app.att_preview_id {
            app.copy_attachment_image(ui, id)?;
        }
        Ok(())
    });
    bind!(on_att_preview_open_external, || |app, _ui| {
        if let Some(id) = app.att_preview_id {
            app.open_attachment_external(id)?;
        }
        Ok(())
    });
    bind!(on_att_preview_save_as, || |app, ui| {
        if let Some(id) = app.att_preview_id {
            app.save_attachment_as(ui, id)?;
        }
        Ok(())
    });
    bind!(on_att_preview_close, || |app, ui| {
        app.att_preview_id = None;
        ui.set_att_preview_open(false);
        ui.set_att_preview_image(slint::Image::default());
        ui.set_att_preview_text("".into());
        Ok(())
    });
    // Vault modal callbacks
    bind!(on_open_vault_modal, |mode| |app, ui| {
        app.vault_pending_save = false;
        app.vault_pending_toggle = false;
        app.open_vault_modal(ui, mode);
        Ok(())
    });
    bind!(on_submit_vault_modal, || |app, ui| app.submit_vault_modal(ui));
    bind!(on_cancel_vault_modal, || |app, ui| {
        app.vault_pending_save = false;
        app.vault_pending_toggle = false;
        ui.set_vault_old_pw("".into());
        ui.set_vault_pw("".into());
        ui.set_vault_pw_confirm("".into());
        ui.set_vault_error("".into());
        ui.set_vault_modal_mode(0);
        Ok(())
    });
    bind!(on_lock_vault, || |app, ui| app.lock_vault(ui));
    bind!(on_toggle_draft_vault, || |app, ui| {
        if ui.get_draft_vaulted() {
            ui.set_draft_vaulted(false);
            ui.set_draft_dirty(true);
            ui.set_note_form_error("".into());
            return Ok(());
        }
        if app.db.vault_config()?.is_none() {
            app.vault_pending_toggle = true;
            app.open_vault_modal(ui, 1);
            return Ok(());
        }
        if app.vault_key.is_none() {
            app.vault_pending_toggle = true;
            app.open_vault_modal(ui, 2);
            return Ok(());
        }
        ui.set_draft_vaulted(true);
        ui.set_draft_dirty(true);
        ui.set_note_form_error("".into());
        Ok(())
    });
    // Ruang Kerja callbacks
    bind!(on_ws_select, |id| |app, ui| {
        ui.set_ws_active_id(id);
        app.sync_workspace(ui)
    });
    bind!(on_ws_create, |name| |app, ui| {
        let id = app.db.create_workspace(name.as_str())?;
        ui.set_ws_active_id(id);
        app.sync_workspace(ui)?;
        app.sync_island_lists();
        Ok(())
    });
    bind!(on_ws_rename, |name| |app, ui| {
        let id = app.ensure_active_ws(ui)?;
        app.db.rename_workspace(id, name.as_str())?;
        app.sync_workspace(ui)?;
        app.sync_island_lists();
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_duplicate(move || {
            with_app(&state, &weak, |app, ui| {
                let id = app.ensure_active_ws(ui)?;
                let new_id = app.db.duplicate_workspace(id)?;
                ui.set_ws_active_id(new_id);
                app.sync_workspace(ui)?;
                app.sync_island_lists();
                app.info(ui, "Ruang kerja diduplikasi.", false);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_delete(move || {
            with_app(&state, &weak, |app, ui| {
                let id = app.ensure_active_ws(ui)?;
                if app.db.workspaces()?.len() > 1 {
                    app.db.delete_workspace(id)?;
                    ui.set_ws_active_id(0);
                    app.sync_workspace(ui)?;
                    app.sync_island_lists();
                    app.info(ui, "Ruang kerja dihapus.", false);
                }
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_launch(move || {
            with_app(&state, &weak, |app, ui| {
                let id = app.ensure_active_ws(ui)?;
                let name = ui.get_ws_active_name().to_string();
                app.launch_workspace_id(ui, id, &name)
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_capture(move || {
            with_app(&state, &weak, |app, ui| {
                let ws_id = app.ensure_active_ws(ui)?;
                let captured = windows::capture_open_windows();
                if captured.is_empty() {
                    app.info(ui, "Tidak ada jendela aplikasi lain yang terbaca.", true);
                    return Ok(());
                }
                let monitors = windows::list_monitors();
                let mut saved = 0usize;
                for m in monitors {
                    let on_mon: Vec<&windows::CapturedWindow> = captured
                        .iter()
                        .filter(|c| c.monitor_index == m.index)
                        .take(4)
                        .collect();
                    if on_mon.is_empty() {
                        continue;
                    }
                    let lay = match on_mon.len() {
                        1 => 6,
                        2 => 0,
                        3 => 3,
                        _ => 4,
                    };
                    app.db.save_workspace_monitor(ws_id, m.index, lay, 0, 60)?;
                    for z in 0..4 {
                        let _ = app.db.clear_workspace_slot(ws_id, m.index, z);
                    }
                    for (idx, w) in on_mon.iter().enumerate() {
                        if app
                            .db
                            .set_workspace_slot(ws_id, m.index, idx as i32, &w.title, &w.target, "")
                            .is_ok()
                        {
                            saved += 1;
                        }
                    }
                }
                app.sync_workspace(ui)?;
                app.sync_island_lists();
                app.info(ui, &format!("{saved} jendela terbuka disimpan ke ruang ini."), false);
                Ok(())
            })
        });
    }
    bind!(on_ws_select_monitor, |mon| |app, ui| {
        ui.set_ws_active_monitor(mon.max(1));
        app.sync_workspace(ui)
    });
    bind!(on_ws_set_layout, |lay| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        let cur = app.db.workspace_monitor(ws_id, mon)?;
        app.db
            .save_workspace_monitor(ws_id, mon, lay, cur.gap, cur.split)?;
        app.sync_workspace(ui)
    });
    bind!(on_ws_set_gap, |gap| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        let cur = app.db.workspace_monitor(ws_id, mon)?;
        app.db
            .save_workspace_monitor(ws_id, mon, cur.layout, gap, cur.split)?;
        app.sync_workspace(ui)
    });
    bind!(on_ws_set_split, |split| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        let cur = app.db.workspace_monitor(ws_id, mon)?;
        app.db
            .save_workspace_monitor(ws_id, mon, cur.layout, cur.gap, split)?;
        app.sync_workspace(ui)
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_filter_rack(move || {
            with_app(&state, &weak, |app, ui| app.sync_rack(ui))
        });
    }
    bind!(on_ws_assign_slot, |zone, title, target, profile| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        let prof = if native::is_chrome_target(target.as_str()) {
            profile.as_str()
        } else {
            ""
        };
        app.db
            .set_workspace_slot(ws_id, mon, zone, title.as_str(), target.as_str(), prof)?;
        app.sync_workspace(ui)?;
        app.sync_island_lists();
        Ok(())
    });
    bind!(on_ws_swap_slots, |a, b| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        app.db.swap_workspace_slots(ws_id, mon, a, b)?;
        app.sync_workspace(ui)
    });
    bind!(on_ws_clear_slot, |zone| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        app.db.clear_workspace_slot(ws_id, mon, zone)?;
        app.sync_workspace(ui)?;
        app.sync_island_lists();
        Ok(())
    });
    bind!(on_ws_open_slot_editor, |zone| |app, ui| {
        let ws_id = app.ensure_active_ws(ui)?;
        let mon = ui.get_ws_active_monitor().max(1);
        let existing = app
            .db
            .workspace_slots(ws_id)?
            .into_iter()
            .find(|s| s.monitor_index == mon && s.zone_index == zone);
        ui.set_ws_edit_zone_index(zone);
        if let Some(s) = existing {
            let is_ch = native::is_chrome_target(&s.target);
            ui.set_ws_edit_zone_filled(true);
            ui.set_ws_slot_title(s.title.into());
            ui.set_ws_slot_target(s.target.into());
            ui.set_ws_slot_profile(s.chrome_profile.clone().into());
            ui.set_ws_slot_is_chrome(is_ch);
            if is_ch {
                app.sync_ws_chrome_profiles(ui, &s.chrome_profile);
            }
        } else {
            ui.set_ws_edit_zone_filled(false);
            ui.set_ws_slot_title("".into());
            ui.set_ws_slot_target("".into());
            ui.set_ws_slot_profile("".into());
            ui.set_ws_slot_is_chrome(false);
            app.sync_ws_chrome_profiles(ui, "");
        }
        ui.set_ws_slot_modal(true);
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_slot_target_changed(move || {
            with_app(&state, &weak, |app, ui| {
                let is_ch = native::is_chrome_target(ui.get_ws_slot_target().as_str());
                ui.set_ws_slot_is_chrome(is_ch);
                if is_ch {
                    app.sync_ws_chrome_profiles(ui, ui.get_ws_slot_profile().as_str());
                }
                Ok(())
            })
        });
    }
    bind!(on_ws_select_slot_profile, |idx| |_app, ui| {
        if idx <= 0 {
            ui.set_ws_slot_profile("".into());
            ui.set_ws_chrome_profile_index(0);
        } else if let Some(cp) = ui.get_chrome_profiles().row_data((idx - 1) as usize) {
            ui.set_ws_slot_profile(cp.dir);
            ui.set_ws_chrome_profile_index(idx);
        }
        Ok(())
    });
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_save_slot(move || {
            with_app(&state, &weak, |app, ui| {
                let ws_id = app.ensure_active_ws(ui)?;
                let mon = ui.get_ws_active_monitor().max(1);
                let zone = ui.get_ws_edit_zone_index();
                let target = ui.get_ws_slot_target().to_string();
                let prof = if native::is_chrome_target(&target) {
                    ui.get_ws_slot_profile().to_string()
                } else {
                    String::new()
                };
                app.db.set_workspace_slot(
                    ws_id,
                    mon,
                    zone,
                    ui.get_ws_slot_title().as_str(),
                    &target,
                    &prof,
                )?;
                ui.set_ws_slot_modal(false);
                app.sync_workspace(ui)?;
                app.sync_island_lists();
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_browse_slot_exe(move || {
            with_app(&state, &weak, |app, ui| {
                if let Some(path) = native::browse() {
                    if ui.get_ws_slot_title().is_empty() {
                        let name = std::path::Path::new(&path)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("");
                        ui.set_ws_slot_title(name.into());
                    }
                    let is_ch = native::is_chrome_target(&path);
                    ui.set_ws_slot_target(path.into());
                    ui.set_ws_slot_is_chrome(is_ch);
                    if is_ch {
                        app.sync_ws_chrome_profiles(ui, ui.get_ws_slot_profile().as_str());
                    }
                }
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        ui.on_ws_open_app_picker_for_slot(move || {
            with_app(&state, &weak, |app, ui| {
                app.ensure_apps_loaded(false);
                ui.set_app_query("".into());
                ui.set_app_return_popup(2);
                app.filter_apps(ui);
                ui.set_popup(3);
                Ok(())
            })
        });
    }
    bind!(on_set_island_monitor, |mon| |app, ui| {
        let mut next = app.prefs.clone();
        next.island_monitor = mon.clamp(0, 8);
        next.write(&app.dir)?;
        app.prefs = next;
        app.sync_suasana(ui);
        app.sync_island(ui, true);
        Ok(())
    });
    bind!(on_set_island_bar_mode, |_bm| |app, ui| {
        let mut next = app.prefs.clone();
        next.island_bar_mode = 1;
        next.write(&app.dir)?;
        app.prefs = next;
        if let Some(isl) = app.island_ui.upgrade() {
            isl.set_mode(0);
        }
        app.island_leave_at = None;
        app.sync_suasana(ui);
        app.sync_island(ui, true);
        Ok(())
    });

    // Sorela Island callbacks
    {
        let state = state.clone();
        let weak = ui.as_weak();
        let isl_w = island_ui.as_weak();
        island_ui.on_hover_changed(move |inside| {
            if let (Some(_ui), Some(isl), Ok(mut app)) =
                (weak.upgrade(), isl_w.upgrade(), state.try_borrow_mut())
            {
                if inside {
                    app.island_leave_at = None;
                } else if isl.get_mode() == 1 && !isl.get_alert_active() {
                    app.island_leave_at = Some(Instant::now());
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        let isl_w = island_ui.as_weak();
        island_ui.on_set_mode(move |mode| {
            if let (Some(ui), Some(isl), Ok(mut app)) =
                (weak.upgrade(), isl_w.upgrade(), state.try_borrow_mut())
            {
                let m = mode.clamp(0, 2);
                isl.set_mode(m);
                app.island_leave_at = None;
                app.island_open_fg = if m == 2 {
                    island::foreground_hwnd()
                } else {
                    0
                };
                app.sync_island(&ui, true);
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_focus_cmd(move |cmd| {
            with_app(&state, &weak, |app, ui| {
                app.command(ui, cmd.as_str())?;
                app.sync_island(ui, false);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_set_ambient(move |mode| {
            with_app(&state, &weak, |app, ui| {
                let mut next = app.prefs.clone();
                next.ambient_mode = mode.clamp(0, 3);
                next.ambient_follow_focus = false;
                next.write(&app.dir)?;
                app.prefs = next;
                app.sync_ambient();
                app.sync_suasana(ui);
                app.sync_island(ui, false);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        island_ui.on_media_cmd(move |cmd| {
            if let Ok(app) = state.try_borrow() {
                match cmd.as_str() {
                    "toggle" => app.media.send(media::MediaCmd::Toggle),
                    "next" => app.media.send(media::MediaCmd::Next),
                    "prev" => app.media.send(media::MediaCmd::Prev),
                    _ => {}
                }
            }
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_alert_action(move |act| {
            with_app(&state, &weak, |app, ui| {
                match act.as_str() {
                    "snooze" => {
                        if let Some(id) = app.island_alert_alarm_id {
                            app.db.snooze_alarm(id, 5, Local::now().timestamp())?;
                            app.refresh(ui)?;
                        }
                        app.clear_island_alert();
                    }
                    _ => app.clear_island_alert(),
                }
                app.sync_island(ui, true);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_toggle_task(move |id| {
            with_app(&state, &weak, |app, ui| {
                app.db.toggle(id, &app.day)?;
                app.refresh(ui)?;
                app.sync_island(ui, false);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_launch_workspace(move |id, name| {
            with_app(&state, &weak, |app, ui| {
                let nm = name.to_string();
                app.set_island_alert(3, &format!("Membuka {nm}"), None, 3);
                app.launch_workspace_id(ui, id, &nm)?;
                app.sync_island(ui, true);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_keylogger_toggle(move || {
            with_app(&state, &weak, |app, ui| app.toggle_keylogger(ui))
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_keylogger_clear(move || {
            with_app(&state, &weak, |app, ui| {
                app.keylogger.clear_ram_display();
                app.sync_island(ui, false);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        island_ui.on_ai_quick_send(move |prompt| {
            with_app(&state, &weak, |app, ui| {
                app.start_ai_turn(ui, &prompt, true)
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        let isl_w = island_ui.as_weak();
        island_ui.on_right_slot_click(move || {
            with_app(&state, &weak, |app, ui| {
                let Some(isl) = isl_w.upgrade() else {
                    return Ok(());
                };
                match isl.get_right_slot_kind() {
                    1 => {
                        ui.invoke_navigate(4);
                        let _ = ui.show();
                        ui.window().set_minimized(false);
                        native::front();
                        isl.set_mode(0);
                    }
                    2 => {
                        app.toggle_audio_mute_all(ui)?;
                    }
                    3 => {
                        let mut next = app.prefs.clone();
                        next.ambient_mode = 0;
                        next.ambient_follow_focus = false;
                        next.write(&app.dir)?;
                        app.prefs = next;
                        app.sync_ambient();
                        app.sync_suasana(ui);
                    }
                    4 => {
                        ui.invoke_navigate(9);
                        let _ = ui.show();
                        ui.window().set_minimized(false);
                        native::front();
                        isl.set_mode(0);
                    }
                    _ => {
                        ui.invoke_navigate(0);
                        let _ = ui.show();
                        ui.window().set_minimized(false);
                        native::front();
                        isl.set_mode(0);
                    }
                }
                app.sync_island(ui, false);
                Ok(())
            })
        });
    }
    {
        let state = state.clone();
        let weak = ui.as_weak();
        let isl_w = island_ui.as_weak();
        island_ui.on_open_main(move |page| {
            if let (Some(ui), Ok(mut app)) = (weak.upgrade(), state.try_borrow_mut()) {
                ui.invoke_navigate(page);
                let _ = ui.show();
                ui.window().set_minimized(false);
                native::front();
                if let Some(isl) = isl_w.upgrade() {
                    isl.set_mode(0);
                    app.sync_island(&ui, true);
                }
            }
        });
    }

    {
        let state = state.clone();
        let weak = ui.as_weak();
        let isl_w = island_ui.as_weak();
        island_ui.window().on_close_requested(move || {
            if let (Some(ui), Ok(mut app), Some(isl)) =
                (weak.upgrade(), state.try_borrow_mut(), isl_w.upgrade())
            {
                isl.set_mode(0);
                app.sync_island(&ui, true);
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
    }

    let keep = state.clone();
    ui.window().on_close_requested(move || {
        if let Ok(app) = keep.try_borrow()
            && !should_hide_on_close(app.prefs.tray || app.net.sessions.active_count()>0, app.native.tray_ok, app.prefs.island_enabled)
        {
            let _ = slint::quit_event_loop();
        }
        slint::CloseRequestResponse::HideWindow
    });
    let timer = Timer::default();
    let weak = ui.as_weak();
    let tick_state = state.clone();
    timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
        with_app(&tick_state, &weak, App::tick)
    });
    let morph_timer = Rc::new(Timer::default());
    let kick_mt = Rc::clone(&morph_timer);
    let kick_state = state.clone();
    state.borrow_mut().island_morph_kick = Some(Rc::new(move || {
        let mt_stop = Rc::clone(&kick_mt);
        let st = kick_state.clone();
        kick_mt.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let keep = st.try_borrow_mut().is_ok_and(|mut app| app.step_island_anim());
            if !keep {
                mt_stop.stop();
            }
        });
    }));
    if std::env::args_os().any(|arg| arg == "--jendela") {
        ui.set_ws_tab(2);
        ui.invoke_navigate(5);
    } else if std::env::args_os().any(|arg| arg == "--audio") {
        ui.invoke_navigate(10);
    } else {
        let args: Vec<String> = std::env::args().collect();
        if let Some(pos) = args.iter().position(|a| a == "--scan")
            && let Some(scan_path) = args.get(pos + 1).cloned()
            && !scan_path.trim().is_empty()
        {
            ui.invoke_navigate(11);
            let mut a = state.borrow_mut();
            a.disk_custom_root = Some(scan_path.clone());
            a.refresh_disk_drives(&ui);
            let idx = a.disk_drives.len() as i32;
            ui.set_disk_drive_index(idx);
            a.sync_disk_drive_header(&ui, idx);
            a.disk_scanner.start(scan_path);
            ui.set_disk_scanning(true);
            ui.set_disk_tab(0);
        }
    }
    ui.show()?;
    #[cfg(not(feature = "ui-test"))]
    let _max_timer = {
        let weak_max = ui.as_weak();
        let t = Timer::default();
        t.start(TimerMode::SingleShot, Duration::from_millis(120), move || {
            if let Some(u) = weak_max.upgrade() {
                u.window().set_maximized(true);
            }
            native::maximize_main_window();
        });
        t
    };
    state.borrow().sync_suasana(&ui);
    if state.borrow().prefs.island_enabled || cfg!(feature = "ui-test") {
        let ew = island::monitor_logical_width(0);
        let bh = island::bar_height_for_mode(state.borrow().prefs.island_bar_mode);
        if let Some((ix, iy)) = island::initial_island_pos(0, ew, bh, bh, 0) {
            island_ui
                .window()
                .set_position(slint::WindowPosition::Physical(slint::PhysicalPosition::new(
                    ix, iy,
                )));
        }
        let _ = island_ui.show();
    }
    {
        let mut a = state.borrow_mut();
        a.keylogger.set_enabled(a.prefs.keylogger_enabled);
        a.keylogger.install();
        a.sync_island(&ui, true);
    }
    #[cfg(feature = "ui-test")]
    let _test = ui_test::exercise(&ui, &island_ui, &state);
    let result = slint::run_event_loop_until_quit();
    {
        let mut a = state.borrow_mut();
        a.net.stop_all_recording("app_exit");
        let pending = a.keylogger.drain_pending();
        let _ = a.db.insert_keylogs(&pending);
        a.keylogger.stop();
        a.disk_scanner.cancel();
        a.disk_watcher.stop();
    }
    {
        let app = state.borrow();
        let _ = app
            .db
            .set_focus_seconds(&app.day, app.focus.elapsed_secs(Instant::now()));
    }
    let _ = island_ui.hide();
    island::remove_appbar();
    attach::clear_vault_temp(&state.borrow().dir);
    native::set_awake(false);
    state.borrow_mut().ambient.shutdown();
    state.borrow_mut().audio.shutdown();
    windows::shutdown();
    result?;
    Ok(())
}
fn main() {
    if let Err(err) = start() {
        #[cfg(not(feature = "ui-test"))]
        native::alert(&err.to_string());
        #[cfg(feature = "ui-test")]
        panic!("{err}");
    }
}

#[cfg(feature = "ui-test")]
mod ui_test;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_snippet_and_checklist_counts() {
        let b = insert_note_snippet("", "task");
        assert_eq!(b, "- [ ] ");
        let b = insert_note_snippet("Catatan awal", "task");
        assert_eq!(b, "Catatan awal\n- [ ] ");
        let b = insert_note_snippet(&format!("{b}Satu\n- [x] Dua"), "heading");
        assert_eq!(b, "Catatan awal\n- [ ] Satu\n- [x] Dua\n# ");
        assert_eq!(note_checklist_counts(&b), (1, 2));
        assert_eq!(count_words("# Agenda\n- [ ] Satu dua\n- [x] Tiga\n- [ ] "), 4);
        assert_eq!(insert_note_snippet("ok\n", "bullet"), "ok\n- ");
    }

    #[test]
    fn hide_on_close_respects_tray_and_island() {
        assert!(should_hide_on_close(true, true, false));
        assert!(should_hide_on_close(true, true, true));
        assert!(!should_hide_on_close(false, true, true));
        assert!(!should_hide_on_close(true, false, true));
        assert!(!should_hide_on_close(false, false, true));
        assert!(!should_hide_on_close(false, true, false));
        assert!(!should_hide_on_close(true, false, false));
        assert!(!should_hide_on_close(false, false, false));
    }
}
