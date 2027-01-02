[CmdletBinding()]
param(
    [string]$Path = (Join-Path $env:LOCALAPPDATA 'SorelaBuild\WhatsAppAppLab\events.csv'),
    [int]$ProcessId = 0
)

$ErrorActionPreference = 'Stop'
$events = @(Import-Csv -LiteralPath $Path -Header Process,Micros,Event,Id)
if ($ProcessId -ne 0) { $events = @($events | Where-Object { [int]$_.Process -eq $ProcessId }) }
$pending = @{}
$latencies = [System.Collections.Generic.List[double]]::new()
$counts = @{}
foreach ($event in $events) {
    $counts[$event.Event] = 1 + [int]$counts[$event.Event]
    $key = "$($event.Process):$($event.Id)"
    if ($event.Event -eq 'received') {
        $pending[$key] = [long]$event.Micros
    } elseif ($event.Event -eq 'shown' -and $pending.ContainsKey($key)) {
        $elapsed = ([long]$event.Micros - [long]$pending[$key]) / 1000.0
        if ($elapsed -ge 0) { $latencies.Add($elapsed) }
        $pending.Remove($key)
    } elseif ($event.Event -in @('removed', 'dismissed', 'click_unavailable')) {
        $pending.Remove($key)
    }
}
$sorted = @($latencies | Sort-Object)
$p95 = if ($sorted.Count) { $sorted[[math]::Ceiling(0.95 * $sorted.Count) - 1] } else { $null }
[pscustomobject]@{
    Events = $events.Count
    Received = [int]$counts['received']
    Shown = [int]$counts['shown']
    BodyPresent = [int]$counts['body_present']
    BodyEmpty = [int]$counts['body_empty']
    UiOpen = [int]$counts['ui_open']
    UiClose = [int]$counts['ui_close']
    Clicked = [int]$counts['clicked']
    ClickFailed = [int]$counts['click_failed']
    ClickUnavailable = [int]$counts['click_unavailable']
    Dropped = [int]$counts['dropped']
    Unmatched = $pending.Count
    Paired = $sorted.Count
    P95ReceiveToShownMs = if ($null -ne $p95) { [math]::Round($p95, 2) } else { $null }
    MaxReceiveToShownMs = if ($sorted.Count) { [math]::Round($sorted[-1], 2) } else { $null }
}
