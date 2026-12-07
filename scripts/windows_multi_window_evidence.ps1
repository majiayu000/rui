# Reuse the checked-in WindowPixels helpers without running their example suite.
$helper = Get-Content (Join-Path $PSScriptRoot 'windows_window_pixels.ps1') -Raw
$prefix = ($helper -split '(?m)^Open-Example "hello_world"\r?$', 2)[0]
if ($prefix -eq $helper) { throw 'Could not isolate the WindowPixels helpers' }
. ([ScriptBlock]::Create($prefix))

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class WindowOwners {
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    delegate bool WindowCallback(IntPtr hwnd, IntPtr param);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string className, string title);
    [DllImport("user32.dll")] static extern bool EnumWindows(WindowCallback callback, IntPtr param);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder title, int capacity);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT pt);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
    public static IntPtr RootAt(int x, int y) {
        return GetAncestor(WindowFromPoint(new POINT { X = x, Y = y }), 2);
    }
    public static bool MoveTopmost(IntPtr hwnd, int x, int y) {
        const uint KeepSize = 0x0001, KeepFocus = 0x0010;
        return SetWindowPos(hwnd, new IntPtr(-1), x, y, 0, 0, KeepSize | KeepFocus);
    }
    public static IntPtr FindOwned(string title, uint expectedPid) {
        IntPtr hwnd = FindWindow(null, title);
        uint owner;
        GetWindowThreadProcessId(hwnd, out owner);
        return owner == expectedPid && IsWindowVisible(hwnd) ? hwnd : IntPtr.Zero;
    }
    public static string Describe(uint expectedPid) {
        var output = new StringBuilder();
        EnumWindows((hwnd, _) => {
            uint owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner == expectedPid) {
                var title = new StringBuilder(256);
                GetWindowText(hwnd, title, title.Capacity);
                output.AppendFormat("hwnd={0} visible={1} title={2}; ", hwnd, IsWindowVisible(hwnd), title);
            }
            return true;
        }, IntPtr.Zero);
        return output.ToString();
    }
}
'@

function Snap($hwnd, $file) {
    $area = [WindowPixels]::ClientArea($hwnd)
    foreach ($x in ($area.Left + 10), ($area.Right - 10)) {
        foreach ($y in ($area.Top + 10), ($area.Bottom - 10)) {
            if ([WindowOwners]::RootAt($x, $y) -ne $hwnd) { throw "${file}: client corner is obscured" }
        }
    }
    [WindowPixels]::Capture($area, (Join-Path $out $file))
}

$log = Join-Path $out 'multi_window.log'
$env:RUST_LOG = 'rui=info'
$app = Start-Process -FilePath (Join-Path $examples 'multi_window.exe') -RedirectStandardError $log -PassThru
try {
    $first = [IntPtr]::Zero
    $second = [IntPtr]::Zero
    for ($i = 0; $i -lt 200; $i++) {
        if ($app.HasExited) { throw 'multi_window exited before both windows presented' }
        $first = [WindowOwners]::FindOwned('RUI first', $app.Id)
        $second = [WindowOwners]::FindOwned('RUI second', $app.Id)
        $presented = @(Select-String -Path $log -Pattern 'winit window presenting through').Count
        if ($first -ne [IntPtr]::Zero -and $second -ne [IntPtr]::Zero -and $presented -ge 2) { break }
        Start-Sleep -Milliseconds 100
    }
    if ($first -eq [IntPtr]::Zero -or $second -eq [IntPtr]::Zero -or $first -eq $second -or $presented -lt 2) {
        Write-Output "PID=$($app.Id) first=$first second=$second presents=$presented found=$([WindowOwners]::Describe($app.Id))"
        throw 'Expected two distinct presented windows owned by the example process'
    }
    Write-Output "PID=$($app.Id) first=$first second=$second presents=$presented"
    if (![WindowOwners]::MoveTopmost($first, 10, 80)) { throw 'Could not position first window' }
    $firstArea = [WindowPixels]::ClientArea($first)
    if (![WindowOwners]::MoveTopmost($second, $firstArea.Right + 24, 80)) { throw 'Could not position second window' }
    $secondArea = [WindowPixels]::ClientArea($second)
    if ($firstArea.IntersectsWith($secondArea)) { throw 'Client windows overlap' }

    [WindowPixels]::SetCursorPos(0, 0) | Out-Null
    Start-Sleep -Seconds 1
    Snap $first 'first-before.png'
    Snap $second 'second-before.png'

    $scale = [WindowPixels]::GetDpiForWindow($second) / 96.0
    $clickX = $secondArea.X + [int](32 * $scale)
    $clickY = $secondArea.Y + [int](28 * $scale)
    if ([WindowOwners]::RootAt($clickX, $clickY) -ne $second) { throw 'Click was not in the second example window' }
    [WindowPixels]::Click($clickX, $clickY)
    Start-Sleep -Milliseconds 200
    [WindowPixels]::SetCursorPos(0, 0) | Out-Null
    Start-Sleep -Seconds 1

    Snap $first 'first-after.png'
    Snap $second 'second-after.png'
    $firstDiff = [WindowPixels]::Compare((Join-Path $out 'first-before.png'), (Join-Path $out 'first-after.png'), 0)
    $secondDiff = [WindowPixels]::Compare((Join-Path $out 'second-before.png'), (Join-Path $out 'second-after.png'), 0)
    Write-Output "Click=$clickX,$clickY first changed=$firstDiff pixels second changed=$secondDiff pixels"
    if ($firstDiff -ne 0 -or $secondDiff -le 0) { throw 'Expected a change only in the second window' }
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id }
}
