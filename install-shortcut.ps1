# Memasang Sorela ke %LOCALAPPDATA%\Programs\Sorela dan membuat shortcut Start Menu.
param([switch]$Launch)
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
if ($Launch) {
    Start-Process -FilePath $dst -WorkingDirectory $installDir
}
