// WizTree-inspired fast parallel Win32 disk space analyzer for Sorela.
// Uses FindFirstFileExW (FindExInfoBasic + LARGE_FETCH) so no UAC/Admin prompt is needed.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Instant,
};

#[derive(Clone, Debug, Default)]
pub struct DriveInfo {
    pub path: String,
    pub label: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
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
            self.path.clone()
        } else {
            format!("{} ({})", self.path.trim_end_matches('\\'), self.label)
        };
        format!(
            "{name} — {} bebas / {}",
            format_bytes(self.free_bytes),
            format_bytes(self.total_bytes)
        )
    }
}

#[derive(Clone, Debug)]
pub struct DiskNode {
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    pub name: String,
    pub path: String,
    pub ext: String,
    pub size: u64,
    pub files: u64,
    pub folders: u64,
    pub modified_unix: i64,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct TreeRow {
    pub node_idx: usize,
    pub depth: i32,
    pub name: String,
    pub path: String,
    pub size_label: String,
    pub pct_parent: f32,
    pub pct_label: String,
    pub files: u64,
    pub folders: u64,
    pub modified_label: String,
    pub is_dir: bool,
    pub expanded: bool,
    pub has_children: bool,
    pub color_rgb: (u8, u8, u8),
}

#[derive(Clone, Debug)]
pub struct TreemapRect {
    pub node_idx: usize,
    pub nx: f32,
    pub ny: f32,
    pub nw: f32,
    pub nh: f32,
    pub name: String,
    pub path: String,
    pub size_label: String,
    pub pct_label: String,
    pub is_dir: bool,
    pub is_frame: bool,
    pub light_text: bool,
    pub show_label: bool,
    pub color_rgb: (u8, u8, u8),
}

#[derive(Clone, Debug)]
pub struct ExtStat {
    pub ext: String,
    pub category: &'static str,
    pub size: u64,
    pub size_label: String,
    pub count: u64,
    pub pct: f32,
    pub pct_label: String,
    pub color_rgb: (u8, u8, u8),
}

#[derive(Clone, Debug)]
pub struct FileRow {
    pub node_idx: usize,
    pub name: String,
    pub dir_path: String,
    pub path: String,
    pub ext: String,
    pub size_label: String,
    pub pct: f32,
    pub pct_label: String,
    pub modified_label: String,
    pub color_rgb: (u8, u8, u8),
}

#[derive(Clone, Debug)]
pub struct ScanResult {
    pub root_path: String,
    pub nodes: Vec<DiskNode>,
    pub exts: Vec<ExtStat>,
    pub top_files: Vec<usize>,
    pub elapsed_ms: u64,
    pub cancelled: bool,
    pub total_files: u64,
    pub total_folders: u64,
    pub root_size: u64,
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

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        if b >= 100.0 * GB {
            format!("{:.1} GB", b / GB)
        } else {
            format!("{:.2} GB", b / GB)
        }
    } else if b >= MB {
        if b >= 100.0 * MB {
            format!("{:.0} MB", b / MB)
        } else {
            format!("{:.1} MB", b / MB)
        }
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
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

pub fn format_unix_date(ts: i64) -> String {
    if ts <= 0 {
        return "-".into();
    }
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%d/%m/%Y %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "-".into())
}

pub fn ext_of_name(name: &str) -> String {
    match name.rfind('.') {
        Some(idx) if idx > 0 && idx + 1 < name.len() => name[idx..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn ext_category_and_color(ext: &str) -> (&'static str, (u8, u8, u8)) {
    match ext {
        ".mp4" | ".mkv" | ".avi" | ".mov" | ".webm" | ".flv" | ".wmv" | ".m4v" => {
            ("Video", (220, 78, 86))
        }
        ".mp3" | ".flac" | ".wav" | ".m4a" | ".ogg" | ".aac" | ".wma" | ".opus" => {
            ("Audio", (235, 165, 52))
        }
        ".png" | ".jpg" | ".jpeg" | ".webp" | ".gif" | ".bmp" | ".svg" | ".ico"
        | ".tif" | ".tiff" | ".heic" => ("Gambar", (196, 192, 52)),
        ".psd" | ".raw" | ".cr2" | ".nef" | ".arw" | ".dng" | ".ai" | ".fig" => {
            ("Gambar Pro", (198, 66, 132))
        }
        ".vhdx" | ".vhd" | ".vmdk" | ".vdi" => ("Disk Virtual", (42, 196, 214)),
        ".zip" | ".rar" | ".7z" | ".tar" | ".gz" | ".xz" | ".bz2" | ".iso" | ".wim"
        | ".img" | ".cab" | ".ppkg" => ("Arsip & Image", (52, 168, 178)),
        ".exe" | ".msi" | ".msix" | ".appx" | ".com" | ".bat" | ".ps1" => {
            ("Aplikasi", (222, 118, 28))
        }
        ".dll" | ".sys" | ".drv" | ".ocx" | ".efi" | ".inf" | ".cat" => {
            ("Sistem", (50, 166, 86))
        }
        ".pdf" | ".doc" | ".docx" | ".xls" | ".xlsx" | ".ppt" | ".pptx" | ".txt" | ".md"
        | ".rtf" | ".csv" => ("Dokumen", (142, 76, 194)),
        ".sqlite" | ".sqlite3" | ".db" | ".ldb" | ".dat" | ".bin" | ".pak" | ".json"
        | ".xml" | ".toml" | ".yaml" | ".yml" | ".log" => ("Data & DB", (64, 124, 224)),
        ".rs" | ".js" | ".mjs" | ".jsx" | ".ts" | ".tsx" | ".py" | ".pyd" | ".go" | ".java"
        | ".kt" | ".c" | ".h" | ".cpp" | ".hpp" | ".cs" | ".php" | ".html" | ".css"
        | ".scss" | ".vue" | ".svelte" | ".rlib" | ".rmeta" | ".lib" | ".obj" | ".pdb"
        | ".o" => ("Kode & Build", (112, 186, 56)),
        "" => ("Tanpa ekstensi", (114, 126, 138)),
        _ => ("Lainnya", (104, 116, 126)),
    }
}

pub fn node_color(node: &DiskNode) -> (u8, u8, u8) {
    if node.is_dir {
        (97, 187, 167)
    } else {
        ext_category_and_color(&node.ext).1
    }
}

fn dominant_leaf_color(res: &ScanResult, start_idx: usize) -> (u8, u8, u8) {
    let mut cur = start_idx;
    for _ in 0..18 {
        let Some(n) = res.nodes.get(cur) else {
            break;
        };
        if !n.is_dir {
            return ext_category_and_color(&n.ext).1;
        }
        // Prefer the biggest direct child that isn't empty; fallback to teal only on empty dirs.
        if let Some(&next) = n
            .children
            .iter()
            .find(|&&c| res.nodes.get(c).is_some_and(|x| x.size > 0 && !x.path.is_empty()))
        {
            cur = next;
        } else {
            break;
        }
    }
    (84, 136, 148)
}

fn needs_light_text((r, g, b): (u8, u8, u8)) -> bool {
    let lum = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
    lum < 146.0
}

fn dir_of_path(path: &str) -> String {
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

pub fn build_derived(nodes: &mut [DiskNode]) -> (Vec<ExtStat>, Vec<usize>, u64, u64) {
    let mut ext_map: HashMap<String, (u64, u64)> = HashMap::new();
    let mut file_indices: Vec<usize> = Vec::new();
    let mut total_files = 0u64;
    let mut total_folders = 0u64;
    for (idx, n) in nodes.iter().enumerate() {
        if n.path.is_empty() {
            continue;
        }
        if n.is_dir {
            if idx > 0 {
                total_folders += 1;
            }
        } else {
            total_files += 1;
            file_indices.push(idx);
            let e = ext_map.entry(n.ext.clone()).or_insert((0, 0));
            e.0 = e.0.saturating_add(n.size);
            e.1 += 1;
        }
    }
    // Sort children descending by size for every folder.
    let sizes: Vec<u64> = nodes.iter().map(|n| n.size).collect();
    for n in nodes.iter_mut() {
        if n.children.len() > 1 {
            n.children
                .sort_unstable_by(|&a, &b| sizes[b].cmp(&sizes[a]).then_with(|| a.cmp(&b)));
        }
    }
    file_indices.sort_unstable_by(|&a, &b| sizes[b].cmp(&sizes[a]));
    file_indices.truncate(500);

    let root_size = nodes.first().map(|n| n.size).unwrap_or(0).max(1);
    let mut exts: Vec<ExtStat> = ext_map
        .into_iter()
        .map(|(ext, (size, count))| {
            let (cat, color_rgb) = ext_category_and_color(&ext);
            let pct = (size as f64 / root_size as f64 * 100.0).clamp(0.0, 100.0) as f32;
            ExtStat {
                ext: if ext.is_empty() {
                    "(tanpa ekstensi)".into()
                } else {
                    ext
                },
                category: cat,
                size,
                size_label: format_bytes(size),
                count,
                pct: pct / 100.0,
                pct_label: format!("{pct:.1}%"),
                color_rgb,
            }
        })
        .collect();
    exts.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    exts.truncate(80);
    (exts, file_indices, total_files, total_folders)
}

pub fn finalize_scan(
    root_path: String,
    mut nodes: Vec<DiskNode>,
    elapsed_ms: u64,
    cancelled: bool,
) -> ScanResult {
    // Bottom-up size/count accumulation (parents always have smaller index than children in BFS/arena build).
    for i in (0..nodes.len()).rev() {
        if let Some(p) = nodes[i].parent {
            let (sz, fl, fd) = (nodes[i].size, nodes[i].files, nodes[i].folders);
            let is_dir = nodes[i].is_dir;
            nodes[p].size = nodes[p].size.saturating_add(sz);
            nodes[p].files = nodes[p].files.saturating_add(fl);
            nodes[p].folders = nodes[p].folders.saturating_add(fd + u64::from(is_dir));
            if nodes[i].modified_unix > nodes[p].modified_unix {
                nodes[p].modified_unix = nodes[i].modified_unix;
            }
        }
    }
    let (exts, top_files, total_files, total_folders) = build_derived(&mut nodes);
    let root_size = nodes.first().map(|n| n.size).unwrap_or(0);
    ScanResult {
        root_path,
        nodes,
        exts,
        top_files,
        elapsed_ms,
        cancelled,
        total_files,
        total_folders,
        root_size,
    }
}

pub fn remove_path_from_scan(res: &mut ScanResult, target_path: &str) -> bool {
    let Some(idx) = res
        .nodes
        .iter()
        .position(|n| n.path.eq_ignore_ascii_case(target_path))
    else {
        return false;
    };
    if idx == 0 {
        return false;
    }
    let mut stack = vec![idx];
    let mut dead = vec![false; res.nodes.len()];
    while let Some(cur) = stack.pop() {
        if dead[cur] {
            continue;
        }
        dead[cur] = true;
        for &ch in &res.nodes[cur].children {
            stack.push(ch);
        }
    }
    let (rm_size, rm_files, rm_folders) = if res.nodes[idx].is_dir {
        (
            res.nodes[idx].size,
            res.nodes[idx].files,
            res.nodes[idx].folders + 1,
        )
    } else {
        (res.nodes[idx].size, 1, 0)
    };
    if let Some(p) = res.nodes[idx].parent {
        res.nodes[p].children.retain(|&c| c != idx);
        let mut cur = Some(p);
        while let Some(anc) = cur {
            res.nodes[anc].size = res.nodes[anc].size.saturating_sub(rm_size);
            res.nodes[anc].files = res.nodes[anc].files.saturating_sub(rm_files);
            res.nodes[anc].folders = res.nodes[anc].folders.saturating_sub(rm_folders);
            cur = res.nodes[anc].parent;
        }
    }
    // Zero removed nodes in-place so parent/child indices remain valid without full re-index.
    for (i, d) in dead.iter().enumerate() {
        if *d {
            res.nodes[i].size = 0;
            res.nodes[i].files = 0;
            res.nodes[i].folders = 0;
            res.nodes[i].children.clear();
            res.nodes[i].parent = None;
            res.nodes[i].path.clear();
            res.nodes[i].name.clear();
        }
    }
    let (exts, top_files, total_files, total_folders) = build_derived(&mut res.nodes);
    res.exts = exts;
    res.top_files = top_files;
    res.total_files = total_files;
    res.total_folders = total_folders;
    res.root_size = res.nodes.first().map(|n| n.size).unwrap_or(0);
    true
}

pub fn build_tree_rows(
    res: &ScanResult,
    zoom_idx: usize,
    expanded: &HashSet<usize>,
    max_rows: usize,
) -> Vec<TreeRow> {
    let mut out = Vec::new();
    let Some(root) = res.nodes.get(zoom_idx) else {
        return out;
    };
    fn walk(
        res: &ScanResult,
        idx: usize,
        depth: i32,
        parent_size: u64,
        expanded: &HashSet<usize>,
        out: &mut Vec<TreeRow>,
        max_rows: usize,
    ) {
        if out.len() >= max_rows {
            return;
        }
        let n = &res.nodes[idx];
        if n.path.is_empty() {
            return;
        }
        let pct = if parent_size > 0 {
            (n.size as f64 / parent_size as f64).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let is_exp = expanded.contains(&idx);
        out.push(TreeRow {
            node_idx: idx,
            depth,
            name: n.name.clone(),
            path: n.path.clone(),
            size_label: format_bytes(n.size),
            pct_parent: pct,
            pct_label: format!("{:.1}%", pct * 100.0),
            files: n.files,
            folders: n.folders,
            modified_label: format_unix_date(n.modified_unix),
            is_dir: n.is_dir,
            expanded: is_exp,
            has_children: n.is_dir && !n.children.is_empty(),
            color_rgb: node_color(n),
        });
        if n.is_dir && is_exp {
            let cap = if depth == 0 { 80 } else { 40 };
            for &ch in n.children.iter().take(cap) {
                if out.len() >= max_rows {
                    break;
                }
                walk(res, ch, depth + 1, n.size, expanded, out, max_rows);
            }
        }
    }
    let root_size = root.size.max(1);
    for &ch in root.children.iter().take(120) {
        walk(res, ch, 0, root_size, expanded, &mut out, max_rows);
        if out.len() >= max_rows {
            break;
        }
    }
    out
}

pub fn build_file_rows(res: &ScanResult, filter: &str, max_rows: usize) -> Vec<FileRow> {
    let q = filter.trim().to_ascii_lowercase();
    let root_size = res.root_size.max(1);
    let mut out = Vec::new();
    for &idx in &res.top_files {
        let n = &res.nodes[idx];
        if n.path.is_empty() || n.is_dir {
            continue;
        }
        if !q.is_empty() {
            let ext_match = if q == "(tanpa ekstensi)" {
                n.ext.is_empty()
            } else {
                n.ext.to_ascii_lowercase().contains(&q)
            };
            if !ext_match && !n.name.to_ascii_lowercase().contains(&q) && !n.path.to_ascii_lowercase().contains(&q) {
                continue;
            }
        }
        let pct = (n.size as f64 / root_size as f64).clamp(0.0, 1.0) as f32;
        out.push(FileRow {
            node_idx: idx,
            name: n.name.clone(),
            dir_path: dir_of_path(&n.path),
            path: n.path.clone(),
            ext: if n.ext.is_empty() { "-".into() } else { n.ext.clone() },
            size_label: format_bytes(n.size),
            pct,
            pct_label: format!("{:.1}%", pct * 100.0),
            modified_label: format_unix_date(n.modified_unix),
            color_rgb: ext_category_and_color(&n.ext).1,
        });
        if out.len() >= max_rows {
            break;
        }
    }
    out
}

/// Largest-remainder proportional slot apportionment: every item gets >= 1 slot,
/// summing strictly to `total_slots` (when `total_slots >= sizes.len()`) so no sibling is ever dropped.
fn allocate_slots(sizes: &[f64], total_slots: usize) -> Vec<usize> {
    let n = sizes.len();
    if n == 0 {
        return Vec::new();
    }
    let mut alloc = vec![1usize; n];
    if total_slots <= n {
        return alloc;
    }
    let extra = total_slots - n;
    let sum: f64 = sizes.iter().sum();
    if sum <= 0.0 {
        return alloc;
    }
    let mut remainders: Vec<(usize, f64)> = Vec::with_capacity(n);
    let mut used = 0usize;
    for (i, &sz) in sizes.iter().enumerate() {
        let exact = (sz / sum) * extra as f64;
        let whole = exact.floor() as usize;
        alloc[i] += whole;
        used += whole;
        remainders.push((i, exact - whole as f64));
    }
    if used < extra {
        remainders.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));
        for &(i, _) in remainders.iter().take(extra - used) {
            alloc[i] += 1;
        }
    }
    alloc
}

/// Squarified treemap layout returning normalized 0..=1 rectangles (scales instantaneously on resize).
/// Guarantees gap-free 100% coverage inside every folder with pixel-tight WizTree header frames.
pub fn compute_treemap(res: &ScanResult, zoom_idx: usize, max_items: usize) -> Vec<TreemapRect> {
    compute_treemap_sized(res, zoom_idx, max_items, 920.0, 380.0)
}

pub fn compute_treemap_sized(
    res: &ScanResult,
    zoom_idx: usize,
    max_items: usize,
    px_w: f32,
    px_h: f32,
) -> Vec<TreemapRect> {
    let Some(root) = res.nodes.get(zoom_idx) else {
        return Vec::new();
    };
    let total_size = root.size.max(1);
    let cap = max_items.clamp(1, 1200);
    let mut out = Vec::with_capacity(cap);
    squarify_children(
        res,
        zoom_idx,
        &root.children,
        (0.0, 0.0, 1.0, 1.0),
        total_size,
        0,
        cap,
        px_w.max(240.0),
        px_h.max(180.0),
        &mut out,
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn squarify_children(
    res: &ScanResult,
    parent_idx: usize,
    children: &[usize],
    bounds: (f32, f32, f32, f32),
    root_total: u64,
    depth: u32,
    slot_budget: usize,
    px_w: f32,
    px_h: f32,
    out: &mut Vec<TreemapRect>,
) {
    if slot_budget == 0 || bounds.2 <= 0.0 || bounds.3 <= 0.0 {
        return;
    }
    let non_empty: Vec<usize> = children
        .iter()
        .copied()
        .filter(|&i| res.nodes[i].size > 0 && !res.nodes[i].path.is_empty())
        .collect();
    if non_empty.is_empty() {
        return;
    }
    // Keep room to recurse into large children while guaranteeing every remaining tail item is summed
    // into one solid block (zero black holes, 100% faithful area proportions).
    let max_direct = if depth == 0 {
        slot_budget.min(64)
    } else {
        slot_budget.min(48)
    };
    let (direct_slice, tail_slice) = if non_empty.len() > max_direct && max_direct >= 2 {
        (&non_empty[..max_direct - 1], &non_empty[max_direct - 1..])
    } else if non_empty.len() > max_direct {
        (&non_empty[..0], &non_empty[..])
    } else {
        (&non_empty[..], &non_empty[0..0])
    };
    let tail_size: u64 = tail_slice
        .iter()
        .fold(0u64, |acc, &i| acc.saturating_add(res.nodes[i].size));
    let mut items: Vec<(usize, f64)> = direct_slice
        .iter()
        .map(|&i| (i, res.nodes[i].size as f64))
        .collect();
    if tail_size > 0 {
        items.push((usize::MAX, tail_size as f64));
    }
    if items.is_empty() {
        return;
    }
    let sum: f64 = items.iter().map(|it| it.1).sum();
    if sum <= 0.0 {
        return;
    }
    let area_total = (bounds.2 * bounds.3) as f64;
    let scaled: Vec<(usize, f64)> = items
        .iter()
        .map(|&(i, v)| (i, v / sum * area_total))
        .collect();
    let sizes_only: Vec<f64> = items.iter().map(|&(_, v)| v).collect();
    let alloc = allocate_slots(&sizes_only, slot_budget.max(items.len()));

    let mut rects: Vec<(usize, f32, f32, f32, f32)> = Vec::with_capacity(scaled.len());
    squarify_step(&scaled, bounds, &mut rects);

    // Pixel-accurate compact header height (~14px regardless of monitor resolution).
    let header_h_norm = (14.5 / px_h).clamp(0.020, 0.056);

    for (ri, (idx, x, y, w, h)) in rects.into_iter().enumerate() {
        let sub_budget = alloc.get(ri).copied().unwrap_or(1);
        let pct = if idx == usize::MAX {
            (tail_size as f64 / root_total as f64 * 100.0).clamp(0.0, 100.0) as f32
        } else {
            (res.nodes[idx].size as f64 / root_total as f64 * 100.0).clamp(0.0, 100.0) as f32
        };

        // Merged remainder block: fills leftover proportional bytes edge-to-edge with dominant child color.
        if idx == usize::MAX {
            let color_rgb = tail_slice
                .first()
                .map(|&c| dominant_leaf_color(res, c))
                .unwrap_or((84, 136, 148));
            let parent = &res.nodes[parent_idx];
            out.push(TreemapRect {
                node_idx: parent_idx,
                nx: x,
                ny: y,
                nw: w,
                nh: h,
                name: format!("{} item lain", tail_slice.len()),
                path: parent.path.clone(),
                size_label: format_bytes(tail_size),
                pct_label: format!("{pct:.1}%"),
                is_dir: true,
                is_frame: false,
                light_text: needs_light_text(color_rgb),
                show_label: w * px_w >= 54.0 && h * px_h >= 16.0,
                color_rgb,
            });
            continue;
        }

        let n = &res.nodes[idx];
        let bw = w * px_w;
        let bh = h * px_h;
        // Recurse deep (up to 12 levels) until tiny or single-slot so folders reveal real files.
        let can_descend =
            sub_budget >= 2 && depth < 12 && n.is_dir && !n.children.is_empty() && bw >= 16.0 && bh >= 12.0;
        if can_descend {
            // Draw compact WizTree-style dark folder header frame when container fits >= 14px header + content.
            let show_frame = depth < 4 && bw >= 66.0 && bh >= 42.0 && sub_budget >= 3;
            let (inner, reserve) = if show_frame {
                let hh = header_h_norm.min(h * 0.34);
                let px = (1.5 / px_w).min(w * 0.03);
                let py = (1.5 / px_h).min(h * 0.03);
                (
                    (x + px, y + hh, (w - px * 2.0).max(0.0), (h - hh - py).max(0.0)),
                    1usize,
                )
            } else {
                (
                    (x, y, w, h),
                    0usize,
                )
            };
            let frame_pos = if show_frame {
                let pos = out.len();
                out.push(TreemapRect {
                    node_idx: idx,
                    nx: x,
                    ny: y,
                    nw: w,
                    nh: h,
                    name: format!("{}\\", n.name),
                    path: n.path.clone(),
                    size_label: format_bytes(n.size),
                    pct_label: format!("{pct:.1}%"),
                    is_dir: true,
                    is_frame: true,
                    light_text: true,
                    show_label: true,
                    color_rgb: (26, 31, 30),
                });
                Some(pos)
            } else {
                None
            };
            let before = out.len();
            squarify_children(
                res,
                idx,
                &n.children,
                inner,
                root_total,
                depth + 1,
                sub_budget.saturating_sub(reserve).max(1),
                px_w,
                px_h,
                out,
            );
            if out.len() > before {
                continue;
            }
            if let Some(pos) = frame_pos {
                out.truncate(pos);
            }
        }
        let color_rgb = if n.is_dir {
            dominant_leaf_color(res, idx)
        } else {
            ext_category_and_color(&n.ext).1
        };
        out.push(TreemapRect {
            node_idx: idx,
            nx: x,
            ny: y,
            nw: w,
            nh: h,
            name: n.name.clone(),
            path: n.path.clone(),
            size_label: format_bytes(n.size),
            pct_label: format!("{pct:.1}%"),
            is_dir: n.is_dir,
            is_frame: false,
            light_text: needs_light_text(color_rgb),
            show_label: bw >= 40.0 && bh >= 14.0,
            color_rgb,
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
    while !rem.is_empty() && bounds.2 > 0.0 && bounds.3 > 0.0 {
        let horizontal = bounds.2 >= bounds.3;
        let side = if horizontal { bounds.3 } else { bounds.2 } as f64;
        let mut row_len = 1usize;
        let mut row_areas = vec![rem[0].1];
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

pub fn export_csv(res: &ScanResult, dest: &Path) -> crate::store::Result<()> {
    let mut w = BufWriter::new(File::create(dest)?);
    writeln!(w, "Nama,Path,Ukuran (Byte),Ukuran,File,Folder,Diubah,Ekstensi")?;
    let esc = |s: &str| {
        if s.contains(',') || s.contains('"') || s.contains('\n') {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else {
            s.to_string()
        }
    };
    for n in &res.nodes {
        if n.path.is_empty() {
            continue;
        }
        writeln!(
            w,
            "{},{},{},{},{},{},{},{}",
            esc(&n.name),
            esc(&n.path),
            n.size,
            esc(&format_bytes(n.size)),
            n.files,
            n.folders,
            esc(&format_unix_date(n.modified_unix)),
            esc(&n.ext),
        )?;
    }
    w.flush()?;
    Ok(())
}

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
            let scan = scan_root_parallel(&r_bg, &cancel, &files, &folders, &bytes);
            let elapsed_ms = t0.elapsed().as_millis() as u64;
            let done = finalize_scan(r_bg, scan, elapsed_ms, cancel.load(Ordering::Acquire));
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
pub fn list_drives() -> Vec<DriveInfo> {
    vec![DriveInfo {
        path: "C:\\".into(),
        label: "Windows".into(),
        total_bytes: 512 * 1024 * 1024 * 1024,
        free_bytes: 184 * 1024 * 1024 * 1024,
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
fn scan_root_parallel(
    root: &str,
    _cancel: &AtomicBool,
    _files: &AtomicU64,
    _folders: &AtomicU64,
    _bytes: &AtomicU64,
) -> Vec<DiskNode> {
    vec![DiskNode {
        parent: None,
        children: Vec::new(),
        name: root.to_string(),
        path: root.to_string(),
        ext: String::new(),
        size: 0,
        files: 0,
        folders: 0,
        modified_unix: 0,
        is_dir: true,
    }]
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::*;
    use std::{ffi::c_void, mem::size_of, ptr::null_mut};

    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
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
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            avail: *mut u64,
            total: *mut u64,
            free: *mut u64,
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
            let ok = unsafe {
                GetDiskFreeSpaceExW(wroot.as_ptr(), &mut avail, &mut total, &mut free) != 0
            };
            if !ok || total == 0 {
                continue;
            }
            let mut label_buf = [0u16; 128];
            let mut label = String::new();
            if unsafe {
                GetVolumeInformationW(
                    wroot.as_ptr(),
                    label_buf.as_mut_ptr(),
                    label_buf.len() as u32,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    0,
                )
            } != 0
            {
                let len = label_buf.iter().position(|&c| c == 0).unwrap_or(label_buf.len());
                label = String::from_utf16_lossy(&label_buf[..len]);
            }
            out.push(DriveInfo {
                path: root,
                label,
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
        from.push(0); // double null-terminator required by SHFileOperationW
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
        let _ = size_of::<ShFileOpStructW>();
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

    struct RawEntry {
        name: String,
        path: String,
        size: u64,
        modified: i64,
        is_dir: bool,
    }

    fn read_dir_win32(dir_path: &str) -> Vec<RawEntry> {
        let pattern = if dir_path.ends_with('\\') {
            format!("{dir_path}*")
        } else {
            format!("{dir_path}\\*")
        };
        let wide_pat = wide_z(&pattern);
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
            return Vec::new();
        }
        let mut out = Vec::new();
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
                if !is_dot && !is_dotdot {
                    let is_reparse = d.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
                    if !is_reparse {
                        let name = String::from_utf16_lossy(&d.file_name[..len]);
                        let full = if dir_path.ends_with('\\') {
                            format!("{dir_path}{name}")
                        } else {
                            format!("{dir_path}\\{name}")
                        };
                        let is_dir = d.attributes & FILE_ATTRIBUTE_DIRECTORY != 0;
                        let size = if is_dir {
                            0
                        } else {
                            ((d.file_size_high as u64) << 32) | d.file_size_low as u64
                        };
                        out.push(RawEntry {
                            name,
                            path: full,
                            size,
                            modified: d.last_write_time.to_unix(),
                            is_dir,
                        });
                    }
                }
            }
            if unsafe { FindNextFileW(handle, data.as_mut_ptr()) } == 0 {
                break;
            }
        }
        unsafe { FindClose(handle) };
        out
    }

    pub fn scan_root_parallel(
        root: &str,
        cancel: &AtomicBool,
        files_ctr: &AtomicU64,
        folders_ctr: &AtomicU64,
        bytes_ctr: &AtomicU64,
    ) -> Vec<DiskNode> {
        let root_norm = if root.len() == 2 && root.ends_with(':') {
            format!("{root}\\")
        } else {
            root.to_string()
        };
        let nodes = Arc::new(Mutex::new(vec![DiskNode {
            parent: None,
            children: Vec::new(),
            name: root_norm.clone(),
            path: root_norm.clone(),
            ext: String::new(),
            size: 0,
            files: 0,
            folders: 0,
            modified_unix: 0,
            is_dir: true,
        }]));
        let queue = Arc::new(Mutex::new(VecDeque::from([(0usize, root_norm)])));
        let active = Arc::new(AtomicU64::new(0));
        let workers = thread::available_parallelism()
            .map(|n| n.get().clamp(2, 6))
            .unwrap_or(4);

        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let nodes = Arc::clone(&nodes);
            let queue = Arc::clone(&queue);
            let active = Arc::clone(&active);
            let cancel_ptr = cancel as *const AtomicBool as usize;
            let files_ptr = files_ctr as *const AtomicU64 as usize;
            let folders_ptr = folders_ctr as *const AtomicU64 as usize;
            let bytes_ptr = bytes_ctr as *const AtomicU64 as usize;
            handles.push(thread::spawn(move || {
                let cancel = unsafe { &*(cancel_ptr as *const AtomicBool) };
                let files_ctr = unsafe { &*(files_ptr as *const AtomicU64) };
                let folders_ctr = unsafe { &*(folders_ptr as *const AtomicU64) };
                let bytes_ctr = unsafe { &*(bytes_ptr as *const AtomicU64) };
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let job = {
                        let mut q = match queue.lock() {
                            Ok(g) => g,
                            Err(_) => break,
                        };
                        if let Some(j) = q.pop_front() {
                            active.fetch_add(1, Ordering::AcqRel);
                            Some(j)
                        } else {
                            None
                        }
                    };
                    let Some((parent_idx, path)) = job else {
                        if active.load(Ordering::Acquire) == 0 {
                            break;
                        }
                        thread::yield_now();
                        continue;
                    };
                    let entries = read_dir_win32(&path);
                    let mut local_files = 0u64;
                    let mut local_dirs = 0u64;
                    let mut local_bytes = 0u64;
                    let mut new_dirs = Vec::new();
                    {
                        if let Ok(mut arena) = nodes.lock() {
                            for e in entries {
                                let child_idx = arena.len();
                                let ext = if e.is_dir {
                                    local_dirs += 1;
                                    String::new()
                                } else {
                                    local_files += 1;
                                    local_bytes = local_bytes.saturating_add(e.size);
                                    ext_of_name(&e.name)
                                };
                                arena.push(DiskNode {
                                    parent: Some(parent_idx),
                                    children: Vec::new(),
                                    name: e.name,
                                    path: e.path.clone(),
                                    ext,
                                    size: e.size,
                                    files: u64::from(!e.is_dir),
                                    folders: 0,
                                    modified_unix: e.modified,
                                    is_dir: e.is_dir,
                                });
                                arena[parent_idx].children.push(child_idx);
                                if e.is_dir {
                                    new_dirs.push((child_idx, e.path));
                                }
                            }
                        }
                    }
                    if !new_dirs.is_empty()
                        && let Ok(mut q) = queue.lock()
                    {
                        for d in new_dirs {
                            q.push_back(d);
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
                    active.fetch_sub(1, Ordering::AcqRel);
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        Arc::try_unwrap(nodes)
            .ok()
            .and_then(|m| m.into_inner().ok())
            .unwrap_or_default()
    }
}

#[cfg(not(feature = "ui-test"))]
pub use win::{list_drives, move_to_recycle_bin, open_local_path, reveal_in_explorer, scan_root_parallel};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_scan() -> ScanResult {
        let nodes = vec![
            DiskNode {
                parent: None,
                children: vec![1, 2],
                name: "C:\\".into(),
                path: "C:\\".into(),
                ext: String::new(),
                size: 0,
                files: 0,
                folders: 0,
                modified_unix: 0,
                is_dir: true,
            },
            DiskNode {
                parent: Some(0),
                children: vec![3, 4],
                name: "Videos".into(),
                path: "C:\\Videos".into(),
                ext: String::new(),
                size: 0,
                files: 0,
                folders: 0,
                modified_unix: 0,
                is_dir: true,
            },
            DiskNode {
                parent: Some(0),
                children: Vec::new(),
                name: "backup.zip".into(),
                path: "C:\\backup.zip".into(),
                ext: ".zip".into(),
                size: 300,
                files: 1,
                folders: 0,
                modified_unix: 1000,
                is_dir: false,
            },
            DiskNode {
                parent: Some(1),
                children: Vec::new(),
                name: "movie.mp4".into(),
                path: "C:\\Videos\\movie.mp4".into(),
                ext: ".mp4".into(),
                size: 600,
                files: 1,
                folders: 0,
                modified_unix: 2000,
                is_dir: false,
            },
            DiskNode {
                parent: Some(1),
                children: Vec::new(),
                name: "clip.mp4".into(),
                path: "C:\\Videos\\clip.mp4".into(),
                ext: ".mp4".into(),
                size: 100,
                files: 1,
                folders: 0,
                modified_unix: 1500,
                is_dir: false,
            },
        ];
        finalize_scan("C:\\".into(), nodes, 12, false)
    }

    #[test]
    fn formats_bytes_counts_and_categories() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(256 * 1024 * 1024 * 1024), "256.0 GB");
        assert_eq!(format_count(1_234_567), "1.234.567");
        assert_eq!(ext_of_name("Movie.MKV"), ".mkv");
        assert_eq!(ext_of_name("README"), "");
        assert_eq!(ext_category_and_color(".mp4").0, "Video");
        assert_eq!(ext_category_and_color(".zip").0, "Arsip & Image");
    }

    #[test]
    fn finalize_treemap_and_in_memory_remove() {
        let mut res = sample_scan();
        assert_eq!(res.root_size, 1000);
        assert_eq!(res.total_files, 3);
        assert_eq!(res.total_folders, 1);
        assert_eq!(res.exts[0].ext, ".mp4");
        assert_eq!(res.exts[0].size, 700);
        assert_eq!(res.top_files[0], 3);
        let rects = compute_treemap(&res, 0, 50);
        assert!(!rects.is_empty());
        for r in &rects {
            assert!(r.nx >= 0.0 && r.ny >= 0.0 && r.nx + r.nw <= 1.002 && r.ny + r.nh <= 1.002);
        }
        assert!(remove_path_from_scan(&mut res, "C:\\Videos\\movie.mp4"));
        assert_eq!(res.root_size, 400);
        assert_eq!(res.total_files, 2);
        assert_eq!(res.nodes[1].size, 100);
    }

    #[test]
    fn treemap_packs_100_percent_with_tail_merge() {
        let mut nodes = vec![DiskNode {
            parent: None,
            children: (1..=80).collect(),
            name: "C:\\".into(),
            path: "C:\\".into(),
            ext: String::new(),
            size: 0,
            files: 0,
            folders: 0,
            modified_unix: 0,
            is_dir: true,
        }];
        for i in 1..=80 {
            nodes.push(DiskNode {
                parent: Some(0),
                children: Vec::new(),
                name: format!("f{i}.bin"),
                path: format!("C:\\f{i}.bin"),
                ext: ".bin".into(),
                size: (81 - i) as u64 * 10,
                files: 1,
                folders: 0,
                modified_unix: 0,
                is_dir: false,
            });
        }
        let res = finalize_scan("C:\\".into(), nodes, 5, false);
        let rects = compute_treemap_sized(&res, 0, 20, 900.0, 320.0);
        let covered: f64 = rects
            .iter()
            .filter(|r| !r.is_frame)
            .map(|r| (r.nw * r.nh) as f64)
            .sum();
        assert!((covered - 1.0).abs() < 0.01, "expected full coverage, got {covered}");
        assert!(rects.iter().any(|r| r.name.contains("item lain")));
    }
}
