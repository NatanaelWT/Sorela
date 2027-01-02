use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Weekday};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, error::Error, fs, path::Path};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub tray: bool,
    pub focus_target_minutes: i32,
    pub focus_sound: bool,
    pub focus_awake: bool,
    pub autostart_asked: bool,
    pub theme_mode: i32,
    pub quiet_hours: bool,
    pub quiet_start: i32,
    pub quiet_end: i32,
    pub ambient_mode: i32,
    pub ambient_volume: i32,
    pub ambient_follow_focus: bool,
    pub auto_check_updates: bool,
    pub update_repo: String,
    pub island_enabled: bool,
    pub island_hide_fullscreen: bool,
    pub island_show_media: bool,
    pub island_monitor: i32,
    pub island_bar_mode: i32,
    pub island_top_offset: i32,
    pub keylogger_enabled: bool,
    pub sidebar_collapsed: bool,
    pub whatsapp: WhatsAppOptions,
    pub ai: crate::ai::AiOptions,
    pub windows: crate::layout::Options,
    pub layout_presets: Vec<crate::layout::LayoutPreset>,
    pub audio: crate::audio::AudioOptions,
}
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct WhatsAppOptions {
    pub preview: String,
    pub resume_requested: bool,
    pub memory_mode: String,
    pub mute_during_focus: bool,
    pub notifications_allowed: bool,
}
impl Default for WhatsAppOptions {
    fn default() -> Self {
        Self {
            preview: "full".into(),
            resume_requested: false,
            memory_mode: "hemat".into(),
            mute_during_focus: true,
            notifications_allowed: true,
        }
    }
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            tray: true,
            focus_target_minutes: 480,
            focus_sound: true,
            focus_awake: false,
            autostart_asked: false,
            theme_mode: 0,
            quiet_hours: false,
            quiet_start: 22,
            quiet_end: 7,
            ambient_mode: 0,
            ambient_volume: 45,
            ambient_follow_focus: true,
            auto_check_updates: true,
            update_repo: "NatanaelWT/Sorela".into(),
            island_enabled: true,
            island_hide_fullscreen: true,
            island_show_media: true,
            island_monitor: 0,
            island_bar_mode: 1,
            island_top_offset: 0,
            keylogger_enabled: true,
            sidebar_collapsed: false,
            whatsapp: WhatsAppOptions::default(),
            ai: Default::default(),
            windows: Default::default(),
            layout_presets: Vec::new(),
            audio: Default::default(),
        }
    }
}
impl Settings {
    pub fn read(dir: &Path) -> Result<Self> {
        let file = dir.join("pengaturan.toml");
        let mut s: Self = if file.exists() {
            toml::from_str(&fs::read_to_string(file)?)?
        } else {
            Self::default()
        };
        s.focus_target_minutes = s.focus_target_minutes.clamp(0, 960);
        s.theme_mode = s.theme_mode.clamp(0, 2);
        s.quiet_start = s.quiet_start.clamp(0, 23);
        s.quiet_end = s.quiet_end.clamp(0, 23);
        s.ambient_mode = s.ambient_mode.clamp(0, 3);
        s.ambient_volume = s.ambient_volume.clamp(0, 100);
        s.island_monitor = s.island_monitor.clamp(0, 8);
        s.island_bar_mode = 1;
        s.island_top_offset = s.island_top_offset.clamp(0, 40);
        if !matches!(s.whatsapp.preview.as_str(), "full" | "sender" | "private") {
            s.whatsapp.preview = "private".into();
        }
        s.whatsapp.memory_mode = match s.whatsapp.memory_mode.as_str() {
            "hemat" | "adaptive" => "hemat",
            "sleep" => "sleep",
            "full" | "normal" => "full",
            _ => "hemat",
        }
        .into();
        if !crate::updater::valid_repo(&s.update_repo) {
            s.update_repo = "NatanaelWT/Sorela".into();
        }
        s.windows.normalize();
        s.ai.normalize();
        s.layout_presets.retain_mut(|p| {
            p.normalize();
            !p.name.is_empty()
        });
        s.audio.normalize();
        Ok(s)
    }
    pub fn write(&self, dir: &Path) -> Result<()> {
        let tmp = dir.join("pengaturan.tmp");
        fs::write(&tmp, toml::to_string_pretty(self)?)?;
        fs::rename(tmp, dir.join("pengaturan.toml"))?;
        Ok(())
    }
}

#[cfg(not(feature = "ui-test"))]
pub fn data_dir() -> Result<std::path::PathBuf> {
    let root = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA tidak ditemukan")?;
    let root = std::path::PathBuf::from(root);
    let path = root.join("Sorela");
    migrate_legacy_dir(&root.join("RuangKerja"), &path)?;
    Ok(path)
}

#[cfg(any(not(feature = "ui-test"), test))]
fn migrate_legacy_dir(legacy: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target)?;
    if !legacy.is_dir() {
        return Ok(());
    }
    for (src_name, dst_name) in [
        ("ruangkerja.sqlite3", "sorela.sqlite3"),
        ("ruangkerja.sqlite3-wal", "sorela.sqlite3-wal"),
        ("ruangkerja.sqlite3-shm", "sorela.sqlite3-shm"),
        ("pengaturan.toml", "pengaturan.toml"),
    ] {
        let src = legacy.join(src_name);
        let dst = target.join(dst_name);
        if src.is_file() && !dst.exists() {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

pub const TASK: i32 = 1;
pub const NOTE: i32 = 3;
pub const ALARM: i32 = 4;
pub const LINK: i32 = 5;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Workspace {
    pub id: i32,
    pub name: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceMonitor {
    pub layout: i32,
    pub gap: i32,
    pub split: i32,
}
impl Default for WorkspaceMonitor {
    fn default() -> Self {
        Self {
            layout: 4,
            gap: 0,
            split: 60,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceSlot {
    pub workspace_id: i32,
    pub monitor_index: i32,
    pub zone_index: i32,
    pub title: String,
    pub target: String,
    pub chrome_profile: String,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)]
pub struct AttachmentRow {
    pub id: i32,
    pub note_id: i32,
    pub name: String,
    pub ext: String,
    pub size_bytes: u64,
    pub stored_name: String,
    pub encrypted: bool,
    pub created: i64,
}

#[derive(Debug, Clone, Default)]
pub struct Entry {
    pub id: i32,
    pub kind: i32,
    pub title: String,
    pub body: String,
    pub done: bool,
    pub star: bool,
    pub due: i64,
    pub changed: i64,
    pub finished: String,
    pub tag: String,
    pub repeat: i32,
    pub sessions: i32,
    pub remind: bool,
    pub launch_monitor: i32,
    pub launch_zone: i32,
    pub launch_profile: String,
    pub vaulted: bool,
    pub doc_json: String,
}
pub struct Store(Connection);
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA busy_timeout=5000;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS entries(
                id INTEGER PRIMARY KEY AUTOINCREMENT,kind INTEGER NOT NULL,title TEXT NOT NULL,
                body TEXT NOT NULL DEFAULT '',done INTEGER NOT NULL DEFAULT 0,
                star INTEGER NOT NULL DEFAULT 0,due INTEGER NOT NULL DEFAULT 0,changed INTEGER NOT NULL,
                finished TEXT NOT NULL DEFAULT '',tag TEXT NOT NULL DEFAULT '',
                repeat INTEGER NOT NULL DEFAULT 0,sessions INTEGER NOT NULL DEFAULT 0,
                remind INTEGER NOT NULL DEFAULT 0,launch_monitor INTEGER NOT NULL DEFAULT 0,
                launch_zone INTEGER NOT NULL DEFAULT 0,launch_profile TEXT NOT NULL DEFAULT '',
                vaulted INTEGER NOT NULL DEFAULT 0,doc_json TEXT NOT NULL DEFAULT '');
            CREATE TABLE IF NOT EXISTS vault_config(
                id INTEGER PRIMARY KEY CHECK(id=1),
                salt BLOB NOT NULL,
                nonce BLOB NOT NULL,
                ct BLOB NOT NULL,
                tag BLOB NOT NULL,
                iterations INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS note_attachments(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                note_id INTEGER NOT NULL,
                name TEXT NOT NULL,
                ext TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                stored_name TEXT NOT NULL,
                encrypted INTEGER NOT NULL DEFAULT 0,
                created INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS note_att_note ON note_attachments(note_id);
            CREATE INDEX IF NOT EXISTS alarm_index ON entries(kind,done,due);
            CREATE INDEX IF NOT EXISTS entries_kind_done_fin ON entries(kind,done,finished);
            CREATE TABLE IF NOT EXISTS focus(day TEXT PRIMARY KEY, minutes INTEGER NOT NULL, sessions INTEGER NOT NULL, seconds INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS workspaces(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                sort_order INTEGER NOT NULL DEFAULT 0,
                changed INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS workspace_monitors(
                workspace_id INTEGER NOT NULL,
                monitor_index INTEGER NOT NULL,
                layout INTEGER NOT NULL DEFAULT 4,
                gap INTEGER NOT NULL DEFAULT 0,
                split INTEGER NOT NULL DEFAULT 60,
                PRIMARY KEY(workspace_id, monitor_index)
            );
            CREATE TABLE IF NOT EXISTS workspace_slots(
                workspace_id INTEGER NOT NULL,
                monitor_index INTEGER NOT NULL,
                zone_index INTEGER NOT NULL,
                title TEXT NOT NULL,
                target TEXT NOT NULL,
                chrome_profile TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(workspace_id, monitor_index, zone_index)
            );
            CREATE TABLE IF NOT EXISTS keylogs(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts_ms INTEGER NOT NULL,
                day TEXT NOT NULL,
                app TEXT NOT NULL DEFAULT '',
                title TEXT NOT NULL DEFAULT '',
                vk INTEGER NOT NULL,
                label TEXT NOT NULL,
                ch TEXT NOT NULL DEFAULT '',
                typing INTEGER NOT NULL DEFAULT 1
            );
            CREATE INDEX IF NOT EXISTS keylogs_day_ts ON keylogs(day, ts_ms DESC);
            CREATE INDEX IF NOT EXISTS keylogs_day_app ON keylogs(day, app);
            CREATE INDEX IF NOT EXISTS keylogs_ts ON keylogs(ts_ms DESC);
            CREATE TABLE IF NOT EXISTS ai_sessions(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                created INTEGER NOT NULL,
                updated INTEGER NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                summary TEXT NOT NULL DEFAULT '',
                compacted_before_id INTEGER NOT NULL DEFAULT 0,
                mode INTEGER NOT NULL DEFAULT 0,
                tokens_in INTEGER NOT NULL DEFAULT 0,
                tokens_out INTEGER NOT NULL DEFAULT 0,
                tokens_cached INTEGER NOT NULL DEFAULT 0,
                last_prompt_tokens INTEGER NOT NULL DEFAULT 0,
                usage_exact INTEGER NOT NULL DEFAULT 0,
                tool_calls INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS ai_messages(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id INTEGER NOT NULL,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                actions TEXT NOT NULL DEFAULT '',
                trace_json TEXT NOT NULL DEFAULT '',
                tokens_in INTEGER NOT NULL DEFAULT 0,
                tokens_out INTEGER NOT NULL DEFAULT 0,
                duration_ms INTEGER NOT NULL DEFAULT 0,
                model TEXT NOT NULL DEFAULT '',
                mode INTEGER NOT NULL DEFAULT 0,
                ts INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS ai_msg_ses ON ai_messages(session_id, id);
            CREATE TABLE IF NOT EXISTS notifications(
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source TEXT NOT NULL,
                thread_key TEXT NOT NULL,
                title TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                time_label TEXT NOT NULL,
                action_kind TEXT NOT NULL DEFAULT '',
                action_payload TEXT NOT NULL DEFAULT '',
                dismissed INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS notif_active_ts ON notifications(dismissed, created_at DESC, id DESC);
            CREATE INDEX IF NOT EXISTS notif_thread ON notifications(source, thread_key, dismissed, id DESC);",
        )?;
        // Non-destructive column migration for pre-v0.4 and pre-unified-agenda databases.
        let mut cols = Vec::new();
        {
            let mut stmt = db.prepare("PRAGMA table_info(entries)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            for c in rows {
                cols.push(c?);
            }
        }
        for (name, ddl) in [
            ("tag", "ALTER TABLE entries ADD COLUMN tag TEXT NOT NULL DEFAULT ''"),
            (
                "repeat",
                "ALTER TABLE entries ADD COLUMN repeat INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "sessions",
                "ALTER TABLE entries ADD COLUMN sessions INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "remind",
                "ALTER TABLE entries ADD COLUMN remind INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "launch_monitor",
                "ALTER TABLE entries ADD COLUMN launch_monitor INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "launch_zone",
                "ALTER TABLE entries ADD COLUMN launch_zone INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "launch_profile",
                "ALTER TABLE entries ADD COLUMN launch_profile TEXT NOT NULL DEFAULT ''",
            ),
            (
                "vaulted",
                "ALTER TABLE entries ADD COLUMN vaulted INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "doc_json",
                "ALTER TABLE entries ADD COLUMN doc_json TEXT NOT NULL DEFAULT ''",
            ),
        ] {
            if !cols.iter().any(|c| c == name) {
                db.execute(ddl, [])?;
            }
        }
        db.execute("UPDATE entries SET remind=1 WHERE kind=4 AND remind=0", [])?;
        let mut focus_cols = Vec::new();
        {
            let mut stmt = db.prepare("PRAGMA table_info(focus)")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
            for c in rows {
                focus_cols.push(c?);
            }
        }
        if !focus_cols.iter().any(|c| c == "seconds") {
            db.execute("ALTER TABLE focus ADD COLUMN seconds INTEGER NOT NULL DEFAULT 0", [])?;
            db.execute("UPDATE focus SET seconds = minutes * 60 WHERE seconds = 0 AND minutes > 0", [])?;
        }
        // Non-destructive migrations for v0.20.0 AI Agent telemetry, mode, and compaction.
        for (tbl, col_defs) in [
            (
                "ai_sessions",
                &[
                    ("pinned", "ALTER TABLE ai_sessions ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0"),
                    ("summary", "ALTER TABLE ai_sessions ADD COLUMN summary TEXT NOT NULL DEFAULT ''"),
                    ("compacted_before_id", "ALTER TABLE ai_sessions ADD COLUMN compacted_before_id INTEGER NOT NULL DEFAULT 0"),
                    ("mode", "ALTER TABLE ai_sessions ADD COLUMN mode INTEGER NOT NULL DEFAULT 0"),
                    ("tokens_in", "ALTER TABLE ai_sessions ADD COLUMN tokens_in INTEGER NOT NULL DEFAULT 0"),
                    ("tokens_out", "ALTER TABLE ai_sessions ADD COLUMN tokens_out INTEGER NOT NULL DEFAULT 0"),
                    ("tokens_cached", "ALTER TABLE ai_sessions ADD COLUMN tokens_cached INTEGER NOT NULL DEFAULT 0"),
                    ("last_prompt_tokens", "ALTER TABLE ai_sessions ADD COLUMN last_prompt_tokens INTEGER NOT NULL DEFAULT 0"),
                    ("usage_exact", "ALTER TABLE ai_sessions ADD COLUMN usage_exact INTEGER NOT NULL DEFAULT 0"),
                    ("tool_calls", "ALTER TABLE ai_sessions ADD COLUMN tool_calls INTEGER NOT NULL DEFAULT 0"),
                ][..],
            ),
            (
                "ai_messages",
                &[
                    ("trace_json", "ALTER TABLE ai_messages ADD COLUMN trace_json TEXT NOT NULL DEFAULT ''"),
                    ("tokens_in", "ALTER TABLE ai_messages ADD COLUMN tokens_in INTEGER NOT NULL DEFAULT 0"),
                    ("tokens_out", "ALTER TABLE ai_messages ADD COLUMN tokens_out INTEGER NOT NULL DEFAULT 0"),
                    ("duration_ms", "ALTER TABLE ai_messages ADD COLUMN duration_ms INTEGER NOT NULL DEFAULT 0"),
                    ("model", "ALTER TABLE ai_messages ADD COLUMN model TEXT NOT NULL DEFAULT ''"),
                    ("mode", "ALTER TABLE ai_messages ADD COLUMN mode INTEGER NOT NULL DEFAULT 0"),
                ][..],
            ),
        ] {
            let mut existing = Vec::new();
            {
                let mut stmt = db.prepare(&format!("PRAGMA table_info({tbl})"))?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
                for c in rows {
                    existing.push(c?);
                }
            }
            for (name, ddl) in col_defs {
                if !existing.iter().any(|c| c == name) {
                    db.execute(ddl, [])?;
                }
            }
        }
        // Remove retired Aktivitas (`usage` table) and Clipboard Snippet (`kind=2`) data permanently.
        let had_usage: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='usage')",
            [],
            |r| r.get(0),
        )?;
        let deleted_snippets = db.execute("DELETE FROM entries WHERE kind=2", [])?;
        if had_usage {
            db.execute_batch("DROP TABLE IF EXISTS usage;")?;
        }
        if had_usage || deleted_snippets > 0 {
            let _ = db.execute_batch("VACUUM;");
        }
        let store = Self(db);
        store.migrate_links_to_workspaces()?;
        Ok(store)
    }
    fn migrate_links_to_workspaces(&self) -> Result<()> {
        let count: i32 = self
            .0
            .query_row("SELECT COUNT(*) FROM workspaces", [], |r| r.get(0))?;
        if count > 0 {
            return Ok(());
        }
        let links = self.entries(LINK)?;
        if links.is_empty() {
            let _ = self.create_workspace("Kerja")?;
            return Ok(());
        }
        let mut grouped: std::collections::BTreeMap<String, Vec<Entry>> =
            std::collections::BTreeMap::new();
        for e in links {
            let g = if e.tag.trim().is_empty() {
                "Utama".to_string()
            } else {
                e.tag.trim().to_string()
            };
            grouped.entry(g).or_default().push(e);
        }
        for (name, items) in grouped {
            let ws_id = self.create_workspace(&name)?;
            let mut per_mon: std::collections::BTreeMap<i32, Vec<Entry>> =
                std::collections::BTreeMap::new();
            for it in items {
                let mon = if it.launch_monitor > 0 {
                    it.launch_monitor
                } else {
                    1
                };
                per_mon.entry(mon).or_default().push(it);
            }
            for (mon, list) in per_mon {
                let layout = match list.len() {
                    1 => 6,
                    2 => 0,
                    3 => 3,
                    _ => 4,
                };
                self.save_workspace_monitor(ws_id, mon, layout, 0, 60)?;
                for (idx, it) in list.into_iter().take(4).enumerate() {
                    let _ = self.set_workspace_slot(
                        ws_id,
                        mon,
                        idx as i32,
                        &it.title,
                        &it.body,
                        &it.launch_profile,
                    );
                }
            }
        }
        Ok(())
    }
    pub fn workspaces(&self) -> Result<Vec<Workspace>> {
        let mut stmt = self
            .0
            .prepare("SELECT id,name FROM workspaces ORDER BY sort_order,id")?;
        let rows = stmt.query_map([], |r| {
            Ok(Workspace {
                id: r.get(0)?,
                name: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn create_workspace(&self, name: &str) -> Result<i32> {
        let clean: String = name.trim().chars().take(36).collect();
        if clean.is_empty() {
            return Err("Nama ruang kerja belum diisi.".into());
        }
        let max_order: i32 = self
            .0
            .query_row("SELECT COALESCE(MAX(sort_order),0) FROM workspaces", [], |r| {
                r.get(0)
            })?;
        let now = Local::now().timestamp_millis();
        self.0.execute(
            "INSERT INTO workspaces(name,sort_order,changed) VALUES(?,?,?)",
            params![clean, max_order + 1, now],
        )?;
        Ok(self.0.last_insert_rowid() as i32)
    }
    pub fn rename_workspace(&self, id: i32, name: &str) -> Result<()> {
        let clean: String = name.trim().chars().take(36).collect();
        if clean.is_empty() {
            return Err("Nama ruang kerja belum diisi.".into());
        }
        let now = Local::now().timestamp_millis();
        self.0.execute(
            "UPDATE workspaces SET name=?,changed=? WHERE id=?",
            params![clean, now, id],
        )?;
        Ok(())
    }
    pub fn duplicate_workspace(&self, id: i32) -> Result<i32> {
        let orig_name: String = self
            .0
            .query_row("SELECT name FROM workspaces WHERE id=?", [id], |r| r.get(0))?;
        let new_id = self.create_workspace(&format!("{orig_name} (salinan)"))?;
        self.0.execute(
            "INSERT INTO workspace_monitors(workspace_id,monitor_index,layout,gap,split)
             SELECT ?,monitor_index,layout,gap,split FROM workspace_monitors WHERE workspace_id=?",
            params![new_id, id],
        )?;
        self.0.execute(
            "INSERT INTO workspace_slots(workspace_id,monitor_index,zone_index,title,target,chrome_profile)
             SELECT ?,monitor_index,zone_index,title,target,chrome_profile FROM workspace_slots WHERE workspace_id=?",
            params![new_id, id],
        )?;
        Ok(new_id)
    }
    pub fn delete_workspace(&self, id: i32) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM workspace_slots WHERE workspace_id=?", [id])?;
        tx.execute("DELETE FROM workspace_monitors WHERE workspace_id=?", [id])?;
        tx.execute("DELETE FROM workspaces WHERE id=?", [id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn workspace_monitor(&self, ws_id: i32, mon_idx: i32) -> Result<WorkspaceMonitor> {
        let mut stmt = self.0.prepare(
            "SELECT layout,gap,split FROM workspace_monitors WHERE workspace_id=? AND monitor_index=?",
        )?;
        let res = stmt
            .query_row(params![ws_id, mon_idx], |r| {
                Ok(WorkspaceMonitor {
                    layout: r.get::<_, i32>(0)?.clamp(0, 6),
                    gap: r.get::<_, i32>(1)?.clamp(0, 32),
                    split: r.get::<_, i32>(2)?.clamp(30, 70),
                })
            })
            .ok();
        Ok(res.unwrap_or_default())
    }
    pub fn save_workspace_monitor(
        &self,
        ws_id: i32,
        mon_idx: i32,
        layout: i32,
        gap: i32,
        split: i32,
    ) -> Result<()> {
        let mon_idx = mon_idx.max(1);
        let layout = layout.clamp(0, 6);
        let gap = gap.clamp(0, 32);
        let split = split.clamp(30, 70);
        self.0.execute(
            "INSERT INTO workspace_monitors(workspace_id,monitor_index,layout,gap,split) VALUES(?,?,?,?,?)
             ON CONFLICT(workspace_id,monitor_index) DO UPDATE SET layout=excluded.layout,gap=excluded.gap,split=excluded.split",
            params![ws_id, mon_idx, layout, gap, split],
        )?;
        Ok(())
    }
    pub fn workspace_slots(&self, ws_id: i32) -> Result<Vec<WorkspaceSlot>> {
        let mut stmt = self.0.prepare(
            "SELECT workspace_id,monitor_index,zone_index,title,target,chrome_profile
             FROM workspace_slots WHERE workspace_id=? ORDER BY monitor_index,zone_index",
        )?;
        let rows = stmt.query_map([ws_id], |r| {
            Ok(WorkspaceSlot {
                workspace_id: r.get(0)?,
                monitor_index: r.get(1)?,
                zone_index: r.get(2)?,
                title: r.get(3)?,
                target: r.get(4)?,
                chrome_profile: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    #[cfg(test)]
    pub fn workspace_slot_count(&self, ws_id: i32) -> Result<i32> {
        Ok(self.0.query_row(
            "SELECT COUNT(*) FROM workspace_slots WHERE workspace_id=?",
            [ws_id],
            |r| r.get(0),
        )?)
    }
    pub fn set_workspace_slot(
        &self,
        ws_id: i32,
        mon_idx: i32,
        zone_idx: i32,
        title: &str,
        target: &str,
        chrome_profile: &str,
    ) -> Result<()> {
        let target = target.trim();
        validate_link(target)?;
        let profile = chrome_profile.trim();
        if !valid_chrome_profile(profile) {
            return Err("Nama profil Chrome tidak valid.".into());
        }
        let title = if title.trim().is_empty() {
            target
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(target)
                .trim_end_matches(".exe")
                .trim_end_matches(".lnk")
                .to_string()
        } else {
            title.trim().chars().take(48).collect()
        };
        self.0.execute(
            "INSERT INTO workspace_slots(workspace_id,monitor_index,zone_index,title,target,chrome_profile)
             VALUES(?,?,?,?,?,?)
             ON CONFLICT(workspace_id,monitor_index,zone_index) DO UPDATE SET
               title=excluded.title,target=excluded.target,chrome_profile=excluded.chrome_profile",
            params![ws_id, mon_idx.max(1), zone_idx.max(0), title, target, profile],
        )?;
        Ok(())
    }
    pub fn clear_workspace_slot(&self, ws_id: i32, mon_idx: i32, zone_idx: i32) -> Result<()> {
        self.0.execute(
            "DELETE FROM workspace_slots WHERE workspace_id=? AND monitor_index=? AND zone_index=?",
            params![ws_id, mon_idx, zone_idx],
        )?;
        Ok(())
    }
    pub fn workspace_slot_counts(&self) -> Result<std::collections::HashMap<i32, i32>> {
        let mut stmt = self.0.prepare(
            "SELECT workspace_id, COUNT(*) FROM workspace_slots GROUP BY workspace_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i32>(1)?)))?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (id, cnt) = row?;
            map.insert(id, cnt);
        }
        Ok(map)
    }
    pub fn swap_workspace_slots(
        &self,
        ws_id: i32,
        mon_idx: i32,
        zone_a: i32,
        zone_b: i32,
    ) -> Result<()> {
        if zone_a == zone_b {
            return Ok(());
        }
        let slots = self.workspace_slots(ws_id)?;
        let a = slots
            .iter()
            .find(|s| s.monitor_index == mon_idx && s.zone_index == zone_a)
            .cloned();
        let b = slots
            .iter()
            .find(|s| s.monitor_index == mon_idx && s.zone_index == zone_b)
            .cloned();
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM workspace_slots WHERE workspace_id=? AND monitor_index=? AND zone_index IN (?,?)",
            params![ws_id, mon_idx, zone_a, zone_b],
        )?;
        if let Some(sa) = a {
            tx.execute(
                "INSERT INTO workspace_slots(workspace_id,monitor_index,zone_index,title,target,chrome_profile) VALUES(?,?,?,?,?,?)",
                params![ws_id, mon_idx, zone_b, sa.title, sa.target, sa.chrome_profile],
            )?;
        }
        if let Some(sb) = b {
            tx.execute(
                "INSERT INTO workspace_slots(workspace_id,monitor_index,zone_index,title,target,chrome_profile) VALUES(?,?,?,?,?,?)",
                params![ws_id, mon_idx, zone_a, sb.title, sb.target, sb.chrome_profile],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn save_entry(
        &self,
        id: i32,
        kind: i32,
        title: &str,
        body: &str,
        star: bool,
        due: i64,
        tag: &str,
        repeat: i32,
    ) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err("Judul belum diisi.".into());
        }
        if ![TASK, NOTE, ALARM, LINK].contains(&kind) {
            return Err("Jenis entri tidak dikenal.".into());
        }
        if kind == LINK {
            validate_link(body.trim())?;
        }
        if kind == ALARM && due <= Local::now().timestamp() {
            return Err("Pilih waktu yang akan datang.".into());
        }
        let tag = tag.trim();
        let remind = kind == ALARM;
        let repeat = if remind { repeat.clamp(0, 3) } else { 0 };
        let now = Local::now().timestamp_millis();
        if id == 0 {
            self.0.execute(
                "INSERT INTO entries(kind,title,body,star,due,changed,tag,repeat,remind) VALUES(?,?,?,?,?,?,?,?,?)",
                params![kind, title, body.trim(), star, due, now, tag, repeat, remind],
            )?;
        } else {
            let n = self.0.execute(
                "UPDATE entries SET title=?,body=?,star=?,due=?,changed=?,tag=?,repeat=?,remind=?,
                done=CASE WHEN kind=4 THEN 0 ELSE done END WHERE id=? AND kind=?",
                params![title, body.trim(), star, due, now, tag, repeat, remind, id, kind],
            )?;
            if n == 0 {
                return Err("Entri sudah dihapus.".into());
            }
        }
        Ok(())
    }
    /// Save a unified Agenda item that can act as a task, note, checklist, and/or scheduled reminder.
    #[allow(clippy::too_many_arguments)]
    pub fn save_agenda(
        &self,
        id: i32,
        checkable: bool,
        title: &str,
        body: &str,
        star: bool,
        due: i64,
        remind: bool,
        tag: &str,
        repeat: i32,
    ) -> Result<i32> {
        self.save_agenda_ex(id, checkable, title, body, star, due, remind, tag, repeat, false, "")
    }
    #[allow(clippy::too_many_arguments)]
    pub fn save_agenda_ex(
        &self,
        id: i32,
        checkable: bool,
        title: &str,
        body: &str,
        star: bool,
        due: i64,
        remind: bool,
        tag: &str,
        repeat: i32,
        vaulted: bool,
        doc_json: &str,
    ) -> Result<i32> {
        let title = title.trim();
        if title.is_empty() {
            return Err("Judul belum diisi.".into());
        }
        if remind && due <= Local::now().timestamp() {
            return Err("Pilih waktu pengingat yang akan datang.".into());
        }
        let kind = if checkable { TASK } else { NOTE };
        let tag = tag.trim();
        let repeat = if remind { repeat.clamp(0, 3) } else { 0 };
        let now = Local::now().timestamp_millis();
        if id == 0 {
            self.0.execute(
                "INSERT INTO entries(kind,title,body,star,due,changed,tag,repeat,remind,vaulted,doc_json) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![kind, title, body.trim(), star, due, now, tag, repeat, remind, vaulted, doc_json],
            )?;
            Ok(self.0.last_insert_rowid() as i32)
        } else {
            let keep_done = if kind == TASK { 1 } else { 0 };
            let n = self.0.execute(
                "UPDATE entries SET kind=?,title=?,body=?,star=?,due=?,changed=?,tag=?,repeat=?,remind=?,vaulted=?,doc_json=?,
                done=CASE WHEN ?=1 AND kind!=4 THEN done ELSE 0 END WHERE id=? AND kind IN (1,3,4)",
                params![kind, title, body.trim(), star, due, now, tag, repeat, remind, vaulted, doc_json, keep_done, id],
            )?;
            if n == 0 {
                return Err("Item sudah dihapus.".into());
            }
            Ok(id)
        }
    }
    pub fn vault_config(&self) -> Result<Option<crate::vault::VaultConfig>> {
        let mut stmt = self.0.prepare("SELECT salt,nonce,ct,tag,iterations FROM vault_config WHERE id=1")?;
        let mut rows = stmt.query_map([], |r| {
            Ok(crate::vault::VaultConfig {
                salt: r.get(0)?,
                nonce: r.get(1)?,
                ct: r.get(2)?,
                tag: r.get(3)?,
                iterations: r.get::<_, i64>(4)?.max(10_000) as u64,
            })
        })?;
        Ok(rows.next().transpose()?)
    }
    pub fn set_vault_config(&self, cfg: &crate::vault::VaultConfig) -> Result<()> {
        self.0.execute(
            "INSERT INTO vault_config(id,salt,nonce,ct,tag,iterations) VALUES(1,?,?,?,?,?)
             ON CONFLICT(id) DO UPDATE SET salt=excluded.salt,nonce=excluded.nonce,ct=excluded.ct,tag=excluded.tag,iterations=excluded.iterations",
            params![cfg.salt, cfg.nonce, cfg.ct, cfg.tag, cfg.iterations as i64],
        )?;
        Ok(())
    }
    pub fn vault_note_count(&self) -> Result<i32> {
        Ok(self.0.query_row("SELECT COUNT(*) FROM entries WHERE kind IN (1,3,4) AND vaulted=1", [], |r| r.get(0))?)
    }
    pub fn add_attachment(
        &self,
        note_id: i32,
        name: &str,
        ext: &str,
        size_bytes: u64,
        stored_name: &str,
        encrypted: bool,
    ) -> Result<i32> {
        let now = Local::now().timestamp_millis();
        self.0.execute(
            "INSERT INTO note_attachments(note_id,name,ext,size_bytes,stored_name,encrypted,created) VALUES(?,?,?,?,?,?,?)",
            params![note_id, name, ext, size_bytes as i64, stored_name, encrypted, now],
        )?;
        Ok(self.0.last_insert_rowid() as i32)
    }
    pub fn list_attachments(&self, note_id: i32) -> Result<Vec<AttachmentRow>> {
        let mut stmt = self.0.prepare(
            "SELECT id,note_id,name,ext,size_bytes,stored_name,encrypted,created
             FROM note_attachments WHERE note_id=? ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([note_id], |r| {
            Ok(AttachmentRow {
                id: r.get(0)?,
                note_id: r.get(1)?,
                name: r.get(2)?,
                ext: r.get(3)?,
                size_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                stored_name: r.get(5)?,
                encrypted: r.get::<_, i32>(6)? != 0,
                created: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn get_attachment(&self, att_id: i32) -> Result<Option<AttachmentRow>> {
        let mut stmt = self.0.prepare(
            "SELECT id,note_id,name,ext,size_bytes,stored_name,encrypted,created
             FROM note_attachments WHERE id=?",
        )?;
        let mut rows = stmt.query_map([att_id], |r| {
            Ok(AttachmentRow {
                id: r.get(0)?,
                note_id: r.get(1)?,
                name: r.get(2)?,
                ext: r.get(3)?,
                size_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                stored_name: r.get(5)?,
                encrypted: r.get::<_, i32>(6)? != 0,
                created: r.get(7)?,
            })
        })?;
        Ok(rows.next().transpose()?)
    }
    pub fn assign_attachments(&self, note_id: i32, ids: &[i32]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let tx = self.0.unchecked_transaction()?;
        for &aid in ids {
            tx.execute(
                "UPDATE note_attachments SET note_id=? WHERE id=? AND note_id=0",
                params![note_id, aid],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn set_attachment_encryption(&self, att_id: i32, stored_name: &str, encrypted: bool) -> Result<()> {
        self.0.execute(
            "UPDATE note_attachments SET stored_name=?, encrypted=? WHERE id=?",
            params![stored_name, encrypted, att_id],
        )?;
        Ok(())
    }
    pub fn list_all_encrypted_attachments(&self) -> Result<Vec<AttachmentRow>> {
        let mut stmt = self.0.prepare(
            "SELECT id,note_id,name,ext,size_bytes,stored_name,encrypted,created
             FROM note_attachments WHERE encrypted=1 ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AttachmentRow {
                id: r.get(0)?,
                note_id: r.get(1)?,
                name: r.get(2)?,
                ext: r.get(3)?,
                size_bytes: r.get::<_, i64>(4)?.max(0) as u64,
                stored_name: r.get(5)?,
                encrypted: r.get::<_, i32>(6)? != 0,
                created: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn delete_attachment(&self, att_id: i32) -> Result<Option<String>> {
        let row = self.get_attachment(att_id)?;
        if let Some(a) = row {
            self.0.execute("DELETE FROM note_attachments WHERE id=?", [att_id])?;
            return Ok(Some(a.stored_name));
        }
        Ok(None)
    }
    pub fn take_attachments_for_note(&self, note_id: i32) -> Result<Vec<String>> {
        let list = self.list_attachments(note_id)?;
        self.0.execute("DELETE FROM note_attachments WHERE note_id=?", [note_id])?;
        Ok(list.into_iter().map(|a| a.stored_name).collect())
    }
    pub fn update_vault_entry_cipher(&self, id: i32, title: &str, body: &str, doc_json: &str) -> Result<()> {
        self.0.execute(
            "UPDATE entries SET title=?, body=?, doc_json=? WHERE id=? AND vaulted=1",
            params![title, body, doc_json, id],
        )?;
        Ok(())
    }
    /// Save a Peluncur shortcut with optional monitor/zone placement and validated Chrome profile.
    #[allow(clippy::too_many_arguments)]
    pub fn save_link(
        &self,
        id: i32,
        title: &str,
        body: &str,
        star: bool,
        tag: &str,
        monitor: i32,
        zone: i32,
        profile: &str,
    ) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err("Judul belum diisi.".into());
        }
        let body = body.trim();
        validate_link(body)?;
        let profile = profile.trim();
        if !valid_chrome_profile(profile) {
            return Err("Nama profil Chrome tidak valid.".into());
        }
        let monitor = monitor.clamp(0, 8);
        let zone = zone.clamp(0, 10);
        let tag = tag.trim();
        let now = Local::now().timestamp_millis();
        if id == 0 {
            self.0.execute(
                "INSERT INTO entries(kind,title,body,star,due,changed,tag,repeat,remind,launch_monitor,launch_zone,launch_profile)
                VALUES(?,?,?,?,0,?,?,0,0,?,?,?)",
                params![LINK, title, body, star, now, tag, monitor, zone, profile],
            )?;
        } else {
            let n = self.0.execute(
                "UPDATE entries SET title=?,body=?,star=?,changed=?,tag=?,launch_monitor=?,launch_zone=?,launch_profile=?
                WHERE id=? AND kind=?",
                params![title, body, star, now, tag, monitor, zone, profile, id, LINK],
            )?;
            if n == 0 {
                return Err("Pintasan sudah dihapus.".into());
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn save(
        &self,
        id: i32,
        kind: i32,
        title: &str,
        body: &str,
        star: bool,
        due: i64,
    ) -> Result<()> {
        self.save_entry(id, kind, title, body, star, due, "", 0)
    }
    pub fn entry(&self, id: i32) -> Result<Option<Entry>> {
        let mut stmt = self.0.prepare(
            "SELECT id,kind,title,body,done,star,due,changed,finished,tag,repeat,sessions,remind,launch_monitor,launch_zone,launch_profile,vaulted,doc_json
            FROM entries WHERE id=?",
        )?;
        let mut rows = stmt.query_map([id], Self::map_entry)?;
        Ok(rows.next().transpose()?)
    }
    pub fn entries(&self, kind: i32) -> Result<Vec<Entry>> {
        let order = if kind == TASK {
            "ORDER BY done,star DESC,CASE WHEN due>0 THEN 0 ELSE 1 END,due ASC,changed DESC,id DESC"
        } else {
            "ORDER BY done,star DESC,due ASC,changed DESC,id DESC"
        };
        let sql = format!(
            "SELECT id,kind,title,body,done,star,due,changed,finished,tag,repeat,sessions,remind,launch_monitor,launch_zone,launch_profile,vaulted,doc_json
            FROM entries WHERE kind=? {order}"
        );
        let mut stmt = self.0.prepare(&sql)?;
        let rows = stmt.query_map([kind], Self::map_entry)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn agenda_entries(&self) -> Result<Vec<Entry>> {
        let mut stmt = self.0.prepare(
            "SELECT id,kind,title,body,done,star,due,changed,finished,tag,repeat,sessions,remind,launch_monitor,launch_zone,launch_profile,vaulted,doc_json
            FROM entries WHERE kind IN (1,3,4)
            ORDER BY CASE WHEN kind=3 THEN 0 ELSE done END,
                     vaulted DESC,
                     CASE WHEN (remind=1 OR kind=4) AND due>0 THEN 0 WHEN due>0 THEN 1 ELSE 2 END,
                     due ASC,
                     changed DESC,
                     id DESC",
        )?;
        let rows = stmt.query_map([], Self::map_entry)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    fn map_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<Entry> {
        let kind: i32 = r.get(1)?;
        let remind_col: bool = r.get(12)?;
        Ok(Entry {
            id: r.get(0)?,
            kind,
            title: r.get(2)?,
            body: r.get(3)?,
            done: r.get(4)?,
            star: r.get(5)?,
            due: r.get(6)?,
            changed: r.get(7)?,
            finished: r.get(8)?,
            tag: r.get(9)?,
            repeat: r.get(10)?,
            sessions: r.get(11)?,
            remind: remind_col || kind == ALARM,
            launch_monitor: r.get(13)?,
            launch_zone: r.get(14)?,
            launch_profile: r.get(15)?,
            vaulted: r.get::<_, i32>(16)? != 0,
            doc_json: r.get(17)?,
        })
    }
    pub fn restore_entry(&self, e: &Entry) -> Result<()> {
        self.0.execute(
            "INSERT INTO entries(kind,title,body,done,star,due,changed,finished,tag,repeat,sessions,remind,launch_monitor,launch_zone,launch_profile,vaulted,doc_json)
            VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                e.kind,
                e.title,
                e.body,
                e.done,
                e.star,
                e.due,
                e.changed,
                e.finished,
                e.tag,
                e.repeat,
                e.sessions,
                e.remind,
                e.launch_monitor,
                e.launch_zone,
                e.launch_profile,
                e.vaulted,
                e.doc_json
            ],
        )?;
        Ok(())
    }
    pub fn toggle(&self, id: i32, day: &str) -> Result<()> {
        self.0.execute(
            "UPDATE entries SET done=1-done,finished=CASE WHEN done=0 THEN ? ELSE '' END,
            changed=? WHERE id=? AND kind=1",
            params![day, Local::now().timestamp_millis(), id],
        )?;
        Ok(())
    }
    pub fn remove(&self, id: i32) -> Result<Option<Entry>> {
        let old = self.entry(id)?;
        self.0.execute("DELETE FROM entries WHERE id=?", [id])?;
        Ok(old)
    }
    pub fn clear_done_tasks(&self) -> Result<i32> {
        let n = self
            .0
            .execute("DELETE FROM entries WHERE kind=1 AND done=1 AND vaulted=0", [])?;
        Ok(n as i32)
    }
    pub fn next_alarm(&self) -> Result<Option<i64>> {
        Ok(self.0.query_row(
            "SELECT MIN(due) FROM entries WHERE kind IN (1,3,4) AND (kind=4 OR remind=1) AND done=0 AND due>0 AND vaulted=0",
            [],
            |r| r.get(0),
        )?)
    }
    pub fn next_alarm_before(&self, end_ts: i64) -> Result<Option<(String, i64)>> {
        let mut stmt = self.0.prepare(
            "SELECT title, due FROM entries WHERE kind IN (1,3,4) AND (kind=4 OR remind=1) AND done=0 AND due>0 AND due<=? AND vaulted=0 ORDER BY due LIMIT 1",
        )?;
        let mut rows = stmt.query_map([end_ts], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        Ok(rows.next().transpose()?)
    }
    pub fn insert_keylogs(&mut self, entries: &[crate::keylogger::KeylogEntry]) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let tx = self.0.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO keylogs(ts_ms, day, app, title, vk, label, ch, typing) VALUES(?,?,?,?,?,?,?,?)",
            )?;
            for e in entries {
                stmt.execute(params![
                    e.timestamp_ms,
                    e.day,
                    e.app,
                    e.window_title,
                    i32::from(e.vk_code),
                    e.label,
                    e.ch,
                    i32::from(e.typing_key),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
    pub fn query_keylogs(
        &self,
        day_filter: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<KeylogDbRow>> {
        let lim = limit.clamp(1, 5000) as i64;
        let q = query.trim();
        let esc_like = |s: &str| {
            let mut out = String::with_capacity(s.len() + 4);
            out.push('%');
            for ch in s.chars() {
                if matches!(ch, '\\' | '%' | '_') {
                    out.push('\\');
                }
                out.push(ch);
            }
            out.push('%');
            out
        };
        let mapper = |r: &rusqlite::Row<'_>| {
            Ok(KeylogDbRow {
                id: r.get(0)?,
                ts_ms: r.get(1)?,
                day: r.get(2)?,
                app: r.get(3)?,
                title: r.get(4)?,
                vk: r.get(5)?,
                label: r.get(6)?,
                ch: r.get(7)?,
                typing: r.get::<_, i32>(8)? != 0,
            })
        };
        let like_pat = if q.is_empty() { String::new() } else { esc_like(q) };
        let rows: Vec<KeylogDbRow> = match (day_filter, q.is_empty()) {
            (Some(d), true) => {
                let mut stmt = self.0.prepare(
                    "SELECT id, ts_ms, day, app, title, vk, label, ch, typing FROM keylogs WHERE day=? ORDER BY ts_ms DESC, id DESC LIMIT ?",
                )?;
                stmt.query_map(params![d, lim], mapper)?.collect::<rusqlite::Result<_>>()?
            }
            (None, true) => {
                let mut stmt = self.0.prepare(
                    "SELECT id, ts_ms, day, app, title, vk, label, ch, typing FROM keylogs ORDER BY ts_ms DESC, id DESC LIMIT ?",
                )?;
                stmt.query_map(params![lim], mapper)?.collect::<rusqlite::Result<_>>()?
            }
            (Some(d), false) => {
                let mut stmt = self.0.prepare(
                    "SELECT id, ts_ms, day, app, title, vk, label, ch, typing FROM keylogs
                     WHERE day=? AND (app LIKE ? ESCAPE '\\' OR title LIKE ? ESCAPE '\\' OR label LIKE ? ESCAPE '\\' OR ch LIKE ? ESCAPE '\\')
                     ORDER BY ts_ms DESC, id DESC LIMIT ?",
                )?;
                stmt.query_map(params![d, like_pat, like_pat, like_pat, like_pat, lim], mapper)?
                    .collect::<rusqlite::Result<_>>()?
            }
            (None, false) => {
                let mut stmt = self.0.prepare(
                    "SELECT id, ts_ms, day, app, title, vk, label, ch, typing FROM keylogs
                     WHERE app LIKE ? ESCAPE '\\' OR title LIKE ? ESCAPE '\\' OR label LIKE ? ESCAPE '\\' OR ch LIKE ? ESCAPE '\\'
                     ORDER BY ts_ms DESC, id DESC LIMIT ?",
                )?;
                stmt.query_map(params![like_pat, like_pat, like_pat, like_pat, lim], mapper)?
                    .collect::<rusqlite::Result<_>>()?
            }
        };
        Ok(rows)
    }
    pub fn prune_old_keylogs(&self, retain_days: i64) -> Result<usize> {
        let days = retain_days.clamp(7, 3650);
        let cutoff_ms = Local::now().timestamp_millis() - days * 86_400_000;
        let removed = self.0.execute("DELETE FROM keylogs WHERE ts_ms < ?", [cutoff_ms])?;
        Ok(removed)
    }
    pub fn keylog_stats(&self, day: &str) -> Result<KeylogStats> {
        let today_count: i32 = self.0.query_row(
            "SELECT COUNT(*) FROM keylogs WHERE day=?",
            [day],
            |r| r.get(0),
        )?;
        let total_count: i32 = self
            .0
            .query_row("SELECT COUNT(*) FROM keylogs", [], |r| r.get(0))?;
        let app_count: i32 = self.0.query_row(
            "SELECT COUNT(DISTINCT CASE WHEN app='' THEN 'Sistem' ELSE app END) FROM keylogs WHERE day=?",
            [day],
            |r| r.get(0),
        )?;
        Ok(KeylogStats {
            today_count,
            total_count,
            app_count,
        })
    }
    pub fn clear_keylogs(&self, day_filter: Option<&str>) -> Result<usize> {
        let n = if let Some(d) = day_filter {
            self.0.execute("DELETE FROM keylogs WHERE day=?", [d])?
        } else {
            self.0.execute("DELETE FROM keylogs", [])?
        };
        Ok(n)
    }
    pub fn ai_sessions(&self) -> Result<Vec<AiSessionRow>> {
        let mut stmt = self.0.prepare(
            "SELECT s.id, s.title, s.updated,
                    COALESCE((SELECT content FROM ai_messages m WHERE m.session_id=s.id ORDER BY m.id DESC LIMIT 1), ''),
                    (SELECT COUNT(*) FROM ai_messages m WHERE m.session_id=s.id),
                    s.pinned, s.summary, s.compacted_before_id, s.mode,
                    s.tokens_in, s.tokens_out, s.tokens_cached, s.last_prompt_tokens,
                    s.usage_exact, s.tool_calls
             FROM ai_sessions s ORDER BY s.pinned DESC, s.updated DESC, s.id DESC LIMIT 100",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AiSessionRow {
                id: r.get(0)?,
                title: r.get(1)?,
                updated: r.get(2)?,
                preview: r.get(3)?,
                msg_count: r.get(4)?,
                pinned: r.get::<_, i32>(5)? != 0,
                summary: r.get(6)?,
                compacted_before_id: r.get(7)?,
                mode: r.get(8)?,
                tokens_in: r.get(9)?,
                tokens_out: r.get(10)?,
                tokens_cached: r.get(11)?,
                last_prompt_tokens: r.get(12)?,
                usage_exact: r.get::<_, i32>(13)? != 0,
                tool_calls: r.get(14)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn ai_session(&self, id: i32) -> Result<Option<AiSessionRow>> {
        let mut stmt = self.0.prepare(
            "SELECT s.id, s.title, s.updated,
                    COALESCE((SELECT content FROM ai_messages m WHERE m.session_id=s.id ORDER BY m.id DESC LIMIT 1), ''),
                    (SELECT COUNT(*) FROM ai_messages m WHERE m.session_id=s.id),
                    s.pinned, s.summary, s.compacted_before_id, s.mode,
                    s.tokens_in, s.tokens_out, s.tokens_cached, s.last_prompt_tokens,
                    s.usage_exact, s.tool_calls
             FROM ai_sessions s WHERE s.id=?",
        )?;
        let mut rows = stmt.query_map([id], |r| {
            Ok(AiSessionRow {
                id: r.get(0)?,
                title: r.get(1)?,
                updated: r.get(2)?,
                preview: r.get(3)?,
                msg_count: r.get(4)?,
                pinned: r.get::<_, i32>(5)? != 0,
                summary: r.get(6)?,
                compacted_before_id: r.get(7)?,
                mode: r.get(8)?,
                tokens_in: r.get(9)?,
                tokens_out: r.get(10)?,
                tokens_cached: r.get(11)?,
                last_prompt_tokens: r.get(12)?,
                usage_exact: r.get::<_, i32>(13)? != 0,
                tool_calls: r.get(14)?,
            })
        })?;
        Ok(rows.next().transpose()?)
    }
    pub fn create_ai_session(&self, title: &str) -> Result<i32> {
        let now = Local::now().timestamp();
        let clean = title.trim();
        let t = if clean.is_empty() { "Obrolan Baru" } else { clean };
        self.0.execute(
            "INSERT INTO ai_sessions(title, created, updated) VALUES(?,?,?)",
            params![t, now, now],
        )?;
        Ok(self.0.last_insert_rowid() as i32)
    }
    pub fn rename_ai_session(&self, id: i32, title: &str) -> Result<()> {
        let clean = title.trim();
        if !clean.is_empty() {
            self.0.execute("UPDATE ai_sessions SET title=? WHERE id=?", params![clean, id])?;
        }
        Ok(())
    }
    pub fn set_ai_session_pinned(&self, id: i32, pinned: bool) -> Result<()> {
        self.0.execute(
            "UPDATE ai_sessions SET pinned=? WHERE id=?",
            params![if pinned { 1 } else { 0 }, id],
        )?;
        Ok(())
    }
    pub fn set_ai_session_mode(&self, id: i32, mode: i32) -> Result<()> {
        self.0.execute(
            "UPDATE ai_sessions SET mode=? WHERE id=?",
            params![mode.clamp(0, 2), id],
        )?;
        Ok(())
    }
    pub fn set_ai_session_compaction(
        &self,
        id: i32,
        summary: &str,
        compacted_before_id: i32,
    ) -> Result<()> {
        let now = Local::now().timestamp();
        self.0.execute(
            "UPDATE ai_sessions SET summary=?, compacted_before_id=?, last_prompt_tokens=0, updated=? WHERE id=?",
            params![summary.trim(), compacted_before_id, now, id],
        )?;
        Ok(())
    }
    pub fn update_ai_session_usage(
        &self,
        id: i32,
        add_in: i64,
        add_out: i64,
        add_cached: i64,
        last_prompt_tokens: i64,
        exact: bool,
        add_tool_calls: i32,
    ) -> Result<()> {
        self.0.execute(
            "UPDATE ai_sessions
             SET tokens_in = tokens_in + ?,
                 tokens_out = tokens_out + ?,
                 tokens_cached = tokens_cached + ?,
                 last_prompt_tokens = ?,
                 usage_exact = CASE WHEN ? = 1 THEN 1 ELSE usage_exact END,
                 tool_calls = tool_calls + ?
             WHERE id = ?",
            params![
                add_in.max(0),
                add_out.max(0),
                add_cached.max(0),
                last_prompt_tokens.max(0),
                if exact { 1 } else { 0 },
                add_tool_calls.max(0),
                id
            ],
        )?;
        Ok(())
    }
    pub fn delete_ai_session(&self, id: i32) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM ai_messages WHERE session_id=?", [id])?;
        tx.execute("DELETE FROM ai_sessions WHERE id=?", [id])?;
        tx.commit()?;
        Ok(())
    }
    pub fn ai_messages(&self, session_id: i32) -> Result<Vec<AiMessageRow>> {
        let mut stmt = self.0.prepare(
            "SELECT id, role, content, actions, trace_json, tokens_in, tokens_out, duration_ms, model, mode, ts
             FROM ai_messages WHERE session_id=? ORDER BY id DESC LIMIT 500",
        )?;
        let rows = stmt.query_map([session_id], |r| {
            Ok(AiMessageRow {
                id: r.get(0)?,
                role: r.get(1)?,
                content: r.get(2)?,
                actions: r.get(3)?,
                trace_json: r.get(4)?,
                tokens_in: r.get(5)?,
                tokens_out: r.get(6)?,
                duration_ms: r.get(7)?,
                model: r.get(8)?,
                mode: r.get(9)?,
                ts: r.get(10)?,
            })
        })?;
        let mut out: Vec<AiMessageRow> = rows.collect::<rusqlite::Result<_>>()?;
        out.reverse();
        Ok(out)
    }
    #[cfg(test)]
    pub fn append_ai_message(
        &self,
        session_id: i32,
        role: &str,
        content: &str,
        actions: &str,
    ) -> Result<()> {
        let _ = self.append_ai_message_ex(session_id, role, content, actions, "", 0, 0, 0, "", 0)?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn append_ai_message_ex(
        &self,
        session_id: i32,
        role: &str,
        content: &str,
        actions: &str,
        trace_json: &str,
        tokens_in: i64,
        tokens_out: i64,
        duration_ms: i64,
        model: &str,
        mode: i32,
    ) -> Result<i32> {
        let now = Local::now().timestamp();
        let tx = self.0.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO ai_messages(session_id, role, content, actions, trace_json, tokens_in, tokens_out, duration_ms, model, mode, ts)
             VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            params![
                session_id,
                role,
                content,
                actions,
                trace_json,
                tokens_in.max(0),
                tokens_out.max(0),
                duration_ms.max(0),
                model,
                mode.clamp(0, 2),
                now
            ],
        )?;
        let id = tx.last_insert_rowid() as i32;
        tx.execute(
            "UPDATE ai_sessions SET updated=? WHERE id=?",
            params![now, session_id],
        )?;
        tx.commit()?;
        Ok(id)
    }
    pub fn delete_ai_message(&self, msg_id: i32) -> Result<()> {
        self.0.execute("DELETE FROM ai_messages WHERE id=?", [msg_id])?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub fn insert_notification(
        &self,
        source: &str,
        thread_key: &str,
        title: &str,
        body: &str,
        created_at: i64,
        time_label: &str,
        action_kind: &str,
        action_payload: &str,
        dedup: bool,
    ) -> Result<i32> {
        let src = source.trim();
        let tkey = thread_key.trim();
        if dedup {
            let existing: Option<i32> = self
                .0
                .query_row(
                    "SELECT id FROM notifications WHERE source=? AND thread_key=? AND dismissed=0 ORDER BY id DESC LIMIT 1",
                    params![src, tkey],
                    |r| r.get(0),
                )
                .ok();
            if let Some(id) = existing {
                self.0.execute(
                    "UPDATE notifications SET title=?, body=?, created_at=?, time_label=?, action_kind=?, action_payload=? WHERE id=?",
                    params![title, body, created_at, time_label, action_kind, action_payload, id],
                )?;
                return Ok(id);
            }
        }
        self.0.execute(
            "INSERT INTO notifications(source,thread_key,title,body,created_at,time_label,action_kind,action_payload,dismissed)
             VALUES(?,?,?,?,?,?,?,?,0)",
            params![src, tkey, title, body, created_at, time_label, action_kind, action_payload],
        )?;
        Ok(self.0.last_insert_rowid() as i32)
    }
    pub fn active_notifications(&self, limit: usize) -> Result<Vec<NotifRow>> {
        let lim = limit.clamp(1, 500) as i64;
        let mut stmt = self.0.prepare(
            "SELECT id, source, thread_key, title, body, created_at, time_label, action_kind, action_payload
             FROM notifications WHERE dismissed=0 ORDER BY created_at DESC, id DESC LIMIT ?",
        )?;
        let rows = stmt.query_map([lim], |r| {
            Ok(NotifRow {
                id: r.get(0)?,
                source: r.get(1)?,
                thread_key: r.get(2)?,
                title: r.get(3)?,
                body: r.get(4)?,
                created_at: r.get(5)?,
                time_label: r.get(6)?,
                action_kind: r.get(7)?,
                action_payload: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn dismiss_notification(&self, id: i32) -> Result<Option<(String, String)>> {
        let prev: Option<(String, String)> = self
            .0
            .query_row(
                "SELECT source, action_payload FROM notifications WHERE id=? AND dismissed=0",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        self.0
            .execute("UPDATE notifications SET dismissed=1 WHERE id=?", [id])?;
        Ok(prev)
    }
    pub fn dismiss_notification_thread(
        &self,
        source: &str,
        thread_key: &str,
    ) -> Result<Vec<String>> {
        let mut stmt = self.0.prepare(
            "SELECT action_payload FROM notifications WHERE source=? AND thread_key=? AND dismissed=0",
        )?;
        let payloads: Vec<String> = stmt
            .query_map(params![source, thread_key], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        self.0.execute(
            "UPDATE notifications SET dismissed=1 WHERE source=? AND thread_key=? AND dismissed=0",
            params![source, thread_key],
        )?;
        Ok(payloads)
    }
    pub fn clear_notifications(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.0.prepare(
            "SELECT source, action_payload FROM notifications WHERE dismissed=0",
        )?;
        let rows: Vec<(String, String)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        self.0
            .execute("UPDATE notifications SET dismissed=1 WHERE dismissed=0", [])?;
        Ok(rows)
    }
    pub fn purge_whatsapp_notifications(&self) -> Result<()> {
        self.0
            .execute("DELETE FROM notifications WHERE source='whatsapp'", [])?;
        Ok(())
    }
    pub fn clear_notification_action_by_payload(&self, source: &str, payload: &str) -> Result<()> {
        self.0.execute(
            "UPDATE notifications SET action_payload='' WHERE source=? AND action_payload=?",
            params![source, payload],
        )?;
        Ok(())
    }
    pub fn due(&self, now: i64) -> Result<Vec<(i32, String, i32, i64)>> {
        let mut stmt = self.0.prepare(
            "SELECT id,title,repeat,due FROM entries WHERE kind IN (1,3,4) AND (kind=4 OR remind=1) AND done=0 AND due>0 AND due<=? ORDER BY due",
        )?;
        let rows = stmt.query_map([now], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn fire_alarm(&self, id: i32, now: i64) -> Result<()> {
        if let Some(e) = self.entry(id)?
            && (e.kind == ALARM || e.remind)
        {
            if e.repeat > 0 {
                let next = next_occurrence(e.due, e.repeat, now);
                self.0.execute(
                    "UPDATE entries SET due=?,remind=1,done=0,changed=? WHERE id=?",
                    params![next, Local::now().timestamp_millis(), id],
                )?;
            } else if e.kind == ALARM {
                self.0
                    .execute("UPDATE entries SET done=1,remind=0 WHERE id=?", [id])?;
            } else {
                // Keep unified tasks/notes alive after a one-time reminder fires.
                self.0
                    .execute("UPDATE entries SET remind=0 WHERE id=?", [id])?;
            }
        }
        Ok(())
    }
    pub fn snooze_alarm(&self, id: i32, minutes: i32, now: i64) -> Result<()> {
        let base = self.entry(id)?.map_or(now, |e| e.due.max(now));
        let due = base + i64::from(minutes.max(1)) * 60;
        self.0.execute(
            "UPDATE entries SET due=?,remind=1,done=CASE WHEN kind=4 THEN 0 ELSE done END,changed=? WHERE id=? AND kind IN (1,3,4)",
            params![due, Local::now().timestamp_millis(), id],
        )?;
        Ok(())
    }
    pub fn focus_seconds(&self, day: &str) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT COALESCE((SELECT CASE WHEN seconds > 0 THEN seconds ELSE minutes * 60 END FROM focus WHERE day=?1), 0)",
            [day],
            |r| r.get(0),
        )?)
    }
    pub fn set_focus_seconds(&self, day: &str, secs: i64) -> Result<()> {
        let s = secs.max(0);
        let mins = (s / 60) as i32;
        self.0.execute(
            "INSERT INTO focus(day,minutes,sessions,seconds) VALUES(?,?,0,?)
            ON CONFLICT(day) DO UPDATE SET minutes=excluded.minutes,seconds=excluded.seconds",
            params![day, mins, s],
        )?;
        Ok(())
    }
    pub fn totals(&self, day: &str) -> Result<(i32, i32, i32)> {
        Ok(self.0.query_row(
            "SELECT
            (SELECT COUNT(*) FROM entries WHERE kind=1 AND finished=?1 AND done=1),
            COALESCE((SELECT CASE WHEN seconds > 0 THEN seconds / 60 ELSE minutes END FROM focus WHERE day=?1),0),
            COALESCE((SELECT sessions FROM focus WHERE day=?1),0)",
            [day],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?)
    }
    pub fn focus_week(&self, end_day: &str) -> Result<Vec<(String, i32, i32)>> {
        let days = last_n_days(end_day, 7)?;
        let start = days[0].as_str();
        let mut stmt = self
            .0
            .prepare("SELECT day,CASE WHEN seconds > 0 THEN seconds / 60 ELSE minutes END,sessions FROM focus WHERE day>=? AND day<=?")?;
        let mut map = HashMap::new();
        for row in stmt.query_map(params![start, end_day], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i32>(1)?, r.get::<_, i32>(2)?))
        })? {
            let (d, m, s) = row?;
            map.insert(d, (m, s));
        }
        Ok(days
            .into_iter()
            .map(|d| {
                let (m, s) = map.get(&d).copied().unwrap_or((0, 0));
                (d, m, s)
            })
            .collect())
    }
    pub fn done_tasks_week(&self, end_day: &str) -> Result<i32> {
        let days = last_n_days(end_day, 7)?;
        Ok(self.0.query_row(
            "SELECT COUNT(*) FROM entries WHERE kind=1 AND done=1 AND finished>=? AND finished<=?",
            params![days[0], end_day],
            |r| r.get(0),
        )?)
    }
}

pub fn last_n_days(end_day: &str, n: i64) -> Result<Vec<String>> {
    let end = NaiveDate::parse_from_str(end_day, "%Y-%m-%d")?;
    let n = n.max(1);
    Ok((0..n)
        .rev()
        .map(|off| (end - Duration::days(off)).to_string())
        .collect())
}

pub fn short_day_label(day_iso: &str) -> String {
    let Ok(d) = NaiveDate::parse_from_str(day_iso, "%Y-%m-%d") else {
        return day_iso.to_string();
    };
    let names = ["Sen", "Sel", "Rab", "Kam", "Jum", "Sab", "Min"];
    names[d.weekday().num_days_from_monday() as usize].to_string()
}

pub fn shift_day_iso(day_iso: &str, delta: i64) -> String {
    NaiveDate::parse_from_str(day_iso, "%Y-%m-%d")
        .map(|d| (d + Duration::days(delta)).to_string())
        .unwrap_or_else(|_| day_iso.to_string())
}

pub fn next_occurrence(due: i64, repeat: i32, now: i64) -> i64 {
    let Some(mut dt) = Local.timestamp_opt(due, 0).single() else {
        return now + 86_400;
    };
    let target_time = dt.time();
    for _ in 0..400 {
        let step = match repeat {
            3 => 7,
            _ => 1,
        };
        let next_date = dt.date_naive() + Duration::days(step);
        if repeat == 2 && matches!(next_date.weekday(), Weekday::Sat | Weekday::Sun) {
            dt = Local
                .from_local_datetime(&NaiveDateTime::new(next_date, target_time))
                .earliest()
                .unwrap_or(dt + Duration::days(1));
            continue;
        }
        let candidate = Local
            .from_local_datetime(&NaiveDateTime::new(next_date, target_time))
            .earliest()
            .unwrap_or(dt + Duration::days(step));
        dt = candidate;
        if dt.timestamp() > now {
            return dt.timestamp();
        }
    }
    now + 86_400
}

pub fn repeat_label(repeat: i32) -> &'static str {
    match repeat {
        1 => "Harian",
        2 => "Hari kerja",
        3 => "Mingguan",
        _ => "",
    }
}

pub fn friendly_app_name(exe: &str) -> String {
    let lower = exe.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "code.exe" => "VS Code",
        "chrome.exe" => "Chrome",
        "msedge.exe" => "Edge",
        "firefox.exe" => "Firefox",
        "brave.exe" => "Brave",
        "opera.exe" => "Opera",
        "explorer.exe" => "File Explorer",
        "windowsterminal.exe" => "Terminal",
        "powershell.exe" | "pwsh.exe" => "PowerShell",
        "cmd.exe" => "Command Prompt",
        "winword.exe" => "Word",
        "excel.exe" => "Excel",
        "powerpnt.exe" => "PowerPoint",
        "onenote.exe" => "OneNote",
        "outlook.exe" | "olk.exe" => "Outlook",
        "discord.exe" => "Discord",
        "spotify.exe" => "Spotify",
        "telegram.exe" => "Telegram",
        "whatsapp.exe" | "whatsapp.root.exe" => "WhatsApp",
        "zoom.exe" => "Zoom",
        "teams.exe" | "ms-teams.exe" => "Teams",
        "notepad.exe" => "Notepad",
        "steam.exe" => "Steam",
        "obs64.exe" => "OBS Studio",
        "vlc.exe" => "VLC",
        "sorela.exe" => "Sorela",
        "antigravity.exe" => "Antigravity",
        "voicemeeterpro.exe" | "voicemeeter.exe" => "VoiceMeeter",
        _ => "",
    };
    if !mapped.is_empty() {
        return mapped.to_string();
    }
    exe.strip_suffix(".exe")
        .or_else(|| exe.strip_suffix(".EXE"))
        .unwrap_or(exe)
        .to_string()
}

pub fn parse_date_optional(value: &str) -> Result<i64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let date = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map_err(|_| "Format tenggat YYYY-MM-DD, misalnya 2027-01-30.")?;
    let dt = NaiveDateTime::new(date, NaiveTime::from_hms_opt(23, 59, 0).unwrap());
    Ok(Local
        .from_local_datetime(&dt)
        .single()
        .ok_or("Tanggal lokal tidak valid.")?
        .timestamp())
}

pub fn shift_alarm_str(current: &str, days: i64, minutes: i64) -> String {
    let base = parse_due(current)
        .ok()
        .and_then(|ts| Local.timestamp_opt(ts, 0).single())
        .unwrap_or_else(Local::now);
    let next = base + Duration::days(days) + Duration::minutes(minutes);
    next.format("%Y-%m-%d %H:%M").to_string()
}

pub fn preset_alarm_str(preset: &str) -> String {
    let now = Local::now();
    let target = match preset {
        "17:00" => {
            let today = NaiveDateTime::new(
                now.date_naive(),
                NaiveTime::from_hms_opt(17, 0, 0).unwrap(),
            );
            let cand = Local
                .from_local_datetime(&today)
                .earliest()
                .unwrap_or(now + Duration::hours(1));
            if cand > now {
                cand
            } else {
                cand + Duration::days(1)
            }
        }
        "tomorrow9" => {
            let tomorrow = now.date_naive() + Duration::days(1);
            let dt = NaiveDateTime::new(tomorrow, NaiveTime::from_hms_opt(9, 0, 0).unwrap());
            Local
                .from_local_datetime(&dt)
                .earliest()
                .unwrap_or(now + Duration::days(1))
        }
        s => {
            let mins = s.parse::<i64>().unwrap_or(15);
            now + Duration::minutes(mins)
        }
    };
    target.format("%Y-%m-%d %H:%M").to_string()
}

pub fn validate_link(target: &str) -> Result<()> {
    if !target.chars().any(|c| c.is_control()) && !target.contains('"') {
        let lower = target.to_ascii_lowercase();
        if let Some(host) = lower
            .strip_prefix("https://")
            .or_else(|| lower.strip_prefix("http://"))
        {
            if !host.starts_with('/') && !host.is_empty() && !target.contains([' ', '\\']) {
                return Ok(());
            }
        }
        let p = Path::new(target);
        if p.is_absolute()
            && target.as_bytes().get(1) == Some(&b':')
            && (p.is_dir()
                || ((lower.ends_with(".exe") || lower.ends_with(".lnk")) && p.is_file()))
        {
            return Ok(());
        }
    }
    Err("Masukkan URL http(s), folder lokal, atau file .exe/.lnk yang ada.".into())
}
pub fn valid_chrome_profile(profile: &str) -> bool {
    let p = profile.trim();
    if p.is_empty() {
        return true;
    }
    p.len() <= 64
        && p != "."
        && p != ".."
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-' | b'.'))
}
pub fn launch_zone_label(zone: i32) -> &'static str {
    match zone {
        1 => "Penuh",
        2 => "Kiri",
        3 => "Kanan",
        4 => "Atas",
        5 => "Bawah",
        6 => "Kiri atas",
        7 => "Kanan atas",
        8 => "Kiri bawah",
        9 => "Kanan bawah",
        10 => "Tengah",
        _ => "Default",
    }
}
pub fn launch_zone_rect(work: crate::layout::Area, zone: i32) -> crate::layout::Area {
    let hw = work.w / 2;
    let hh = work.h / 2;
    match zone {
        2 => crate::layout::Area::new(work.x, work.y, hw, work.h),
        3 => crate::layout::Area::new(work.x + hw, work.y, work.w - hw, work.h),
        4 => crate::layout::Area::new(work.x, work.y, work.w, hh),
        5 => crate::layout::Area::new(work.x, work.y + hh, work.w, work.h - hh),
        6 => crate::layout::Area::new(work.x, work.y, hw, hh),
        7 => crate::layout::Area::new(work.x + hw, work.y, work.w - hw, hh),
        8 => crate::layout::Area::new(work.x, work.y + hh, hw, work.h - hh),
        9 => crate::layout::Area::new(work.x + hw, work.y + hh, work.w - hw, work.h - hh),
        10 => {
            let w = (work.w * 4) / 5;
            let h = (work.h * 4) / 5;
            crate::layout::Area::new(work.x + (work.w - w) / 2, work.y + (work.h - h) / 2, w, h)
        }
        _ => work,
    }
}
pub fn parse_due(value: &str) -> Result<i64> {
    let dt = NaiveDateTime::parse_from_str(value.trim(), "%Y-%m-%d %H:%M")
        .map_err(|_| "Gunakan format tanggal YYYY-MM-DD HH:MM, misalnya 2027-01-30 09:15.")?;
    Ok(Local
        .from_local_datetime(&dt)
        .single()
        .ok_or("Waktu lokal tidak valid.")?
        .timestamp())
}
pub fn local_time(secs: i64, fmt: &str) -> String {
    Local
        .timestamp_opt(secs, 0)
        .single()
        .map(|x| x.format(fmt).to_string())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotifRow {
    pub id: i32,
    pub source: String,
    pub thread_key: String,
    pub title: String,
    pub body: String,
    pub created_at: i64,
    pub time_label: String,
    pub action_kind: String,
    pub action_payload: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeylogDbRow {
    pub id: i32,
    pub ts_ms: i64,
    pub day: String,
    pub app: String,
    pub title: String,
    pub vk: i32,
    pub label: String,
    pub ch: String,
    pub typing: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeylogStats {
    pub today_count: i32,
    pub total_count: i32,
    pub app_count: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeylogSession {
    pub app: String,
    pub title: String,
    pub time_label: String,
    pub key_count: usize,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeylogAppStat {
    pub name: String,
    pub count: usize,
    pub ratio: f32,
}

pub fn format_app_display(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return "Sistem".into();
    }
    let with_exe = if t.to_ascii_lowercase().ends_with(".exe") {
        t.to_string()
    } else {
        format!("{t}.exe")
    };
    let mapped = friendly_app_name(&with_exe);
    if !mapped.eq_ignore_ascii_case(t) {
        return mapped;
    }
    let mut chars = t.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
        _ => t.to_string(),
    }
}

pub fn build_keylog_apps(rows: &[KeylogDbRow]) -> Vec<KeylogAppStat> {
    if rows.is_empty() {
        return Vec::new();
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for r in rows {
        let name = format_app_display(&r.app);
        *counts.entry(name).or_insert(0) += 1;
    }
    let total = rows.len().max(1) as f32;
    let mut out: Vec<KeylogAppStat> = counts
        .into_iter()
        .map(|(name, count)| KeylogAppStat {
            name,
            count,
            ratio: (count as f32 / total).clamp(0.0, 1.0),
        })
        .collect();
    out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    out
}

pub fn build_keylog_sessions(rows_newest_first: &[KeylogDbRow], gap_ms: i64) -> Vec<KeylogSession> {
    let mut sessions: Vec<KeylogSession> = Vec::new();
    let mut cur_app = String::new();
    let mut cur_title = String::new();
    let mut first_ts = 0i64;
    let mut last_ts = 0i64;
    let mut key_count = 0usize;
    let mut buf = String::new();

    let flush = |sessions: &mut Vec<KeylogSession>,
                 app: &str,
                 title: &str,
                 first_ts: i64,
                 last_ts: i64,
                 key_count: usize,
                 buf: &str| {
        let trimmed = buf.trim();
        if trimmed.is_empty() || key_count == 0 {
            return;
        }
        let t0 = local_time(first_ts / 1000, "%H:%M:%S");
        let t1 = local_time(last_ts / 1000, "%H:%M");
        let time_label = if t0.starts_with(&t1) {
            t0
        } else {
            format!("{t0} – {t1}")
        };
        sessions.push(KeylogSession {
            app: format_app_display(app),
            title: title.to_string(),
            time_label,
            key_count,
            text: trimmed.to_string(),
        });
    };

    for row in rows_newest_first.iter().rev() {
        let row_app = format_app_display(&row.app);
        let same_ctx = row_app == cur_app
            && row.title == cur_title
            && key_count > 0
            && row.ts_ms.saturating_sub(last_ts) <= gap_ms;
        if !same_ctx {
            flush(&mut sessions, &cur_app, &cur_title, first_ts, last_ts, key_count, &buf);
            cur_app = row_app;
            cur_title.clone_from(&row.title);
            first_ts = row.ts_ms;
            last_ts = row.ts_ms;
            key_count = 0;
            buf.clear();
        } else {
            last_ts = row.ts_ms;
        }
        if !row.ch.is_empty() {
            if row.ch == "\x08" {
                buf.pop();
            } else {
                buf.push_str(&row.ch);
            }
            key_count += 1;
        }
    }
    flush(&mut sessions, &cur_app, &cur_title, first_ts, last_ts, key_count, &buf);
    sessions.reverse();
    sessions
}

pub fn keylogs_to_csv(rows: &[KeylogDbRow]) -> String {
    let esc = |s: &str| {
        if s.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    let mut out = String::from("waktu,hari,aplikasi,jendela,tombol,teks,ketikan\n");
    for r in rows {
        let t = local_time(r.ts_ms / 1000, "%Y-%m-%d %H:%M:%S");
        out.push_str(&format!(
            "{},{},{},{},{},{},{}\n",
            esc(&t),
            esc(&r.day),
            esc(&r.app),
            esc(&r.title),
            esc(&r.label),
            esc(&r.ch),
            if r.typing { "ya" } else { "tidak" }
        ));
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiSessionRow {
    pub id: i32,
    pub title: String,
    pub updated: i64,
    pub preview: String,
    pub msg_count: i32,
    pub pinned: bool,
    pub summary: String,
    pub compacted_before_id: i32,
    pub mode: i32,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub tokens_cached: i64,
    pub last_prompt_tokens: i64,
    pub usage_exact: bool,
    pub tool_calls: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiMessageRow {
    pub id: i32,
    pub role: String,
    pub content: String,
    pub actions: String,
    pub trace_json: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub duration_ms: i64,
    pub model: String,
    pub mode: i32,
    pub ts: i64,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whatsapp_settings_migrate_and_reject_unknown_preview() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("sorela-wa-settings-{}-{}",
            std::process::id(), Local::now().timestamp_micros()));
        fs::create_dir(&dir)?;
        fs::write(dir.join("pengaturan.toml"), "tray = true\n")?;
        let old = Settings::read(&dir)?;
        assert_eq!(old.whatsapp.preview, "full");
        assert_eq!(old.whatsapp.memory_mode, "hemat");
        assert!(old.whatsapp.mute_during_focus);
        assert!(old.whatsapp.notifications_allowed);
        assert!(!old.whatsapp.resume_requested);
        fs::write(dir.join("pengaturan.toml"), "[whatsapp]\npreview = \"invalid\"\nmemory_mode = \"adaptive\"\n")?;
        let migrated = Settings::read(&dir)?;
        assert_eq!(migrated.whatsapp.preview, "private");
        assert_eq!(migrated.whatsapp.memory_mode, "hemat");
        fs::write(dir.join("pengaturan.toml"), "[whatsapp]\nmemory_mode = \"normal\"\n")?;
        assert_eq!(Settings::read(&dir)?.whatsapp.memory_mode, "full");
        fs::write(dir.join("pengaturan.toml"), "[whatsapp]\nmemory_mode = \"sleep\"\n")?;
        assert_eq!(Settings::read(&dir)?.whatsapp.memory_mode, "sleep");
        let root = std::env::temp_dir().canonicalize()?;
        let actual = dir.canonicalize()?;
        assert_eq!(actual.parent(), Some(root.as_path()));
        fs::remove_dir_all(actual)?;
        Ok(())
    }
    fn mem() -> Store {
        Store::open(Path::new(":memory:")).unwrap()
    }
    #[test]
    fn tasks_order_edit_and_finish() -> Result<()> {
        let db = mem();
        db.save(0, TASK, "  biasa ", "", false, 0)?;
        db.save(0, TASK, "segera", "", true, 0)?;
        let first = &db.entries(TASK)?[0];
        assert_eq!(first.title, "segera");
        db.toggle(first.id, "today")?;
        assert_eq!(db.totals("today")?.0, 1);
        assert_eq!(db.entries(TASK)?[0].title, "biasa");
        db.save(first.id, TASK, "baru", "desc", false, 0)?;
        assert!(db.entries(TASK)?[1].done);
        assert_eq!(db.entries(TASK)?[1].body, "desc");
        db.toggle(first.id, "today")?;
        assert_eq!(db.totals("today")?.0, 0);
        let removed = db.remove(first.id)?.unwrap();
        assert_eq!(db.entries(TASK)?.len(), 1);
        db.restore_entry(&removed)?;
        assert_eq!(db.entries(TASK)?.len(), 2);
        Ok(())
    }
    #[test]
    fn alarm_once_repeat_snooze_and_reschedule() -> Result<()> {
        let db = mem();
        let t = Local::now().timestamp() + 60;
        db.save_entry(0, ALARM, "uji", "", false, t, "", 0)?;
        assert_eq!(db.next_alarm()?, Some(t));
        assert!(db.due(t - 1)?.is_empty());
        let id = db.due(t)?[0].0;
        db.fire_alarm(id, t)?;
        assert!(db.due(t + 100)?.is_empty());
        assert_eq!(db.next_alarm()?, None);
        db.save_entry(id, ALARM, "uji", "", false, t + 10, "", 1)?;
        db.fire_alarm(id, t + 10)?;
        let next = db.entry(id)?.unwrap();
        assert!(!next.done && next.due > t + 10);
        db.snooze_alarm(id, 15, t + 10)?;
        assert!(db.entry(id)?.unwrap().due >= next.due + 900);
        assert!(parse_due("2026-02-30 10:30").is_err());
        Ok(())
    }
    #[test]
    fn statistics_by_day_and_week() -> Result<()> {
        let db = mem();
        db.save_entry(0, TASK, "t1", "", false, 0, "Kerja", 0)?;
        let tid = db.entries(TASK)?[0].id;
        db.set_focus_seconds("2026-12-25", 25 * 60)?;
        db.set_focus_seconds("2026-12-26", 15 * 60 + 45)?;
        assert_eq!(db.focus_seconds("2026-12-26")?, 945);
        assert_eq!(db.totals("2026-12-26")?.1, 15);
        let week = db.focus_week("2026-12-26")?;
        assert_eq!(week.len(), 7);
        assert_eq!(week[5].1, 25);
        assert_eq!(week[6].1, 15);
        assert_eq!(tid > 0, true);
        assert_eq!(friendly_app_name("Code.exe"), "VS Code");
        Ok(())
    }
    #[test]
    fn clear_done_and_tags_migration() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "sorela-mig-col-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        fs::create_dir(&dir)?;
        let file = dir.join("old.sqlite3");
        {
            // Simulate legacy v0.3 schema without tag/repeat/sessions columns.
            let raw = Connection::open(&file)?;
            raw.execute_batch(
                "CREATE TABLE entries(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,kind INTEGER NOT NULL,title TEXT NOT NULL,
                    body TEXT NOT NULL DEFAULT '',done INTEGER NOT NULL DEFAULT 0,
                    star INTEGER NOT NULL DEFAULT 0,due INTEGER NOT NULL DEFAULT 0,changed INTEGER NOT NULL,
                    finished TEXT NOT NULL DEFAULT '');
                 INSERT INTO entries(kind,title,done,changed,finished) VALUES(1,'lama',1,1,'2026-12-26');",
            )?;
        }
        let db = Store::open(&file)?;
        assert_eq!(db.entries(TASK)?.len(), 1);
        assert_eq!(db.clear_done_tasks()?, 1);
        assert!(db.entries(TASK)?.is_empty());
        db.save_entry(0, NOTE, "n", "halo", false, 0, "Ide", 0)?;
        assert_eq!(db.entries(NOTE)?[0].tag, "Ide");
        drop(db);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
    #[test]
    fn persist_notes_and_settings() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "rk-test-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        fs::create_dir(&dir)?;
        let file = dir.join("test.sqlite3");
        {
            let db = Store::open(&file)?;
            db.save(0, NOTE, "Contoh ✨", "Baris 1\nBaris 2", true, 0)?;
            db.save(0, LINK, "Tes", "https://example.com", false, 0)?;
            let mut prefs = Settings::default();
            prefs.write(&dir)?;
            prefs.focus_target_minutes = 360;
            prefs.write(&dir)?;
        }
        {
            let db = Store::open(&file)?;
            assert_eq!(db.entries(NOTE)?[0].body, "Baris 1\nBaris 2");
            assert!(db.entries(NOTE)?[0].star);
            assert_eq!(db.entries(LINK)?[0].body, "https://example.com");
            let p = Settings::read(&dir)?;
            assert_eq!(p.focus_target_minutes, 360);
        }
        fs::remove_file(file)?;
        fs::remove_file(dir.join("pengaturan.toml"))?;
        fs::remove_dir(dir)?;
        Ok(())
    }
    #[test]
    fn launcher_and_defaults() {
        assert!(validate_link("https://example.com").is_ok());
        for s in [
            "file:///a",
            "javascript:alert(1)",
            "cmd /c start",
            "https://",
            "",
        ] {
            assert!(validate_link(s).is_err())
        }
        let d = Settings::default();
        assert!(d.focus_sound && d.focus_target_minutes == 480 && d.island_enabled);
    }
    #[test]
    fn links_layout_presets_and_cleanup_migration() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "sorela-v09-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        fs::create_dir(&dir)?;
        let db_path = dir.join("s.sqlite3");
        {
            let raw = Connection::open(&db_path)?;
            raw.execute_batch(
                "CREATE TABLE entries(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,kind INTEGER NOT NULL,title TEXT NOT NULL,
                    body TEXT NOT NULL DEFAULT '',done INTEGER NOT NULL DEFAULT 0,
                    star INTEGER NOT NULL DEFAULT 0,due INTEGER NOT NULL DEFAULT 0,changed INTEGER NOT NULL,
                    finished TEXT NOT NULL DEFAULT '',tag TEXT NOT NULL DEFAULT '',
                    repeat INTEGER NOT NULL DEFAULT 0,sessions INTEGER NOT NULL DEFAULT 0,
                    remind INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE usage(day TEXT NOT NULL,app TEXT NOT NULL,seconds INTEGER NOT NULL,PRIMARY KEY(day,app));
                 INSERT INTO usage VALUES('2026-12-26','Code.exe',120);
                 INSERT INTO entries(kind,title,body,changed) VALUES(2,'old snippet','secret',1);",
            )?;
        }
        let db = Store::open(&db_path)?;
        let has_usage: bool = db.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='usage')",
            [],
            |r| r.get(0),
        )?;
        assert!(!has_usage);
        assert!(db.entries(2)?.is_empty());
        assert!(db.save_entry(0, 2, "Nope", "x", false, 0, "", 0).is_err());
        db.save_entry(0, LINK, "Docs", "https://example.com", true, 0, "Kerja", 0)?;
        assert_eq!(db.entries(LINK)?[0].tag, "Kerja");
        let mut prefs = Settings::default();
        prefs.layout_presets.push(crate::layout::LayoutPreset {
            name: "Coding".into(),
            layout: 3,
            gap: 10,
            split: 65,
        });
        prefs.write(&dir)?;
        // Old settings keys `clipboard` and `tracking` must still deserialize cleanly.
        let mut raw_toml = fs::read_to_string(dir.join("pengaturan.toml"))?;
        raw_toml.push_str("\nclipboard = true\ntracking = true\n");
        fs::write(dir.join("pengaturan.toml"), raw_toml)?;
        let read = Settings::read(&dir)?;
        assert_eq!(read.layout_presets.len(), 1);
        assert_eq!(read.layout_presets[0].name, "Coding");
        assert_eq!(read.layout_presets[0].split, 65);
        drop(db);
        fs::remove_dir_all(&dir)?;
        Ok(())
    }
    #[test]
    fn migrate_legacy_dir_preserves_old_files() -> Result<()> {
        let base = std::env::temp_dir().join(format!(
            "sorela-mig-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        let old = base.join("RuangKerja");
        let new = base.join("Sorela");
        fs::create_dir_all(&old)?;
        fs::write(old.join("ruangkerja.sqlite3"), b"db")?;
        fs::write(old.join("pengaturan.toml"), b"tray = true\n")?;
        migrate_legacy_dir(&old, &new)?;
        assert_eq!(fs::read(new.join("sorela.sqlite3"))?, b"db");
        assert_eq!(fs::read(new.join("pengaturan.toml"))?, b"tray = true\n");
        assert!(old.join("ruangkerja.sqlite3").exists());
        fs::write(new.join("pengaturan.toml"), b"tray = false\n")?;
        migrate_legacy_dir(&old, &new)?;
        assert_eq!(fs::read(new.join("pengaturan.toml"))?, b"tray = false\n");
        fs::remove_dir_all(&base)?;
        Ok(())
    }
    #[test]
    fn unified_agenda_task_note_reminder() -> Result<()> {
        let path = std::env::temp_dir().join(format!(
            "sorela-agenda-{}-{}.sqlite3",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        let s = Store::open(&path)?;
        let future = Local::now().timestamp() + 3600;
        s.save_agenda(0, false, "Rapat Senin", "# Agenda\n- [ ] Cek slide", true, future, true, "Kerja", 0)?;
        s.save_agenda(0, true, "Kirim ringkasan", "Lampiran PDF", false, future + 60, true, "Kerja", 1)?;
        s.save_agenda(0, true, "Beli HDMI", "", false, 0, false, "", 0)?;

        let all = s.agenda_entries()?;
        assert_eq!(all.len(), 3);
        let due = s.due(future + 120)?;
        assert_eq!(due.len(), 2);

        // One-time note reminder clears `remind` without deleting or completing the note.
        let note_id = all.iter().find(|e| e.title == "Rapat Senin").unwrap().id;
        s.fire_alarm(note_id, future + 10)?;
        let after = s.entry(note_id)?.unwrap();
        assert!(!after.remind);
        assert!(!after.done);

        // Converting a note into a checkable task preserves body and tag.
        s.save_agenda(note_id, true, "Rapat Senin", &after.body, true, 0, false, &after.tag, 0)?;
        let conv = s.entry(note_id)?.unwrap();
        assert_eq!(conv.kind, TASK);
        assert!(conv.body.contains("Cek slide"));
        assert_eq!(conv.tag, "Kerja");

        let _ = fs::remove_file(&path);
        Ok(())
    }
    #[test]
    fn launcher_placement_and_profile_migration() -> Result<()> {
        assert!(valid_chrome_profile(""));
        assert!(valid_chrome_profile("Default"));
        assert!(valid_chrome_profile("Profile 2"));
        assert!(!valid_chrome_profile("Profile 1\" --bad"));
        assert!(!valid_chrome_profile("../etc"));

        let mon = crate::layout::Area::new(-1920, 0, 1920, 1040);
        for z in 2..=10 {
            let r = launch_zone_rect(mon, z);
            assert!(r.w > 0 && r.h > 0);
            assert!(mon.contains(r.x, r.y) && mon.contains(r.x + r.w - 1, r.y + r.h - 1));
        }

        let db = mem();
        db.save_link(0, "Chrome Kerja", "https://example.com", true, "Kerja", 2, 3, "Profile 1")?;
        let e = &db.entries(LINK)?[0];
        assert_eq!(e.launch_monitor, 2);
        assert_eq!(e.launch_zone, 3);
        assert_eq!(e.launch_profile, "Profile 1");
        assert!(db.save_link(0, "Bad", "https://example.com", false, "", 1, 1, "bad\"arg").is_err());
        Ok(())
    }
    #[test]
    fn workspace_crud_swap_duplicate_and_link_migration() -> Result<()> {
        let path = std::env::temp_dir().join(format!(
            "sorela-ws-{}-{}.sqlite3",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        {
            let db = Store::open(&path)?;
            // Fresh DB seeds 1 starter workspace named Kerja.
            assert_eq!(db.workspaces()?[0].name, "Kerja");
            let ws_id = db.workspaces()?[0].id;
            db.save_workspace_monitor(ws_id, 1, 4, 10, 60)?;
            db.set_workspace_slot(ws_id, 1, 0, "Chrome", "https://example.com", "Profile 11")?;
            db.set_workspace_slot(ws_id, 1, 2, "Docs", "https://rust-lang.org", "")?;
            db.swap_workspace_slots(ws_id, 1, 0, 2)?;
            let slots = db.workspace_slots(ws_id)?;
            assert_eq!(slots.len(), 2);
            assert_eq!(slots[0].zone_index, 0);
            assert_eq!(slots[0].title, "Docs");
            assert_eq!(slots[1].zone_index, 2);
            assert_eq!(slots[1].chrome_profile, "Profile 11");
            let dup = db.duplicate_workspace(ws_id)?;
            assert_eq!(db.workspace_slot_count(dup)?, 2);
            db.rename_workspace(dup, "Coding")?;
            assert_eq!(db.workspace_monitor(dup, 1)?.gap, 10);
            db.delete_workspace(dup)?;
            assert_eq!(db.workspaces()?.len(), 1);
        }
        let _ = fs::remove_file(&path);
        // Verify automatic migration of legacy LINK rows into workspaces.
        let path2 = std::env::temp_dir().join(format!(
            "sorela-ws-mig-{}-{}.sqlite3",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        {
            let raw = Connection::open(&path2)?;
            raw.execute_batch(
                "CREATE TABLE entries(
                    id INTEGER PRIMARY KEY AUTOINCREMENT,kind INTEGER NOT NULL,title TEXT NOT NULL,
                    body TEXT NOT NULL DEFAULT '',done INTEGER NOT NULL DEFAULT 0,
                    star INTEGER NOT NULL DEFAULT 0,due INTEGER NOT NULL DEFAULT 0,changed INTEGER NOT NULL,
                    finished TEXT NOT NULL DEFAULT '',tag TEXT NOT NULL DEFAULT '',
                    repeat INTEGER NOT NULL DEFAULT 0,sessions INTEGER NOT NULL DEFAULT 0,
                    remind INTEGER NOT NULL DEFAULT 0,launch_monitor INTEGER NOT NULL DEFAULT 0,
                    launch_zone INTEGER NOT NULL DEFAULT 0,launch_profile TEXT NOT NULL DEFAULT '');
                 INSERT INTO entries(kind,title,body,changed,tag,launch_monitor,launch_profile)
                   VALUES(5,'Chrome','https://example.com',1,'Rapat',2,'Profile 3');",
            )?;
        }
        let db2 = Store::open(&path2)?;
        let wss = db2.workspaces()?;
        assert_eq!(wss.len(), 1);
        assert_eq!(wss[0].name, "Rapat");
        let s = db2.workspace_slots(wss[0].id)?;
        assert_eq!(s[0].monitor_index, 2);
        assert_eq!(s[0].chrome_profile, "Profile 3");
        drop(db2);
        let _ = fs::remove_file(&path2);
        Ok(())
    }
    #[test]
    fn keylogs_sqlite_sessions_csv_and_clear() -> Result<()> {
        let mut db = mem();
        let now_ms = Local::now().timestamp_millis();
        let day = Local::now().format("%Y-%m-%d").to_string();
        let mk = |offset: i64, app: &str, title: &str, vk: u16, label: &str, ch: &str| {
            crate::keylogger::KeylogEntry {
                timestamp_ms: now_ms + offset,
                day: day.clone(),
                time_label: "12:00:00".into(),
                app: app.into(),
                window_title: title.into(),
                vk_code: vk,
                scan_code: vk as u32,
                label: label.into(),
                ch: ch.into(),
                typing_key: true,
            }
        };
        let batch = vec![
            mk(0, "Notepad", "Catatan.txt", 0x48, "H", "h"),
            mk(100, "Notepad", "Catatan.txt", 0x41, "A", "a"),
            mk(200, "Notepad", "Catatan.txt", 0x58, "X", "x"),
            mk(300, "Notepad", "Catatan.txt", 0x08, "Back", "\x08"),
            mk(400, "Notepad", "Catatan.txt", 0x49, "I", "i"),
            mk(60_000, "Chrome", "Docs", 0x4F, "O", "o"),
            mk(60_100, "Chrome", "Docs", 0x4B, "K", "k"),
        ];
        db.insert_keylogs(&batch)?;
        let stats = db.keylog_stats(&day)?;
        assert_eq!(stats.today_count, 7);
        assert_eq!(stats.total_count, 7);
        assert_eq!(stats.app_count, 2);

        let rows = db.query_keylogs(Some(&day), "", 100)?;
        assert_eq!(rows.len(), 7);
        let apps = build_keylog_apps(&rows);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Notepad");
        assert_eq!(apps[0].count, 5);
        assert_eq!(format_app_display("chrome"), "Chrome");
        let sessions = build_keylog_sessions(&rows, 45_000);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].app, "Chrome");
        assert_eq!(sessions[0].text, "ok");
        assert_eq!(sessions[1].app, "Notepad");
        assert_eq!(sessions[1].text, "hai");

        let filtered = db.query_keylogs(None, "chrome", 100)?;
        assert_eq!(filtered.len(), 2);
        let csv = keylogs_to_csv(&filtered);
        assert!(csv.contains("Chrome,Docs,O,o,ya"));

        let removed = db.clear_keylogs(Some(&day))?;
        assert_eq!(removed, 7);
        assert_eq!(db.keylog_stats(&day)?.total_count, 0);

        let sid = db.create_ai_session("Obrolan Uji")?;
        db.append_ai_message(sid, "user", "Halo Sorela", "")?;
        let mid = db.append_ai_message_ex(
            sid,
            "assistant",
            "Halo! Siap membantu.",
            "✓ Cek ringkasan",
            r#"[{"name":"get_overview","args":"{}","result":"ok","ok":true,"ms":12}]"#,
            320,
            45,
            410,
            "gpt-4o-mini",
            0,
        )?;
        db.set_ai_session_pinned(sid, true)?;
        db.set_ai_session_mode(sid, 1)?;
        db.update_ai_session_usage(sid, 320, 45, 64, 320, true, 1)?;
        db.set_ai_session_compaction(sid, "Ringkasan uji", mid)?;
        let ses = db.ai_session(sid)?.unwrap();
        assert!(ses.pinned);
        assert_eq!(ses.mode, 1);
        assert_eq!(ses.msg_count, 2);
        assert_eq!(ses.tokens_in, 320);
        assert_eq!(ses.tokens_out, 45);
        assert_eq!(ses.tokens_cached, 64);
        assert_eq!(ses.tool_calls, 1);
        assert!(ses.usage_exact);
        assert_eq!(ses.summary, "Ringkasan uji");
        assert_eq!(ses.compacted_before_id, mid);
        let msgs = db.ai_messages(sid)?;
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[1].actions, "✓ Cek ringkasan");
        assert_eq!(msgs[1].tokens_in, 320);
        assert_eq!(msgs[1].duration_ms, 410);
        assert_eq!(db.ai_sessions()?[0].preview, "Halo! Siap membantu.");
        db.delete_ai_message(mid)?;
        assert_eq!(db.ai_messages(sid)?.len(), 1);
        db.delete_ai_session(sid)?;
        assert!(db.ai_sessions()?.is_empty());

        // Persistent notifications CRUD + dedup + thread dismiss + purge WA
        let n1 = db.insert_notification(
            "whatsapp",
            "wa:budi",
            "Budi",
            "Halo 1",
            100,
            "10:00:01",
            "wa-open",
            "11",
            false,
        )?;
        let n2 = db.insert_notification(
            "whatsapp",
            "wa:budi",
            "Budi",
            "Halo 2",
            105,
            "10:00:06",
            "wa-open",
            "12",
            false,
        )?;
        assert_ne!(n1, n2);
        let w1 = db.insert_notification(
            "window",
            "window:notice",
            "Jendela disematkan",
            "",
            110,
            "10:00:11",
            "open-page",
            "9",
            true,
        )?;
        let w2 = db.insert_notification(
            "window",
            "window:notice",
            "Sematan dilepas",
            "",
            115,
            "10:00:16",
            "open-page",
            "9",
            true,
        )?;
        assert_eq!(w1, w2);
        let rows = db.active_notifications(50)?;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].title, "Sematan dilepas");
        db.clear_notification_action_by_payload("whatsapp", "11")?;
        assert_eq!(
            db.active_notifications(50)?
                .iter()
                .find(|r| r.id == n1)
                .unwrap()
                .action_payload,
            ""
        );
        let dismissed_payloads = db.dismiss_notification_thread("whatsapp", "wa:budi")?;
        assert_eq!(dismissed_payloads.len(), 2);
        assert_eq!(db.active_notifications(50)?.len(), 1);
        let cleared = db.clear_notifications()?;
        assert_eq!(cleared.len(), 1);
        assert!(db.active_notifications(50)?.is_empty());
        db.insert_notification("whatsapp", "wa:ani", "Ani", "Hai", 120, "10:01:00", "wa-open", "13", false)?;
        db.purge_whatsapp_notifications()?;
        let mut cnt_stmt = db.0.prepare("SELECT COUNT(*) FROM notifications WHERE source='whatsapp'")?;
        let wa_cnt: i64 = cnt_stmt.query_row([], |r| r.get(0))?;
        assert_eq!(wa_cnt, 0);
        Ok(())
    }
}
