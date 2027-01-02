[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Executable,
    [string]$OutputDirectory = (Join-Path $env:LOCALAPPDATA 'SorelaBuild\WhatsAppUiCheck'),
    [switch]$Full,
    [ValidateRange(10, 600)][int]$TimeoutSeconds = 180
)

$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path -LiteralPath $Executable).Path
New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
$env:RK_SHOTS = (Resolve-Path -LiteralPath $OutputDirectory).Path

# An isolated desktop keeps simulated input and windows away from the user's desktop.
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class SorelaIsolatedUiCheck {
    [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct STARTUPINFO {
        public int cb; public string reserved, desktop, title;
        public int x,y,xsize,ysize,xchars,ychars,fill,flags;
        public short show,reserved2; public IntPtr p2,stdin,stdout,stderr;
    }
    [StructLayout(LayoutKind.Sequential)] public struct PROCESS_INFORMATION {
        public IntPtr process,thread; public int pid,tid;
    }
    [DllImport("user32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateDesktopW(string name,IntPtr dev,IntPtr mode,int flags,uint access,IntPtr sa);
    [DllImport("user32.dll")] public static extern bool CloseDesktop(IntPtr h);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool CreateProcessW(string app,StringBuilder cmd,IntPtr pa,IntPtr ta,bool inherit,uint flags,IntPtr env,string cwd,ref STARTUPINFO si,out PROCESS_INFORMATION pi);
    [DllImport("kernel32.dll")] public static extern uint WaitForSingleObject(IntPtr h,uint ms);
    [DllImport("kernel32.dll")] public static extern bool GetExitCodeProcess(IntPtr h,out uint code);
    [DllImport("kernel32.dll")] public static extern bool TerminateProcess(IntPtr h,uint code);
    [DllImport("kernel32.dll")] public static extern bool CloseHandle(IntPtr h);
}
'@

$name = "SorelaWaCheck_$PID"
$desktop = [SorelaIsolatedUiCheck]::CreateDesktopW($name,[IntPtr]::Zero,[IntPtr]::Zero,0,0x000F01FF,[IntPtr]::Zero)
if ($desktop -eq [IntPtr]::Zero) { throw "Gagal membuat desktop uji: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())" }
try {
    $si = New-Object SorelaIsolatedUiCheck+STARTUPINFO
    $si.cb = [Runtime.InteropServices.Marshal]::SizeOf($si)
    $si.desktop = "WinSta0\$name"
    $pi = New-Object SorelaIsolatedUiCheck+PROCESS_INFORMATION
    $argsText = if ($Full) { '' } else { ' --whatsapp-ui-check' }
    $cmd = [Text.StringBuilder]::new('"' + $exe + '"' + $argsText)
    if (-not [SorelaIsolatedUiCheck]::CreateProcessW($exe,$cmd,[IntPtr]::Zero,[IntPtr]::Zero,$false,0,[IntPtr]::Zero,(Get-Location).Path,[ref]$si,[ref]$pi)) {
        throw "Gagal memulai UI uji: $([Runtime.InteropServices.Marshal]::GetLastWin32Error())"
    }
    try {
        if ([SorelaIsolatedUiCheck]::WaitForSingleObject($pi.process,($TimeoutSeconds * 1000)) -eq 258) {
            [void][SorelaIsolatedUiCheck]::TerminateProcess($pi.process,99)
            throw 'Tes UI melewati batas waktu.'
        }
        [uint32]$code = 0
        [void][SorelaIsolatedUiCheck]::GetExitCodeProcess($pi.process,[ref]$code)
        if ($code -ne 0) { throw "Tes UI gagal: $code" }
        Write-Output "Tes UI lulus: $code"
    } finally {
        [void][SorelaIsolatedUiCheck]::CloseHandle($pi.thread)
        [void][SorelaIsolatedUiCheck]::CloseHandle($pi.process)
    }
} finally {
    [void][SorelaIsolatedUiCheck]::CloseDesktop($desktop)
}
