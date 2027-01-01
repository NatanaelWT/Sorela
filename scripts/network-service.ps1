# Manajemen siklus hidup Sorela Network Service (Administrator untuk perubahan layanan).
# Aplikasi harian Sorela.exe tetap berjalan sebagai pengguna biasa; skrip ini TIDAK mengubah preferensi Mulai bersama Windows.
param(
    [ValidateSet('Status','Verify','Install','Update','Repair','Rollback','Uninstall')]
    [string]$Action = 'Status',
    [string]$SourceExe = (Join-Path $PSScriptRoot '..\sorela-network-service.exe'),
    [ValidatePattern('^S-1-5-21-\d+-\d+-\d+-\d+$|^S-1-12-1-\d+-\d+-\d+-\d+$')]
    [string]$OwnerSid = ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value),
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
    icacls.exe $Path /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' '*S-1-5-32-545:(OI)(CI)RX' | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Gagal melindungi direktori layanan." }
}

function Test-ServiceBinary([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw 'Berkas layanan tidak ada.' }
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash
    if (Test-Path -LiteralPath "$Path.sha256" -PathType Leaf) {
        $expected = ((Get-Content -LiteralPath "$Path.sha256" -Raw) -split '\s+')[0]
        if ($hash -ne $expected) { throw 'Checksum layanan tidak cocok.' }
    }
    $check = & $Path --selftest
    if ($LASTEXITCODE -ne 0) { throw 'Pemeriksaan mandiri layanan gagal.' }
    $result = $check | ConvertFrom-Json -ErrorAction Stop
    if ($result.ok -ne $true -or $result.db_ready -ne $true -or $result.proto_version -ne 4) {
        throw 'Basis data belum siap atau protokol layanan tidak cocok dengan Sorela.'
    }
    return $hash
}

function Protect-ServiceData {
    # ProgramData can inherit read access for all users. Only the service and
    # administrators need filesystem access. The desktop uses the named pipe.
    foreach ($path in @((Join-Path $env:ProgramData 'Sorela'), $DataRoot)) {
        if ((Test-Path -LiteralPath $path) -and (Get-Item -Force -LiteralPath $path).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) {
            throw "Direktori data yang dialihkan tidak dapat digunakan. $path"
        }
    }
    New-Item -ItemType Directory -Path $DataRoot -Force | Out-Null
    $acl = New-Object System.Security.AccessControl.DirectorySecurity
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($id in @('S-1-5-18', 'S-1-5-32-544')) {
        $sid = [Security.Principal.SecurityIdentifier]::new($id)
        $rule = [Security.AccessControl.FileSystemAccessRule]::new($sid, 'FullControl', 'ContainerInherit,ObjectInherit','None','Allow')
        $acl.AddAccessRule($rule)
    }
    Set-Acl -LiteralPath $DataRoot -AclObject $acl
}

function Stop-InstalledService {
    $service = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
    if (-not $service -or $service.Status -eq 'Stopped') { return $false }
    Stop-Service -Name $ServiceName -ErrorAction Stop
    $service.WaitForStatus('Stopped', [TimeSpan]::FromSeconds(15))
    return $true
}

function Enable-InstalledService {
    $service = Get-Service -Name $ServiceName -ErrorAction Stop
    if ($service.StartType -ne 'Automatic') {
        Set-Service -Name $ServiceName -StartupType Automatic
    }
    if ($service.Status -ne 'Running') {
        Start-Service -Name $ServiceName -ErrorAction Stop
    }
    $service.WaitForStatus('Running', [TimeSpan]::FromSeconds(15))
}

function Get-ServiceCommand([string]$Sid) {
    return ('"{0}" --service --owner-sid {1}' -f $TargetExe, $Sid)
}

function Copy-ServiceBinary([string]$Source, [string]$Checksum) {
    Copy-Item -LiteralPath $Source -Destination $TargetExe -Force
    if ((Get-FileHash -LiteralPath $TargetExe -Algorithm SHA256).Hash -ne $Checksum) {
        throw 'Salinan biner berbeda dari berkas yang diperiksa.'
    }
}

switch ($Action) {
    'Verify' {
        $hash = Test-ServiceBinary $SourceExe
        Write-Output "STATUS=VERIFIED PROTO=4 SHA256=$hash"
    }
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
        if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
            throw 'Layanan sudah ada. Gunakan Update untuk mempertahankan cadangan dan pemilik.'
        }
        $hash = Test-ServiceBinary $SourceExe
        Protect-ServiceData
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        Ensure-AdminAcl $InstallDir
        Copy-ServiceBinary $SourceExe $hash
        $binCmd = Get-ServiceCommand $OwnerSid
        New-Service -Name $ServiceName -BinaryPathName $binCmd -StartupType Automatic -DisplayName 'Sorela Network Service' | Out-Null
        Enable-InstalledService
        Write-Output 'Layanan terpasang dan siap. Pemantauan mengikuti izin di Sorela.'
    }
    'Repair' {
        Assert-Admin
        $service = Get-CimInstance -ClassName Win32_Service -Filter "Name='$ServiceName'"
        if (-not $service -or $service.PathName -ne (Get-ServiceCommand $OwnerSid)) {
            throw 'Layanan belum terpasang untuk pengguna ini. Jalankan pemasang Sorela.'
        }
        $null = Test-ServiceBinary $TargetExe
        Enable-InstalledService
        Write-Output 'Layanan aktif dan akan dimulai otomatis oleh Windows.'
    }
    'Update' {
        Assert-Admin
        $installed = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
        if (-not $installed -or -not (Test-Path -LiteralPath $TargetExe -PathType Leaf)) {
            throw 'Layanan belum terpasang.'
        }
        $hash = Test-ServiceBinary $SourceExe
        $service = Get-CimInstance -ClassName Win32_Service -Filter "Name='$ServiceName'"
        $setOwner = $PSBoundParameters.ContainsKey('OwnerSid') -and $service.PathName -ne (Get-ServiceCommand $OwnerSid)
        if ((Get-FileHash -LiteralPath $TargetExe).Hash -eq $hash -and -not $setOwner) {
            Enable-InstalledService
            Write-Output 'Biner layanan sudah sesuai dan layanan aktif.'
            break
        }
        $oldStartType = $installed.StartType
        $serviceKey = "HKLM:\SYSTEM\CurrentControlSet\Services\$ServiceName"
        $wasDelayed = (Get-ItemProperty -LiteralPath $serviceKey -Name DelayedAutostart -ErrorAction SilentlyContinue).DelayedAutostart -eq 1
        $previous = Join-Path $BackupDir 'sorela-network-service.exe'
        New-Item -ItemType Directory -Force -Path $BackupDir | Out-Null
        Ensure-AdminAcl $BackupDir
        Copy-Item -LiteralPath $TargetExe -Destination $previous -Force
        $oldHash = (Get-FileHash -LiteralPath $previous).Hash
        if ((Get-FileHash -LiteralPath $TargetExe).Hash -ne $oldHash) { throw 'Cadangan biner tidak cocok.' }
        Set-Content -LiteralPath "$previous.sha256" -Encoding Ascii -Value $oldHash
        $wasRunning = Stop-InstalledService
        $change = $null
        try {
            Protect-ServiceData
            Ensure-AdminAcl $InstallDir
            Copy-ServiceBinary $SourceExe $hash
            # Preserve the configured desktop owner, including when an administrator
            # performs the update on behalf of a standard user.
            if ($setOwner) {
                $binCmd = Get-ServiceCommand $OwnerSid
                $change = Invoke-CimMethod -InputObject $service -MethodName Change -Arguments @{PathName=$binCmd}
                if ($change.ReturnValue -ne 0) { throw 'Perubahan pemilik layanan gagal.' }
            }
            Enable-InstalledService
        } catch {
            $failure = $_
            $null = Stop-InstalledService
            Copy-ServiceBinary $previous $oldHash
            if ($null -ne $change -and $change.ReturnValue -eq 0) {
                $revert = Invoke-CimMethod -InputObject $service -MethodName Change -Arguments @{PathName=$service.PathName}
                if ($revert.ReturnValue -ne 0) { throw 'Pemulihan pemilik layanan gagal.' }
            }
            if ($wasDelayed -and $oldStartType -eq 'Automatic') {
                sc.exe config $ServiceName start= delayed-auto | Out-Null
                if ($LASTEXITCODE -ne 0) { throw 'Pengaturan mulai layanan sebelumnya tidak dapat dipulihkan.' }
            } else {
                Set-Service -Name $ServiceName -StartupType $oldStartType
            }
            if ($wasRunning) { Start-Service -Name $ServiceName -ErrorAction Stop }
            throw $failure
        }
        Write-Output 'Layanan diperbarui dan siap dimulai otomatis.'
    }
    'Rollback' {
        Assert-Admin
        $previous = Join-Path $BackupDir 'sorela-network-service.exe'
        $hash = (Get-Content -LiteralPath "$previous.sha256" -Raw).Trim()
        if ((Get-FileHash -LiteralPath $previous).Hash -ne $hash) { throw 'Cadangan tidak cocok dengan checksum.' }
        $wasRunning = Stop-InstalledService
        Copy-ServiceBinary $previous $hash
        Ensure-AdminAcl $InstallDir
        if ($wasRunning) { Start-Service -Name $ServiceName -ErrorAction Stop }
        Write-Output 'Versi layanan sebelumnya berhasil dipulihkan.'
    }
    'Uninstall' {
        Assert-Admin
        if (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue) {
            $null = Stop-InstalledService
            sc.exe delete $ServiceName | Out-Null
            if ($LASTEXITCODE -ne 0) { throw "Pencopotan layanan gagal." }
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
