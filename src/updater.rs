// GitHub Releases auto-updater (zero extra crates; uses Windows curl.exe + PowerShell JSON/SHA-256).
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
};

#[cfg(not(feature = "ui-test"))]
use std::os::windows::process::CommandExt;

#[cfg(not(feature = "ui-test"))]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub exe_url: String,
    pub sha_url: String,
    pub exe_size: u64,
}

#[derive(Clone, Debug)]
pub enum UpdateEvent {
    UpToDate(String),
    Available(UpdateInfo),
    Progress { downloaded: u64, total: u64 },
    Verifying(String),
    Installing(String),
    Error(String),
}

pub fn format_download_progress(downloaded: u64, total: u64) -> (f32, String) {
    let mb = 1024.0 * 1024.0;
    let dl_mb = downloaded as f64 / mb;
    if total > 0 {
        let tot_mb = total as f64 / mb;
        let ratio = (downloaded as f64 / total as f64).clamp(0.0, 1.0) as f32;
        let pct = (ratio * 100.0).round() as i32;
        (
            ratio,
            format!("Mengunduh: {dl_mb:.1} / {tot_mb:.1} MB ({pct}%)"),
        )
    } else {
        (0.0, format!("Mengunduh: {dl_mb:.1} MB…"))
    }
}

pub fn valid_repo(repo: &str) -> bool {
    let r = repo.trim();
    let Some((owner, name)) = r.split_once('/') else {
        return false;
    };
    if owner.is_empty() || name.is_empty() || name.contains('/') {
        return false;
    }
    let ok = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    ok(owner) && ok(name)
}

pub fn valid_github_asset_url(url: &str) -> bool {
    let u = url.trim();
    u.starts_with("https://github.com/") || u.starts_with("https://objects.githubusercontent.com/")
}

pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    let clean = raw.trim().trim_start_matches(['v', 'V']);
    let mut parts = clean.split(['.', '-', '+']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

pub fn parse_sha256_text(text: &str) -> Option<String> {
    let tok = text
        .split_whitespace()
        .find(|t| t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(tok.to_ascii_lowercase())
}

#[cfg(feature = "ui-test")]
pub fn spawn_check(_repo: String) -> Receiver<UpdateEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(UpdateEvent::UpToDate(APP_VERSION.to_string()));
    rx
}

#[cfg(feature = "ui-test")]
pub fn spawn_install(_info: UpdateInfo, _data_dir: PathBuf) -> Receiver<UpdateEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(UpdateEvent::Error("Mode uji UI.".into()));
    rx
}

#[cfg(not(feature = "ui-test"))]
pub fn spawn_check(repo: String) -> Receiver<UpdateEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let ev = match check_latest(&repo) {
            Ok(Some(info)) => UpdateEvent::Available(info),
            Ok(None) => UpdateEvent::UpToDate(APP_VERSION.to_string()),
            Err(msg) => UpdateEvent::Error(msg),
        };
        let _ = tx.send(ev);
    });
    rx
}

#[cfg(not(feature = "ui-test"))]
fn check_latest(repo: &str) -> Result<Option<UpdateInfo>, String> {
    let repo = repo.trim();
    if !valid_repo(repo) {
        return Err("Format repo GitHub tidak valid (harus owner/repo).".into());
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let script = format!(
        "$ErrorActionPreference='Stop'; \
         [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; \
         $r = Invoke-RestMethod -Uri '{url}' -Headers @{{'User-Agent'='Sorela/{APP_VERSION}';'Accept'='application/vnd.github+json'}} -TimeoutSec 12; \
         $exeAsset = ($r.assets | Where-Object {{ $_.name -eq 'Sorela.exe' }} | Select-Object -First 1); \
         $exe = $exeAsset.browser_download_url; \
         $size = if ($exeAsset.size) {{ [int64]$exeAsset.size }} else {{ 0 }}; \
         $sha = ($r.assets | Where-Object {{ $_.name -eq 'Sorela.exe.sha256' }} | Select-Object -First 1).browser_download_url; \
         Write-Output (\"$($r.tag_name)|$exe|$sha|$size\")"
    );
    let out = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|_| "Tidak dapat menjalankan pengecekan update.".to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("404") || err.contains("Not Found") {
            return Err("Belum ada rilis di repo GitHub.".into());
        }
        return Err("Gagal menghubungi GitHub (periksa koneksi internet).".into());
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let mut cols = line.split('|');
    let tag = cols.next().unwrap_or("").trim();
    let exe_url = cols.next().unwrap_or("").trim();
    let sha_url = cols.next().unwrap_or("").trim();
    let exe_size: u64 = cols.next().unwrap_or("0").trim().parse().unwrap_or(0);
    if tag.is_empty() {
        return Err("Respons rilis GitHub tidak lengkap.".into());
    }
    if !is_newer(tag, APP_VERSION) {
        return Ok(None);
    }
    if !valid_github_asset_url(exe_url) || !valid_github_asset_url(sha_url) {
        return Err("Aset Sorela.exe atau Sorela.exe.sha256 belum tersedia di rilis terbaru.".into());
    }
    Ok(Some(UpdateInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        exe_url: exe_url.to_string(),
        sha_url: sha_url.to_string(),
        exe_size,
    }))
}

#[cfg(not(feature = "ui-test"))]
pub fn spawn_install(info: UpdateInfo, data_dir: PathBuf) -> Receiver<UpdateEvent> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        match download_and_launch_swap(&info, &data_dir, &tx) {
            Ok(()) => {
                let _ = tx.send(UpdateEvent::Installing(info.version));
            }
            Err(msg) => {
                let _ = tx.send(UpdateEvent::Error(msg));
            }
        }
    });
    rx
}

#[cfg(not(feature = "ui-test"))]
fn download_and_launch_swap(
    info: &UpdateInfo,
    data_dir: &Path,
    tx: &mpsc::Sender<UpdateEvent>,
) -> Result<(), String> {
    if !valid_github_asset_url(&info.exe_url) || !valid_github_asset_url(&info.sha_url) {
        return Err("URL unduhan update tidak valid.".into());
    }
    let stage_dir = data_dir.join("update");
    std::fs::create_dir_all(&stage_dir).map_err(|_| "Gagal menyiapkan folder update.".to_string())?;
    let new_exe = stage_dir.join("Sorela.new.exe");
    let sha_file = stage_dir.join("Sorela.exe.sha256");

    let curl = Path::new(r"C:\Windows\System32\curl.exe");
    let dl_sha = Command::new(curl)
        .args(["-fsSL", "--max-time", "30", "-o"])
        .arg(&sha_file)
        .arg(&info.sha_url)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|_| "Gagal mengunduh checksum SHA-256.".to_string())?;
    if !dl_sha.success() {
        return Err("Gagal mengunduh file checksum dari GitHub.".into());
    }
    let sha_raw =
        std::fs::read_to_string(&sha_file).map_err(|_| "File checksum tidak terbaca.".to_string())?;
    let expected =
        parse_sha256_text(&sha_raw).ok_or_else(|| "Format checksum SHA-256 tidak valid.".to_string())?;

    let _ = std::fs::remove_file(&new_exe);
    let _ = tx.send(UpdateEvent::Progress {
        downloaded: 0,
        total: info.exe_size,
    });
    let mut child = Command::new(curl)
        .args(["-fsSL", "--max-time", "360", "-o"])
        .arg(&new_exe)
        .arg(&info.exe_url)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "Gagal mengunduh binary update.".to_string())?;
    let mut last_sent = 0u64;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                let cur = std::fs::metadata(&new_exe).map(|m| m.len()).unwrap_or(0);
                if cur != last_sent {
                    last_sent = cur;
                    let _ = tx.send(UpdateEvent::Progress {
                        downloaded: cur,
                        total: info.exe_size,
                    });
                }
                thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(_) => return Err("Gagal memantau proses unduhan update.".to_string()),
        }
    };
    if !status.success() {
        let _ = std::fs::remove_file(&new_exe);
        return Err("Gagal mengunduh Sorela.exe terbaru.".into());
    }
    let final_size = std::fs::metadata(&new_exe)
        .map(|m| m.len())
        .unwrap_or(info.exe_size);
    let _ = tx.send(UpdateEvent::Progress {
        downloaded: final_size,
        total: info.exe_size.max(final_size),
    });
    let _ = tx.send(UpdateEvent::Verifying(info.version.clone()));

    let hash_out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash",
                new_exe.to_string_lossy().replace('\'', "''")
            ),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|_| "Gagal memverifikasi SHA-256.".to_string())?;
    let actual = String::from_utf8_lossy(&hash_out.stdout)
        .trim()
        .to_ascii_lowercase();
    if actual != expected {
        let _ = std::fs::remove_file(&new_exe);
        return Err("Verifikasi SHA-256 gagal. File update dibatalkan.".into());
    }

    let target_exe = std::env::current_exe().map_err(|_| "Lokasi Sorela.exe tidak terbaca.".to_string())?;
    let pid = std::process::id();
    let script_path = stage_dir.join("apply-update.ps1");
    let script = build_swap_script(pid, &new_exe, &sha_file, &target_exe);
    std::fs::write(&script_path, script)
        .map_err(|_| "Gagal membuat skrip pembaruan.".to_string())?;

    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "Gagal menjalankan pembaruan otomatis.".to_string())?;
    Ok(())
}

fn build_swap_script(pid: u32, new_exe: &Path, sha_file: &Path, target_exe: &Path) -> String {
    let escape_ps = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let target_dir = target_exe.parent().unwrap_or_else(|| Path::new("."));
    format!(
        "$ErrorActionPreference='SilentlyContinue'\r\n\
         $copied = $false\r\n\
         try {{\r\n\
           for ($i = 0; $i -lt 40; $i++) {{\r\n\
             if (-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{ break }}\r\n\
             Start-Sleep -Milliseconds 250\r\n\
           }}\r\n\
           Start-Sleep -Milliseconds 300\r\n\
           for ($r = 0; $r -lt 15; $r++) {{\r\n\
             try {{\r\n\
               Copy-Item -LiteralPath '{new}' -Destination '{dst}' -Force -ErrorAction Stop\r\n\
               $copied = $true\r\n\
               break\r\n\
             }} catch {{\r\n\
               Start-Sleep -Milliseconds 300\r\n\
             }}\r\n\
           }}\r\n\
           if ($copied) {{\r\n\
             Remove-Item -LiteralPath '{new}' -Force\r\n\
             Remove-Item -LiteralPath '{sha}' -Force\r\n\
           }}\r\n\
         }} finally {{\r\n\
           Start-Process -FilePath '{dst}' -WorkingDirectory '{dir}'\r\n\
         }}\r\n",
        pid = pid,
        new = escape_ps(new_exe),
        dst = escape_ps(target_exe),
        sha = escape_ps(sha_file),
        dir = escape_ps(target_dir),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_repo_url_and_sha_validation() {
        assert_eq!(parse_semver("v0.7.1"), Some((0, 7, 1)));
        assert_eq!(parse_semver("1.2"), Some((1, 2, 0)));
        assert!(is_newer("v0.7.1", "0.7.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("v0.7.0", "0.7.0"));
        assert!(!is_newer("v0.6.9", "0.7.0"));

        assert!(valid_repo("NatanaelWT/Sorela"));
        assert!(!valid_repo("bad repo/name"));
        assert!(!valid_repo("a/b/c"));
        assert!(!valid_repo("https://github.com/a/b"));

        assert!(valid_github_asset_url("https://github.com/NatanaelWT/Sorela/releases/download/v0.7.0/Sorela.exe"));
        assert!(!valid_github_asset_url("http://github.com/a/b"));
        assert!(!valid_github_asset_url("https://evil.example/Sorela.exe"));

        let h = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(parse_sha256_text(&format!("{h}  Sorela.exe\n")), Some(h.to_string()));
        assert!(parse_sha256_text("not-a-hash").is_none());

        let s = build_swap_script(
            42,
            Path::new(r"C:\Data\Sorela.new.exe"),
            Path::new(r"C:\Data\Sorela.exe.sha256"),
            Path::new(r"C:\App's\Sorela.exe"),
        );
        assert!(s.contains("Get-Process -Id 42"));
        assert!(s.contains("for ($r = 0; $r -lt 15; $r++)"));
        assert!(s.contains("if ($copied)"));
        assert!(s.contains("finally {"));
        assert!(s.contains(r"Start-Process -FilePath 'C:\App''s\Sorela.exe' -WorkingDirectory 'C:\App''s'"));

        let (r0, t0) = format_download_progress(0, 0);
        assert_eq!(r0, 0.0);
        assert_eq!(t0, "Mengunduh: 0.0 MB…");
        let (r1, t1) = format_download_progress(16 * 1024 * 1024, 32 * 1024 * 1024);
        assert!((r1 - 0.5).abs() < 0.001);
        assert_eq!(t1, "Mengunduh: 16.0 / 32.0 MB (50%)");
        let (r2, t2) = format_download_progress(40 * 1024 * 1024, 32 * 1024 * 1024);
        assert_eq!(r2, 1.0);
        assert!(t2.contains("(100%)"));
    }
}
