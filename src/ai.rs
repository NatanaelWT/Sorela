// External AI Assistant client supporting OpenAI-compatible, Gemini, Anthropic Claude, and custom endpoints.
// Runs HTTP requests via system curl.exe on a background thread with bidirectional tool calling.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
};

pub const PROVIDER_OPENAI: i32 = 0;
pub const PROVIDER_GEMINI: i32 = 1;
pub const PROVIDER_ANTHROPIC: i32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiOptions {
    /// 0 = OpenAI / Custom compatible, 1 = Gemini, 2 = Anthropic Claude
    pub provider: i32,
    pub endpoint: String,
    pub model: String,
    pub api_key: String,
    pub system_prompt: String,
    pub allow_notes: bool,
    pub allow_keylogs: bool,
    pub confirm_destructive: bool,
}

impl Default for AiOptions {
    fn default() -> Self {
        Self {
            provider: PROVIDER_OPENAI,
            endpoint: "https://api.openai.com/v1/chat/completions".into(),
            model: "gpt-4o-mini".into(),
            api_key: String::new(),
            system_prompt: String::new(),
            allow_notes: true,
            allow_keylogs: false,
            confirm_destructive: true,
        }
    }
}

impl AiOptions {
    pub fn normalize(&mut self) {
        self.provider = self.provider.clamp(0, 2);
        self.endpoint = self.endpoint.trim().to_string();
        self.model = self.model.trim().to_string();
        self.api_key = self.api_key.trim().to_string();
        self.system_prompt = self.system_prompt.trim().to_string();
        if self.model.is_empty() {
            self.model = default_model(self.provider).into();
        }
        if self.endpoint.is_empty() {
            self.endpoint = default_endpoint(self.provider).into();
        }
    }

    pub fn provider_label(&self) -> &'static str {
        match self.provider {
            PROVIDER_GEMINI => "Gemini",
            PROVIDER_ANTHROPIC => "Claude",
            _ => "OpenAI / Custom",
        }
    }

    pub fn is_localhost(&self) -> bool {
        let lower = self.endpoint.to_ascii_lowercase();
        lower.starts_with("http://localhost")
            || lower.starts_with("http://127.0.0.1")
            || lower.starts_with("https://localhost")
    }
}

pub fn default_endpoint(provider: i32) -> &'static str {
    match provider {
        PROVIDER_GEMINI => "https://generativelanguage.googleapis.com",
        PROVIDER_ANTHROPIC => "https://api.anthropic.com/v1/messages",
        _ => "https://api.openai.com/v1/chat/completions",
    }
}

pub fn default_model(provider: i32) -> &'static str {
    match provider {
        PROVIDER_GEMINI => "gemini-2.5-flash",
        PROVIDER_ANTHROPIC => "claude-sonnet-4-5",
        _ => "gpt-4o-mini",
    }
}

pub fn validate_endpoint(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("URL endpoint tidak boleh kosong.".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("Endpoint harus diawali http:// atau https://".into());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL endpoint mengandung spasi atau karakter tidak valid.".into());
    }
    Ok(trimmed.to_string())
}

pub fn resolve_endpoint(provider: i32, raw_endpoint: &str, model: &str) -> Result<String, String> {
    let base = if raw_endpoint.trim().is_empty() {
        default_endpoint(provider).to_string()
    } else {
        validate_endpoint(raw_endpoint)?
    };
    let trimmed = base.trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    match provider {
        PROVIDER_GEMINI => {
            if lower.contains(":generatecontent") {
                Ok(trimmed.to_string())
            } else if lower.ends_with("/v1beta") || lower.ends_with("/v1") {
                Ok(format!("{trimmed}/models/{model}:generateContent"))
            } else {
                Ok(format!("{trimmed}/v1beta/models/{model}:generateContent"))
            }
        }
        PROVIDER_ANTHROPIC => {
            if lower.ends_with("/messages") {
                Ok(trimmed.to_string())
            } else if lower.ends_with("/v1") {
                Ok(format!("{trimmed}/messages"))
            } else {
                Ok(format!("{trimmed}/v1/messages"))
            }
        }
        _ => {
            if lower.ends_with("/chat/completions") || lower.ends_with("/responses") {
                Ok(trimmed.to_string())
            } else if lower.ends_with("/v1") {
                Ok(format!("{trimmed}/chat/completions"))
            } else {
                Ok(format!("{trimmed}/v1/chat/completions"))
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct HistoryTurn {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug)]
pub struct ToolCallSpec {
    pub id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Clone, Debug)]
pub enum AiEvent {
    Status(String),
    ToolRequest {
        call_id: String,
        name: String,
        args: Value,
    },
    Done {
        reply: String,
        actions: Vec<String>,
    },
    TestOk(String),
    Error(String),
}

pub enum AiToolReply {
    Result {
        output_json: String,
        summary_pill: Option<String>,
    },
}

pub struct AiWorkerHandle {
    pub rx: Receiver<AiEvent>,
    pub tx: Sender<AiToolReply>,
    pub cancel: Arc<AtomicBool>,
}

pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub parameters: Value,
}

pub fn sorela_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "get_overview",
            description: "Ambil ringkasan kondisi Sorela: waktu kerja hari ini, target, suara latar, tema, performa CPU/RAM/Disk/GPU/WiFi-LAN, audio router, dan jumlah pin jendela.",
            parameters: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "list_agenda",
            description: "Lihat daftar tugas, catatan, dan pengingat di SQLite.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "enum": ["all", "task", "note", "reminder", "pending", "done"] },
                    "query": { "type": "string" }
                }
            }),
        },
        ToolSpec {
            name: "save_agenda",
            description: "Buat baru (id=0) atau ubah tugas/catatan/pengingat. Format due: 'YYYY-MM-DD HH:MM' atau kosong.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "integer" },
                    "kind": { "type": "string", "enum": ["task", "note", "reminder"] },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "star": { "type": "boolean" },
                    "due": { "type": "string" },
                    "remind": { "type": "boolean" },
                    "tag": { "type": "string" },
                    "repeat": { "type": "integer", "description": "0=sekali, 1=harian, 2=hari kerja, 3=mingguan" }
                },
                "required": ["kind", "title"]
            }),
        },
        ToolSpec {
            name: "toggle_task",
            description: "Ubah status selesai/belum tugas berdasarkan id.",
            parameters: json!({
                "type": "object",
                "properties": { "id": { "type": "integer" } },
                "required": ["id"]
            }),
        },
        ToolSpec {
            name: "delete_agenda",
            description: "Hapus tugas, catatan, atau pengingat berdasarkan id (aksi berisiko).",
            parameters: json!({
                "type": "object",
                "properties": { "id": { "type": "integer" } },
                "required": ["id"]
            }),
        },
        ToolSpec {
            name: "control_focus",
            description: "Kontrol timer kerja harian, target menit, suara latar (ambient), dan tema Sorela.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "pause", "toggle", "add15", "sub15", "reset"] },
                    "target_minutes": { "type": "integer" },
                    "ambient": { "type": "string", "enum": ["off", "rain", "brown", "wind"] },
                    "ambient_volume": { "type": "integer" },
                    "theme": { "type": "string", "enum": ["light", "dark", "auto"] }
                }
            }),
        },
        ToolSpec {
            name: "get_audio_state",
            description: "Lihat status Router Audio, daftar output speaker, volume/mute/delay, preset grup, dan sesi volume per aplikasi.",
            parameters: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "control_audio",
            description: "Atur Router Audio, volume/mute/delay speaker output, volume/mute per aplikasi, atau terapkan preset.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "enabled": { "type": "boolean" },
                    "mute_all": { "type": "boolean" },
                    "output_query": { "type": "string", "description": "Nama atau id perangkat output" },
                    "output_enabled": { "type": "boolean" },
                    "output_volume": { "type": "integer" },
                    "output_muted": { "type": "boolean" },
                    "output_delay_ms": { "type": "integer" },
                    "app_query": { "type": "string", "description": "Nama aplikasi atau PID" },
                    "app_volume": { "type": "integer" },
                    "app_muted": { "type": "boolean" },
                    "preset_name": { "type": "string" }
                }
            }),
        },
        ToolSpec {
            name: "list_workspaces_and_windows",
            description: "Lihat daftar Ruang Kerja, jendela yang sedang di-pin Always on Top, serta pengaturan zona jendela.",
            parameters: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        },
        ToolSpec {
            name: "control_workspace_and_windows",
            description: "Luncurkan Ruang Kerja, atur zona/tata letak jendela, atau lepas pin jendela.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "launch_workspace": { "type": "string" },
                    "pin_shortcut": { "type": "boolean" },
                    "zones_enabled": { "type": "boolean" },
                    "layout": { "type": "integer" },
                    "gap": { "type": "integer" },
                    "unpin_title": { "type": "string" },
                    "unpin_all": { "type": "boolean" }
                }
            }),
        },
        ToolSpec {
            name: "control_disk",
            description: "Lihat drive, jalankan scan disk, baca ringkasan hasil scan terakhir, atau bersihkan RAM Sorela.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["summary", "scan", "clear_ram"] },
                    "path": { "type": "string" }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "get_keylogs",
            description: "Baca statistik atau ringkasan riwayat ketikan dari SQLite (hanya tersedia jika izin ketikan aktif).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["stats", "sessions", "raw"] },
                    "scope": { "type": "string", "enum": ["today", "all"] },
                    "query": { "type": "string" },
                    "limit": { "type": "integer" }
                }
            }),
        },
        ToolSpec {
            name: "control_keylogger",
            description: "Aktifkan/jedakan pencatatan ketikan, atau bersihkan riwayat ketikan di SQLite (hapus memerlukan konfirmasi).",
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["enable", "pause", "clear_today", "clear_all"] }
                },
                "required": ["action"]
            }),
        },
        ToolSpec {
            name: "navigate_and_settings",
            description: "Buka halaman tertentu di Sorela atau ubah pengaturan Sorela Island & system tray.",
            parameters: json!({
                "type": "object",
                "properties": {
                    "open_page": { "type": "string", "enum": ["ringkasan", "agenda", "ruang_kerja", "jendela", "audio", "disk", "ketikan", "pengaturan", "ai"] },
                    "island_enabled": { "type": "boolean" },
                    "island_mode": { "type": "string", "enum": ["tipis", "lengkap"] },
                    "tray": { "type": "boolean" }
                }
            }),
        },
    ]
}

pub fn build_system_instruction(opts: &AiOptions, live_context: &str) -> String {
    let mut base = format!(
        "Kamu adalah Asisten AI Sorela — aplikasi utilitas desktop Windows lokal.\n\
         Jawab dalam Bahasa Indonesia yang ringkas, jelas, dan membantu.\n\
         Gunakan tool yang tersedia untuk membaca data atau menjalankan aksi nyata di Sorela. \
         Jangan pernah mengarang data jika belum memanggil tool terkait.\n\
         Izin privasi saat ini: akses_catatan={}, akses_ketikan={}, konfirmasi_aksi_berisiko={}.\n\n\
         Konteks aplikasi saat ini:\n{live_context}",
        opts.allow_notes, opts.allow_keylogs, opts.confirm_destructive
    );
    if !opts.system_prompt.trim().is_empty() {
        base.push_str("\n\nInstruksi tambahan pengguna:\n");
        base.push_str(opts.system_prompt.trim());
    }
    base
}

pub fn is_destructive_tool(name: &str, args: &Value) -> Option<String> {
    match name {
        "delete_agenda" => {
            let id = args.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            Some(format!("Hapus item agenda #{id} secara permanen dari SQLite?"))
        }
        "control_focus" if args.get("action").and_then(|v| v.as_str()) == Some("reset") => {
            Some("Reset timer waktu kerja hari ini ke 00:00:00?".into())
        }
        "control_keylogger" => match args.get("action").and_then(|v| v.as_str()) {
            Some("clear_today") => Some("Hapus semua riwayat ketikan hari ini dari SQLite?".into()),
            Some("clear_all") => Some("Hapus SEMUA riwayat ketikan permanen dari SQLite?".into()),
            _ => None,
        },
        "control_workspace_and_windows"
            if args.get("unpin_all").and_then(|v| v.as_bool()) == Some(true) =>
        {
            Some("Lepas sematan Always on Top dari semua jendela?".into())
        }
        _ => None,
    }
}

pub fn parse_openai_response(raw: &str) -> Result<(Option<String>, Vec<ToolCallSpec>), String> {
    let v: Value = serde_json::from_str(raw).map_err(|_| "Respons JSON tidak valid.".to_string())?;
    if let Some(err) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
        return Err(err.to_string());
    }
    let msg = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .ok_or_else(|| "Format respons OpenAI tidak dikenali.".to_string())?;
    let content = msg
        .get("content")
        .and_then(|c| c.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut calls = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for (idx, tc) in arr.iter().enumerate() {
            let id = tc
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{idx}"));
            let func = tc.get("function").unwrap_or(&Value::Null);
            let name = func
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let raw_args = func.get("arguments").and_then(|v| v.as_str()).unwrap_or("{}");
            let args = serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
            if !name.is_empty() {
                calls.push(ToolCallSpec { id, name, args });
            }
        }
    }
    Ok((content, calls))
}

pub fn parse_gemini_response(raw: &str) -> Result<(Option<String>, Vec<ToolCallSpec>), String> {
    let v: Value = serde_json::from_str(raw).map_err(|_| "Respons JSON Gemini tidak valid.".to_string())?;
    if let Some(err) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
        return Err(err.to_string());
    }
    let parts = v
        .get("candidates")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
        .ok_or_else(|| "Respons Gemini tidak memiliki konten.".to_string())?;
    let mut text_parts = Vec::new();
    let mut calls = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        if let Some(t) = part.get("text").and_then(|x| x.as_str())
            && !t.trim().is_empty()
        {
            text_parts.push(t.trim().to_string());
        }
        if let Some(fc) = part.get("functionCall") {
            let name = fc.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
            let args = fc.get("args").cloned().unwrap_or_else(|| json!({}));
            if !name.is_empty() {
                calls.push(ToolCallSpec {
                    id: format!("gem_{idx}_{name}"),
                    name,
                    args,
                });
            }
        }
    }
    let text = if text_parts.is_empty() {
        None
    } else {
        Some(text_parts.join("\n"))
    };
    Ok((text, calls))
}

pub fn parse_anthropic_response(raw: &str) -> Result<(Option<String>, Vec<ToolCallSpec>), String> {
    let v: Value =
        serde_json::from_str(raw).map_err(|_| "Respons JSON Claude tidak valid.".to_string())?;
    if let Some(err) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
        return Err(err.to_string());
    }
    let blocks = v
        .get("content")
        .and_then(|c| c.as_array())
        .ok_or_else(|| "Respons Claude tidak memiliki blok konten.".to_string())?;
    let mut text_parts = Vec::new();
    let mut calls = Vec::new();
    for (idx, b) in blocks.iter().enumerate() {
        match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if let Some(t) = b.get("text").and_then(|x| x.as_str())
                    && !t.trim().is_empty()
                {
                    text_parts.push(t.trim().to_string());
                }
            }
            Some("tool_use") => {
                let id = b
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("claude_{idx}"));
                let name = b.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let args = b.get("input").cloned().unwrap_or_else(|| json!({}));
                if !name.is_empty() {
                    calls.push(ToolCallSpec { id, name, args });
                }
            }
            _ => {}
        }
    }
    let text = if text_parts.is_empty() {
        None
    } else {
        Some(text_parts.join("\n"))
    };
    Ok((text, calls))
}

#[cfg(feature = "ui-test")]
pub fn spawn_chat_turn(
    opts: AiOptions,
    _system_prompt: String,
    history: Vec<HistoryTurn>,
) -> AiWorkerHandle {
    let (tx_ev, rx_ev) = mpsc::channel();
    let (tx_tool, rx_tool) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let last_user = history
        .last()
        .map(|h| h.content.to_lowercase())
        .unwrap_or_default();
    std::thread::spawn(move || {
        if last_user.contains("hapus") {
            let _ = tx_ev.send(AiEvent::ToolRequest {
                call_id: "test_del".into(),
                name: "delete_agenda".into(),
                args: json!({ "id": 99 }),
            });
            let _ = rx_tool.recv();
            let _ = tx_ev.send(AiEvent::Done {
                reply: "Permintaan penghapusan diproses sesuai pilihan konfirmasi Anda.".into(),
                actions: Vec::new(),
            });
        } else {
            let _ = tx_ev.send(AiEvent::Done {
                reply: format!(
                    "Siap! Terhubung via {} ({}). Saya bisa membuat tugas, mengatur suara/audio, dan memeriksa data Sorela.",
                    opts.provider_label(),
                    opts.model
                ),
                actions: vec!["✓ get_overview: Ringkasan kondisi Sorela".into()],
            });
        }
    });
    AiWorkerHandle {
        rx: rx_ev,
        tx: tx_tool,
        cancel,
    }
}

#[cfg(feature = "ui-test")]
pub fn spawn_test_connection(opts: AiOptions) -> Receiver<AiEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(AiEvent::TestOk(format!(
        "Koneksi siap ({} · {}).",
        opts.provider_label(),
        opts.model
    )));
    rx
}

#[cfg(not(feature = "ui-test"))]
pub fn spawn_test_connection(mut opts: AiOptions) -> Receiver<AiEvent> {
    opts.normalize();
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        let history = vec![HistoryTurn {
            role: "user".into(),
            content: "Balas singkat dengan satu kata: Siap".into(),
        }];
        let res = run_http_chat_once(&opts, "Jawab sangat singkat.", &history, false, &cancel);
        let ev = match res {
            Ok((Some(txt), _)) => AiEvent::TestOk(format!(
                "Terhubung ke {} ({}) · Balasan: {}",
                opts.provider_label(),
                opts.model,
                txt.chars().take(60).collect::<String>()
            )),
            Ok((None, _)) => AiEvent::TestOk(format!(
                "Terhubung ke {} ({}).",
                opts.provider_label(),
                opts.model
            )),
            Err(e) => AiEvent::Error(e),
        };
        let _ = tx.send(ev);
    });
    rx
}

#[cfg(not(feature = "ui-test"))]
pub fn spawn_chat_turn(
    mut opts: AiOptions,
    system_prompt: String,
    history: Vec<HistoryTurn>,
) -> AiWorkerHandle {
    opts.normalize();
    let (tx_ev, rx_ev) = mpsc::channel();
    let (tx_tool, rx_tool) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = Arc::clone(&cancel);
    std::thread::spawn(move || {
        if let Err(err) = run_turn_loop(opts, system_prompt, history, &tx_ev, &rx_tool, &cancel_worker) {
            if !cancel_worker.load(Ordering::Relaxed) {
                let _ = tx_ev.send(AiEvent::Error(err));
            }
        }
    });
    AiWorkerHandle {
        rx: rx_ev,
        tx: tx_tool,
        cancel,
    }
}

#[cfg(not(feature = "ui-test"))]
fn run_turn_loop(
    opts: AiOptions,
    system_prompt: String,
    history: Vec<HistoryTurn>,
    tx_ev: &Sender<AiEvent>,
    rx_tool: &Receiver<AiToolReply>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if opts.api_key.is_empty() && !opts.is_localhost() {
        return Err("API Key belum diisi. Klik 'Atur API' untuk mengatur endpoint & API Key.".into());
    }
    let _ = tx_ev.send(AiEvent::Status(format!("Menghubungi {}…", opts.model)));
    let mut actions = Vec::new();
    match opts.provider {
        PROVIDER_GEMINI => run_gemini_loop(&opts, &system_prompt, &history, tx_ev, rx_tool, cancel, &mut actions),
        PROVIDER_ANTHROPIC => run_anthropic_loop(&opts, &system_prompt, &history, tx_ev, rx_tool, cancel, &mut actions),
        _ => run_openai_loop(&opts, &system_prompt, &history, tx_ev, rx_tool, cancel, &mut actions),
    }
}

#[cfg(not(feature = "ui-test"))]
fn run_openai_loop(
    opts: &AiOptions,
    system_prompt: &str,
    history: &[HistoryTurn],
    tx_ev: &Sender<AiEvent>,
    rx_tool: &Receiver<AiToolReply>,
    cancel: &AtomicBool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let url = resolve_endpoint(PROVIDER_OPENAI, &opts.endpoint, &opts.model)?;
    let tools: Vec<Value> = sorela_tools()
        .into_iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                }
            })
        })
        .collect();
    let mut messages = vec![json!({ "role": "system", "content": system_prompt })];
    for h in history {
        messages.push(json!({ "role": h.role, "content": h.content }));
    }

    for _round in 0..6 {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let body = json!({
            "model": opts.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto"
        });
        let raw = post_json_curl(&url, opts, &body, cancel)?;
        let (content, calls) = parse_openai_response(&raw)?;
        if calls.is_empty() {
            let reply = content.unwrap_or_else(|| "Selesai.".into());
            let _ = tx_ev.send(AiEvent::Done {
                reply,
                actions: std::mem::take(actions),
            });
            return Ok(());
        }
        let tc_json: Vec<Value> = calls
            .iter()
            .map(|c| {
                json!({
                    "id": c.id,
                    "type": "function",
                    "function": {
                        "name": c.name,
                        "arguments": c.args.to_string()
                    }
                })
            })
            .collect();
        messages.push(json!({
            "role": "assistant",
            "content": content,
            "tool_calls": tc_json
        }));
        for c in calls {
            let _ = tx_ev.send(AiEvent::Status(format!("Menjalankan {}…", c.name)));
            let _ = tx_ev.send(AiEvent::ToolRequest {
                call_id: c.id.clone(),
                name: c.name.clone(),
                args: c.args.clone(),
            });
            let AiToolReply::Result {
                output_json,
                summary_pill,
                ..
            } = rx_tool
                .recv()
                .map_err(|_| "Eksekusi perintah dibatalkan.".to_string())?;
            if let Some(pill) = summary_pill {
                actions.push(pill);
            }
            messages.push(json!({
                "role": "tool",
                "tool_call_id": c.id,
                "content": output_json
            }));
        }
        let _ = tx_ev.send(AiEvent::Status(format!("Menyusun jawaban ({})…", opts.model)));
    }
    Err("Batas langkah tool (6 putaran) tercapai.".into())
}

#[cfg(not(feature = "ui-test"))]
fn run_gemini_loop(
    opts: &AiOptions,
    system_prompt: &str,
    history: &[HistoryTurn],
    tx_ev: &Sender<AiEvent>,
    rx_tool: &Receiver<AiToolReply>,
    cancel: &AtomicBool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let url = resolve_endpoint(PROVIDER_GEMINI, &opts.endpoint, &opts.model)?;
    let decls: Vec<Value> = sorela_tools()
        .into_iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "parameters": t.parameters
            })
        })
        .collect();
    let mut contents: Vec<Value> = history
        .iter()
        .map(|h| {
            let role = if h.role == "assistant" { "model" } else { "user" };
            json!({ "role": role, "parts": [{ "text": h.content }] })
        })
        .collect();

    for _round in 0..6 {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let body = json!({
            "systemInstruction": { "parts": [{ "text": system_prompt }] },
            "contents": contents,
            "tools": [{ "functionDeclarations": decls }]
        });
        let raw = post_json_curl(&url, opts, &body, cancel)?;
        let (content, calls) = parse_gemini_response(&raw)?;
        if calls.is_empty() {
            let reply = content.unwrap_or_else(|| "Selesai.".into());
            let _ = tx_ev.send(AiEvent::Done {
                reply,
                actions: std::mem::take(actions),
            });
            return Ok(());
        }
        let mut model_parts: Vec<Value> = Vec::new();
        if let Some(t) = content {
            model_parts.push(json!({ "text": t }));
        }
        for c in &calls {
            model_parts.push(json!({
                "functionCall": { "name": c.name, "args": c.args }
            }));
        }
        contents.push(json!({ "role": "model", "parts": model_parts }));

        let mut resp_parts = Vec::new();
        for c in calls {
            let _ = tx_ev.send(AiEvent::Status(format!("Menjalankan {}…", c.name)));
            let _ = tx_ev.send(AiEvent::ToolRequest {
                call_id: c.id.clone(),
                name: c.name.clone(),
                args: c.args.clone(),
            });
            let AiToolReply::Result {
                output_json,
                summary_pill,
                ..
            } = rx_tool
                .recv()
                .map_err(|_| "Eksekusi perintah dibatalkan.".to_string())?;
            if let Some(pill) = summary_pill {
                actions.push(pill);
            }
            let parsed_resp: Value = serde_json::from_str(&output_json)
                .unwrap_or_else(|_| json!({ "result": output_json }));
            resp_parts.push(json!({
                "functionResponse": {
                    "name": c.name,
                    "response": { "result": parsed_resp }
                }
            }));
        }
        contents.push(json!({ "role": "user", "parts": resp_parts }));
        let _ = tx_ev.send(AiEvent::Status(format!("Menyusun jawaban ({})…", opts.model)));
    }
    Err("Batas langkah tool (6 putaran) tercapai.".into())
}

#[cfg(not(feature = "ui-test"))]
fn run_anthropic_loop(
    opts: &AiOptions,
    system_prompt: &str,
    history: &[HistoryTurn],
    tx_ev: &Sender<AiEvent>,
    rx_tool: &Receiver<AiToolReply>,
    cancel: &AtomicBool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let url = resolve_endpoint(PROVIDER_ANTHROPIC, &opts.endpoint, &opts.model)?;
    let tools: Vec<Value> = sorela_tools()
        .into_iter()
        .map(|t| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.parameters
            })
        })
        .collect();
    let mut messages: Vec<Value> = history
        .iter()
        .map(|h| json!({ "role": h.role, "content": h.content }))
        .collect();

    for _round in 0..6 {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let body = json!({
            "model": opts.model,
            "max_tokens": 2048,
            "system": system_prompt,
            "messages": messages,
            "tools": tools
        });
        let raw = post_json_curl(&url, opts, &body, cancel)?;
        let (content, calls) = parse_anthropic_response(&raw)?;
        if calls.is_empty() {
            let reply = content.unwrap_or_else(|| "Selesai.".into());
            let _ = tx_ev.send(AiEvent::Done {
                reply,
                actions: std::mem::take(actions),
            });
            return Ok(());
        }
        let mut assistant_blocks = Vec::new();
        if let Some(t) = content {
            assistant_blocks.push(json!({ "type": "text", "text": t }));
        }
        for c in &calls {
            assistant_blocks.push(json!({
                "type": "tool_use",
                "id": c.id,
                "name": c.name,
                "input": c.args
            }));
        }
        messages.push(json!({ "role": "assistant", "content": assistant_blocks }));

        let mut user_results = Vec::new();
        for c in calls {
            let _ = tx_ev.send(AiEvent::Status(format!("Menjalankan {}…", c.name)));
            let _ = tx_ev.send(AiEvent::ToolRequest {
                call_id: c.id.clone(),
                name: c.name.clone(),
                args: c.args.clone(),
            });
            let AiToolReply::Result {
                output_json,
                summary_pill,
                ..
            } = rx_tool
                .recv()
                .map_err(|_| "Eksekusi perintah dibatalkan.".to_string())?;
            if let Some(pill) = summary_pill {
                actions.push(pill);
            }
            user_results.push(json!({
                "type": "tool_result",
                "tool_use_id": c.id,
                "content": output_json
            }));
        }
        messages.push(json!({ "role": "user", "content": user_results }));
        let _ = tx_ev.send(AiEvent::Status(format!("Menyusun jawaban ({})…", opts.model)));
    }
    Err("Batas langkah tool (6 putaran) tercapai.".into())
}

#[cfg(not(feature = "ui-test"))]
fn run_http_chat_once(
    opts: &AiOptions,
    system_prompt: &str,
    history: &[HistoryTurn],
    _with_tools: bool,
    cancel: &AtomicBool,
) -> Result<(Option<String>, Vec<ToolCallSpec>), String> {
    if opts.api_key.is_empty() && !opts.is_localhost() {
        return Err("API Key belum diisi.".into());
    }
    let url = resolve_endpoint(opts.provider, &opts.endpoint, &opts.model)?;
    match opts.provider {
        PROVIDER_GEMINI => {
            let body = json!({
                "systemInstruction": { "parts": [{ "text": system_prompt }] },
                "contents": history.iter().map(|h| json!({ "role": "user", "parts": [{ "text": h.content }] })).collect::<Vec<_>>()
            });
            let raw = post_json_curl(&url, opts, &body, cancel)?;
            parse_gemini_response(&raw)
        }
        PROVIDER_ANTHROPIC => {
            let body = json!({
                "model": opts.model,
                "max_tokens": 128,
                "system": system_prompt,
                "messages": history.iter().map(|h| json!({ "role": h.role, "content": h.content })).collect::<Vec<_>>()
            });
            let raw = post_json_curl(&url, opts, &body, cancel)?;
            parse_anthropic_response(&raw)
        }
        _ => {
            let mut msgs = vec![json!({ "role": "system", "content": system_prompt })];
            for h in history {
                msgs.push(json!({ "role": h.role, "content": h.content }));
            }
            let body = json!({ "model": opts.model, "messages": msgs });
            let raw = post_json_curl(&url, opts, &body, cancel)?;
            parse_openai_response(&raw)
        }
    }
}

#[cfg(not(feature = "ui-test"))]
fn post_json_curl(
    url: &str,
    opts: &AiOptions,
    body: &Value,
    cancel: &AtomicBool,
) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sorela-ai-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|_| "Gagal menyiapkan folder sementara HTTP.".to_string())?;

    struct TempGuard(std::path::PathBuf);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _guard = TempGuard(dir.clone());

    let body_path = dir.join("req.json");
    let cfg_path = dir.join("curl.cfg");
    let body_bytes = serde_json::to_vec(body).map_err(|_| "Gagal menyusun JSON request.".to_string())?;
    std::fs::write(&body_path, body_bytes).map_err(|_| "Gagal menulis payload JSON.".to_string())?;

    let q_escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut cfg = String::from("header = \"Content-Type: application/json\"\n");
    if !opts.api_key.is_empty() {
        match opts.provider {
            PROVIDER_GEMINI => {
                cfg.push_str(&format!("header = \"x-goog-api-key: {}\"\n", q_escape(&opts.api_key)));
            }
            PROVIDER_ANTHROPIC => {
                cfg.push_str(&format!("header = \"x-api-key: {}\"\n", q_escape(&opts.api_key)));
                cfg.push_str("header = \"anthropic-version: 2023-06-01\"\n");
            }
            _ => {
                cfg.push_str(&format!(
                    "header = \"Authorization: Bearer {}\"\n",
                    q_escape(&opts.api_key)
                ));
            }
        }
    }
    std::fs::write(&cfg_path, cfg).map_err(|_| "Gagal menulis konfigurasi header.".to_string())?;

    if cancel.load(Ordering::Relaxed) {
        return Err("Dibatalkan.".into());
    }

    let out = Command::new(r"C:\Windows\System32\curl.exe")
        .args([
            "-sS",
            "--max-time",
            "90",
            "-K",
        ])
        .arg(&cfg_path)
        .arg("--data-binary")
        .arg(format!("@{}", body_path.display()))
        .args(["-w", "\n__SORELA_CODE__:%{http_code}"])
        .arg(url)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|_| "Gagal menjalankan curl.exe Windows.".to_string())?;

    let combined = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() && combined.trim().is_empty() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Gagal terhubung ke endpoint AI.".into()
        } else {
            err
        });
    }
    let (resp_body, status) = if let Some((b, code)) = combined.rsplit_once("\n__SORELA_CODE__:") {
        (b.trim().to_string(), code.trim().parse::<u16>().unwrap_or(0))
    } else {
        (combined.trim().to_string(), 0)
    };
    if status >= 400 {
        if let Ok(v) = serde_json::from_str::<Value>(&resp_body)
            && let Some(msg) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str())
        {
            return Err(format!("HTTP {status}: {msg}"));
        }
        let preview: String = resp_body.chars().take(180).collect();
        return Err(format!("HTTP {status}: {preview}"));
    }
    Ok(resp_body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_provider_endpoints_and_parses_tool_calls() {
        assert_eq!(
            resolve_endpoint(PROVIDER_OPENAI, "http://localhost:11434", "llama3").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            resolve_endpoint(PROVIDER_OPENAI, "https://proxy.ku/v1", "gpt-4o").unwrap(),
            "https://proxy.ku/v1/chat/completions"
        );
        assert_eq!(
            resolve_endpoint(PROVIDER_OPENAI, "https://proxy.ku/custom/chat/completions", "x").unwrap(),
            "https://proxy.ku/custom/chat/completions"
        );
        assert_eq!(
            resolve_endpoint(PROVIDER_GEMINI, "", "gemini-2.5-flash").unwrap(),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent"
        );
        assert_eq!(
            resolve_endpoint(PROVIDER_ANTHROPIC, "https://claude.proxy", "claude-sonnet").unwrap(),
            "https://claude.proxy/v1/messages"
        );
        assert!(resolve_endpoint(PROVIDER_OPENAI, "ftp://bad", "x").is_err());

        let oai = r#"{"choices":[{"message":{"content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"save_agenda","arguments":"{\"kind\":\"task\",\"title\":\"Bayar listrik\"}"}}]}}]}"#;
        let (txt, calls) = parse_openai_response(oai).unwrap();
        assert!(txt.is_none());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "save_agenda");
        assert_eq!(calls[0].args["title"], "Bayar listrik");

        let gem = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"control_audio","args":{"mute_all":true}}}]}}]}"#;
        let (_, gcalls) = parse_gemini_response(gem).unwrap();
        assert_eq!(gcalls[0].name, "control_audio");
        assert_eq!(gcalls[0].args["mute_all"], true);

        let ant = r#"{"content":[{"type":"text","text":"Baik"},{"type":"tool_use","id":"u1","name":"control_focus","input":{"action":"start"}}]}"#;
        let (atxt, acalls) = parse_anthropic_response(ant).unwrap();
        assert_eq!(atxt.as_deref(), Some("Baik"));
        assert_eq!(acalls[0].name, "control_focus");

        assert!(is_destructive_tool("delete_agenda", &json!({"id": 3})).is_some());
        assert!(is_destructive_tool("control_focus", &json!({"action": "reset"})).is_some());
        assert!(is_destructive_tool("control_focus", &json!({"action": "start"})).is_none());
    }
}
