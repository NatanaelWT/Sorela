// WizTree 4.27-parity, low-memory parallel Win32 disk space analyzer for Sorela.
// Core DiskNode stays 40 bytes; cold metadata (allocated, attrs, created, accessed, own_modified, mft_ref)
// lives in parallel SoA sidecars so cache locality stays hot during sorting and treemap rasterization.
use std::{
    cmp::Ordering as CmpOrd,
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Instant,
};

pub const NONE_IDX: u32 = u32::MAX;
const FLAG_DIR: u8 = 1;
const FLAG_DELETED: u8 = 2;

pub const ATTR_RO: u8 = 1 << 0;
pub const ATTR_HIDDEN: u8 = 1 << 1;
pub const ATTR_SYS: u8 = 1 << 2;
pub const ATTR_ARCHIVE: u8 = 1 << 3;
pub const ATTR_COMP: u8 = 1 << 4;
pub const ATTR_ENC: u8 = 1 << 5;
pub const ATTR_SPARSE: u8 = 1 << 6;
pub const ATTR_REPARSE: u8 = 1 << 7;

/// Exact 12-color palette decoded from user's WizTree3.ini (Delphi BGR -> RGB).
pub const WIZTREE_COLORS: [(u8, u8, u8); 12] = [
    (155, 80, 12),  // color0 #9B500C
    (139, 142, 4),  // color1 #8B8E04
    (22, 117, 31),  // color2 #16751F
    (109, 40, 165), // color3 #6D28A5
    (135, 38, 77),  // color4 #87264D
    (15, 112, 198), // color5 #0F70C6
    (88, 82, 250),  // color6 #5852FA
    (163, 29, 150), // color7 #A31D96
    (177, 12, 11),  // color8 #B10C0B
    (77, 105, 28),  // color9 #4D691C
    (15, 158, 126), // color10 #0F9E7E
    (97, 63, 21),   // color11 #613F15
];

const COLORBLIND_COLORS: [(u8, u8, u8); 8] = [
    (0, 114, 178),
    (230, 159, 0),
    (0, 158, 115),
    (204, 121, 167),
    (86, 180, 233),
    (213, 94, 0),
    (240, 228, 66),
    (118, 126, 138),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SizeUnit {
    #[default]
    Dynamic = 0,
    Bytes = 1,
    Kb = 2,
    Mb = 3,
    Gb = 4,
    Tb = 5,
}
impl SizeUnit {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::Bytes,
            2 => Self::Kb,
            3 => Self::Mb,
            4 => Self::Gb,
            5 => Self::Tb,
            _ => Self::Dynamic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PaletteMode {
    #[default]
    WizTree = 0,
    ColorBlind = 1,
    Grayscale = 2,
}
impl PaletteMode {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::ColorBlind,
            2 => Self::Grayscale,
            _ => Self::WizTree,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiskViewOptions {
    pub unit: SizeUnit,
    pub decimals: u8,
    pub palette: PaletteMode,
    pub classic_theme: bool,
    pub use_allocated: bool,
    pub show_free_space: bool,
    pub show_treemap_names: bool,
    pub gradient: bool,
    pub alt_rows: bool,
    pub horz_lines: bool,
    pub max_modified_date: bool,
    pub group_min_bytes: u64,
    #[allow(dead_code)]
    pub auto_scan: bool,
    pub show_treemap: bool,
    pub show_file_types: bool,
}
impl Default for DiskViewOptions {
    fn default() -> Self {
        Self {
            unit: SizeUnit::Dynamic,
            decimals: 1,
            palette: PaletteMode::WizTree,
            classic_theme: false,
            use_allocated: true,
            show_free_space: false,
            show_treemap_names: true,
            gradient: true,
            alt_rows: false,
            horz_lines: false,
            max_modified_date: true,
            group_min_bytes: 0,
            auto_scan: true,
            show_treemap: true,
            show_file_types: true,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DriveInfo {
    pub path: String,
    pub label: String,
    pub fs_name: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    #[allow(dead_code)]
    pub cluster_size: u64,
}
impl DriveInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.free_bytes)
    }
    pub fn used_ratio(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes() as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }
    pub fn display_label(&self) -> String {
        if self.total_bytes == 0 {
            return self.path.clone();
        }
        let name = if self.label.is_empty() {
            self.path.trim_end_matches('\\').to_string()
        } else {
            format!("{} ({})", self.path.trim_end_matches('\\'), self.label)
        };
        let fs = if self.fs_name.is_empty() {
            String::new()
        } else {
            format!(" [{}]", self.fs_name)
        };
        format!(
            "{name}{fs} — {} bebas / {}",
            format_bytes(self.free_bytes),
            format_bytes(self.total_bytes)
        )
    }
}

/// Compact 40-byte node with zero per-node heap allocations.
#[derive(Clone, Copy, Debug)]
pub struct DiskNode {
    pub size: u64,
    pub parent: u32,
    pub child_start: u32,
    pub child_len: u32,
    pub files: u32,
    pub folders: u32,
    pub modified_unix: u32,
    pub name_off: u32,
    pub name_len: u16,
    pub flags: u8,
    _pad: u8,
}
impl DiskNode {
    #[inline]
    pub fn is_dir(&self) -> bool {
        self.flags & FLAG_DIR != 0
    }
    #[inline]
    pub fn is_deleted(&self) -> bool {
        self.flags & FLAG_DELETED != 0
    }
}

/// Flat arena builder with SoA cold sidecars.
pub struct ScanArena {
    pub nodes: Vec<DiskNode>,
    pub names: String,
    pub first_child: Vec<u32>,
    pub next_sib: Vec<u32>,
    pub allocated: Vec<u64>,
    pub attrs: Vec<u8>,
    pub created: Vec<u32>,
    pub accessed: Vec<u32>,
    pub own_modified: Vec<u32>,
    pub mft_ref: Vec<u64>,
    pub cluster_size: u64,
}
impl ScanArena {
    pub fn new(root_name: &str) -> Self {
        Self::with_cluster(root_name, 4096)
    }
    pub fn with_cluster(root_name: &str, cluster_size: u64) -> Self {
        let mut a = Self {
            nodes: Vec::new(),
            names: String::new(),
            first_child: Vec::new(),
            next_sib: Vec::new(),
            allocated: Vec::new(),
            attrs: Vec::new(),
            created: Vec::new(),
            accessed: Vec::new(),
            own_modified: Vec::new(),
            mft_ref: Vec::new(),
            cluster_size: cluster_size.max(512),
        };
        a.push_node(None, root_name, 0, 0, true);
        a
    }
    pub fn push_node(
        &mut self,
        parent: Option<usize>,
        name: &str,
        size: u64,
        modified_unix: i64,
        is_dir: bool,
    ) -> usize {
        let alloc = if is_dir {
            0
        } else {
            round_up_cluster(size, self.cluster_size)
        };
        self.push_node_full(
            parent,
            name,
            size,
            alloc,
            modified_unix,
            modified_unix,
            modified_unix,
            0,
            is_dir,
            0,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn push_node_full(
        &mut self,
        parent: Option<usize>,
        name: &str,
        size: u64,
        allocated: u64,
        modified_unix: i64,
        created_unix: i64,
        accessed_unix: i64,
        attrs: u8,
        is_dir: bool,
        mft_ref: u64,
    ) -> usize {
        let idx = self.nodes.len();
        if idx >= NONE_IDX as usize {
            return 0;
        }
        let max_len = u16::MAX as usize;
        let clamped_name = if name.len() <= max_len {
            name
        } else {
            let mut end = max_len;
            while end > 0 && !name.is_char_boundary(end) {
                end -= 1;
            }
            &name[..end]
        };
        let (off, nlen) = if self.names.len() + clamped_name.len() < u32::MAX as usize {
            let o = self.names.len() as u32;
            self.names.push_str(clamped_name);
            (o, clamped_name.len() as u16)
        } else {
            (0, 0)
        };
        let p_u32 = parent.map(|p| p as u32).unwrap_or(NONE_IDX);
        let mod_u32 = modified_unix.clamp(0, u32::MAX as i64) as u32;
        self.nodes.push(DiskNode {
            size,
            parent: p_u32,
            child_start: 0,
            child_len: 0,
            files: u32::from(!is_dir),
            folders: 0,
            modified_unix: mod_u32,
            name_off: off,
            name_len: nlen,
            flags: if is_dir { FLAG_DIR } else { 0 },
            _pad: 0,
        });
        self.first_child.push(NONE_IDX);
        self.next_sib.push(NONE_IDX);
        self.allocated.push(allocated);
        self.attrs.push(attrs);
        self.created.push(created_unix.clamp(0, u32::MAX as i64) as u32);
        self.accessed.push(accessed_unix.clamp(0, u32::MAX as i64) as u32);
        self.own_modified.push(mod_u32);
        if mft_ref != 0 {
            if self.mft_ref.is_empty() {
                self.mft_ref.resize(idx, 0);
            }
            self.mft_ref.push(mft_ref);
        } else if !self.mft_ref.is_empty() {
            self.mft_ref.push(0);
        }
        if let Some(p) = parent
            && p < idx
        {
            self.next_sib[idx] = self.first_child[p];
            self.first_child[p] = idx as u32;
            self.nodes[p].child_len = self.nodes[p].child_len.saturating_add(1);
        }
        idx
    }
}

#[inline]
pub fn round_up_cluster(size: u64, cluster: u64) -> u64 {
    if size == 0 {
        return 0;
    }
    let c = cluster.max(512);
    size.saturating_add(c - 1) / c * c
}

#[derive(Clone, Debug)]
pub struct VisibleTreeEntry {
    pub node_idx: u32,
    pub depth: u16,
    pub parent_size: u64,
    pub parent_alloc: u64,
}

#[derive(Clone, Debug)]
pub struct ExtStat {
    pub ext: String,
    pub category: &'static str,
    pub size: u64,
    pub allocated: u64,
    pub count: u64,
    pub pct: f32,
    pub color_rgb: (u8, u8, u8),
}

#[derive(Clone, Copy, Debug)]
pub struct TreemapHit {
    pub node_idx: u32,
    pub nx: f32,
    pub ny: f32,
    pub nw: f32,
    pub nh: f32,
    pub is_dir: bool,
    #[allow(dead_code)]
    pub is_frame: bool,
    pub is_free: bool,
}

#[derive(Clone, Debug)]
pub struct TreemapLabel {
    pub text: String,
    pub sub: String,
    pub nx: f32,
    pub ny: f32,
    pub nw: f32,
    pub nh: f32,
    pub is_frame: bool,
    pub light_text: bool,
}

pub struct TreemapBuffer {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub hits: Vec<TreemapHit>,
    pub labels: Vec<TreemapLabel>,
}
impl TreemapBuffer {
    pub fn hit_test(&self, nx: f32, ny: f32) -> Option<TreemapHit> {
        for h in self.hits.iter().rev() {
            if nx >= h.nx && nx <= h.nx + h.nw && ny >= h.ny && ny <= h.ny + h.nh {
                return Some(*h);
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct ScanResult {
    pub root_path: String,
    pub nodes: Vec<DiskNode>,
    pub names: String,
    pub children_pool: Vec<u32>,
    pub allocated: Vec<u64>,
    pub attrs: Vec<u8>,
    #[allow(dead_code)]
    pub created: Vec<u32>,
    #[allow(dead_code)]
    pub accessed: Vec<u32>,
    pub own_modified: Vec<u32>,
    #[allow(dead_code)]
    pub mft_ref: Vec<u64>,
    pub exts: Vec<ExtStat>,
    pub all_files: Vec<u32>,
    pub elapsed_ms: u64,
    pub cancelled: bool,
    pub total_files: u64,
    pub total_folders: u64,
    pub root_size: u64,
    pub root_allocated: u64,
    #[allow(dead_code)]
    pub cluster_size: u64,
    pub drive_total: u64,
    pub drive_free: u64,
}
impl ScanResult {
    #[inline]
    pub fn is_valid(&self, idx: usize) -> bool {
        self.nodes.get(idx).is_some_and(|n| !n.is_deleted())
    }
    #[inline]
    pub fn node_alloc(&self, idx: usize) -> u64 {
        self.allocated.get(idx).copied().unwrap_or(0)
    }
    #[inline]
    pub fn node_attrs(&self, idx: usize) -> u8 {
        self.attrs.get(idx).copied().unwrap_or(0)
    }
    #[inline]
    pub fn node_mod(&self, idx: usize, max_mod: bool) -> u32 {
        if max_mod {
            self.nodes.get(idx).map(|n| n.modified_unix).unwrap_or(0)
        } else {
            self.own_modified.get(idx).copied().unwrap_or(0)
        }
    }
    #[inline]
    pub fn node_metric(&self, idx: usize, use_alloc: bool) -> u64 {
        if use_alloc {
            self.node_alloc(idx)
        } else {
            self.nodes.get(idx).map(|n| n.size).unwrap_or(0)
        }
    }
    #[inline]
    pub fn node_name(&self, idx: usize) -> &str {
        let Some(n) = self.nodes.get(idx) else {
            return "";
        };
        let s = n.name_off as usize;
        let e = s.saturating_add(n.name_len as usize);
        self.names.get(s..e).unwrap_or("")
    }
    #[inline]
    pub fn node_children(&self, idx: usize) -> &[u32] {
        let Some(n) = self.nodes.get(idx) else {
            return &[];
        };
        let s = n.child_start as usize;
        let e = s.saturating_add(n.child_len as usize);
        self.children_pool.get(s..e).unwrap_or(&[])
    }
    #[inline]
    pub fn has_live_children(&self, idx: usize) -> bool {
        self.node_children(idx)
            .iter()
            .any(|&c| self.is_valid(c as usize))
    }
    pub fn reserved_bytes(&self) -> u64 {
        if self.drive_total == 0 {
            return 0;
        }
        let used = self.drive_total.saturating_sub(self.drive_free);
        used.saturating_sub(self.root_allocated)
    }
    pub fn node_path(&self, idx: usize) -> String {
        if !self.is_valid(idx) {
            return String::new();
        }
        if idx == 0 {
            return self.root_path.clone();
        }
        let mut parts = Vec::with_capacity(8);
        let mut cur = idx;
        for _ in 0..128 {
            if cur == 0 {
                break;
            }
            let n = self.nodes[cur];
            if n.is_deleted() {
                return String::new();
            }
            parts.push(self.node_name(cur));
            if n.parent == NONE_IDX {
                break;
            }
            cur = n.parent as usize;
        }
        let mut out = String::with_capacity(self.root_path.len() + parts.len() * 16);
        out.push_str(&self.root_path);
        for seg in parts.into_iter().rev() {
            if !out.ends_with('\\') && !out.is_empty() {
                out.push('\\');
            }
            out.push_str(seg);
        }
        out
    }
    pub fn find_by_path(&self, target: &str) -> Option<usize> {
        let t = target.trim_end_matches('\\');
        let r = self.root_path.trim_end_matches('\\');
        if t.eq_ignore_ascii_case(r) {
            return self.is_valid(0).then_some(0);
        }
        let rest = if t.len() > r.len()
            && t.is_char_boundary(r.len())
            && t[..r.len()].eq_ignore_ascii_case(r)
        {
            t[r.len()..].trim_start_matches('\\')
        } else {
            return None;
        };
        if rest.is_empty() {
            return self.is_valid(0).then_some(0);
        }
        let mut cur = 0usize;
        for seg in rest.split('\\').filter(|s| !s.is_empty()) {
            let next = self.node_children(cur).iter().copied().find(|&c| {
                let ci = c as usize;
                self.is_valid(ci) && self.node_name(ci).eq_ignore_ascii_case(seg)
            })?;
            cur = next as usize;
        }
        Some(cur)
    }
    pub fn ext_rows_sorted(&self, col: i32, desc: bool, use_alloc: bool, palette: PaletteMode) -> Vec<ExtStat> {
        let base = if use_alloc {
            self.root_allocated.max(1)
        } else {
            self.root_size.max(1)
        };
        let mut out: Vec<ExtStat> = self
            .exts
            .iter()
            .map(|e| {
                let v = if use_alloc { e.allocated } else { e.size };
                let raw_ext = if e.ext == "(tanpa ekstensi)" { "" } else { e.ext.as_str() };
                ExtStat {
                    ext: e.ext.clone(),
                    category: e.category,
                    size: e.size,
                    allocated: e.allocated,
                    count: e.count,
                    pct: (v as f64 / base as f64).clamp(0.0, 1.0) as f32,
                    color_rgb: ext_color_with_palette(raw_ext, palette),
                }
            })
            .collect();
        out.sort_unstable_by(|a, b| {
            let o = match col {
                1 => a.ext.cmp(&b.ext),
                2 => a.category.cmp(b.category),
                3 => a.pct.total_cmp(&b.pct),
                4 => a.size.cmp(&b.size),
                5 => a.allocated.cmp(&b.allocated),
                6 => a.count.cmp(&b.count),
                _ => a.allocated.cmp(&b.allocated),
            };
            if desc { o.reverse() } else { o }
        });
        out
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScanProgress {
    pub scanning: bool,
    pub root_path: String,
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

// ─── Formatting Helpers ───

pub fn format_bytes(bytes: u64) -> String {
    format_size_unit(bytes, SizeUnit::Dynamic, 1)
}

pub fn format_size_unit(bytes: u64, unit: SizeUnit, decimals: u8) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let d = decimals.min(3) as usize;
    let b = bytes as f64;
    match unit {
        SizeUnit::Bytes => format!("{} B", format_count(bytes)),
        SizeUnit::Kb => format!("{:.*} KB", d, b / KB),
        SizeUnit::Mb => format!("{:.*} MB", d, b / MB),
        SizeUnit::Gb => format!("{:.*} GB", d, b / GB),
        SizeUnit::Tb => format!("{:.*} TB", d, b / TB),
        SizeUnit::Dynamic => {
            if b >= TB {
                format!("{:.*} TB", d.max(1), b / TB)
            } else if b >= GB {
                format!("{:.*} GB", d, b / GB)
            } else if b >= MB {
                format!("{:.*} MB", d, b / MB)
            } else if b >= KB {
                format!("{:.*} KB", d.min(1), b / KB)
            } else {
                format!("{bytes} B")
            }
        }
    }
}

pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn format_attrs(a: u8) -> String {
    if a == 0 {
        return "-".into();
    }
    let mut s = String::with_capacity(6);
    if a & ATTR_RO != 0 { s.push('R'); }
    if a & ATTR_HIDDEN != 0 { s.push('H'); }
    if a & ATTR_SYS != 0 { s.push('S'); }
    if a & ATTR_ARCHIVE != 0 { s.push('A'); }
    if a & ATTR_COMP != 0 { s.push('C'); }
    if a & ATTR_ENC != 0 { s.push('E'); }
    if a & ATTR_SPARSE != 0 { s.push('P'); }
    if s.is_empty() { "-".into() } else { s }
}

pub fn format_unix_date(ts: i64) -> String {
    if ts <= 0 {
        return "-".into();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| dt.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M").to_string())
        .unwrap_or_else(|| "-".into())
}

#[inline]
pub fn ext_slice_of_name(name: &str) -> &str {
    match name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < name.len() => &name[idx..],
        _ => "",
    }
}

pub fn ext_of_name(name: &str) -> String {
    ext_slice_of_name(name).to_ascii_lowercase()
}

pub fn dir_of_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('\\');
    if let Some(i) = trimmed.rfind('\\') {
        if i <= 2 {
            format!("{}\\", &trimmed[..i])
        } else {
            trimmed[..i].to_string()
        }
    } else {
        String::new()
    }
}

/// Maps extension to WizTree category + exact palette index (0..12).
fn ext_category_slot(ext: &str) -> (&'static str, usize) {
    match ext {
        ".mp4" | ".mkv" | ".avi" | ".mov" | ".webm" | ".flv" | ".wmv" | ".m4v" => ("Video", 8),
        ".mp3" | ".flac" | ".wav" | ".m4a" | ".ogg" | ".aac" | ".wma" | ".opus" => ("Audio", 1),
        ".png" | ".jpg" | ".jpeg" | ".webp" | ".gif" | ".bmp" | ".svg" | ".ico" | ".tif"
        | ".tiff" | ".heic" => ("Gambar", 4),
        ".psd" | ".raw" | ".cr2" | ".nef" | ".arw" | ".dng" | ".ai" | ".fig" => ("Gambar Pro", 7),
        ".vhdx" | ".vhd" | ".vmdk" | ".vdi" => ("Disk Virtual", 6),
        ".zip" | ".rar" | ".7z" | ".tar" | ".gz" | ".xz" | ".bz2" | ".iso" | ".wim" | ".img"
        | ".cab" | ".ppkg" => ("Arsip & Image", 10),
        ".exe" | ".msi" | ".msix" | ".appx" | ".com" | ".bat" | ".ps1" => ("Aplikasi", 0),
        ".dll" | ".sys" | ".drv" | ".ocx" | ".efi" | ".inf" | ".cat" => ("Sistem", 2),
        ".pdf" | ".doc" | ".docx" | ".xls" | ".xlsx" | ".ppt" | ".pptx" | ".txt" | ".md"
        | ".rtf" | ".csv" => ("Dokumen", 3),
        ".sqlite" | ".sqlite3" | ".db" | ".ldb" | ".dat" | ".bin" | ".pak" | ".json" | ".xml"
        | ".toml" | ".yaml" | ".yml" | ".log" => ("Data & DB", 5),
        ".rs" | ".js" | ".mjs" | ".jsx" | ".ts" | ".tsx" | ".py" | ".pyd" | ".go" | ".java"
        | ".kt" | ".c" | ".h" | ".cpp" | ".hpp" | ".cs" | ".php" | ".html" | ".css" | ".scss"
        | ".vue" | ".svelte" | ".rlib" | ".rmeta" | ".lib" | ".obj" | ".pdb" | ".o" => {
            ("Kode & Build", 9)
        }
        "" => ("Tanpa ekstensi", 11),
        _ => ("Lainnya", 11),
    }
}

pub fn ext_color_with_palette(ext: &str, palette: PaletteMode) -> (u8, u8, u8) {
    let (_, slot) = ext_category_slot(ext);
    match palette {
        PaletteMode::WizTree => WIZTREE_COLORS[slot % WIZTREE_COLORS.len()],
        PaletteMode::ColorBlind => COLORBLIND_COLORS[slot % COLORBLIND_COLORS.len()],
        PaletteMode::Grayscale => {
            let v = 78 + ((slot as u8) * 12) % 130;
            (v, v, v)
        }
    }
}

pub fn ext_category_and_color(ext: &str) -> (&'static str, (u8, u8, u8)) {
    let (cat, slot) = ext_category_slot(ext);
    (cat, WIZTREE_COLORS[slot % WIZTREE_COLORS.len()])
}

pub fn ext_color_from_name(name: &str, palette: PaletteMode) -> (u8, u8, u8) {
    let raw = ext_slice_of_name(name);
    if raw.bytes().any(|b| b.is_ascii_uppercase()) {
        ext_color_with_palette(&raw.to_ascii_lowercase(), palette)
    } else {
        ext_color_with_palette(raw, palette)
    }
}

fn dominant_leaf_color(res: &ScanResult, start_idx: usize, palette: PaletteMode) -> (u8, u8, u8) {
    let mut cur = start_idx;
    for _ in 0..16 {
        let Some(n) = res.nodes.get(cur) else { break };
        if n.is_deleted() {
            break;
        }
        if !n.is_dir() {
            return ext_color_from_name(res.node_name(cur), palette);
        }
        if let Some(&next) = res.node_children(cur).iter().find(|&&c| {
            res.nodes.get(c as usize).is_some_and(|x| x.size > 0 && !x.is_deleted())
        }) {
            cur = next as usize;
        } else {
            break;
        }
    }
    (84, 112, 126)
}

#[inline]
fn needs_light_text((r, g, b): (u8, u8, u8)) -> bool {
    (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) < 150.0
}

// ─── Include / Exclude Glob + Size Filter Engine ───

#[derive(Clone, Debug)]
enum FilterRule {
    Glob(String),
    Size { op: u8, bytes: u64 }, // op: 0=>, 1=>=, 2=<, 3=<=, 4==
}

#[derive(Clone, Debug, Default)]
pub struct DiskFilter {
    include: Vec<FilterRule>,
    exclude: Vec<FilterRule>,
    pub match_path: bool,
}
impl DiskFilter {
    pub fn compile(include_raw: &str, exclude_raw: &str, match_path: bool) -> Self {
        Self {
            include: parse_rules(include_raw),
            exclude: parse_rules(exclude_raw),
            match_path,
        }
    }
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }
    pub fn matches_node(&self, name_low: &str, full_low: Option<&str>, size: u64) -> bool {
        let hay = if self.match_path {
            full_low.unwrap_or(name_low)
        } else {
            name_low
        };
        if !self.include.is_empty()
            && !self.include.iter().any(|r| rule_matches(r, hay, size))
        {
            return false;
        }
        if self.exclude.iter().any(|r| rule_matches(r, hay, size)) {
            return false;
        }
        true
    }
}

fn parse_size_rule(tok: &str) -> Option<FilterRule> {
    let t = tok.trim().to_ascii_lowercase();
    let (op, rest) = if let Some(r) = t.strip_prefix(">=") {
        (1, r)
    } else if let Some(r) = t.strip_prefix("<=") {
        (3, r)
    } else if let Some(r) = t.strip_prefix('>') {
        (0, r)
    } else if let Some(r) = t.strip_prefix('<') {
        (2, r)
    } else if let Some(r) = t.strip_prefix('=') {
        (4, r)
    } else {
        return None;
    };
    let rest = rest.trim();
    let split = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    let num: f64 = rest[..split].parse().ok()?;
    let unit = rest[split..].trim();
    let mult: f64 = match unit {
        "" | "b" | "byte" | "bytes" => 1.0,
        "k" | "kb" => 1024.0,
        "m" | "mb" => 1024.0 * 1024.0,
        "g" | "gb" => 1024.0 * 1024.0 * 1024.0,
        "t" | "tb" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some(FilterRule::Size {
        op,
        bytes: (num * mult).max(0.0) as u64,
    })
}

fn parse_rules(raw: &str) -> Vec<FilterRule> {
    raw.split(['|', ';'])
        .filter_map(|p| {
            let t = p.trim();
            if t.is_empty() {
                return None;
            }
            if let Some(sr) = parse_size_rule(t) {
                return Some(sr);
            }
            let low = t.to_ascii_lowercase();
            // Auto-wrap bare terms without wildcards as substring match (*term*) for smooth WizTree UX
            let pat = if low.contains('*') || low.contains('?') {
                low
            } else {
                format!("*{low}*")
            };
            Some(FilterRule::Glob(pat))
        })
        .collect()
}

fn rule_matches(rule: &FilterRule, hay: &str, size: u64) -> bool {
    match rule {
        FilterRule::Size { op, bytes } => match op {
            0 => size > *bytes,
            1 => size >= *bytes,
            2 => size < *bytes,
            3 => size <= *bytes,
            _ => size == *bytes,
        },
        FilterRule::Glob(pat) => glob_match(pat.as_bytes(), hay.as_bytes()),
    }
}

/// Fast iterative wildcard matcher (`*` and `?`) — zero regex allocation, O(n+m) typical.
pub fn glob_match(pat: &[u8], text: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut match_i) = (usize::MAX, 0usize);
    while ti < text.len() {
        if pi < pat.len() && (pat[pi] == b'?' || pat[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star = pi;
            match_i = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            match_i += 1;
            ti = match_i;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

// ─── Scan Finalization & In-Memory Mutation ───

fn build_derived(res: &mut ScanResult) {
    let mut ext_map: HashMap<String, (u64, u64, u64)> = HashMap::new();
    let mut all_files: Vec<u32> = Vec::new();
    let mut total_files = 0u64;
    let mut total_folders = 0u64;
    for idx in 0..res.nodes.len() {
        let n = res.nodes[idx];
        if n.is_deleted() {
            continue;
        }
        if n.is_dir() {
            if idx > 0 {
                total_folders += 1;
            }
        } else {
            total_files += 1;
            all_files.push(idx as u32);
            let alloc = res.allocated.get(idx).copied().unwrap_or(0);
            let s = n.name_off as usize;
            let e = s.saturating_add(n.name_len as usize);
            let name = res.names.get(s..e).unwrap_or("");
            let raw_ext = ext_slice_of_name(name);
            if !raw_ext.bytes().any(|b| b.is_ascii_uppercase()) {
                if let Some(stat) = ext_map.get_mut(raw_ext) {
                    stat.0 = stat.0.saturating_add(n.size);
                    stat.1 = stat.1.saturating_add(alloc);
                    stat.2 += 1;
                } else {
                    ext_map.insert(raw_ext.to_string(), (n.size, alloc, 1));
                }
            } else {
                let low = raw_ext.to_ascii_lowercase();
                let stat = ext_map.entry(low).or_insert((0, 0, 0));
                stat.0 = stat.0.saturating_add(n.size);
                stat.1 = stat.1.saturating_add(alloc);
                stat.2 += 1;
            }
        }
    }
    // Pre-sort file indices by allocated size descending (WizTree default)
    let alloc_ref = &res.allocated;
    let nodes_ref = &res.nodes;
    all_files.sort_unstable_by(|&a, &b| {
        alloc_ref[b as usize]
            .cmp(&alloc_ref[a as usize])
            .then_with(|| nodes_ref[b as usize].size.cmp(&nodes_ref[a as usize].size))
    });
    let root_alloc = res.allocated.first().copied().unwrap_or(0).max(1);
    let mut exts: Vec<ExtStat> = ext_map
        .into_iter()
        .map(|(ext, (size, allocated, count))| {
            let (cat, color_rgb) = ext_category_and_color(&ext);
            ExtStat {
                ext: if ext.is_empty() {
                    "(tanpa ekstensi)".into()
                } else {
                    ext
                },
                category: cat,
                size,
                allocated,
                count,
                pct: (allocated as f64 / root_alloc as f64).clamp(0.0, 1.0) as f32,
                color_rgb,
            }
        })
        .collect();
    exts.sort_unstable_by(|a, b| b.allocated.cmp(&a.allocated).then_with(|| b.size.cmp(&a.size)));
    all_files.shrink_to_fit();
    res.exts = exts;
    res.all_files = all_files;
    res.total_files = total_files;
    res.total_folders = total_folders;
    res.root_size = res.nodes.first().map(|n| n.size).unwrap_or(0);
    res.root_allocated = res.allocated.first().copied().unwrap_or(0);
}

pub fn finalize_scan(
    root_path: String,
    mut arena: ScanArena,
    elapsed_ms: u64,
    cancelled: bool,
) -> ScanResult {
    let n_len = arena.nodes.len();
    for i in (0..n_len).rev() {
        let p = arena.nodes[i].parent;
        if p != NONE_IDX && (p as usize) < n_len {
            let pi = p as usize;
            let child = arena.nodes[i];
            let child_alloc = arena.allocated[i];
            let par = &mut arena.nodes[pi];
            par.size = par.size.saturating_add(child.size);
            par.files = par.files.saturating_add(child.files);
            par.folders = par
                .folders
                .saturating_add(child.folders + u32::from(child.is_dir()));
            if child.modified_unix > par.modified_unix {
                par.modified_unix = child.modified_unix;
            }
            arena.allocated[pi] = arena.allocated[pi].saturating_add(child_alloc);
        }
    }
    let mut children_pool: Vec<u32> = Vec::with_capacity(n_len.saturating_sub(1));
    for p in 0..n_len {
        let count = arena.nodes[p].child_len as usize;
        if count == 0 {
            arena.nodes[p].child_start = 0;
            continue;
        }
        let start = children_pool.len();
        let mut cur = arena.first_child[p];
        while cur != NONE_IDX {
            children_pool.push(cur);
            cur = arena.next_sib[cur as usize];
        }
        let slice = &mut children_pool[start..];
        if slice.len() > 1 {
            let alloc_ref = &arena.allocated;
            let nodes_ref = &arena.nodes;
            slice.sort_unstable_by(|&a, &b| {
                alloc_ref[b as usize]
                    .cmp(&alloc_ref[a as usize])
                    .then_with(|| nodes_ref[b as usize].size.cmp(&nodes_ref[a as usize].size))
                    .then_with(|| a.cmp(&b))
            });
        }
        arena.nodes[p].child_start = start as u32;
        arena.nodes[p].child_len = slice.len() as u32;
    }
    drop(arena.first_child);
    drop(arena.next_sib);
    arena.nodes.shrink_to_fit();
    arena.names.shrink_to_fit();
    arena.allocated.shrink_to_fit();
    arena.attrs.shrink_to_fit();
    arena.created.shrink_to_fit();
    arena.accessed.shrink_to_fit();
    arena.own_modified.shrink_to_fit();
    arena.mft_ref.shrink_to_fit();
    children_pool.shrink_to_fit();

    let (drive_total, drive_free) = drive_space_for_root(&root_path);
    let mut res = ScanResult {
        root_path,
        nodes: arena.nodes,
        names: arena.names,
        children_pool,
        allocated: arena.allocated,
        attrs: arena.attrs,
        created: arena.created,
        accessed: arena.accessed,
        own_modified: arena.own_modified,
        mft_ref: arena.mft_ref,
        exts: Vec::new(),
        all_files: Vec::new(),
        elapsed_ms,
        cancelled,
        total_files: 0,
        total_folders: 0,
        root_size: 0,
        root_allocated: 0,
        cluster_size: arena.cluster_size,
        drive_total,
        drive_free,
    };
    build_derived(&mut res);
    res
}

pub fn remove_path_from_scan(res: &mut ScanResult, target_path: &str) -> bool {
    let Some(idx) = res.find_by_path(target_path) else {
        return false;
    };
    if idx == 0 {
        return false;
    }
    let node = res.nodes[idx];
    let alloc = res.node_alloc(idx);
    let (rm_size, rm_alloc, rm_files, rm_folders) = if node.is_dir() {
        (node.size, alloc, node.files, node.folders + 1)
    } else {
        (node.size, alloc, 1, 0)
    };
    let mut cur_p = node.parent;
    while cur_p != NONE_IDX {
        let pi = cur_p as usize;
        let anc = &mut res.nodes[pi];
        anc.size = anc.size.saturating_sub(rm_size);
        anc.files = anc.files.saturating_sub(rm_files);
        anc.folders = anc.folders.saturating_sub(rm_folders);
        res.allocated[pi] = res.allocated[pi].saturating_sub(rm_alloc);
        cur_p = anc.parent;
    }
    let mut stack = vec![idx];
    while let Some(cur) = stack.pop() {
        if res.nodes[cur].is_deleted() {
            continue;
        }
        res.nodes[cur].flags |= FLAG_DELETED;
        res.nodes[cur].size = 0;
        res.nodes[cur].files = 0;
        res.nodes[cur].folders = 0;
        if let Some(a) = res.allocated.get_mut(cur) {
            *a = 0;
        }
        let s = res.nodes[cur].child_start as usize;
        let e = s + res.nodes[cur].child_len as usize;
        if let Some(ch_slice) = res.children_pool.get(s..e) {
            for &ch in ch_slice {
                stack.push(ch as usize);
            }
        }
    }
    build_derived(res);
    true
}

// ─── Virtual Uncapped Tree & File Indices with 9-Column Sorting ───

fn cmp_tree_nodes(
    res: &ScanResult,
    a: usize,
    b: usize,
    col: i32,
    desc: bool,
    parent_metric: u64,
    use_alloc: bool,
    max_mod: bool,
) -> CmpOrd {
    let na = res.nodes[a];
    let nb = res.nodes[b];
    let ord = match col {
        0 => res
            .node_name(a)
            .to_ascii_lowercase()
            .cmp(&res.node_name(b).to_ascii_lowercase()),
        1 => {
            let ma = res.node_metric(a, use_alloc);
            let mb = res.node_metric(b, use_alloc);
            let _ = parent_metric;
            ma.cmp(&mb)
        }
        2 => na.size.cmp(&nb.size),
        3 => res.node_alloc(a).cmp(&res.node_alloc(b)),
        4 => (na.files as u64 + na.folders as u64).cmp(&(nb.files as u64 + nb.folders as u64)),
        5 => na.files.cmp(&nb.files),
        6 => na.folders.cmp(&nb.folders),
        7 => res.node_mod(a, max_mod).cmp(&res.node_mod(b, max_mod)),
        8 => res.node_attrs(a).cmp(&res.node_attrs(b)),
        _ => res.node_alloc(a).cmp(&res.node_alloc(b)),
    };
    let ord = ord.then_with(|| na.size.cmp(&nb.size)).then_with(|| a.cmp(&b));
    if desc { ord.reverse() } else { ord }
}

/// Computes an uncapped flat index of visible Tree rows (16 bytes/row) sorted on any column (0..=8).
pub fn build_tree_index(
    res: &ScanResult,
    zoom_idx: usize,
    expanded: &HashSet<usize>,
    sort_col: i32,
    sort_desc: bool,
    filter: &DiskFilter,
    opts: &DiskViewOptions,
) -> Vec<VisibleTreeEntry> {
    let Some(root) = res.nodes.get(zoom_idx) else {
        return Vec::new();
    };
    if root.is_deleted() {
        return Vec::new();
    }
    let has_filter = !filter.is_empty();
    // If filtering, mark matching nodes and bubble visibility upward to ancestors (iterative, fast!).
    let visible_mask: Option<Vec<bool>> = if has_filter {
        let mut vis = vec![false; res.nodes.len()];
        for i in 0..res.nodes.len() {
            let n = res.nodes[i];
            if n.is_deleted() {
                continue;
            }
            let name_low = res.node_name(i).to_ascii_lowercase();
            let full_low = if filter.match_path {
                Some(res.node_path(i).to_ascii_lowercase())
            } else {
                None
            };
            if filter.matches_node(&name_low, full_low.as_deref(), n.size) {
                let mut cur = i;
                while cur != NONE_IDX as usize && cur < vis.len() && !vis[cur] {
                    vis[cur] = true;
                    let p = res.nodes[cur].parent;
                    cur = if p == NONE_IDX { usize::MAX } else { p as usize };
                }
            }
        }
        Some(vis)
    } else {
        None
    };

    let mut out = Vec::with_capacity(256);
    let mut stack: Vec<(usize, u16, u64, u64)> = Vec::with_capacity(64);
    let mut sorted_buf: Vec<u32> = Vec::with_capacity(64);

    let push_children = |parent_idx: usize,
                         depth: u16,
                         stack: &mut Vec<(usize, u16, u64, u64)>,
                         buf: &mut Vec<u32>| {
        let p_size = res.nodes[parent_idx].size;
        let p_alloc = res.node_alloc(parent_idx);
        let p_metric = if opts.use_allocated { p_alloc } else { p_size };
        buf.clear();
        for &c in res.node_children(parent_idx) {
            let ci = c as usize;
            if !res.is_valid(ci) {
                continue;
            }
            if let Some(ref mask) = visible_mask
                && !mask[ci]
            {
                continue;
            }
            buf.push(c);
        }
        if buf.len() > 1 {
            buf.sort_unstable_by(|&a, &b| {
                cmp_tree_nodes(
                    res,
                    a as usize,
                    b as usize,
                    sort_col,
                    sort_desc,
                    p_metric,
                    opts.use_allocated,
                    opts.max_modified_date,
                )
            });
        }
        for &c in buf.iter().rev() {
            stack.push((c as usize, depth, p_size, p_alloc));
        }
    };

    push_children(zoom_idx, 0, &mut stack, &mut sorted_buf);
    while let Some((idx, depth, p_size, p_alloc)) = stack.pop() {
        out.push(VisibleTreeEntry {
            node_idx: idx as u32,
            depth,
            parent_size: p_size,
            parent_alloc: p_alloc,
        });
        if res.nodes[idx].is_dir() && expanded.contains(&idx) {
            push_children(idx, depth.saturating_add(1), &mut stack, &mut sorted_buf);
        }
    }
    out
}

/// Builds an uncapped index of matching files (or files+folders) sorted on any column (0..=8).
pub fn build_file_index(
    res: &ScanResult,
    file_search: &str,
    match_path: bool,
    show_folders: bool,
    global_filter: &DiskFilter,
    sort_col: i32,
    sort_desc: bool,
    max_files: usize,
    opts: &DiskViewOptions,
) -> Vec<u32> {
    let q_filter = DiskFilter::compile(file_search, "", match_path);
    let mut out: Vec<u32> = Vec::new();
    let iter_all = show_folders;
    if iter_all {
        for idx in 1..res.nodes.len() {
            if !res.is_valid(idx) {
                continue;
            }
            if matches_file_filters(res, idx, &q_filter, global_filter, match_path) {
                out.push(idx as u32);
            }
        }
    } else {
        for &idx_u32 in &res.all_files {
            let idx = idx_u32 as usize;
            if !res.is_valid(idx) {
                continue;
            }
            if matches_file_filters(res, idx, &q_filter, global_filter, match_path) {
                out.push(idx_u32);
            }
        }
    }

    let is_default_sort = !iter_all && sort_col == 4 && sort_desc;
    if !is_default_sort && out.len() > 1 {
        out.sort_unstable_by(|&a, &b| {
            let ai = a as usize;
            let bi = b as usize;
            let na = res.nodes[ai];
            let nb = res.nodes[bi];
            let ord = match sort_col {
                0 => res
                    .node_name(ai)
                    .to_ascii_lowercase()
                    .cmp(&res.node_name(bi).to_ascii_lowercase()),
                1 => res
                    .node_path(ai)
                    .to_ascii_lowercase()
                    .cmp(&res.node_path(bi).to_ascii_lowercase()),
                2 => res
                    .node_metric(ai, opts.use_allocated)
                    .cmp(&res.node_metric(bi, opts.use_allocated)),
                3 => na.size.cmp(&nb.size),
                4 => res.node_alloc(ai).cmp(&res.node_alloc(bi)),
                5 => res
                    .node_mod(ai, opts.max_modified_date)
                    .cmp(&res.node_mod(bi, opts.max_modified_date)),
                6 => res.node_attrs(ai).cmp(&res.node_attrs(bi)),
                _ => res.node_alloc(ai).cmp(&res.node_alloc(bi)),
            };
            let ord = ord.then_with(|| na.size.cmp(&nb.size)).then_with(|| a.cmp(&b));
            if sort_desc { ord.reverse() } else { ord }
        });
    }
    if max_files > 0 && out.len() > max_files {
        out.truncate(max_files);
    }
    out
}

fn matches_file_filters(
    res: &ScanResult,
    idx: usize,
    q_filter: &DiskFilter,
    global_filter: &DiskFilter,
    match_path: bool,
) -> bool {
    if q_filter.is_empty() && global_filter.is_empty() {
        return true;
    }
    let sz = res.nodes[idx].size;
    let name_low = res.node_name(idx).to_ascii_lowercase();
    let need_path = match_path || q_filter.match_path || global_filter.match_path;
    let full_low = if need_path {
        Some(res.node_path(idx).to_ascii_lowercase())
    } else {
        None
    };
    if !q_filter.is_empty() && !q_filter.matches_node(&name_low, full_low.as_deref(), sz) {
        return false;
    }
    if !global_filter.is_empty() && !global_filter.matches_node(&name_low, full_low.as_deref(), sz) {
        return false;
    }
    true
}

// ─── Rasterized Cushion Treemap Engine (1 Image widget, 0 rectangle bloat!) ───

struct DrawRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    node_idx: u32,
    color: (u8, u8, u8),
    is_dir: bool,
    is_frame: bool,
    is_free: bool,
    dimmed: bool,
    selected: bool,
    name: String,
    size: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn render_treemap_rgba(
    res: &ScanResult,
    zoom_idx: usize,
    px_w: u32,
    px_h: u32,
    opts: &DiskViewOptions,
    highlight_ext: &str,
    selected_path: &str,
) -> TreemapBuffer {
    let w = px_w.clamp(120, 2560);
    let h = px_h.clamp(80, 1440);
    let bg = if opts.classic_theme {
        [232u8, 235, 240, 255]
    } else {
        [10u8, 12, 16, 255]
    };
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    if !res.is_valid(zoom_idx) {
        return TreemapBuffer {
            width: w,
            height: h,
            rgba,
            hits: Vec::new(),
            labels: Vec::new(),
        };
    }

    let hl_low = highlight_ext.trim().to_ascii_lowercase();
    let hl_active = !hl_low.is_empty();
    let sel_idx = if selected_path.is_empty() {
        None
    } else {
        res.find_by_path(selected_path)
    };

    let mut draw_list: Vec<DrawRect> = Vec::with_capacity(2048);
    let fw = w as f32;
    let fh = h as f32;
    let mut content_bounds = (0.0f32, 0.0f32, fw, fh);

    // Optional Free Space block (right strip matching WizTree proportional layout)
    if opts.show_free_space && zoom_idx == 0 && res.drive_free > 0 && res.drive_total > 0 {
        let used_metric = res.node_metric(0, opts.use_allocated);
        let total = used_metric.saturating_add(res.drive_free).max(1);
        let free_frac = (res.drive_free as f64 / total as f64).clamp(0.03, 0.92) as f32;
        let free_w = (fw * free_frac).round();
        let used_w = (fw - free_w).max(20.0);
        content_bounds = (0.0, 0.0, used_w, fh);
        draw_list.push(DrawRect {
            x: used_w,
            y: 0.0,
            w: fw - used_w,
            h: fh,
            node_idx: 0,
            color: if opts.classic_theme { (182, 188, 196) } else { (44, 52, 60) },
            is_dir: false,
            is_frame: false,
            is_free: true,
            dimmed: hl_active,
            selected: false,
            name: "Ruang Bebas".into(),
            size: res.drive_free,
        });
    }

    let ctx = TmCtx {
        res,
        opts,
        hl_low: &hl_low,
        hl_active,
        sel_idx,
        min_group: opts.group_min_bytes,
    };
    squarify_raster(&ctx, zoom_idx, content_bounds, 0, &mut draw_list);

    let mut hits = Vec::with_capacity(draw_list.len());
    let mut labels = Vec::new();
    let frame_bg = if opts.classic_theme {
        (214u8, 220, 228)
    } else {
        (24u8, 29, 36)
    };
    let frame_border = if opts.classic_theme {
        (132u8, 140, 150)
    } else {
        (60u8, 70, 78)
    };

    for dr in &draw_list {
        let x0 = (dr.x.round() as i32).clamp(0, w as i32) as u32;
        let y0 = (dr.y.round() as i32).clamp(0, h as i32) as u32;
        let x1 = ((dr.x + dr.w).round() as i32).clamp(x0 as i32, w as i32) as u32;
        let y1 = ((dr.y + dr.h).round() as i32).clamp(y0 as i32, h as i32) as u32;
        let rw = x1.saturating_sub(x0);
        let rh = y1.saturating_sub(y0);
        if rw == 0 || rh == 0 {
            continue;
        }
        if dr.is_frame {
            fill_flat(&mut rgba, w, x0, y0, x1, y1, frame_bg);
            stroke_rect(&mut rgba, w, x0, y0, x1, y1, if dr.selected { (255, 255, 255) } else { frame_border });
        } else if dr.is_free {
            fill_hatched(&mut rgba, w, x0, y0, x1, y1, dr.color, dr.dimmed);
            stroke_rect(&mut rgba, w, x0, y0, x1, y1, (90, 98, 108));
        } else if opts.gradient && rw >= 3 && rh >= 3 {
            fill_cushion(&mut rgba, w, x0, y0, x1, y1, dr.color, dr.dimmed);
            let bc = if dr.selected {
                (255, 255, 255)
            } else {
                (
                    (dr.color.0 as u16 / 3) as u8,
                    (dr.color.1 as u16 / 3) as u8,
                    (dr.color.2 as u16 / 3) as u8,
                )
            };
            stroke_rect(&mut rgba, w, x0, y0, x1, y1, bc);
            if dr.selected && rw >= 6 && rh >= 6 {
                let sel_accent = if opts.classic_theme { (15, 98, 184) } else { (45, 212, 180) };
                stroke_rect(&mut rgba, w, x0 + 1, y0 + 1, x1 - 1, y1 - 1, sel_accent);
            }
        } else {
            let c = if dr.dimmed {
                ((dr.color.0 as u16 / 3) as u8, (dr.color.1 as u16 / 3) as u8, (dr.color.2 as u16 / 3) as u8)
            } else {
                dr.color
            };
            fill_flat(&mut rgba, w, x0, y0, x1, y1, c);
            if rw >= 2 && rh >= 2 {
                let bc = if dr.selected { (255, 255, 255) } else { (16, 20, 24) };
                stroke_rect(&mut rgba, w, x0, y0, x1, y1, bc);
            }
        }

        hits.push(TreemapHit {
            node_idx: dr.node_idx,
            nx: x0 as f32 / fw,
            ny: y0 as f32 / fh,
            nw: rw as f32 / fw,
            nh: rh as f32 / fh,
            is_dir: dr.is_dir,
            is_frame: dr.is_frame,
            is_free: dr.is_free,
        });

        if opts.show_treemap_names && labels.len() < 90 {
            if dr.is_frame && rw >= 70 && rh >= 32 {
                labels.push(TreemapLabel {
                    text: format!(
                        "{} ({})",
                        dr.name,
                        format_size_unit(dr.size, opts.unit, opts.decimals)
                    ),
                    sub: String::new(),
                    nx: (x0 + 3) as f32 / fw,
                    ny: y0 as f32 / fh,
                    nw: (rw.saturating_sub(6)) as f32 / fw,
                    nh: 13.0 / fh,
                    is_frame: true,
                    light_text: !opts.classic_theme,
                });
            } else if !dr.is_frame && rw >= 58 && rh >= 22 {
                labels.push(TreemapLabel {
                    text: dr.name.clone(),
                    sub: if rh >= 34 {
                        format_size_unit(dr.size, opts.unit, opts.decimals)
                    } else {
                        String::new()
                    },
                    nx: (x0 + 3) as f32 / fw,
                    ny: (y0 + 2) as f32 / fh,
                    nw: (rw.saturating_sub(6)) as f32 / fw,
                    nh: (rh.saturating_sub(4)) as f32 / fh,
                    is_frame: false,
                    light_text: dr.dimmed || needs_light_text(dr.color),
                });
            }
        }
    }

    TreemapBuffer {
        width: w,
        height: h,
        rgba,
        hits,
        labels,
    }
}

struct TmCtx<'a> {
    res: &'a ScanResult,
    opts: &'a DiskViewOptions,
    hl_low: &'a str,
    hl_active: bool,
    sel_idx: Option<usize>,
    min_group: u64,
}

fn squarify_raster(
    ctx: &TmCtx<'_>,
    parent_idx: usize,
    bounds: (f32, f32, f32, f32),
    depth: u32,
    out: &mut Vec<DrawRect>,
) {
    if bounds.2 < 1.5 || bounds.3 < 1.5 || depth > 14 {
        return;
    }
    let mut non_empty: Vec<(usize, u64)> = ctx
        .res
        .node_children(parent_idx)
        .iter()
        .filter_map(|&c| {
            let ci = c as usize;
            if !ctx.res.is_valid(ci) {
                return None;
            }
            let m = ctx.res.node_metric(ci, ctx.opts.use_allocated);
            (m > 0).then_some((ci, m))
        })
        .collect();
    if non_empty.is_empty() {
        return;
    }
    non_empty.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    // Group tiny files according to File Group Min Size (or cap direct siblings cleanly)
    let mut items: Vec<(usize, f64)> = Vec::with_capacity(non_empty.len().min(96));
    let mut tail_sum = 0u64;
    let mut tail_count = 0usize;
    let mut first_tail_idx = None;
    let area_total = (bounds.2 * bounds.3) as f64;
    let total_val: f64 = non_empty.iter().map(|x| x.1 as f64).sum();
    if total_val <= 0.0 {
        return;
    }
    let max_direct = if depth == 0 { 96 } else { 64 };
    for (k, &(ci, val)) in non_empty.iter().enumerate() {
        let est_px_area = (val as f64 / total_val) * area_total;
        let is_tiny = ctx.min_group > 0 && val < ctx.min_group && !ctx.res.nodes[ci].is_dir();
        if (k >= max_direct || (is_tiny && k >= 1) || est_px_area < 3.0) && k >= 1 {
            tail_sum = tail_sum.saturating_add(val);
            tail_count += 1;
            if first_tail_idx.is_none() {
                first_tail_idx = Some(ci);
            }
        } else {
            items.push((ci, val as f64));
        }
    }
    if tail_sum > 0 {
        items.push((usize::MAX, tail_sum as f64));
    }
    let sum: f64 = items.iter().map(|it| it.1).sum();
    let scaled: Vec<(usize, f64)> = items.iter().map(|&(i, v)| (i, v / sum * area_total)).collect();
    let mut rects: Vec<(usize, f32, f32, f32, f32)> = Vec::with_capacity(scaled.len());
    squarify_step(&scaled, bounds, &mut rects);

    for (idx, x, y, w, h) in rects {
        if w < 1.0 || h < 1.0 {
            continue;
        }
        if idx == usize::MAX {
            let color = first_tail_idx
                .map(|c| dominant_leaf_color(ctx.res, c, ctx.opts.palette))
                .unwrap_or((90, 102, 114));
            out.push(DrawRect {
                x,
                y,
                w,
                h,
                node_idx: parent_idx as u32,
                color,
                is_dir: true,
                is_frame: false,
                is_free: false,
                dimmed: ctx.hl_active,
                selected: false,
                name: format!("{tail_count} item kecil"),
                size: tail_sum,
            });
            continue;
        }
        let n = ctx.res.nodes[idx];
        let metric = ctx.res.node_metric(idx, ctx.opts.use_allocated);
        let selected = ctx.sel_idx == Some(idx);
        if n.is_dir() && ctx.res.has_live_children(idx) && w >= 12.0 && h >= 10.0 {
            let show_frame = depth < 4 && w >= 68.0 && h >= 36.0;
            let inner = if show_frame {
                out.push(DrawRect {
                    x,
                    y,
                    w,
                    h,
                    node_idx: idx as u32,
                    color: (24, 29, 36),
                    is_dir: true,
                    is_frame: true,
                    is_free: false,
                    dimmed: false,
                    selected,
                    name: format!("{}\\", ctx.res.node_name(idx)),
                    size: metric,
                });
                (x + 2.0, y + 14.0, (w - 4.0).max(0.0), (h - 16.0).max(0.0))
            } else {
                (x, y, w, h)
            };
            let before = out.len();
            squarify_raster(ctx, idx, inner, depth + 1, out);
            if out.len() > before {
                continue;
            }
            if show_frame {
                out.pop();
            }
        }
        let name = ctx.res.node_name(idx);
        let ext_low = ext_of_name(name);
        let color = if n.is_dir() {
            dominant_leaf_color(ctx.res, idx, ctx.opts.palette)
        } else {
            ext_color_with_palette(&ext_low, ctx.opts.palette)
        };
        let dimmed = if ctx.hl_active {
            if n.is_dir() {
                true
            } else if ctx.hl_low == "(tanpa ekstensi)" {
                !ext_low.is_empty()
            } else {
                ext_low != ctx.hl_low
            }
        } else {
            false
        };
        out.push(DrawRect {
            x,
            y,
            w,
            h,
            node_idx: idx as u32,
            color,
            is_dir: n.is_dir(),
            is_frame: false,
            is_free: false,
            dimmed,
            selected,
            name: name.to_string(),
            size: metric,
        });
    }
}

fn worst_aspect(row: &[f64], side: f64) -> f64 {
    if row.is_empty() || side <= 0.0 {
        return f64::INFINITY;
    }
    let s: f64 = row.iter().sum();
    let max_a = row.iter().copied().fold(0.0f64, f64::max);
    let min_a = row.iter().copied().fold(f64::INFINITY, f64::min);
    if s <= 0.0 || min_a <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = s * s;
    let w2 = side * side;
    (w2 * max_a / s2).max(s2 / (w2 * min_a))
}

fn squarify_step(
    items: &[(usize, f64)],
    mut bounds: (f32, f32, f32, f32),
    out: &mut Vec<(usize, f32, f32, f32, f32)>,
) {
    let mut rem = items;
    let mut row_areas = Vec::with_capacity(32);
    while !rem.is_empty() && bounds.2 > 0.0 && bounds.3 > 0.0 {
        let horizontal = bounds.2 >= bounds.3;
        let side = if horizontal { bounds.3 } else { bounds.2 } as f64;
        let mut row_len = 1usize;
        row_areas.clear();
        row_areas.push(rem[0].1);
        let mut best_w = worst_aspect(&row_areas, side);
        while row_len < rem.len() {
            row_areas.push(rem[row_len].1);
            let next_w = worst_aspect(&row_areas, side);
            if next_w <= best_w {
                best_w = next_w;
                row_len += 1;
            } else {
                row_areas.pop();
                break;
            }
        }
        let row_sum: f64 = row_areas.iter().sum();
        let thickness = if side > 0.0 { (row_sum / side) as f32 } else { 0.0 };
        if horizontal {
            let mut cy = bounds.1;
            for (k, &(idx, area)) in rem[..row_len].iter().enumerate() {
                let h = if k + 1 == row_len {
                    (bounds.1 + bounds.3 - cy).max(0.0)
                } else if thickness > 0.0 {
                    (area as f32 / thickness).max(0.0)
                } else {
                    0.0
                };
                out.push((idx, bounds.0, cy, thickness.min(bounds.2), h));
                cy += h;
            }
            bounds.0 += thickness;
            bounds.2 = (bounds.2 - thickness).max(0.0);
        } else {
            let mut cx = bounds.0;
            for (k, &(idx, area)) in rem[..row_len].iter().enumerate() {
                let w = if k + 1 == row_len {
                    (bounds.0 + bounds.2 - cx).max(0.0)
                } else if thickness > 0.0 {
                    (area as f32 / thickness).max(0.0)
                } else {
                    0.0
                };
                out.push((idx, cx, bounds.1, w, thickness.min(bounds.3)));
                cx += w;
            }
            bounds.1 += thickness;
            bounds.3 = (bounds.3 - thickness).max(0.0);
        }
        rem = &rem[row_len..];
    }
}

#[inline]
fn fill_flat(buf: &mut [u8], stride_px: u32, x0: u32, y0: u32, x1: u32, y1: u32, c: (u8, u8, u8)) {
    let px = [c.0, c.1, c.2, 255];
    for y in y0..y1 {
        let row = (y as usize) * (stride_px as usize) * 4;
        for x in x0..x1 {
            let o = row + (x as usize) * 4;
            buf[o..o + 4].copy_from_slice(&px);
        }
    }
}

#[inline]
fn fill_hatched(buf: &mut [u8], stride_px: u32, x0: u32, y0: u32, x1: u32, y1: u32, c: (u8, u8, u8), dim: bool) {
    let m = if dim { 0.45f32 } else { 1.0 };
    let base = [(c.0 as f32 * m) as u8, (c.1 as f32 * m) as u8, (c.2 as f32 * m) as u8, 255];
    let hi = [
        ((c.0 as u16 + 22).min(255) as f32 * m) as u8,
        ((c.1 as u16 + 22).min(255) as f32 * m) as u8,
        ((c.2 as u16 + 22).min(255) as f32 * m) as u8,
        255,
    ];
    for y in y0..y1 {
        let row = (y as usize) * (stride_px as usize) * 4;
        for x in x0..x1 {
            let o = row + (x as usize) * 4;
            buf[o..o + 4].copy_from_slice(if (x + y) % 8 < 2 { &hi } else { &base });
        }
    }
}

/// Fast Van Wijk-inspired parabolic cushion shading (exact WizTree visual depth!).
#[inline]
fn fill_cushion(buf: &mut [u8], stride_px: u32, x0: u32, y0: u32, x1: u32, y1: u32, c: (u8, u8, u8), dim: bool) {
    let rw = (x1 - x0) as f32;
    let rh = (y1 - y0) as f32;
    let inv_w = 2.0 / rw.max(1.0);
    let inv_h = 2.0 / rh.max(1.0);
    let scale = if dim { 0.28f32 } else { 1.0 };
    let (cr, cg, cb) = (c.0 as f32 * scale, c.1 as f32 * scale, c.2 as f32 * scale);
    for y in y0..y1 {
        let ny = (y - y0) as f32 * inv_h - 1.0; // -1..1
        let ny2 = ny * ny;
        let row = (y as usize) * (stride_px as usize) * 4;
        for x in x0..x1 {
            let nx = (x - x0) as f32 * inv_w - 1.0; // -1..1
            let sx = -0.78 * nx;
            let sy = -0.78 * ny;
            // Normalized dot product with top-left light (-0.42, -0.42, 0.80)
            let denom = (sx * sx + sy * sy + 1.0).sqrt();
            let diff = ((-0.42 * sx - 0.42 * sy + 0.80) / denom).clamp(0.25, 1.05);
            let bevel = (1.0 - 0.16 * (nx * nx + ny2)).clamp(0.68, 1.05);
            let lit = diff * bevel;
            let o = row + (x as usize) * 4;
            buf[o] = (cr * lit * 1.18).clamp(0.0, 255.0) as u8;
            buf[o + 1] = (cg * lit * 1.18).clamp(0.0, 255.0) as u8;
            buf[o + 2] = (cb * lit * 1.18).clamp(0.0, 255.0) as u8;
            buf[o + 3] = 255;
        }
    }
}

#[inline]
fn stroke_rect(buf: &mut [u8], stride_px: u32, x0: u32, y0: u32, x1: u32, y1: u32, c: (u8, u8, u8)) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let px = [c.0, c.1, c.2, 255];
    let top = (y0 as usize) * (stride_px as usize) * 4;
    let bot = ((y1 - 1) as usize) * (stride_px as usize) * 4;
    for x in x0..x1 {
        let ox = (x as usize) * 4;
        buf[top + ox..top + ox + 4].copy_from_slice(&px);
        buf[bot + ox..bot + ox + 4].copy_from_slice(&px);
    }
    let lx = (x0 as usize) * 4;
    let rx = ((x1 - 1) as usize) * 4;
    for y in y0..y1 {
        let row = (y as usize) * (stride_px as usize) * 4;
        buf[row + lx..row + lx + 4].copy_from_slice(&px);
        buf[row + rx..row + rx + 4].copy_from_slice(&px);
    }
}

// ─── CSV Export (Basic; Tahap 2 expands with full frmExportOptions modal!) ───

#[allow(dead_code)]
pub fn export_csv(res: &ScanResult, dest: &Path) -> crate::store::Result<()> {
    let mut w = BufWriter::new(File::create(dest)?);
    writeln!(w, "File Name,Size,Allocated,Modified,Attributes,Files,Folders")?;
    let esc = |s: &str| {
        if s.contains(',') || s.contains('"') || s.contains('\n') {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    for idx in 0..res.nodes.len() {
        if !res.is_valid(idx) {
            continue;
        }
        let n = res.nodes[idx];
        let path = res.node_path(idx);
        writeln!(
            w,
            "{},{},{},{},{},{},{}",
            esc(&path),
            n.size,
            res.node_alloc(idx),
            esc(&format_unix_date(n.modified_unix as i64)),
            esc(&format_attrs(res.node_attrs(idx))),
            n.files,
            n.folders,
        )?;
    }
    w.flush()?;
    Ok(())
}

// ─── Background Parallel Scanner Controller ───

pub struct DiskScanner {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<ScanProgress>>,
    result: Arc<Mutex<Option<ScanResult>>>,
    files: Arc<AtomicU64>,
    folders: Arc<AtomicU64>,
    bytes: Arc<AtomicU64>,
    started: Option<Instant>,
}
impl DiskScanner {
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(ScanProgress::default())),
            result: Arc::new(Mutex::new(None)),
            files: Arc::new(AtomicU64::new(0)),
            folders: Arc::new(AtomicU64::new(0)),
            bytes: Arc::new(AtomicU64::new(0)),
            started: None,
        }
    }
    pub fn start(&mut self, root_path: String) {
        self.cancel();
        let cancel = Arc::new(AtomicBool::new(false));
        let files = Arc::new(AtomicU64::new(0));
        let folders = Arc::new(AtomicU64::new(0));
        let bytes = Arc::new(AtomicU64::new(0));
        let progress = Arc::new(Mutex::new(ScanProgress {
            scanning: true,
            root_path: root_path.clone(),
            ..Default::default()
        }));
        let result = Arc::new(Mutex::new(None));
        self.cancel = Arc::clone(&cancel);
        self.progress = Arc::clone(&progress);
        self.result = Arc::clone(&result);
        self.files = Arc::clone(&files);
        self.folders = Arc::clone(&folders);
        self.bytes = Arc::clone(&bytes);
        self.started = Some(Instant::now());

        let r_bg = root_path.clone();
        let prog_bg = Arc::clone(&progress);
        let res_bg = Arc::clone(&result);
        thread::spawn(move || {
            let t0 = Instant::now();
            let arena = scan_root_parallel(&r_bg, &cancel, &files, &folders, &bytes);
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            if cancel.load(Ordering::Acquire) {
                drop(arena);
                if let Ok(mut g) = prog_bg.lock() {
                    g.scanning = false;
                }
                return;
            }
            let done = finalize_scan(r_bg, arena, elapsed_ms, false);
            if let Ok(mut g) = prog_bg.lock() {
                g.scanning = false;
                g.files = done.total_files;
                g.folders = done.total_folders;
                g.bytes = done.root_size;
                g.elapsed_ms = elapsed_ms;
            }
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(done);
            }
        });
    }
    pub fn start_multi(&mut self, roots: Vec<String>) {
        if roots.len() == 1 {
            self.start(roots[0].clone());
            return;
        }
        self.cancel();
        let cancel = Arc::new(AtomicBool::new(false));
        let files = Arc::new(AtomicU64::new(0));
        let folders = Arc::new(AtomicU64::new(0));
        let bytes = Arc::new(AtomicU64::new(0));
        let label = format!("Multi ({} folder)", roots.len());
        let progress = Arc::new(Mutex::new(ScanProgress {
            scanning: true,
            root_path: label.clone(),
            ..Default::default()
        }));
        let result = Arc::new(Mutex::new(None));
        self.cancel = Arc::clone(&cancel);
        self.progress = Arc::clone(&progress);
        self.result = Arc::clone(&result);
        self.files = Arc::clone(&files);
        self.folders = Arc::clone(&folders);
        self.bytes = Arc::clone(&bytes);
        self.started = Some(Instant::now());

        let prog_bg = Arc::clone(&progress);
        let res_bg = Arc::clone(&result);
        thread::spawn(move || {
            let t0 = Instant::now();
            let mut merged = ScanArena::new(&label);
            for r in &roots {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                let sub = scan_root_parallel(r, &cancel, &files, &folders, &bytes);
                let sub_root = merged.push_node(Some(0), r, 0, 0, true);
                let mut map = vec![0usize; sub.nodes.len()];
                map[0] = sub_root;
                for i in 1..sub.nodes.len() {
                    let n = sub.nodes[i];
                    let p = if n.parent == NONE_IDX { sub_root } else { map[n.parent as usize] };
                    let s = n.name_off as usize;
                    let e = s.saturating_add(n.name_len as usize);
                    let name = sub.names.get(s..e).unwrap_or("");
                    let ni = merged.push_node_full(
                        Some(p),
                        name,
                        n.size,
                        sub.allocated[i],
                        n.modified_unix as i64,
                        sub.created[i] as i64,
                        sub.accessed[i] as i64,
                        sub.attrs[i],
                        n.is_dir(),
                        0,
                    );
                    map[i] = ni;
                }
            }
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            if cancel.load(Ordering::Acquire) {
                if let Ok(mut g) = prog_bg.lock() {
                    g.scanning = false;
                }
                return;
            }
            let done = finalize_scan(label, merged, elapsed_ms, false);
            if let Ok(mut g) = prog_bg.lock() {
                g.scanning = false;
                g.files = done.total_files;
                g.folders = done.total_folders;
                g.bytes = done.root_size;
                g.elapsed_ms = elapsed_ms;
            }
            if let Ok(mut g) = res_bg.lock() {
                *g = Some(done);
            }
        });
    }
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn progress(&self) -> ScanProgress {
        let mut p = self.progress.lock().map(|g| g.clone()).unwrap_or_default();
        if p.scanning {
            p.files = self.files.load(Ordering::Relaxed);
            p.folders = self.folders.load(Ordering::Relaxed);
            p.bytes = self.bytes.load(Ordering::Relaxed);
            p.elapsed_ms = self.started.map_or(0, |t| t.elapsed().as_millis() as u64);
        }
        p
    }
    pub fn take_result(&mut self) -> Option<ScanResult> {
        self.result.lock().ok().and_then(|mut g| g.take())
    }
}

#[cfg(feature = "ui-test")]
pub fn process_ram_mb() -> f32 {
    42.0
}
#[cfg(feature = "ui-test")]
pub fn trim_working_set() -> (f32, f32) {
    (42.0, 18.0)
}
#[cfg(feature = "ui-test")]
pub fn drive_space_for_root(_root: &str) -> (u64, u64) {
    (512 * 1024 * 1024 * 1024, 184 * 1024 * 1024 * 1024)
}
#[cfg(feature = "ui-test")]
pub fn list_drives() -> Vec<DriveInfo> {
    vec![DriveInfo {
        path: "C:\\".into(),
        label: "Windows".into(),
        fs_name: "NTFS".into(),
        total_bytes: 512 * 1024 * 1024 * 1024,
        free_bytes: 184 * 1024 * 1024 * 1024,
        cluster_size: 4096,
    }]
}
#[cfg(feature = "ui-test")]
pub fn move_to_recycle_bin(_path: &str) -> crate::store::Result<()> {
    Ok(())
}
#[cfg(feature = "ui-test")]
pub fn reveal_in_explorer(_path: &str) {}
#[cfg(feature = "ui-test")]
pub fn open_local_path(_path: &str) {}
#[cfg(feature = "ui-test")]
pub fn open_terminal_at(_path: &str) {}
#[cfg(feature = "ui-test")]
fn scan_root_parallel(
    root: &str,
    _cancel: &AtomicBool,
    _files: &AtomicU64,
    _folders: &AtomicU64,
    _bytes: &AtomicU64,
) -> ScanArena {
    ScanArena::new(root)
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::*;
    use std::{collections::VecDeque, ffi::c_void, mem::size_of, ptr::null_mut};

    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
    const FILE_ATTR_RO: u32 = 0x1;
    const FILE_ATTR_HIDDEN: u32 = 0x2;
    const FILE_ATTR_SYSTEM: u32 = 0x4;
    const FILE_ATTR_DIRECTORY: u32 = 0x10;
    const FILE_ATTR_ARCHIVE: u32 = 0x20;
    const FILE_ATTR_SPARSE: u32 = 0x200;
    const FILE_ATTR_REPARSE_POINT: u32 = 0x400;
    const FILE_ATTR_COMPRESSED: u32 = 0x800;
    const FILE_ATTR_ENCRYPTED: u32 = 0x4000;
    const FIND_EX_INFO_BASIC: u32 = 1;
    const FIND_EX_SEARCH_NAME_MATCH: u32 = 0;
    const FIND_FIRST_EX_LARGE_FETCH: u32 = 2;
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;
    const FO_DELETE: u32 = 3;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    impl FileTime {
        fn to_unix(self) -> i64 {
            let ticks = ((self.high as u64) << 32) | self.low as u64;
            if ticks < 116_444_736_000_000_000 {
                0
            } else {
                ((ticks - 116_444_736_000_000_000) / 10_000_000) as i64
            }
        }
    }

    #[repr(C)]
    struct Win32FindDataW {
        attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        file_size_high: u32,
        file_size_low: u32,
        reserved0: u32,
        reserved1: u32,
        file_name: [u16; 260],
        alternate_file_name: [u16; 14],
    }

    #[repr(C)]
    struct ShFileOpStructW {
        hwnd: *mut c_void,
        w_func: u32,
        p_from: *const u16,
        p_to: *const u16,
        f_flags: u16,
        f_any_operations_aborted: i32,
        h_name_mappings: *mut c_void,
        lpsz_progress_title: *const u16,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn SetProcessWorkingSetSize(process: *mut c_void, min_size: usize, max_size: usize) -> i32;
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            avail: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
        fn GetDiskFreeSpaceW(
            root: *const u16,
            sectors_per_cluster: *mut u32,
            bytes_per_sector: *mut u32,
            free_clusters: *mut u32,
            total_clusters: *mut u32,
        ) -> i32;
        fn GetVolumeInformationW(
            root: *const u16,
            vol_name: *mut u16,
            vol_name_len: u32,
            serial: *mut u32,
            max_comp: *mut u32,
            flags: *mut u32,
            fs_name: *mut u16,
            fs_name_len: u32,
        ) -> i32;
        fn GetCompressedFileSizeW(file_name: *const u16, high: *mut u32) -> u32;
        fn FindFirstFileExW(
            file_name: *const u16,
            info_level: u32,
            data: *mut Win32FindDataW,
            search_op: u32,
            filter: *mut c_void,
            flags: u32,
        ) -> *mut c_void;
        fn FindNextFileW(handle: *mut c_void, data: *mut Win32FindDataW) -> i32;
        fn FindClose(handle: *mut c_void) -> i32;
    }

    #[link(name = "psapi")]
    unsafe extern "system" {
        fn GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHFileOperationW(op: *mut ShFileOpStructW) -> i32;
        fn ShellExecuteW(
            hwnd: *mut c_void,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn to_extended_pattern(dir_path: &str, buf: &mut Vec<u16>) {
        buf.clear();
        if !dir_path.starts_with("\\\\?\\") {
            if let Some(unc) = dir_path.strip_prefix("\\\\") {
                buf.extend("\\\\?\\UNC\\".encode_utf16());
                buf.extend(unc.encode_utf16());
            } else {
                buf.extend("\\\\?\\".encode_utf16());
                buf.extend(dir_path.encode_utf16());
            }
        } else {
            buf.extend(dir_path.encode_utf16());
        }
        if !dir_path.ends_with('\\') {
            buf.push(b'\\' as u16);
        }
        buf.push(b'*' as u16);
        buf.push(0);
    }

    pub fn process_ram_mb() -> f32 {
        unsafe {
            let mut pmc = ProcessMemoryCounters {
                cb: size_of::<ProcessMemoryCounters>() as u32,
                ..Default::default()
            };
            if GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) != 0 {
                pmc.working_set_size as f32 / (1024.0 * 1024.0)
            } else {
                0.0
            }
        }
    }

    pub fn trim_working_set() -> (f32, f32) {
        let before = process_ram_mb();
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
        let after = process_ram_mb();
        (before, after)
    }

    fn cluster_size_for(root: &str) -> u64 {
        let r = if root.len() >= 3 && root.as_bytes()[1] == b':' {
            format!("{}\\", &root[..2])
        } else {
            root.to_string()
        };
        let wr = wide_z(&r);
        let (mut spc, mut bps, mut fc, mut tc) = (0u32, 0u32, 0u32, 0u32);
        if unsafe { GetDiskFreeSpaceW(wr.as_ptr(), &mut spc, &mut bps, &mut fc, &mut tc) } != 0 {
            let c = (spc as u64).saturating_mul(bps as u64);
            if c >= 512 {
                return c;
            }
        }
        4096
    }

    pub fn drive_space_for_root(root: &str) -> (u64, u64) {
        let r = if root.len() >= 2 && root.as_bytes()[1] == b':' {
            format!("{}\\", &root[..2])
        } else {
            root.to_string()
        };
        let wr = wide_z(&r);
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(wr.as_ptr(), &mut avail, &mut total, &mut free) } != 0 {
            (total, free)
        } else {
            (0, 0)
        }
    }

    pub fn list_drives() -> Vec<DriveInfo> {
        let mask = unsafe { GetLogicalDrives() };
        let mut out = Vec::new();
        for bit in 0..26u8 {
            if mask & (1u32 << bit) == 0 {
                continue;
            }
            let letter = (b'A' + bit) as char;
            let root = format!("{letter}:\\");
            let wroot = wide_z(&root);
            let dtype = unsafe { GetDriveTypeW(wroot.as_ptr()) };
            if dtype != DRIVE_FIXED && dtype != DRIVE_REMOVABLE && dtype != DRIVE_REMOTE {
                continue;
            }
            let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
            if unsafe { GetDiskFreeSpaceExW(wroot.as_ptr(), &mut avail, &mut total, &mut free) } == 0
                || total == 0
            {
                continue;
            }
            let mut label_buf = [0u16; 128];
            let mut fs_buf = [0u16; 64];
            let mut label = String::new();
            let mut fs_name = String::new();
            if unsafe {
                GetVolumeInformationW(
                    wroot.as_ptr(),
                    label_buf.as_mut_ptr(),
                    label_buf.len() as u32,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    fs_buf.as_mut_ptr(),
                    fs_buf.len() as u32,
                )
            } != 0
            {
                let llen = label_buf.iter().position(|&c| c == 0).unwrap_or(label_buf.len());
                label = String::from_utf16_lossy(&label_buf[..llen]);
                let flen = fs_buf.iter().position(|&c| c == 0).unwrap_or(fs_buf.len());
                fs_name = String::from_utf16_lossy(&fs_buf[..flen]);
            }
            out.push(DriveInfo {
                cluster_size: cluster_size_for(&root),
                path: root,
                label,
                fs_name,
                total_bytes: total,
                free_bytes: free,
            });
        }
        out
    }

    pub fn move_to_recycle_bin(path: &str) -> crate::store::Result<()> {
        let clean = path.trim_end_matches('\\');
        if clean.len() <= 2 {
            return Err("Tidak dapat menghapus drive root.".into());
        }
        let mut from: Vec<u16> = clean.encode_utf16().collect();
        from.push(0);
        from.push(0);
        let mut op = ShFileOpStructW {
            hwnd: null_mut(),
            w_func: FO_DELETE,
            p_from: from.as_ptr(),
            p_to: std::ptr::null(),
            f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
            f_any_operations_aborted: 0,
            h_name_mappings: null_mut(),
            lpsz_progress_title: std::ptr::null(),
        };
        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc != 0 || op.f_any_operations_aborted != 0 {
            return Err(format!("Gagal memindahkan ke Recycle Bin (kode {rc}).").into());
        }
        Ok(())
    }

    pub fn reveal_in_explorer(path: &str) {
        let _ = std::process::Command::new("explorer.exe")
            .arg(format!("/select,{}", path.trim_end_matches('\\')))
            .spawn();
    }

    pub fn open_local_path(path: &str) {
        let op = wide_z("open");
        let target = wide_z(path);
        unsafe {
            ShellExecuteW(
                null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
    }

    pub fn open_terminal_at(path: &str) {
        let p = Path::new(path);
        let dir = if p.is_dir() {
            path.to_string()
        } else {
            dir_of_path(path)
        };
        let clean_dir = if dir.len() == 2 && dir.ends_with(':') {
            format!("{dir}\\")
        } else {
            dir
        };
        let _ = std::process::Command::new("cmd.exe")
            .current_dir(&clean_dir)
            .arg("/K")
            .spawn();
    }

    #[inline]
    fn pack_attrs(raw: u32) -> u8 {
        let mut a = 0u8;
        if raw & FILE_ATTR_RO != 0 { a |= ATTR_RO; }
        if raw & FILE_ATTR_HIDDEN != 0 { a |= ATTR_HIDDEN; }
        if raw & FILE_ATTR_SYSTEM != 0 { a |= ATTR_SYS; }
        if raw & FILE_ATTR_ARCHIVE != 0 { a |= ATTR_ARCHIVE; }
        if raw & FILE_ATTR_COMPRESSED != 0 { a |= ATTR_COMP; }
        if raw & FILE_ATTR_ENCRYPTED != 0 { a |= ATTR_ENC; }
        if raw & FILE_ATTR_SPARSE != 0 { a |= ATTR_SPARSE; }
        if raw & FILE_ATTR_REPARSE_POINT != 0 { a |= ATTR_REPARSE; }
        a
    }

    struct TempEntry {
        name_off: usize,
        name_len: usize,
        size: u64,
        alloc: u64,
        modified: i64,
        created: i64,
        accessed: i64,
        attrs: u8,
        is_dir: bool,
    }

    fn read_dir_win32(
        dir_path: &str,
        cluster_size: u64,
        name_buf: &mut String,
        entries: &mut Vec<TempEntry>,
        wide_pat: &mut Vec<u16>,
        file_wbuf: &mut Vec<u16>,
    ) {
        name_buf.clear();
        entries.clear();
        to_extended_pattern(dir_path, wide_pat);
        let base_wlen = wide_pat.len().saturating_sub(2); // strip "*\0"

        let mut data = std::mem::MaybeUninit::<Win32FindDataW>::zeroed();
        let handle = unsafe {
            FindFirstFileExW(
                wide_pat.as_ptr(),
                FIND_EX_INFO_BASIC,
                data.as_mut_ptr(),
                FIND_EX_SEARCH_NAME_MATCH,
                null_mut(),
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return;
        }
        loop {
            let d = unsafe { data.assume_init_ref() };
            let len = d
                .file_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(d.file_name.len());
            if len > 0 {
                let is_dot = len == 1 && d.file_name[0] == b'.' as u16;
                let is_dotdot = len == 2
                    && d.file_name[0] == b'.' as u16
                    && d.file_name[1] == b'.' as u16;
                if !is_dot && !is_dotdot && d.attributes & FILE_ATTR_REPARSE_POINT == 0 {
                    let off = name_buf.len();
                    for ch in std::char::decode_utf16(d.file_name[..len].iter().copied()) {
                        name_buf.push(ch.unwrap_or('\u{FFFD}'));
                    }
                    let nlen = name_buf.len() - off;
                    let is_dir = d.attributes & FILE_ATTR_DIRECTORY != 0;
                    let size = if is_dir {
                        0
                    } else {
                        ((d.file_size_high as u64) << 32) | d.file_size_low as u64
                    };
                    let alloc = if is_dir {
                        0
                    } else if d.attributes & (FILE_ATTR_COMPRESSED | FILE_ATTR_SPARSE) != 0 {
                        file_wbuf.clear();
                        file_wbuf.extend_from_slice(&wide_pat[..base_wlen]);
                        file_wbuf.extend_from_slice(&d.file_name[..len]);
                        file_wbuf.push(0);
                        let mut hi = 0u32;
                        let lo = unsafe { GetCompressedFileSizeW(file_wbuf.as_ptr(), &mut hi) };
                        if lo == u32::MAX {
                            round_up_cluster(size, cluster_size)
                        } else {
                            ((hi as u64) << 32) | lo as u64
                        }
                    } else {
                        round_up_cluster(size, cluster_size)
                    };
                    entries.push(TempEntry {
                        name_off: off,
                        name_len: nlen,
                        size,
                        alloc,
                        modified: d.last_write_time.to_unix(),
                        created: d.creation_time.to_unix(),
                        accessed: d.last_access_time.to_unix(),
                        attrs: pack_attrs(d.attributes),
                        is_dir,
                    });
                }
            }
            if unsafe { FindNextFileW(handle, data.as_mut_ptr()) } == 0 {
                break;
            }
        }
        unsafe { FindClose(handle) };
    }

    pub fn scan_root_parallel(
        root: &str,
        cancel: &AtomicBool,
        files_ctr: &AtomicU64,
        folders_ctr: &AtomicU64,
        bytes_ctr: &AtomicU64,
    ) -> ScanArena {
        let root_norm = if root.len() == 2 && root.ends_with(':') {
            format!("{root}\\")
        } else {
            root.to_string()
        };
        let cluster_size = cluster_size_for(&root_norm);
        let arena = Arc::new(Mutex::new(ScanArena::with_cluster(&root_norm, cluster_size)));
        let work = Arc::new((
            Mutex::new((VecDeque::from([(0usize, root_norm)]), 0usize)),
            Condvar::new(),
        ));
        let workers = thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(4);

        thread::scope(|s| {
            for _ in 0..workers {
                let arena = Arc::clone(&arena);
                let work = Arc::clone(&work);
                s.spawn(move || {
                    let mut name_buf = String::with_capacity(4096);
                    let mut entries = Vec::with_capacity(128);
                    let mut wide_pat = Vec::with_capacity(512);
                    let mut file_wbuf = Vec::with_capacity(512);
                    let mut new_dirs = Vec::new();
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            let (_, cvar) = &*work;
                            cvar.notify_all();
                            break;
                        }
                        let (parent_idx, path) = {
                            let (lock, cvar) = &*work;
                            let mut st = match lock.lock() {
                                Ok(g) => g,
                                Err(_) => break,
                            };
                            loop {
                                if cancel.load(Ordering::Relaxed) {
                                    cvar.notify_all();
                                    return;
                                }
                                if let Some(job) = st.0.pop_front() {
                                    st.1 += 1;
                                    break job;
                                }
                                if st.1 == 0 {
                                    cvar.notify_all();
                                    return;
                                }
                                st = match cvar.wait_timeout(st, std::time::Duration::from_millis(50)) {
                                    Ok((g, _)) => g,
                                    Err(_) => return,
                                };
                            }
                        };
                        read_dir_win32(
                            &path,
                            cluster_size,
                            &mut name_buf,
                            &mut entries,
                            &mut wide_pat,
                            &mut file_wbuf,
                        );
                        let mut local_files = 0u64;
                        let mut local_dirs = 0u64;
                        let mut local_bytes = 0u64;
                        new_dirs.clear();
                        if !entries.is_empty()
                            && let Ok(mut a) = arena.lock()
                        {
                            for e in &entries {
                                let name = &name_buf[e.name_off..e.name_off + e.name_len];
                                let child_idx = a.push_node_full(
                                    Some(parent_idx),
                                    name,
                                    e.size,
                                    e.alloc,
                                    e.modified,
                                    e.created,
                                    e.accessed,
                                    e.attrs,
                                    e.is_dir,
                                    0,
                                );
                                if e.is_dir {
                                    local_dirs += 1;
                                    let mut full = String::with_capacity(path.len() + 1 + name.len());
                                    full.push_str(&path);
                                    if !full.ends_with('\\') {
                                        full.push('\\');
                                    }
                                    full.push_str(name);
                                    new_dirs.push((child_idx, full));
                                } else {
                                    local_files += 1;
                                    local_bytes = local_bytes.saturating_add(e.size);
                                }
                            }
                        }
                        if local_files > 0 {
                            files_ctr.fetch_add(local_files, Ordering::Relaxed);
                        }
                        if local_dirs > 0 {
                            folders_ctr.fetch_add(local_dirs, Ordering::Relaxed);
                        }
                        if local_bytes > 0 {
                            bytes_ctr.fetch_add(local_bytes, Ordering::Relaxed);
                        }
                        {
                            let (lock, cvar) = &*work;
                            if let Ok(mut st) = lock.lock() {
                                st.1 = st.1.saturating_sub(1);
                                if !new_dirs.is_empty() {
                                    st.0.extend(new_dirs.drain(..));
                                    cvar.notify_all();
                                } else if st.1 == 0 && st.0.is_empty() {
                                    cvar.notify_all();
                                }
                            }
                        }
                    }
                });
            }
        });

        Arc::try_unwrap(arena)
            .ok()
            .and_then(|m| m.into_inner().ok())
            .unwrap_or_else(|| ScanArena::new(root))
    }
}

#[cfg(not(feature = "ui-test"))]
pub use win::{
    drive_space_for_root, list_drives, move_to_recycle_bin, open_local_path, open_terminal_at,
    process_ram_mb, reveal_in_explorer, scan_root_parallel, trim_working_set,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scan() -> ScanResult {
        let mut arena = ScanArena::with_cluster("C:\\", 4096);
        let videos = arena.push_node(Some(0), "Videos", 0, 0, true);
        let _zip = arena.push_node(Some(0), "backup.zip", 300, 1000, false);
        let _movie = arena.push_node(Some(videos), "movie.mp4", 600, 2000, false);
        let _clip = arena.push_node(Some(videos), "clip.mp4", 100, 1500, false);
        finalize_scan("C:\\".into(), arena, 12, false)
    }

    #[test]
    fn disk_node_stays_compact_40_bytes() {
        assert_eq!(std::mem::size_of::<DiskNode>(), 40);
    }

    #[test]
    fn formats_units_attrs_and_wiztree_palette() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_size_unit(2048, SizeUnit::Bytes, 0), "2.048 B");
        assert_eq!(format_size_unit(5 * 1024 * 1024, SizeUnit::Mb, 2), "5.00 MB");
        assert_eq!(format_attrs(ATTR_RO | ATTR_HIDDEN | ATTR_SYS), "RHS");
        assert_eq!(WIZTREE_COLORS[0], (155, 80, 12));
        assert_eq!(WIZTREE_COLORS[10], (15, 158, 126));
        assert_eq!(round_up_cluster(1, 4096), 4096);
        assert_eq!(round_up_cluster(0, 4096), 0);
    }

    #[test]
    fn filter_glob_and_size_rules() {
        assert!(glob_match(b"*.mp4", b"movie.mp4"));
        assert!(!glob_match(b"*.mkv", b"movie.mp4"));
        let f = DiskFilter::compile("*.mp4|>500b", "clip*", false);
        assert!(f.matches_node("movie.mp4", None, 600));
        assert!(!f.matches_node("clip.mp4", None, 600));
        assert!(f.matches_node("other.bin", None, 900));
        assert!(!f.matches_node("tiny.bin", None, 10));
    }

    #[test]
    fn tree_file_index_sorting_and_removal() {
        let mut res = sample_scan();
        assert_eq!(res.root_size, 1000);
        assert_eq!(res.root_allocated, 3 * 4096);
        assert_eq!(res.total_files, 3);
        let exp = HashSet::from([1usize]);
        let opts = DiskViewOptions::default();
        let rows = build_tree_index(&res, 0, &exp, 3, true, &DiskFilter::default(), &opts);
        assert_eq!(rows.len(), 4);
        let files = build_file_index(&res, ".mp4", false, false, &DiskFilter::default(), 2, true, 0, &opts);
        assert_eq!(files.len(), 2);
        assert_eq!(res.node_name(files[0] as usize), "movie.mp4");
        assert!(remove_path_from_scan(&mut res, "C:\\Videos\\movie.mp4"));
        assert_eq!(res.root_size, 400);
        assert_eq!(res.root_allocated, 2 * 4096);
    }

    #[test]
    fn raster_treemap_renders_and_hit_tests() {
        let res = sample_scan();
        let mut opts = DiskViewOptions::default();
        opts.show_free_space = true;
        let buf = render_treemap_rgba(&res, 0, 480, 240, &opts, "", "");
        assert_eq!(buf.rgba.len(), 480 * 240 * 4);
        assert!(!buf.hits.is_empty());
        assert!(buf.hit_test(0.2, 0.5).is_some());
        assert!(buf.hit_test(0.95, 0.5).is_some());
    }
}
