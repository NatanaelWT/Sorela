// WizTree 4.27 Stage 2 extensions: Duplicate Finder (with optional fast 64KB hash),
// full frmExportOptions CSV export, File Types CSV export, CSV import, Treemap PNG export,
// and multi-folder deduplication helper. Zero extra crates beyond existing `png`.
use crate::{
    disk::{self, PaletteMode, ScanArena, ScanResult},
    store::Result,
};
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DupMethod {
    #[default]
    None = 0,
    NameSize = 1,
    NameSizeDate = 2,
    FastHash = 3,
}
impl DupMethod {
    pub fn from_i32(v: i32) -> Self {
        match v {
            1 => Self::NameSize,
            2 => Self::NameSizeDate,
            3 => Self::FastHash,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CsvExportOptions {
    pub export_files: bool,
    pub export_folders: bool,
    pub export_drive_size: bool,
    pub export_dates: bool,
    pub export_folder_self_size: bool,
    pub export_pct_parent: bool,
    pub export_mft_no: bool,
    pub split_file_names: bool,
    pub max_depth: u32,
    pub selected_only: bool,
}
impl Default for CsvExportOptions {
    fn default() -> Self {
        Self {
            export_files: true,
            export_folders: true,
            export_drive_size: true,
            export_dates: false,
            export_folder_self_size: false,
            export_pct_parent: false,
            export_mft_no: false,
            split_file_names: false,
            max_depth: 0,
            selected_only: false,
        }
    }
}

/// Computes duplicate groups across scanned files.
/// Returns map `node_idx -> (dup_count, total_dup_size)`.
pub fn compute_duplicates(res: &ScanResult, method: DupMethod) -> HashMap<u32, (u32, u64)> {
    let mut out = HashMap::new();
    if method == DupMethod::None {
        return out;
    }
    // Pass 1: group by exact size first (avoids allocating name strings for unique-size files).
    let mut by_size: HashMap<u64, Vec<u32>> = HashMap::new();
    for &idx_u32 in &res.all_files {
        let idx = idx_u32 as usize;
        if !res.is_valid(idx) {
            continue;
        }
        let n = res.nodes[idx];
        if n.is_dir() || n.size == 0 {
            continue;
        }
        by_size.entry(n.size).or_default().push(idx_u32);
    }

    if method == DupMethod::FastHash {
        let mut buf = vec![0u8; 64 * 1024];
        for (sz, group) in by_size {
            if group.len() < 2 {
                continue;
            }
            let mut by_hash: HashMap<u64, Vec<u32>> = HashMap::new();
            for idx_u32 in group {
                let p = res.node_path(idx_u32 as usize);
                if let Some(h) = fast_head_tail_hash(&p, sz, &mut buf) {
                    by_hash.entry(h).or_default().push(idx_u32);
                }
            }
            for (_, hgroup) in by_hash {
                if hgroup.len() >= 2 {
                    let cnt = hgroup.len() as u32;
                    let total = sz.saturating_mul(cnt as u64);
                    for i in hgroup {
                        out.insert(i, (cnt, total));
                    }
                }
            }
        }
    } else {
        for (sz, group) in by_size {
            if group.len() < 2 {
                continue;
            }
            let mut buckets: HashMap<(String, u32), Vec<u32>> = HashMap::new();
            for idx_u32 in group {
                let idx = idx_u32 as usize;
                let key_name = res.node_name(idx).to_ascii_lowercase();
                let key_date = if method == DupMethod::NameSizeDate {
                    res.nodes[idx].modified_unix
                } else {
                    0
                };
                buckets.entry((key_name, key_date)).or_default().push(idx_u32);
            }
            for (_, bgroup) in buckets {
                if bgroup.len() >= 2 {
                    let cnt = bgroup.len() as u32;
                    let total = sz.saturating_mul(cnt as u64);
                    for i in bgroup {
                        out.insert(i, (cnt, total));
                    }
                }
            }
        }
    }
    out
}

/// FNV-1a 64-bit hash over first 64KB + last 64KB + file size (reuses caller buffer).
fn fast_head_tail_hash(path: &str, size: u64, buf: &mut [u8]) -> Option<u64> {
    const CHUNK: usize = 64 * 1024;
    let mut f = File::open(path).ok()?;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ size;
    let take = CHUNK.min(size as usize).min(buf.len());
    let n1 = f.read(&mut buf[..take]).ok()?;
    for &b in &buf[..n1] {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    if size > CHUNK as u64 {
        let off = size.saturating_sub(CHUNK as u64);
        f.seek(SeekFrom::Start(off)).ok()?;
        let n2 = f.read(&mut buf[..take]).ok()?;
        for &b in &buf[..n2] {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    Some(h)
}

fn csv_esc(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn parse_csv_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_q = false;
    while let Some(c) = chars.next() {
        if in_q {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_q = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            in_q = true;
        } else if c == ',' {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

pub fn export_csv_with_opts(
    res: &ScanResult,
    dest: &Path,
    opts: &CsvExportOptions,
    selected_root: Option<usize>,
) -> Result<()> {
    if !opts.export_files && !opts.export_folders {
        return Err("Pilih minimal salah satu: Ekspor File atau Ekspor Folder.".into());
    }
    let mut w = BufWriter::new(File::create(dest)?);
    if opts.export_drive_size && res.drive_total > 0 {
        writeln!(
            w,
            "# Drive={},Total={},Used={},Free={},Reserved={}",
            csv_esc(&res.root_path),
            res.drive_total,
            res.drive_total.saturating_sub(res.drive_free),
            res.drive_free,
            res.reserved_bytes()
        )?;
    }
    let mut header = Vec::new();
    if opts.split_file_names {
        header.extend(["Root", "Folder", "FileName", "Extension"]);
    } else {
        header.push("File Name");
    }
    header.extend(["Size", "Allocated", "Modified", "Attributes", "Files", "Folders"]);
    if opts.export_pct_parent {
        header.push("% of Parent");
    }
    if opts.export_dates {
        header.extend(["Created", "Last Accessed"]);
    }
    if opts.export_folder_self_size {
        header.extend(["Self Size", "Self Allocated"]);
    }
    if opts.export_mft_no {
        header.push("MFT Record");
    }
    writeln!(w, "{}", header.join(","))?;

    let start_idx = if opts.selected_only {
        selected_root.filter(|&i| res.is_valid(i)).unwrap_or(0)
    } else {
        0
    };
    let mut stack = vec![(start_idx, 0u32)];
    while let Some((idx, depth)) = stack.pop() {
        if !res.is_valid(idx) {
            continue;
        }
        if opts.max_depth > 0 && depth > opts.max_depth {
            continue;
        }
        let n = res.nodes[idx];
        let should_emit = (n.is_dir() && opts.export_folders) || (!n.is_dir() && opts.export_files);
        if should_emit {
            let raw_path = res.node_path(idx);
            let path = if n.is_dir() && !raw_path.ends_with('\\') {
                format!("{raw_path}\\")
            } else {
                raw_path
            };
            let mut cols: Vec<String> = Vec::with_capacity(header.len());
            if opts.split_file_names {
                let root_part = if path.len() >= 3 && path.is_char_boundary(3) && path.as_bytes()[1] == b':' {
                    path[..3].to_string()
                } else {
                    res.root_path.clone()
                };
                let folder = disk::dir_of_path(&path);
                let name = res.node_name(idx);
                let ext = if n.is_dir() { "" } else { disk::ext_slice_of_name(name) };
                cols.push(csv_esc(&root_part));
                cols.push(csv_esc(&folder));
                cols.push(csv_esc(name));
                cols.push(csv_esc(ext));
            } else {
                cols.push(csv_esc(&path));
            }
            cols.push(n.size.to_string());
            cols.push(res.node_alloc(idx).to_string());
            cols.push(csv_esc(&disk::format_unix_date(n.modified_unix as i64)));
            cols.push(csv_esc(&disk::format_attrs(res.node_attrs(idx))));
            cols.push(n.files.to_string());
            cols.push(n.folders.to_string());
            if opts.export_pct_parent {
                let p_sz = if n.parent != disk::NONE_IDX {
                    res.nodes.get(n.parent as usize).map(|p| p.size).unwrap_or(0)
                } else {
                    n.size
                };
                let pct = if p_sz > 0 {
                    n.size as f64 / p_sz as f64 * 100.0
                } else {
                    0.0
                };
                cols.push(format!("{pct:.2}%"));
            }
            if opts.export_dates {
                let cr = res.created.get(idx).copied().unwrap_or(0) as i64;
                let ac = res.accessed.get(idx).copied().unwrap_or(0) as i64;
                cols.push(csv_esc(&disk::format_unix_date(cr)));
                cols.push(csv_esc(&disk::format_unix_date(ac)));
            }
            if opts.export_folder_self_size {
                if n.is_dir() {
                    let (mut ss, mut sa) = (0u64, 0u64);
                    for &ch in res.node_children(idx) {
                        let ci = ch as usize;
                        if res.is_valid(ci) && !res.nodes[ci].is_dir() {
                            ss = ss.saturating_add(res.nodes[ci].size);
                            sa = sa.saturating_add(res.node_alloc(ci));
                        }
                    }
                    cols.push(ss.to_string());
                    cols.push(sa.to_string());
                } else {
                    cols.push(n.size.to_string());
                    cols.push(res.node_alloc(idx).to_string());
                }
            }
            if opts.export_mft_no {
                let m = res.mft_ref.get(idx).copied().unwrap_or(0);
                cols.push(m.to_string());
            }
            writeln!(w, "{}", cols.join(","))?;
        }
        if n.is_dir() && (opts.max_depth == 0 || depth < opts.max_depth) {
            for &ch in res.node_children(idx).iter().rev() {
                stack.push((ch as usize, depth + 1));
            }
        }
    }
    w.flush()?;
    Ok(())
}

pub fn export_ext_csv(res: &ScanResult, dest: &Path, use_alloc: bool) -> Result<()> {
    let mut w = BufWriter::new(File::create(dest)?);
    writeln!(w, "Extension,File Type,Percent,Size,Allocated,Files")?;
    let rows = res.ext_rows_sorted(5, true, use_alloc, PaletteMode::WizTree);
    for ex in rows {
        writeln!(
            w,
            "{},{},{:.2}%,{},{},{}",
            csv_esc(&ex.ext),
            csv_esc(ex.category),
            ex.pct * 100.0,
            ex.size,
            ex.allocated,
            ex.count
        )?;
    }
    w.flush()?;
    Ok(())
}

/// Imports a WizTree/Sorela CSV export directly into a ScanResult without re-scanning disk.
pub fn import_csv(src: &Path) -> Result<ScanResult> {
    let f = File::open(src)?;
    let r = BufReader::new(f);
    let mut lines = r.lines();
    let mut root_hint = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("ImporCSV")
        .to_string();
    let mut header: Vec<String> = Vec::new();
    for line in &mut lines {
        let l = line?;
        let trimmed = l.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(meta) = trimmed.strip_prefix("# Drive=") {
            if let Some(d) = meta.split(',').next() {
                root_hint = d.trim_matches('"').to_string();
            }
            continue;
        }
        header = parse_csv_line(trimmed).into_iter().map(|s| s.to_ascii_lowercase()).collect();
        break;
    }
    if header.is_empty() {
        return Err("File CSV kosong atau header tidak valid.".into());
    }
    let idx_of = |names: &[&str]| -> Option<usize> {
        header.iter().position(|h| names.iter().any(|n| h == n))
    };
    let path_col = idx_of(&["file name", "path"]);
    let folder_col = idx_of(&["folder"]);
    let fname_col = idx_of(&["filename"]);
    let size_col = idx_of(&["size", "ukuran (byte)"]);
    let alloc_col = idx_of(&["allocated"]);
    let files_col = idx_of(&["files", "file"]);
    let folders_col = idx_of(&["folders", "folder"]);

    let mut arena = ScanArena::new(&root_hint);
    let mut dir_map: HashMap<String, usize> = HashMap::new();
    dir_map.insert(root_hint.trim_end_matches('\\').to_ascii_lowercase(), 0);
    let mut imported = 0usize;

    let root_trim = root_hint.trim_end_matches('\\').to_ascii_lowercase();
    let ensure_dir = |arena: &mut ScanArena, dir_map: &mut HashMap<String, usize>, full: &str| -> usize {
        let clean = full.trim_end_matches('\\');
        let key = clean.to_ascii_lowercase();
        if let Some(&id) = dir_map.get(&key) {
            return id;
        }
        let rel = if key.len() > root_trim.len()
            && key.starts_with(&root_trim)
            && key.as_bytes().get(root_trim.len()) == Some(&b'\\')
        {
            &clean[root_trim.len() + 1..]
        } else {
            clean
        };
        let mut cur = 0usize;
        let mut acc = root_hint.trim_end_matches('\\').to_string();
        for seg in rel.split(['\\', '/']).filter(|s| !s.is_empty()) {
            if !acc.is_empty() {
                acc.push('\\');
            }
            acc.push_str(seg);
            let k = acc.to_ascii_lowercase();
            if let Some(&id) = dir_map.get(&k) {
                cur = id;
            } else {
                let id = arena.push_node(Some(cur), seg, 0, 0, true);
                dir_map.insert(k, id);
                cur = id;
            }
        }
        cur
    };

    for line in lines {
        let l = line?;
        if l.trim().is_empty() {
            continue;
        }
        let cols = parse_csv_line(&l);
        let full_path = if let Some(pc) = path_col {
            cols.get(pc).cloned().unwrap_or_default()
        } else if let (Some(fc), Some(nc)) = (folder_col, fname_col) {
            let fpart = cols.get(fc).map(|s| s.trim_end_matches('\\')).unwrap_or("");
            let npart = cols.get(nc).map(String::as_str).unwrap_or("");
            if fpart.is_empty() { npart.to_string() } else { format!("{fpart}\\{npart}") }
        } else {
            continue;
        };
        if full_path.is_empty() {
            continue;
        }
        let size: u64 = size_col.and_then(|c| cols.get(c)).and_then(|s| s.parse().ok()).unwrap_or(0);
        let alloc: u64 = alloc_col
            .and_then(|c| cols.get(c))
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| disk::round_up_cluster(size, 4096));
        let fc: u64 = files_col.and_then(|c| cols.get(c)).and_then(|s| s.parse().ok()).unwrap_or(0);
        let dc: u64 = folders_col.and_then(|c| cols.get(c)).and_then(|s| s.parse().ok()).unwrap_or(0);
        let is_dir = full_path.ends_with('\\') || dc > 0 || fc > 1;
        let clean = full_path.trim_end_matches('\\');
        if is_dir {
            let _ = ensure_dir(&mut arena, &mut dir_map, clean);
        } else {
            let parent_path = disk::dir_of_path(clean);
            let name = clean.rsplit(['\\', '/']).next().unwrap_or(clean);
            let p_idx = if parent_path.is_empty() {
                0
            } else {
                ensure_dir(&mut arena, &mut dir_map, &parent_path)
            };
            arena.push_node_full(Some(p_idx), name, size, alloc, 0, 0, 0, 0, false, 0);
        }
        imported += 1;
    }
    if imported == 0 {
        return Err("Tidak ada baris valid di dalam CSV.".into());
    }
    Ok(disk::finalize_scan(root_hint, arena, 0, false))
}

/// Saves the rasterized treemap directly to a PNG file (with optional Shades of Gray).
pub fn export_treemap_png(
    res: &ScanResult,
    zoom_idx: usize,
    width: u32,
    height: u32,
    grayscale: bool,
    base_opts: &disk::DiskViewOptions,
    highlight_ext: &str,
    dest: &Path,
) -> Result<()> {
    let mut opts = base_opts.clone();
    if grayscale {
        opts.palette = PaletteMode::Grayscale;
    }
    let buf = disk::render_treemap_rgba(res, zoom_idx, width, height, &opts, highlight_ext, "");
    let file = File::create(dest)?;
    let w = BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, buf.width, buf.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&buf.rgba).map_err(|e| e.to_string())?;
    Ok(())
}

/// Deduplicates nested folders (e.g. rejects C:\Users\kuron if C:\Users is already listed).
pub fn normalize_multi_roots(roots: &[String]) -> std::result::Result<Vec<String>, String> {
    let mut cleaned: Vec<String> = roots
        .iter()
        .map(|s| s.trim().trim_end_matches('\\').to_string())
        .filter(|s| !s.is_empty())
        .collect();
    cleaned.sort_by_key(|s| s.len());
    let mut out: Vec<String> = Vec::new();
    for r in cleaned {
        let rl = r.to_ascii_lowercase();
        for existing in &out {
            let el = existing.to_ascii_lowercase();
            if rl == el || (rl.starts_with(&el) && rl.as_bytes().get(el.len()) == Some(&b'\\')) {
                return Err(format!("Folder “{r}” sudah termasuk di dalam “{existing}”."));
            }
        }
        out.push(if r.len() == 2 && r.ends_with(':') { format!("{r}\\") } else { r });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicates_and_multi_root_dedup() {
        let mut arena = ScanArena::new("C:\\");
        let a = arena.push_node(Some(0), "A", 0, 100, true);
        let b = arena.push_node(Some(0), "B", 0, 100, true);
        arena.push_node(Some(a), "same.bin", 5000, 100, false);
        arena.push_node(Some(b), "same.bin", 5000, 100, false);
        arena.push_node(Some(b), "uniq.bin", 1234, 100, false);
        let res = disk::finalize_scan("C:\\".into(), arena, 1, false);
        let d1 = compute_duplicates(&res, DupMethod::NameSize);
        assert_eq!(d1.len(), 2);
        let d2 = compute_duplicates(&res, DupMethod::NameSizeDate);
        assert_eq!(d2.len(), 2);
        assert!(normalize_multi_roots(&["C:\\Users".into(), "C:\\Users\\kuron".into()]).is_err());
        assert_eq!(
            normalize_multi_roots(&["D:\\Data".into(), "C:\\Temp".into()]).unwrap().len(),
            2
        );
    }

    #[test]
    fn csv_export_and_import_roundtrip() {
        let mut arena = ScanArena::new("D:\\Test");
        let sub = arena.push_node(Some(0), "Media", 0, 1000, true);
        arena.push_node(Some(sub), "clip.mp4", 8192, 1000, false);
        let res = disk::finalize_scan("D:\\Test".into(), arena, 1, false);
        let tmp = std::env::temp_dir().join("sorela_csv_rt_test.csv");
        let opts = CsvExportOptions {
            export_pct_parent: true,
            export_folder_self_size: true,
            ..Default::default()
        };
        export_csv_with_opts(&res, &tmp, &opts, None).unwrap();
        let back = import_csv(&tmp).unwrap();
        assert_eq!(back.total_files, 1);
        assert_eq!(back.root_size, 8192);
        let _ = std::fs::remove_file(&tmp);
    }
}
