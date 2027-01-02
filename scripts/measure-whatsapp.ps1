[CmdletBinding()]
param(
    [Parameter(Mandatory)][int]$AppProcessId,
    [string]$ProfilePath = "",
    [Parameter(Mandatory)][ValidatePattern('^[A-Za-z0-9_-]+$')][string]$Phase,
    [ValidateRange(5, 86400)][int]$DurationSeconds = 60,
    [ValidateRange(5, 300)][int]$IntervalSeconds = 5,
    [string]$OutputDirectory = (Join-Path $env:LOCALAPPDATA 'SorelaBuild\WhatsAppMeasurements')
)

$ErrorActionPreference = 'Stop'
$invariant = [Globalization.CultureInfo]::InvariantCulture
if (-not (Get-Process -Id $AppProcessId -ErrorAction SilentlyContinue)) {
    throw 'Proses aplikasi tidak ditemukan.'
}
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$file = Join-Path $OutputDirectory ("{0}-{1}.csv" -f $Phase, (Get-Date -Format 'yyyyMMdd-HHmmss'))
$end = (Get-Date).AddSeconds($DurationSeconds)
do {
    if (-not (Get-Process -Id $AppProcessId -ErrorAction SilentlyContinue)) {
        throw 'Proses aplikasi berhenti; pengukuran tidak lengkap.'
    }
    $ids = [System.Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($AppProcessId)
    if ($ProfilePath) {
        # Inspect command lines in memory only; never write them to the report.
        $web = @(Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'")
        foreach ($p in $web) {
            if ($p.CommandLine -and $p.CommandLine.IndexOf($ProfilePath, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                [void]$ids.Add([int]$p.ProcessId)
            }
        }
        do {
            $added = $false
            foreach ($p in $web) {
                if ($ids.Contains([int]$p.ParentProcessId) -and $ids.Add([int]$p.ProcessId)) {
                    $added = $true
                }
            }
        } while ($added)
    }
    $perf = @(Get-CimInstance Win32_PerfFormattedData_PerfProc_Process)
    $matched = @($perf | Where-Object { $ids.Contains([int]$_.IDProcess) })
    $row = [pscustomobject]@{
        Utc = [DateTime]::UtcNow.ToString('o')
        Phase = $Phase
        ProcessCount = $matched.Count
        MissingCounters = $ids.Count - $matched.Count
        PrivateWorkingSetMiB = ([double](($matched | Measure-Object WorkingSetPrivate -Sum).Sum / 1MB)).ToString('F2', $invariant)
        PrivateBytesMiB = ([double](($matched | Measure-Object PrivateBytes -Sum).Sum / 1MB)).ToString('F2', $invariant)
        CpuPercentTotal = ([double](($matched | Measure-Object PercentProcessorTime -Sum).Sum)).ToString('F2', $invariant)
    }
    $row | Export-Csv -LiteralPath $file -Append
    if ((Get-Date).AddSeconds($IntervalSeconds) -lt $end) { Start-Sleep -Seconds $IntervalSeconds }
    else { break }
} while ((Get-Date) -lt $end)
Write-Output $file
