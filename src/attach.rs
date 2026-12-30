//! Local attachment storage (up to 100 MiB per file), Windows clipboard image paste/copy,
//! memory-safe PNG/GDI+ image decoding, Windows Shell thumbnails, and OOXML PPTX/DOCX preview.

use std::{
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::vault;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const MAX_ATTACHMENT_BYTES: u64 = 100 * 1024 * 1024;
const MAX_PREVIEW_MEM_BYTES: usize = 32 * 1024 * 1024;
const MAX_TEXT_PREVIEW_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct PreviewResult {
    pub image: Option<DecodedImage>,
    pub text: String,
    pub subtitle: String,
    pub badge: String,
    pub is_image: bool,
}

pub fn attachments_dir(base_dir: &Path) -> PathBuf {
    let dir = base_dir.join("attachments");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn vault_temp_dir(base_dir: &Path) -> PathBuf {
    let dir = base_dir.join("vault_tmp");
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn clear_vault_temp(base_dir: &Path) {
    let dir = base_dir.join("vault_tmp");
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    if bytes as f64 >= MB {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes as f64 >= KB {
        format!("{:.0} KB", (bytes as f64 / KB).max(1.0))
    } else {
        format!("{bytes} B")
    }
}

pub fn is_image_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "ico")
}

pub fn is_text_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt" | "md" | "csv" | "json" | "toml" | "log" | "rs" | "py" | "js" | "ts"
            | "html" | "htm" | "css" | "xml" | "sql" | "ini" | "yaml" | "yml" | "bat" | "ps1" | "sh"
    )
}

pub fn clean_ext(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default()
}

fn unique_stored_name(ext: &str, encrypted: bool) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let suffix = if encrypted {
        "svf"
    } else if ext.is_empty() {
        "bin"
    } else {
        ext
    };
    format!("att-{pid}-{nanos}.{suffix}")
}

/// Copy a local file into Sorela's attachment storage (up to 100 MiB), optionally AES-256-GCM encrypted.
pub fn store_file(
    base_dir: &Path,
    src: &Path,
    vault_key: Option<&[u8; 32]>,
) -> Result<(String, String, String, u64, bool)> {
    let meta = fs::metadata(src)?;
    if !meta.is_file() {
        return Err("Yang dipilih bukan file.".into());
    }
    let size = meta.len();
    if size > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "Ukuran file {} melebihi batas maksimal 100 MB.",
            format_size(size)
        )
        .into());
    }
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("lampiran")
        .to_string();
    let ext = clean_ext(&name);
    let encrypted = vault_key.is_some();
    let stored = unique_stored_name(&ext, encrypted);
    let dst = attachments_dir(base_dir).join(&stored);
    if let Some(key) = vault_key {
        if let Err(e) = vault::seal_file(key, src, &dst) {
            let _ = fs::remove_file(&dst);
            return Err(e);
        }
    } else {
        let mut fin = BufReader::new(File::open(src)?);
        let mut fout = File::create(&dst)?;
        let mut buf = vec![0u8; 1024 * 1024];
        let mut copied: u64 = 0;
        loop {
            let n = fin.read(&mut buf)?;
            if n == 0 {
                break;
            }
            copied += n as u64;
            if copied > MAX_ATTACHMENT_BYTES {
                drop(fout);
                let _ = fs::remove_file(&dst);
                return Err("Ukuran file melebihi batas maksimal 100 MB.".into());
            }
            fout.write_all(&buf[..n])?;
        }
        fout.flush()?;
    }
    Ok((name, ext, stored, size, encrypted))
}

/// Store raw bytes (e.g. pasted clipboard PNG) into local storage, optionally encrypted.
pub fn store_bytes(
    base_dir: &Path,
    name: &str,
    bytes: &[u8],
    vault_key: Option<&[u8; 32]>,
) -> Result<(String, String, String, u64, bool)> {
    let size = bytes.len() as u64;
    if size > MAX_ATTACHMENT_BYTES {
        return Err("Ukuran file melebihi batas maksimal 100 MB.".into());
    }
    let ext = clean_ext(name);
    let encrypted = vault_key.is_some();
    let stored = unique_stored_name(&ext, encrypted);
    let dst = attachments_dir(base_dir).join(&stored);
    if let Some(key) = vault_key {
        if let Err(e) = vault::seal_bytes_to_file(key, bytes, &dst) {
            let _ = fs::remove_file(&dst);
            return Err(e);
        }
    } else {
        fs::write(&dst, bytes)?;
    }
    Ok((name.to_string(), ext, stored, size, encrypted))
}

pub fn remove_stored_file(base_dir: &Path, stored_name: &str) {
    if !stored_name.is_empty() && !stored_name.contains('/') && !stored_name.contains('\\') {
        let _ = fs::remove_file(attachments_dir(base_dir).join(stored_name));
    }
}

/// Read raw decrypted bytes of an attachment (capped at `max_bytes`).
pub fn read_bytes(
    base_dir: &Path,
    stored_name: &str,
    encrypted: bool,
    vault_key: Option<&[u8; 32]>,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let path = attachments_dir(base_dir).join(stored_name);
    if encrypted {
        let key = vault_key.ok_or("Vault terkunci.")?;
        vault::open_file_to_vec(key, &path, max_bytes)
    } else {
        let meta = fs::metadata(&path)?;
        if meta.len() as usize > max_bytes {
            return Err("Ukuran file melebihi batas pratinjau.".into());
        }
        Ok(fs::read(&path)?)
    }
}

/// Decrypt a Vault attachment to a safe temporary path (caller should clean or lock clears `vault_tmp`).
pub fn materialize_for_open(
    base_dir: &Path,
    stored_name: &str,
    display_name: &str,
    encrypted: bool,
    vault_key: Option<&[u8; 32]>,
) -> Result<PathBuf> {
    let src = attachments_dir(base_dir).join(stored_name);
    if !encrypted {
        return Ok(src);
    }
    let key = vault_key.ok_or("Vault terkunci.")?;
    let safe_name: String = display_name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let dst = vault_temp_dir(base_dir).join(format!("{}-{safe_name}", std::process::id()));
    vault::open_file_to_path(key, &src, &dst)?;
    Ok(dst)
}

/// Pure-Rust PNG decoder using `png` crate + simple downscale to keep UI RAM crisp & bounded.
pub fn decode_png_rgba(bytes: &[u8], max_dim: u32) -> Option<DecodedImage> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let raw = &buf[..info.buffer_size()];
    let (w, h) = (info.width, info.height);
    if w == 0 || h == 0 {
        return None;
    }
    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((w as usize) * (h as usize) * 4);
            for p in raw.chunks_exact(3) {
                out.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((w as usize) * (h as usize) * 4);
            for p in raw.chunks_exact(2) {
                out.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((w as usize) * (h as usize) * 4);
            for &g in raw {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        _ => return None,
    };
    Some(downscale_rgba(w, h, rgba, max_dim))
}

fn downscale_rgba(w: u32, h: u32, rgba: Vec<u8>, max_dim: u32) -> DecodedImage {
    if max_dim == 0 || (w <= max_dim && h <= max_dim) {
        return DecodedImage { width: w, height: h, rgba };
    }
    let scale = (max_dim as f32 / w.max(h) as f32).min(1.0);
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
    for dy in 0..nh {
        let sy = ((dy as f64 * h as f64) / nh as f64) as u32;
        let sy = sy.min(h - 1);
        for dx in 0..nw {
            let sx = ((dx as f64 * w as f64) / nw as f64) as u32;
            let sx = sx.min(w - 1);
            let si = ((sy as usize) * (w as usize) + (sx as usize)) * 4;
            let di = ((dy as usize) * (nw as usize) + (dx as usize)) * 4;
            out[di..di + 4].copy_from_slice(&rgba[si..si + 4]);
        }
    }
    DecodedImage { width: nw, height: nh, rgba: out }
}

pub fn encode_rgba_png(w: u32, h: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(rgba)?;
    }
    Ok(out)
}

/// Convert raw Windows `CF_DIB` (`BITMAPINFOHEADER` 24/32-bpp) bytes to RGBA PNG.
pub fn dib_to_png(dib: &[u8]) -> Result<Vec<u8>> {
    if dib.len() < 40 {
        return Err("Data gambar clipboard tidak valid.".into());
    }
    let hdr_size = u32::from_le_bytes(dib[0..4].try_into()?) as usize;
    let width = i32::from_le_bytes(dib[4..8].try_into()?);
    let height = i32::from_le_bytes(dib[8..12].try_into()?);
    let bit_count = u16::from_le_bytes(dib[14..16].try_into()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into()?) as usize;
    if width <= 0 || height == 0 || width > 8192 || height.abs() > 8192 {
        return Err("Dimensi gambar clipboard tidak didukung.".into());
    }
    let top_down = height < 0;
    let w = width as u32;
    let h = height.unsigned_abs();
    let extra_masks = if compression == 3 && hdr_size == 40 { 12 } else { 0 };
    let palette_bytes = clr_used * 4;
    let offset = hdr_size + extra_masks + palette_bytes;
    if offset >= dib.len() {
        return Err("Header gambar clipboard rusak.".into());
    }
    let px_data = &dib[offset..];
    let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
    match bit_count {
        32 => {
            let stride = (w as usize) * 4;
            if px_data.len() < stride * (h as usize) {
                return Err("Ukuran bitmap 32-bit tidak lengkap.".into());
            }
            for y in 0..h {
                let sy = if top_down { y } else { h - 1 - y };
                let src_row = &px_data[(sy as usize) * stride..(sy as usize + 1) * stride];
                let dst_row = &mut rgba[(y as usize) * stride..(y as usize + 1) * stride];
                for x in 0..(w as usize) {
                    let s = x * 4;
                    dst_row[s] = src_row[s + 2];
                    dst_row[s + 1] = src_row[s + 1];
                    dst_row[s + 2] = src_row[s];
                    dst_row[s + 3] = 255;
                }
            }
        }
        24 => {
            let stride = ((w as usize) * 3 + 3) & !3;
            if px_data.len() < stride * (h as usize) {
                return Err("Ukuran bitmap 24-bit tidak lengkap.".into());
            }
            for y in 0..h {
                let sy = if top_down { y } else { h - 1 - y };
                let src_row = &px_data[(sy as usize) * stride..(sy as usize) * stride + (w as usize) * 3];
                let dst_row = &mut rgba[(y as usize) * (w as usize) * 4..(y as usize + 1) * (w as usize) * 4];
                for x in 0..(w as usize) {
                    dst_row[x * 4] = src_row[x * 3 + 2];
                    dst_row[x * 4 + 1] = src_row[x * 3 + 1];
                    dst_row[x * 4 + 2] = src_row[x * 3];
                    dst_row[x * 4 + 3] = 255;
                }
            }
        }
        _ => return Err(format!("Format gambar clipboard {bit_count}-bit belum didukung.").into()),
    }
    encode_rgba_png(w, h, &rgba)
}

/// Convert RGBA pixels to a standard Windows `CF_DIB` buffer (32-bpp bottom-up BGRA).
pub fn rgba_to_dib(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = (w as usize) * 4;
    let mut out = Vec::with_capacity(40 + stride * (h as usize));
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    out.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&((stride * h as usize) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for y in (0..h).rev() {
        let row = &rgba[(y as usize) * stride..(y as usize + 1) * stride];
        for p in row.chunks_exact(4) {
            out.push(p[2]);
            out.push(p[1]);
            out.push(p[0]);
            out.push(p[3]);
        }
    }
    out
}

/// Decode XML entities and extract text nodes `<{tag}>...</{tag}>` cleanly.
pub fn extract_xml_tag_text(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find(&open) {
        let start = pos + rel;
        let after = start + open.len();
        let next_ch = xml.as_bytes().get(after).copied();
        if next_ch != Some(b'>') && next_ch != Some(b' ') {
            pos = after;
            continue;
        }
        let Some(gt) = xml[after..].find('>') else {
            break;
        };
        let content_start = after + gt + 1;
        let Some(end_rel) = xml[content_start..].find(&close) else {
            break;
        };
        let raw = &xml[content_start..content_start + end_rel];
        let decoded = raw
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'");
        let clean = decoded.trim();
        if !clean.is_empty() {
            out.push(clean.to_string());
        }
        pos = content_start + end_rel + close.len();
    }
    out
}

fn system_tar() -> PathBuf {
    if let Ok(root) = std::env::var("SystemRoot") {
        let p = PathBuf::from(root).join("System32").join("tar.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("tar.exe")
}

/// Extract visual thumbnail and slide/paragraph text from OOXML (`.pptx`, `.docx`, `.xlsx`) via built-in `tar.exe`.
pub fn extract_office_preview(path: &Path, ext: &str) -> (Option<DecodedImage>, String) {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    use std::os::windows::process::CommandExt;
    let tar = system_tar();
    let list_out = Command::new(&tar)
        .args(["-tf"])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(list_out) = list_out else {
        return (None, String::new());
    };
    if !list_out.status.success() {
        return (None, String::new());
    }
    let list_str = String::from_utf8_lossy(&list_out.stdout);
    let entries: Vec<&str> = list_str.lines().map(str::trim).collect();

    let extract_entry = |entry: &str| -> Option<Vec<u8>> {
        let o = Command::new(&tar)
            .args(["-xOf"])
            .arg(path)
            .arg(entry)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if o.status.success() && !o.stdout.is_empty() {
            Some(o.stdout)
        } else {
            None
        }
    };

    // Embedded cover thumbnail (PowerPoint / Word / Excel save this automatically).
    let thumb = entries
        .iter()
        .find(|e| e.eq_ignore_ascii_case("docProps/thumbnail.jpeg") || e.eq_ignore_ascii_case("docProps/thumbnail.png"))
        .and_then(|e| extract_entry(e))
        .and_then(|b| decode_image_rgba(&b, 960));

    let mut text = String::new();
    match ext {
        "pptx" => {
            let mut slides: Vec<(usize, &str)> = entries
                .iter()
                .filter_map(|e| {
                    let rest = e.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?;
                    let num = rest.parse::<usize>().ok()?;
                    Some((num, *e))
                })
                .collect();
            slides.sort_by_key(|(n, _)| *n);
            for (n, entry) in slides.into_iter().take(40) {
                if let Some(bytes) = extract_entry(entry) {
                    let xml = String::from_utf8_lossy(&bytes);
                    let parts = extract_xml_tag_text(&xml, "a:t");
                    if !parts.is_empty() {
                        text.push_str(&format!("— Slide {n} —\n"));
                        text.push_str(&parts.join(" "));
                        text.push_str("\n\n");
                        if text.len() > MAX_TEXT_PREVIEW_BYTES {
                            text.truncate(MAX_TEXT_PREVIEW_BYTES);
                            break;
                        }
                    }
                }
            }
        }
        "docx" => {
            if let Some(bytes) = extract_entry("word/document.xml") {
                let xml = String::from_utf8_lossy(&bytes);
                let mut paras = Vec::new();
                let mut pos = 0;
                while let Some(rel) = xml[pos..].find("<w:p") {
                    let start = pos + rel;
                    let after = start + 4;
                    let nc = xml.as_bytes().get(after).copied();
                    if nc != Some(b'>') && nc != Some(b' ') {
                        pos = after;
                        continue;
                    }
                    let Some(end_rel) = xml[after..].find("</w:p>") else {
                        break;
                    };
                    let seg = &xml[start..after + end_rel];
                    let runs = extract_xml_tag_text(seg, "w:t");
                    if !runs.is_empty() {
                        paras.push(runs.join(""));
                    }
                    pos = after + end_rel + 6;
                    if paras.len() >= 400 {
                        break;
                    }
                }
                text = paras.join("\n\n");
                if text.len() > MAX_TEXT_PREVIEW_BYTES {
                    text.truncate(MAX_TEXT_PREVIEW_BYTES);
                }
            }
        }
        "xlsx" => {
            if let Some(bytes) = extract_entry("xl/sharedStrings.xml") {
                let xml = String::from_utf8_lossy(&bytes);
                let strs = extract_xml_tag_text(&xml, "t");
                if !strs.is_empty() {
                    text = strs.into_iter().take(300).collect::<Vec<_>>().join(" · ");
                }
            }
        }
        _ => {}
    }
    (thumb, text.trim().to_string())
}

pub fn decode_image_rgba(bytes: &[u8], max_dim: u32) -> Option<DecodedImage> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && let Some(img) = decode_png_rgba(bytes, max_dim)
    {
        return Some(img);
    }
    #[cfg(not(feature = "ui-test"))]
    {
        win::gdiplus_decode_rgba(bytes, max_dim)
    }
    #[cfg(feature = "ui-test")]
    {
        let _ = max_dim;
        None
    }
}

pub fn read_clipboard_image_png() -> Result<Option<Vec<u8>>> {
    #[cfg(not(feature = "ui-test"))]
    {
        win::read_clipboard_image_png()
    }
    #[cfg(feature = "ui-test")]
    {
        Ok(None)
    }
}

pub fn write_clipboard_image_png(png_bytes: &[u8]) -> Result<()> {
    #[cfg(not(feature = "ui-test"))]
    {
        win::write_clipboard_image_png(png_bytes)
    }
    #[cfg(feature = "ui-test")]
    {
        let _ = png_bytes;
        Ok(())
    }
}

pub fn shell_thumbnail_rgba(path: &Path, size: u32) -> Option<DecodedImage> {
    #[cfg(not(feature = "ui-test"))]
    {
        win::shell_thumbnail_rgba(path, size)
    }
    #[cfg(feature = "ui-test")]
    {
        let _ = (path, size);
        None
    }
}

/// Build an in-app preview for any attachment (images, text/code, PPTX/DOCX/XLSX, PDF/other via Shell thumbnail).
pub fn build_preview(
    base_dir: &Path,
    name: &str,
    ext: &str,
    stored_name: &str,
    size_bytes: u64,
    encrypted: bool,
    vault_key: Option<&[u8; 32]>,
) -> Result<PreviewResult> {
    let badge = if ext.is_empty() {
        "FILE".to_string()
    } else {
        ext.to_ascii_uppercase()
    };
    let subtitle = format!(
        "{} · {}{}",
        badge,
        format_size(size_bytes),
        if encrypted { " · Terenkripsi di Vault" } else { "" }
    );

    if is_image_ext(ext) {
        let bytes = read_bytes(base_dir, stored_name, encrypted, vault_key, MAX_PREVIEW_MEM_BYTES)?;
        let image = decode_image_rgba(&bytes, 1280);
        return Ok(PreviewResult {
            image,
            text: String::new(),
            subtitle,
            badge,
            is_image: true,
        });
    }

    if is_text_ext(ext) {
        let bytes = read_bytes(base_dir, stored_name, encrypted, vault_key, MAX_TEXT_PREVIEW_BYTES)?;
        let text = String::from_utf8_lossy(&bytes).to_string();
        return Ok(PreviewResult {
            image: None,
            text,
            subtitle,
            badge,
            is_image: false,
        });
    }

    // For Office/PDF/binary previews, materialize briefly if encrypted and wipe right after reading!
    let temp_created = encrypted;
    let work_path = materialize_for_open(base_dir, stored_name, name, encrypted, vault_key)?;
    let (image, text) = if matches!(ext, "pptx" | "docx" | "xlsx") {
        let (thumb, txt) = extract_office_preview(&work_path, ext);
        let img = thumb.or_else(|| shell_thumbnail_rgba(&work_path, 960));
        let final_txt = if txt.is_empty() {
            "Tidak ada teks yang bisa diekstrak. Klik \"Buka\" untuk membuka dokumen di aplikasi default Windows.".to_string()
        } else {
            txt
        };
        (img, final_txt)
    } else {
        let img = shell_thumbnail_rgba(&work_path, 960);
        let msg = if img.is_some() {
            if ext == "pdf" {
                "Pratinjau halaman pertama PDF dari Windows. Klik \"Buka\" untuk membaca seluruh halaman di viewer PDF default.".to_string()
            } else {
                "Pratinjau dari Windows. Klik \"Buka\" untuk membuka file lengkap di aplikasi default.".to_string()
            }
        } else {
            format!(
                "Windows belum memiliki pratinjau langsung untuk file .{}. Klik \"Buka\" untuk membuka file dengan aplikasi default.",
                if ext.is_empty() { "bin" } else { ext }
            )
        };
        (img, msg)
    };
    if temp_created {
        let _ = fs::remove_file(&work_path);
    }
    Ok(PreviewResult {
        image,
        text,
        subtitle,
        badge,
        is_image: false,
    })
}

#[cfg(not(feature = "ui-test"))]
mod win {
    use super::{DecodedImage, Result, dib_to_png, decode_png_rgba, downscale_rgba, rgba_to_dib};
    use std::{
        ffi::c_void,
        path::Path,
        ptr::{copy_nonoverlapping, null_mut},
    };
    use windows_sys::Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
            DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP,
        },
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
                OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
        },
    };

    const CF_DIB: u32 = 8;
    const COINIT_APARTMENTTHREADED: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        d1: u32,
        d2: u16,
        d3: u16,
        d4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Size {
        cx: i32,
        cy: i32,
    }

    #[repr(C)]
    struct GdiplusStartupInput {
        version: u32,
        debug_event_callback: usize,
        suppress_bg_thread: i32,
        suppress_ext_codecs: i32,
    }

    #[repr(C)]
    struct BitmapData {
        width: u32,
        height: u32,
        stride: i32,
        pixel_format: i32,
        scan0: *mut u8,
        reserved: usize,
    }

    #[repr(C)]
    struct GpRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }

    #[repr(C)]
    struct IShellItemImageFactoryVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_image: unsafe extern "system" fn(*mut c_void, Size, u32, *mut HBITMAP) -> i32,
    }

    #[repr(C)]
    struct IStreamVtbl {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, coinit: u32) -> i32;
        fn CoUninitialize();
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHCreateItemFromParsingName(
            psz_path: *const u16,
            pbc: *mut c_void,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn SHCreateMemStream(p_init: *const u8, cb_init: u32) -> *mut c_void;
    }

    #[link(name = "gdiplus")]
    unsafe extern "system" {
        fn GdiplusStartup(
            token: *mut usize,
            input: *const GdiplusStartupInput,
            output: *mut c_void,
        ) -> i32;
        fn GdiplusShutdown(token: usize);
        fn GdipCreateBitmapFromStream(stream: *mut c_void, bitmap: *mut *mut c_void) -> i32;
        fn GdipGetImageWidth(image: *mut c_void, width: *mut u32) -> i32;
        fn GdipGetImageHeight(image: *mut c_void, height: *mut u32) -> i32;
        fn GdipBitmapLockBits(
            bitmap: *mut c_void,
            rect: *const GpRect,
            flags: u32,
            format: i32,
            locked_data: *mut BitmapData,
        ) -> i32;
        fn GdipBitmapUnlockBits(bitmap: *mut c_void, locked_data: *mut BitmapData) -> i32;
        fn GdipDisposeImage(image: *mut c_void) -> i32;
    }

    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x26200A;
    const IMAGE_LOCK_MODE_READ: u32 = 1;
    const SIIGBF_BIGGERSIZEOK: u32 = 0x01;
    const SIIGBF_THUMBNAILONLY: u32 = 0x08;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn gdiplus_decode_rgba(bytes: &[u8], max_dim: u32) -> Option<DecodedImage> {
        unsafe {
            let mut token: usize = 0;
            let input = GdiplusStartupInput {
                version: 1,
                debug_event_callback: 0,
                suppress_bg_thread: 0,
                suppress_ext_codecs: 0,
            };
            if GdiplusStartup(&mut token, &input, null_mut()) != 0 {
                return None;
            }
            let stream = SHCreateMemStream(bytes.as_ptr(), bytes.len() as u32);
            if stream.is_null() {
                GdiplusShutdown(token);
                return None;
            }
            let mut bmp: *mut c_void = null_mut();
            let rc = GdipCreateBitmapFromStream(stream, &mut bmp);
            let svt = &*(*(stream as *const *const IStreamVtbl));
            let res = if rc == 0 && !bmp.is_null() {
                let (mut w, mut h) = (0u32, 0u32);
                GdipGetImageWidth(bmp, &mut w);
                GdipGetImageHeight(bmp, &mut h);
                let out = if w > 0 && h > 0 && w <= 8192 && h <= 8192 {
                    let rect = GpRect { x: 0, y: 0, width: w as i32, height: h as i32 };
                    let mut data = BitmapData {
                        width: 0,
                        height: 0,
                        stride: 0,
                        pixel_format: 0,
                        scan0: null_mut(),
                        reserved: 0,
                    };
                    if GdipBitmapLockBits(bmp, &rect, IMAGE_LOCK_MODE_READ, PIXEL_FORMAT_32BPP_ARGB, &mut data) == 0 {
                        let mut rgba = vec![0u8; (w as usize) * (h as usize) * 4];
                        let stride = data.stride.unsigned_abs() as usize;
                        for y in 0..(h as usize) {
                            let src_row = if data.stride >= 0 {
                                data.scan0.add(y * stride)
                            } else {
                                data.scan0.add((h as usize - 1 - y) * stride)
                            };
                            let src = std::slice::from_raw_parts(src_row, (w as usize) * 4);
                            let dst = &mut rgba[y * (w as usize) * 4..(y + 1) * (w as usize) * 4];
                            for x in 0..(w as usize) {
                                dst[x * 4] = src[x * 4 + 2];
                                dst[x * 4 + 1] = src[x * 4 + 1];
                                dst[x * 4 + 2] = src[x * 4];
                                dst[x * 4 + 3] = src[x * 4 + 3];
                            }
                        }
                        GdipBitmapUnlockBits(bmp, &mut data);
                        Some(downscale_rgba(w, h, rgba, max_dim))
                    } else {
                        None
                    }
                } else {
                    None
                };
                GdipDisposeImage(bmp);
                out
            } else {
                None
            };
            (svt.release)(stream);
            GdiplusShutdown(token);
            res
        }
    }

    pub fn shell_thumbnail_rgba(path: &Path, size: u32) -> Option<DecodedImage> {
        let iid = Guid {
            d1: 0xbcc1_8b79,
            d2: 0xba16,
            d3: 0x442f,
            d4: [0x80, 0xc4, 0x8a, 0x59, 0xc3, 0x0c, 0x46, 0x3b],
        };
        let wpath = wide(&path.to_string_lossy());
        unsafe {
            let co_rc = CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
            let mut factory: *mut c_void = null_mut();
            let hr = SHCreateItemFromParsingName(wpath.as_ptr(), null_mut(), &iid, &mut factory);
            let res = if hr >= 0 && !factory.is_null() {
                let vt = &*(*(factory as *const *const IShellItemImageFactoryVtbl));
                let mut hbmp: HBITMAP = null_mut();
                let sz = Size { cx: size as i32, cy: size as i32 };
                let ok = (vt.get_image)(factory, sz, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK, &mut hbmp) >= 0
                    && !hbmp.is_null();
                let img = if ok {
                    let out = hbitmap_to_rgba(hbmp);
                    DeleteObject(hbmp as *mut c_void);
                    out
                } else {
                    None
                };
                (vt.release)(factory);
                img
            } else {
                None
            };
            if co_rc >= 0 {
                CoUninitialize();
            }
            res
        }
    }

    unsafe fn hbitmap_to_rgba(hbmp: HBITMAP) -> Option<DecodedImage> {
        unsafe {
            let mut bm: BITMAP = std::mem::zeroed();
            if GetObjectW(hbmp as *mut c_void, std::mem::size_of::<BITMAP>() as i32, &mut bm as *mut _ as *mut c_void) == 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth.max(0) as u32, bm.bmHeight.max(0) as u32);
            if w == 0 || h == 0 || w > 4096 || h > 4096 {
                return None;
            }
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w as i32;
            bi.bmiHeader.biHeight = -(h as i32); // top-down
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            bi.bmiHeader.biCompression = BI_RGB;
            let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
            let hdc = CreateCompatibleDC(null_mut());
            if hdc.is_null() {
                return None;
            }
            let lines = GetDIBits(
                hdc,
                hbmp,
                0,
                h,
                bgra.as_mut_ptr() as *mut c_void,
                &mut bi,
                DIB_RGB_COLORS,
            );
            DeleteDC(hdc);
            if lines == 0 {
                return None;
            }
            for p in bgra.chunks_exact_mut(4) {
                p.swap(0, 2);
                if p[3] == 0 {
                    p[3] = 255;
                }
            }
            Some(DecodedImage { width: w, height: h, rgba: bgra })
        }
    }

    pub fn read_clipboard_image_png() -> Result<Option<Vec<u8>>> {
        let png_fmt_name = wide("PNG");
        unsafe {
            let png_fmt = RegisterClipboardFormatW(png_fmt_name.as_ptr());
            let has_png = png_fmt != 0 && IsClipboardFormatAvailable(png_fmt) != 0;
            let has_dib = IsClipboardFormatAvailable(CF_DIB) != 0;
            if !has_png && !has_dib {
                return Ok(None);
            }
            if OpenClipboard(null_mut()) == 0 {
                return Err("Clipboard sedang dipakai aplikasi lain.".into());
            }
            let res = if has_png {
                let h = GetClipboardData(png_fmt);
                copy_hglobal(h).map(Some)
            } else {
                let h = GetClipboardData(CF_DIB);
                match copy_hglobal(h) {
                    Ok(dib) => dib_to_png(&dib).map(Some),
                    Err(e) => Err(e),
                }
            };
            CloseClipboard();
            res
        }
    }

    unsafe fn copy_hglobal(h: *mut c_void) -> Result<Vec<u8>> {
        if h.is_null() {
            return Err("Data clipboard kosong.".into());
        }
        unsafe {
            let sz = GlobalSize(h);
            if sz == 0 || sz > 64 * 1024 * 1024 {
                return Err("Ukuran gambar clipboard tidak valid.".into());
            }
            let ptr = GlobalLock(h) as *const u8;
            if ptr.is_null() {
                return Err("Gagal membaca memori clipboard.".into());
            }
            let mut out = vec![0u8; sz];
            copy_nonoverlapping(ptr, out.as_mut_ptr(), sz);
            GlobalUnlock(h);
            Ok(out)
        }
    }

    pub fn write_clipboard_image_png(png_bytes: &[u8]) -> Result<()> {
        let img = decode_png_rgba(png_bytes, 0)
            .ok_or("Gagal mengolah gambar untuk disalin ke clipboard.")?;
        let dib = rgba_to_dib(img.width, img.height, &img.rgba);
        let png_fmt_name = wide("PNG");
        unsafe {
            let png_fmt = RegisterClipboardFormatW(png_fmt_name.as_ptr());
            if OpenClipboard(null_mut()) == 0 {
                return Err("Clipboard sedang dipakai aplikasi lain.".into());
            }
            EmptyClipboard();
            let put = |fmt: u32, data: &[u8]| -> bool {
                let h = GlobalAlloc(GMEM_MOVEABLE, data.len());
                if h.is_null() {
                    return false;
                }
                let p = GlobalLock(h) as *mut u8;
                if p.is_null() {
                    return false;
                }
                copy_nonoverlapping(data.as_ptr(), p, data.len());
                GlobalUnlock(h);
                !SetClipboardData(fmt, h).is_null()
            };
            let ok_dib = put(CF_DIB, &dib);
            let ok_png = if png_fmt != 0 { put(png_fmt, png_bytes) } else { false };
            CloseClipboard();
            if !ok_dib && !ok_png {
                return Err("Gagal menyalin gambar ke clipboard.".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_text_and_dib_png_roundtrip() {
        let xml = r#"<a:p><a:r><a:t>Halo &amp; Dunia</a:t></a:r><a:r><a:t>Slide 1</a:t></a:r></a:p>"#;
        assert_eq!(extract_xml_tag_text(xml, "a:t"), vec!["Halo & Dunia", "Slide 1"]);

        let rgba = [255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255];
        let dib = rgba_to_dib(2, 2, &rgba);
        let png = dib_to_png(&dib).unwrap();
        let dec = decode_png_rgba(&png, 0).unwrap();
        assert_eq!((dec.width, dec.height), (2, 2));
        assert_eq!(dec.rgba, rgba);
        assert_eq!(format_size(100 * 1024 * 1024), "100.0 MB");
    }
}
