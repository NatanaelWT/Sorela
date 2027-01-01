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
#[cfg(not(feature = "ui-test"))]
const NETWORK_SERVICE_SCRIPT: &str = include_str!("../scripts/network-service.ps1");

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub exe_url: String,
    pub sha_url: String,
    pub exe_size: u64,
    pub service_exe_url: Option<String>,
    pub service_sha_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ServiceStage {
    exe: PathBuf,
    sha: PathBuf,
    script: PathBuf,
    expected_hash: String,
    owner_sid: String,
}

pub fn service_binary_installed() -> bool {
    installed_service_exe().is_file()
}

fn installed_service_exe() -> PathBuf {
    std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
        .join(r"Sorela\NetworkService\sorela-network-service.exe")
}

pub fn valid_owner_sid(sid: &str) -> bool {
    let s = sid.trim();
    if !(s.starts_with("S-1-5-21-") || s.starts_with("S-1-12-1-")) {
        return false;
    }
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() >= 8
        && parts
            .iter()
            .skip(1)
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

pub fn find_bundled_service() -> Option<(PathBuf, PathBuf)> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let candidates = [exe_dir.join("network-service"), exe_dir];
    for dir in candidates {
        let exe = dir.join("sorela-network-service.exe");
        let sha = dir.join("sorela-network-service.exe.sha256");
        if exe.is_file() && sha.is_file() {
            return Some((exe, sha));
        }
    }
    None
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

#[cfg(feature = "ui-test")]
pub fn spawn_service_update(
    _data_dir: PathBuf,
    _owner_sid: String,
    _update_required: bool,
) -> Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::channel();
    let _ = tx.send(Ok("Simulasi pembaruan layanan selesai.".into()));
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
fn curl_path() -> PathBuf {
    if let Some(root) = std::env::var_os("SystemRoot") {
        let p = PathBuf::from(root).join("System32").join("curl.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from(r"C:\Windows\System32\curl.exe")
}

#[cfg(not(feature = "ui-test"))]
struct ChildGuard(Option<std::process::Child>);
#[cfg(not(feature = "ui-test"))]
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(not(feature = "ui-test"))]
fn check_latest(repo: &str) -> Result<Option<UpdateInfo>, String> {
    let repo = repo.trim();
    if !valid_repo(repo) {
        return Err("Format repo GitHub tidak valid (harus owner/repo).".into());
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let ua = format!("User-Agent: Sorela/{APP_VERSION}");
    let out = Command::new(curl_path())
        .args([
            "-sS",
            "-L",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "8",
            "--max-time",
            "15",
            "-w",
            "\n%{http_code}",
            "-H",
            &ua,
            "-H",
            "Accept: application/vnd.github+json",
            &url,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|_| "Tidak dapat menjalankan pengecekan update.".to_string())?;
    if !out.status.success() {
        return Err("Gagal menghubungi GitHub (periksa koneksi internet).".into());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code_str) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
    let http_code: u16 = code_str.trim().parse().unwrap_or(0);
    if http_code == 404 {
        return Err("Belum ada rilis di repo GitHub.".into());
    }
    if !(200..300).contains(&http_code) {
        return Err(format!("GitHub mengembalikan HTTP {http_code}."));
    }
    let v: serde_json::Value =
        serde_json::from_str(body).map_err(|_| "Respons rilis GitHub tidak valid.".to_string())?;
    let tag = v.get("tag_name").and_then(|x| x.as_str()).unwrap_or("").trim();
    if tag.is_empty() {
        return Err("Respons rilis GitHub tidak lengkap.".into());
    }
    if !is_newer(tag, APP_VERSION) {
        return Ok(None);
    }
    let mut exe_url = String::new();
    let mut exe_size = 0u64;
    let mut sha_url = String::new();
    let mut svc_exe_url = String::new();
    let mut svc_sha_url = String::new();
    if let Some(assets) = v.get("assets").and_then(|x| x.as_array()) {
        for a in assets {
            let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let dl = a
                .get("browser_download_url")
                .and_then(|x| x.as_str())
                .unwrap_or("");
            if name == "Sorela.exe" && exe_url.is_empty() {
                exe_url = dl.to_string();
                exe_size = a.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
            } else if name == "Sorela.exe.sha256" && sha_url.is_empty() {
                sha_url = dl.to_string();
            } else if name == "sorela-network-service.exe" && svc_exe_url.is_empty() {
                svc_exe_url = dl.to_string();
            } else if name == "sorela-network-service.exe.sha256" && svc_sha_url.is_empty() {
                svc_sha_url = dl.to_string();
            }
        }
    }
    if !valid_github_asset_url(&exe_url) || !valid_github_asset_url(&sha_url) {
        return Err("Aset Sorela.exe atau Sorela.exe.sha256 belum tersedia di rilis terbaru.".into());
    }
    let (service_exe_url, service_sha_url) =
        if valid_github_asset_url(&svc_exe_url) && valid_github_asset_url(&svc_sha_url) {
            (Some(svc_exe_url), Some(svc_sha_url))
        } else {
            (None, None)
        };
    Ok(Some(UpdateInfo {
        version: tag.trim_start_matches(['v', 'V']).to_string(),
        exe_url,
        sha_url,
        exe_size,
        service_exe_url,
        service_sha_url,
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

    let curl = curl_path();
    let dl_sha = Command::new(&curl)
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "-o",
        ])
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
    let child = Command::new(&curl)
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "360",
            "-o",
        ])
        .arg(&new_exe)
        .arg(&info.exe_url)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "Gagal mengunduh binary update.".to_string())?;
    let mut guard = ChildGuard(Some(child));
    let mut last_sent = 0u64;
    let status = loop {
        match guard.0.as_mut().unwrap().try_wait() {
            Ok(Some(st)) => {
                let _ = guard.0.take();
                break st;
            }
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
            Err(_) => {
                let _ = std::fs::remove_file(&new_exe);
                return Err("Gagal memantau proses unduhan update.".to_string());
            }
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
    let svc_stage = match (&info.service_exe_url, &info.service_sha_url) {
        (Some(svc_url), Some(svc_sha_url))
            if valid_github_asset_url(svc_url) && valid_github_asset_url(svc_sha_url) =>
        {
            download_and_verify_service(&curl, &stage_dir, svc_url, svc_sha_url).ok()
        }
        _ => None,
    };

    let pid = std::process::id();
    let script_path = stage_dir.join("apply-update.ps1");
    let script = build_swap_script(pid, &new_exe, &sha_file, &target_exe, svc_stage.as_ref());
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

#[cfg(not(feature = "ui-test"))]
fn verify_sha256(file: &Path, sha_file: &Path) -> Result<String, String> {
    let sha_raw = std::fs::read_to_string(sha_file)
        .map_err(|_| "File checksum layanan tidak terbaca.".to_string())?;
    let expected = parse_sha256_text(&sha_raw)
        .ok_or_else(|| "Format checksum SHA-256 layanan tidak valid.".to_string())?;
    let hash_out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!(
                "(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash",
                file.to_string_lossy().replace('\'', "''")
            ),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|_| "Gagal memverifikasi SHA-256 layanan.".to_string())?;
    let actual = String::from_utf8_lossy(&hash_out.stdout)
        .trim()
        .to_ascii_lowercase();
    if actual != expected {
        return Err("Verifikasi SHA-256 layanan gagal.".into());
    }
    Ok(expected)
}

#[cfg(not(feature = "ui-test"))]
fn download_and_verify_service(
    curl: &Path,
    stage_dir: &Path,
    exe_url: &str,
    sha_url: &str,
) -> Result<ServiceStage, String> {
    let svc_exe = stage_dir.join("sorela-network-service.new.exe");
    let svc_sha = stage_dir.join("sorela-network-service.exe.sha256");
    let svc_script = stage_dir.join("network-service.ps1");
    let _ = std::fs::remove_file(&svc_exe);
    let dl_sha = Command::new(curl)
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "30",
            "-o",
        ])
        .arg(&svc_sha)
        .arg(sha_url)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|_| "Gagal mengunduh checksum layanan.".to_string())?;
    if !dl_sha.success() {
        return Err("Gagal mengunduh checksum layanan.".into());
    }
    let dl_exe = Command::new(curl)
        .args([
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "10",
            "--max-time",
            "180",
            "-o",
        ])
        .arg(&svc_exe)
        .arg(exe_url)
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|_| "Gagal mengunduh layanan jaringan.".to_string())?;
    if !dl_exe.success() {
        let _ = std::fs::remove_file(&svc_exe);
        return Err("Gagal mengunduh layanan jaringan.".into());
    }
    let expected_hash = match verify_sha256(&svc_exe, &svc_sha) {
        Ok(h) => h,
        Err(e) => {
            let _ = std::fs::remove_file(&svc_exe);
            return Err(e);
        }
    };
    std::fs::write(&svc_script, NETWORK_SERVICE_SCRIPT)
        .map_err(|_| "Gagal menyiapkan skrip layanan.".to_string())?;
    let owner_sid = crate::network::windows_net::current_user_sid_string();
    Ok(ServiceStage {
        exe: svc_exe,
        sha: svc_sha,
        script: svc_script,
        expected_hash,
        owner_sid,
    })
}

#[cfg(not(feature = "ui-test"))]
pub fn spawn_service_update(
    data_dir: PathBuf,
    owner_sid: String,
    update_required: bool,
) -> Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let res = run_service_elevation(&data_dir, &owner_sid, update_required);
        let _ = tx.send(res);
    });
    rx
}

#[cfg(not(feature = "ui-test"))]
fn run_service_elevation(
    data_dir: &Path,
    owner_sid: &str,
    update_required: bool,
) -> Result<String, String> {
    if !valid_owner_sid(owner_sid) {
        return Err("SID pengguna Windows tidak valid.".into());
    }
    let installed_exe = installed_service_exe();
    let installed = installed_exe.is_file();
    let (action, exe_path) = if installed && !update_required {
        ("Repair", installed_exe.clone())
    } else {
        let (exe_path, sha_path) = find_bundled_service().ok_or_else(|| {
            "Biner sorela-network-service.exe tidak ditemukan di folder aplikasi.".to_string()
        })?;
        verify_sha256(&exe_path, &sha_path)?;
        (if installed { "Update" } else { "Install" }, exe_path)
    };

    let helper_dir = data_dir.join("service-helper");
    std::fs::create_dir_all(&helper_dir)
        .map_err(|_| "Gagal menyiapkan folder bantu layanan.".to_string())?;
    let script_path = helper_dir.join("network-service.ps1");
    std::fs::write(&script_path, NETWORK_SERVICE_SCRIPT)
        .map_err(|_| "Gagal menulis skrip layanan.".to_string())?;

    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let preflight = if action == "Repair" {
        format!(
            r#"$svc = Get-CimInstance Win32_Service -Filter "Name='SorelaNetworkService'";
               $command = '"{exe}" --service --owner-sid {owner}';
               if ($null -eq $svc -or $svc.PathName -ne $command) {{ exit 11 }}
               if ($svc.StartMode -eq 'Auto' -and $svc.State -in @('Running','Start Pending')) {{ exit 10 }} "#,
            exe = esc(&installed_exe),
            owner = owner_sid.trim(),
        )
    } else {
        String::new()
    };
    let ps_cmd = format!(
        "$ErrorActionPreference='Stop'; {preflight} \
         $isAdmin=([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator); \
         if ($isAdmin) {{ & '{}' -Action '{}' -SourceExe '{}' -OwnerSid '{}'; exit 0 }} \
         $a=@('-NoProfile','-ExecutionPolicy','Bypass','-File','\"{}\"', '-Action','{}','-SourceExe','\"{}\"', '-OwnerSid','{}'); \
         $p=Start-Process -FilePath 'powershell.exe' -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList $a; \
         exit $p.ExitCode",
        esc(&script_path),
        action,
        esc(&exe_path),
        owner_sid.trim(),
        esc(&script_path),
        action,
        esc(&exe_path),
        owner_sid.trim(),
    );
    let status = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|_| "Gagal meminta izin administrator Windows.".to_string())?;
    match status.code() {
        Some(0) => Ok("Layanan aktif dan akan dimulai otomatis oleh Windows.".into()),
        Some(10) => Ok("Windows sudah menjalankan layanan secara otomatis.".into()),
        Some(11) => Err("Layanan belum terpasang untuk pengguna ini. Jalankan pemasang Sorela.".into()),
        _ => Err("Perubahan layanan gagal atau izin administrator dibatalkan.".into()),
    }
}

fn build_swap_script(
    pid: u32,
    new_exe: &Path,
    sha_file: &Path,
    target_exe: &Path,
    svc: Option<&ServiceStage>,
) -> String {
    let escape_ps = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let target_dir = target_exe.parent().unwrap_or_else(|| Path::new("."));
    let svc_block = if let Some(s) = svc {
        let svc_dir = target_dir.join("network-service");
        let bundled_exe = svc_dir.join("sorela-network-service.exe");
        let bundled_sha = svc_dir.join("sorela-network-service.exe.sha256");
        let bundled_script = svc_dir.join("network-service.ps1");
        let sid_block = if valid_owner_sid(&s.owner_sid) {
            format!(", '-OwnerSid', '{}'", s.owner_sid.trim())
        } else {
            String::new()
        };
        let owner_arg_direct = if valid_owner_sid(&s.owner_sid) {
            format!(" -OwnerSid '{}'", s.owner_sid.trim())
        } else {
            String::new()
        };
        format!(
            "           try {{\r\n\
             New-Item -ItemType Directory -Force -Path '{svc_dir}' | Out-Null\r\n\
             Copy-Item -LiteralPath '{svc_new}' -Destination '{b_exe}' -Force -ErrorAction Stop\r\n\
             Copy-Item -LiteralPath '{svc_sha}' -Destination '{b_sha}' -Force -ErrorAction Stop\r\n\
             Copy-Item -LiteralPath '{svc_scr}' -Destination '{b_scr}' -Force -ErrorAction Stop\r\n\
             Remove-Item -LiteralPath '{svc_new}' -Force -ErrorAction SilentlyContinue\r\n\
             $instSvc = Join-Path $env:ProgramFiles 'Sorela\\NetworkService\\sorela-network-service.exe'\r\n\
             $service = Get-Service -Name 'SorelaNetworkService' -ErrorAction SilentlyContinue\r\n\
             if ($service -and (Test-Path -LiteralPath $instSvc -PathType Leaf)) {{\r\n\
               $instHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $instSvc).Hash.ToLowerInvariant()\r\n\
               if ($instHash -ne '{exp_hash}' -or $service.StartType -ne 'Automatic') {{\r\n\
                 $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)\r\n\
                 if ($isAdmin) {{\r\n\
                   & '{b_scr}' -Action Update -SourceExe '{b_exe}'{owner_arg_direct}\r\n\
                 }} else {{\r\n\
                   $a = @('-NoProfile','-ExecutionPolicy','Bypass','-File','\"{b_scr}\"','-Action','Update','-SourceExe','\"{b_exe}\"'{sid_block})\r\n\
                   Start-Process -FilePath 'powershell.exe' -Verb RunAs -WindowStyle Hidden -Wait -ArgumentList $a | Out-Null\r\n\
                 }}\r\n\
               }}\r\n\
             }}\r\n\
           }} catch {{ }}\r\n",
            svc_dir = escape_ps(&svc_dir),
            svc_new = escape_ps(&s.exe),
            svc_sha = escape_ps(&s.sha),
            svc_scr = escape_ps(&s.script),
            b_exe = escape_ps(&bundled_exe),
            b_sha = escape_ps(&bundled_sha),
            b_scr = escape_ps(&bundled_script),
            exp_hash = s.expected_hash,
            owner_arg_direct = owner_arg_direct,
            sid_block = sid_block,
        )
    } else {
        String::new()
    };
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
{svc_block}\
           }}\r\n\
         }} finally {{\r\n\
           Start-Process -FilePath '{dst}' -WorkingDirectory '{dir}'\r\n\
         }}\r\n",
        pid = pid,
        new = escape_ps(new_exe),
        dst = escape_ps(target_exe),
        sha = escape_ps(sha_file),
        dir = escape_ps(target_dir),
        svc_block = svc_block,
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

        assert!(valid_owner_sid("S-1-5-21-123456-789012-345678-1001"));
        assert!(!valid_owner_sid("S-1-5-21-123; rm -rf /"));
        assert!(!valid_owner_sid("not-a-sid"));

        let h = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        assert_eq!(parse_sha256_text(&format!("{h}  Sorela.exe\n")), Some(h.to_string()));
        assert!(parse_sha256_text("not-a-hash").is_none());

        let s = build_swap_script(
            42,
            Path::new(r"C:\Data\Sorela.new.exe"),
            Path::new(r"C:\Data\Sorela.exe.sha256"),
            Path::new(r"C:\App's\Sorela.exe"),
            None,
        );
        assert!(s.contains("Get-Process -Id 42"));
        assert!(s.contains("for ($r = 0; $r -lt 15; $r++)"));
        assert!(s.contains("if ($copied)"));
        assert!(s.contains("finally {"));
        assert!(s.contains(r"Start-Process -FilePath 'C:\App''s\Sorela.exe' -WorkingDirectory 'C:\App''s'"));
        assert!(!s.contains("Verb RunAs"));

        let svc = ServiceStage {
            exe: PathBuf::from(r"C:\Data\svc.new.exe"),
            sha: PathBuf::from(r"C:\Data\svc.sha256"),
            script: PathBuf::from(r"C:\Data\network-service.ps1"),
            expected_hash: h.to_string(),
            owner_sid: "S-1-5-21-100-200-300-1001".to_string(),
        };
        let s2 = build_swap_script(
            42,
            Path::new(r"C:\Data\Sorela.new.exe"),
            Path::new(r"C:\Data\Sorela.exe.sha256"),
            Path::new(r"C:\App's\Sorela.exe"),
            Some(&svc),
        );
        assert!(s2.contains("sorela-network-service.exe"));
        assert!(s2.contains("-Verb RunAs"));
        assert!(s2.contains(&format!("if ($instHash -ne '{h}' -or $service.StartType -ne 'Automatic')")));
        assert!(s2.contains(h));
        assert!(s2.contains("S-1-5-21-100-200-300-1001"));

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
