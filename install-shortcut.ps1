# Memasang Sorela ke %LOCALAPPDATA%\Programs\Sorela, membuat shortcut Start Menu,
# dan (bila biner layanan berubah/belum terpasang) meminta 1x UAC Administrator untuk menyinkronkan Sorela Network Service.
param(
    [switch]$Launch,
    [switch]$SkipService
)
$ErrorActionPreference = 'Stop'
$src = Join-Path $PSScriptRoot 'Sorela.exe'
if (-not (Test-Path -LiteralPath $src)) {
    throw "File Sorela.exe tidak ditemukan di $src. Jalankan build-release.ps1 terlebih dahulu."
}
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Sorela'
New-Item -ItemType Directory -Force -Path $installDir | Out-Null
$dst = Join-Path $installDir 'Sorela.exe'

# Tutup proses Sorela lama bila sedang berjalan agar file dapat diperbarui.
$running = Get-Process -Name 'Sorela' -ErrorAction SilentlyContinue
if ($running) {
    $running | ForEach-Object { $null = $_.CloseMainWindow() }
    Start-Sleep -Milliseconds 600
    Stop-Process -Name 'Sorela' -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
}
Copy-Item -LiteralPath $src -Destination $dst -Force

# Bundel layanan jaringan + checksum + skrip agar tombol 1-klik "Perbarui Layanan" di Sorela selalu siap.
$svcSrc = Join-Path $PSScriptRoot 'sorela-network-service.exe'
$svcShaSrc = Join-Path $PSScriptRoot 'sorela-network-service.exe.sha256'
$svcScriptSrc = Join-Path $PSScriptRoot 'scripts\network-service.ps1'
$svcStageDir = Join-Path $installDir 'network-service'
$hasBundledSvc = (Test-Path -LiteralPath $svcSrc -PathType Leaf) -and (Test-Path -LiteralPath $svcShaSrc -PathType Leaf) -and (Test-Path -LiteralPath $svcScriptSrc -PathType Leaf)
if ($hasBundledSvc) {
    New-Item -ItemType Directory -Force -Path $svcStageDir | Out-Null
    Copy-Item -LiteralPath $svcSrc -Destination (Join-Path $svcStageDir 'sorela-network-service.exe') -Force
    Copy-Item -LiteralPath $svcShaSrc -Destination (Join-Path $svcStageDir 'sorela-network-service.exe.sha256') -Force
    Copy-Item -LiteralPath $svcScriptSrc -Destination (Join-Path $svcStageDir 'network-service.ps1') -Force
}

# Buat shortcut Start Menu.
$menuDir = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$lnkPath = Join-Path $menuDir 'Sorela.lnk'
$shell = New-Object -ComObject WScript.Shell
$sc = $shell.CreateShortcut($lnkPath)
$sc.TargetPath = $dst
$sc.WorkingDirectory = $installDir
$sc.IconLocation = "$dst,0"
$sc.Description = 'Sorela - sela tenang untuk fokus, jendela, dan suara'
$sc.Save()

# Perbarui kunci autostart bila sebelumnya sudah diaktifkan oleh pengguna.
$runPath = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run'
$existing = (Get-ItemProperty -Path $runPath -Name 'Sorela' -ErrorAction SilentlyContinue).Sorela
if ($existing) {
    Set-ItemProperty -Path $runPath -Name 'Sorela' -Value "`"$dst`""
}

Write-Output "Terpasang di $dst"
Write-Output "Shortcut Start Menu dibuat di $lnkPath"

# Sinkronkan Sorela Network Service hanya bila belum terpasang atau checksum berbeda.
if (-not $SkipService -and $hasBundledSvc) {
    $bundledExe = Join-Path $svcStageDir 'sorela-network-service.exe'
    $bundledShaFile = Join-Path $svcStageDir 'sorela-network-service.exe.sha256'
    $bundledScript = Join-Path $svcStageDir 'network-service.ps1'
    $expectedHash = ((Get-Content -LiteralPath $bundledShaFile -Raw) -split '\s+')[0].Trim().ToUpperInvariant()
    $actualBundledHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $bundledExe).Hash.ToUpperInvariant()
    if ($expectedHash -ne $actualBundledHash) {
        Write-Warning "Checksum sorela-network-service.exe tidak cocok. Pembaruan layanan dilewati."
    } else {
        $installedSvc = Join-Path $env:ProgramFiles 'Sorela\NetworkService\sorela-network-service.exe'
        $action = $null
        if (-not (Test-Path -LiteralPath $installedSvc -PathType Leaf)) {
            $action = 'Install'
        } else {
            $installedHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $installedSvc).Hash.ToUpperInvariant()
            if ($installedHash -ne $expectedHash) {
                $action = 'Update'
            }
        }
        if ($action) {
            $ownerSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
            $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
            Write-Output "Menyinkronkan Sorela Network Service ($action)..."
            try {
                if ($isAdmin) {
                    & $bundledScript -Action $action -SourceExe $bundledExe -OwnerSid $ownerSid
                } else {
                    $argList = @(
                        '-NoProfile',
                        '-ExecutionPolicy', 'Bypass',
                        '-File', "`"$bundledScript`"",
                        '-Action', $action,
                        '-SourceExe', "`"$bundledExe`"",
                        '-OwnerSid', $ownerSid
                    )
                    $proc = Start-Process -FilePath 'powershell.exe' -Verb RunAs -Wait -PassThru -ArgumentList $argList
                    if ($proc.ExitCode -ne 0) {
                        Write-Warning "Pembaruan layanan belum berhasil (kode $($proc.ExitCode)). Anda bisa menekan 'Perbarui Layanan' di halaman Jaringan."
                    } else {
                        Write-Output "Sorela Network Service berhasil disinkronkan ($action)."
                    }
                }
            } catch {
                Write-Warning "Izin administrator dibatalkan. Sorela tetap terpasang; tekan 'Perbarui Layanan' di halaman Jaringan kapan saja."
            }
        } else {
            Write-Output "Sorela Network Service sudah sesuai versi terbaru."
        }
    }
}

if ($Launch) {
    Start-Process -FilePath $dst -WorkingDirectory $installDir
}
