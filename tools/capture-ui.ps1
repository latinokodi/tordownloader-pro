# Captures the TorDownloader PRO window to a PNG so UI changes can be reviewed.
#
#   .\tools\capture-ui.ps1 [-Out <path>] [-ProcessName tordownloader-desktop]
#
# Requires the app to be running. Brings the window to the foreground, then grabs
# the window rectangle (physical pixels, after enabling DPI awareness).

[CmdletBinding()]
param(
    [string]$Out = (Join-Path $env:TEMP 'tdp-ui.png'),
    [string]$ProcessName = 'tordownloader-desktop'
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

Add-Type @"
using System;
using System.Runtime.InteropServices;
public class Win32Capture {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr hWnd, bool fAltTab);
    [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr hWnd, ref POINT lpPoint);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern int GetWindowThreadProcessId(IntPtr hWnd, out int pid);
    [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr hWndInsertAfter, int X, int Y, int cx, int cy, uint uFlags);
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    public struct POINT { public int X, Y; }
}
"@

$HWND_TOPMOST = [IntPtr](-1)
$HWND_NOTOPMOST = [IntPtr](-2)
$SWP_NOMOVE = 0x0002
$SWP_NOSIZE = 0x0001
$SWP_SHOWWINDOW = 0x0040

[Win32Capture]::SetProcessDPIAware() | Out-Null

$proc = $null
$deadline = (Get-Date).AddSeconds(25)
while (-not $proc -and (Get-Date) -lt $deadline) {
    $proc = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue |
        Where-Object { $_.MainWindowHandle -ne 0 } |
        Select-Object -First 1
    if (-not $proc) { Start-Sleep -Milliseconds 400 }
}
if (-not $proc) {
    Write-Error "No se encontro una ventana de '$ProcessName' (25s). Abre la app primero."
    exit 2
}

$handle = $proc.MainWindowHandle
Write-Verbose ("ventana: pid={0} handle={1} titulo='{2}'" -f $proc.Id, $handle, $proc.MainWindowTitle)

# Foreground changes are refused for background processes (AppActivate reports
# success and focus is stolen back). SwitchToThisWindow is the API that actually
# works here; the topmost lift stays as a second guard so the grab photographs
# this window and not whatever was on top of the same rectangle.
[Win32Capture]::ShowWindow($handle, 9) | Out-Null            # SW_RESTORE
$foregroundPid = 0
for ($attempt = 1; $attempt -le 6; $attempt++) {
    [Win32Capture]::SwitchToThisWindow($handle, $true)
    [Win32Capture]::SetWindowPos($handle, $HWND_TOPMOST, 0, 0, 0, 0, ($SWP_NOMOVE -bor $SWP_NOSIZE -bor $SWP_SHOWWINDOW)) | Out-Null
    [Win32Capture]::SetForegroundWindow($handle) | Out-Null
    Start-Sleep -Milliseconds 350
    $foreground = [Win32Capture]::GetForegroundWindow()
    $foregroundPid = 0
    [void][Win32Capture]::GetWindowThreadProcessId($foreground, [ref]$foregroundPid)
    if ($foregroundPid -eq $proc.Id) { break }
}
if ($foregroundPid -ne $proc.Id) {
    Write-Warning "No se pudo poner la ventana en primer plano; la captura puede mostrar otra app."
}

$rect = New-Object Win32Capture+RECT
if (-not [Win32Capture]::GetWindowRect($handle, [ref]$rect)) {
    Write-Error "No se pudo leer el rectangulo de la ventana."
    exit 3
}

# Capture the CLIENT area: the window rect includes the drop shadow and resize
# border, which would photograph the desktop behind the app.
$client = New-Object Win32Capture+RECT
if (-not [Win32Capture]::GetClientRect($handle, [ref]$client)) {
    Write-Error "No se pudo leer el area de cliente."
    exit 3
}
$origin = New-Object Win32Capture+POINT
$origin.X = 0
$origin.Y = 0
[Win32Capture]::ClientToScreen($handle, [ref]$origin) | Out-Null
$rect.Left = $origin.X
$rect.Top = $origin.Y
$rect.Right = $origin.X + ($client.Right - $client.Left)
$rect.Bottom = $origin.Y + ($client.Bottom - $client.Top)

$width = $rect.Right - $rect.Left
$height = $rect.Bottom - $rect.Top
if ($width -le 0 -or $height -le 0) {
    Write-Error "Rectangulo de ventana invalido ($width x $height)."
    exit 4
}

$bitmap = New-Object System.Drawing.Bitmap($width, $height)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
try {
    $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
    $bitmap.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
}
finally {
    $graphics.Dispose()
    $bitmap.Dispose()
    # Restore normal z-order so the app does not stay pinned above everything.
    [Win32Capture]::SetWindowPos($handle, $HWND_NOTOPMOST, 0, 0, 0, 0, ($SWP_NOMOVE -bor $SWP_NOSIZE)) | Out-Null
}

Write-Host ("captura: {0}  ({1}x{2})" -f $Out, $width, $height)
Write-Output $Out
