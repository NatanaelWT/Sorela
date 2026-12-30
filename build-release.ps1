# Jalankan dari PowerShell untuk menghasilkan Sorela.exe dan checksum SHA-256.
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath $PSScriptRoot
$previousTarget = $env:CARGO_TARGET_DIR
$previousJobs = $env:CARGO_BUILD_JOBS
try {
    $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'SorelaBuild\target'
    if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '6' }
    $cargo = if (Get-Command cargo.exe -ErrorAction SilentlyContinue) {
        (Get-Command cargo.exe).Source
    } else { Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
    if (-not (Test-Path -LiteralPath $cargo)) { throw 'Rust belum tersedia. Pasang rustup untuk Windows x64.' }
    & $cargo build --release --locked
    if ($LASTEXITCODE -ne 0) { throw 'Kompilasi gagal.' }
    $target = Join-Path $PSScriptRoot 'Sorela.exe'
    Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'release\sorela.exe') -Destination $target -Force
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $target).Hash.ToLower()
    Set-Content -LiteralPath "$target.sha256" -Value "$hash  Sorela.exe" -Encoding Ascii -NoNewline
    $svcSrc = Join-Path $env:CARGO_TARGET_DIR 'release\sorela-network-service.exe'
    if (Test-Path -LiteralPath $svcSrc) {
        $svcDst = Join-Path $PSScriptRoot 'sorela-network-service.exe'
        Copy-Item -LiteralPath $svcSrc -Destination $svcDst -Force
        $svcHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $svcDst).Hash.ToLower()
        Set-Content -LiteralPath "$svcDst.sha256" -Value "$svcHash  sorela-network-service.exe" -Encoding Ascii -NoNewline
    }
    Write-Output "Selesai. Buka $target (SHA-256: $hash)"
} finally {
    $env:CARGO_TARGET_DIR = $previousTarget
    $env:CARGO_BUILD_JOBS = $previousJobs
    Pop-Location
}
