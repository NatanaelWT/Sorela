# Manajemen siklus hidup Sorela Network Service (memerlukan Administrator saat Install/Update/Rollback/Uninstall).
# Aplikasi harian Sorela.exe tetap berjalan sebagai pengguna biasa; skrip ini TIDAK mengubah preferensi Mulai bersama Windows.
param(
    [ValidateSet('Status','Install','Update','Rollback','Uninstall')]
    [string]$Action = 'Status',
    [string]$SourceExe = (Join-Path $PSScriptRoot '..\sorela-network-service.exe'),
    [switch]$RemoveData
)
$ErrorActionPreference = 'Stop'
$ServiceName = 'SorelaNetworkService'
$InstallDir = Join-Path $env:ProgramFiles 'Sorela\NetworkService'
$BackupDir  = Join-Path $env:ProgramFiles 'Sorela\NetworkService.prev'
$TargetExe  = Join-Path $InstallDir 'sorela-network-service.exe'
$DataRoot   = Join-Path $env:ProgramData 'Sorela\NetworkService'

function Assert-Admin {
    $ok = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    if (-not $ok) {
        throw "Tindakan '$Action' memerlukan PowerShell sebagai Administrator."
    }
}

function Ensure-AdminAcl([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    # Hanya SYSTEM dan Administrators yang dapat mengubah biner layanan.
    icacls $Path /inheritance:r /grant:r 'SYSTEM:(OI)(CI)F' 'Administrators:(OI)(CI)F' 'Users:(OI)(CI)RX' | Out-Null
}

switch ($Action) {
    'Status' {
        $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if (-not $svc) {
            Write-Output "STATUS=NOT_INSTALLED"
        } else {
            Write-Output "STATUS=$($svc.Status) STARTTYPE=$($svc.StartType)"
            if (Test-Path -LiteralPath $TargetExe) {
                & $TargetExe --version
            }
        }
    }
    'Install' {
        Assert-Admin
        if (-not (Test-Path -LiteralPath $SourceExe)) { throw "File sumber tidak ditemukan: $SourceExe" }
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Copy-Item -LiteralPath $SourceExe -Destination $TargetExe -Force
        Ensure-AdminAcl $InstallDir
        $binCmd = "`"$TargetExe`" --service"
        if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) {
            sc.exe create $ServiceName binPath= $binCmd start= demand DisplayName= "Sorela Network Service" | Out-Null
        } else {
            sc.exe config $ServiceName binPath= $binCmd start= demand | Out-Null
        }
        Write-Output "Sorela Network Service terpasang (manual/demand; tidak mengaktifkan pemantauan otomatis)."
    }
    'Update' {
        Assert-Admin
        if (-not (Test-Path -LiteralPath $SourceExe)) { throw "File baru tidak ditemukan: $SourceExe" }
        if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
            Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
            Start-Sleep -Milliseconds 500
        }
        if (Test-Path -LiteralPath $TargetExe) {
            if (Test-Path -LiteralPath $BackupDir) { Remove-Item -Recurse -Force -LiteralPath $BackupDir }
            New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
            Copy-Item -LiteralPath $TargetExe -Destination (Join-Path $BackupDir 'sorela-network-service.exe') -Force
        }
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Copy-Item -LiteralPath $SourceExe -Destination $TargetExe -Force
        Ensure-AdminAcl $InstallDir
        $check = & $TargetExe --selftest
        if ($LASTEXITCODE -ne 0) {
            Write-Warning "Verifikasi gagal; memulihkan versi sebelumnya..."
            if (Test-Path -LiteralPath (Join-Path $BackupDir 'sorela-network-service.exe')) {
                Copy-Item -LiteralPath (Join-Path $BackupDir 'sorela-network-service.exe') -Destination $TargetExe -Force
            }
            throw "Update dibatalkan dan dipulihkan."
        }
        Write-Output "Update berhasil dan selftest lulus: $check"
    }
    'Rollback' {
        Assert-Admin
        $prev = Join-Path $BackupDir 'sorela-network-service.exe'
        if (-not (Test-Path -LiteralPath $prev)) { throw "Tidak ada cadangan versi sebelumnya untuk rollback." }
        if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
            Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
        }
        Copy-Item -LiteralPath $prev -Destination $TargetExe -Force
        Ensure-AdminAcl $InstallDir
        Write-Output "Rollback ke versi sebelumnya selesai."
    }
    'Uninstall' {
        Assert-Admin
        if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
            Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
            sc.exe delete $ServiceName | Out-Null
        }
        if (Test-Path -LiteralPath $InstallDir) { Remove-Item -Recurse -Force -LiteralPath $InstallDir }
        if (Test-Path -LiteralPath $BackupDir) { Remove-Item -Recurse -Force -LiteralPath $BackupDir }
        if ($RemoveData -and (Test-Path -LiteralPath $DataRoot)) {
            Remove-Item -Recurse -Force -LiteralPath $DataRoot
            Write-Output "Layanan dan data jaringan dihapus. Data produktivitas & ekspor PCAPNG pengguna tetap aman."
        } else {
            Write-Output "Layanan dicopot tanpa perekam tersisa. Data lokal dipertahankan."
        }
    }
}
