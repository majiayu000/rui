# Reuse the repository's Windows capture helpers, without running their examples.
$helper = Get-Content (Join-Path $PSScriptRoot 'windows_window_pixels.ps1') -Raw
$prefix = ($helper -split '(?m)^Open-Example "hello_world"\r?$', 2)[0]
if ($prefix -eq $helper) { throw 'Could not isolate the capture helpers' }
. ([ScriptBlock]::Create($prefix))

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, WindowsBase
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class DropEvidence {
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string className, string title);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT point);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr hwnd, uint flags);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
    public static void HoldLeftButton(bool down) {
        mouse_event(down ? 0x2u : 0x4u, 0, 0, 0, UIntPtr.Zero);
    }
    public static uint Owner(IntPtr hwnd) {
        uint pid;
        GetWindowThreadProcessId(hwnd, out pid);
        return pid;
    }
    public static IntPtr FindOwned(string title, uint pid) {
        IntPtr hwnd = FindWindow(null, title);
        return IsWindowVisible(hwnd) && Owner(hwnd) == pid ? hwnd : IntPtr.Zero;
    }
    public static IntPtr RootAt(int x, int y) {
        return GetAncestor(WindowFromPoint(new POINT { X = x, Y = y }), 2);
    }
    public static bool Place(IntPtr hwnd, int x, int y, int width, int height) {
        uint flags = width == 0 ? 0x11u : 0x10u;
        return SetWindowPos(hwnd, new IntPtr(-1), x, y, width, height, flags);
    }
}
'@

function WaitFor($label, [scriptblock]$find) {
    for ($i = 0; $i -lt 120; $i++) {
        $result = & $find
        if ($result) { return $result }
        Start-Sleep -Milliseconds 125
    }
    throw "Timed out waiting for $label"
}

function Snap($h, $name) {
    [WindowPixels]::Capture([WindowPixels]::ClientArea($h), (Join-Path $out $name))
}

function FindExplorerItem($root, $file) {
    $at = [System.Windows.Automation.AutomationElement]
    $name = [IO.Path]::GetFileNameWithoutExtension($file)
    foreach ($title in $file, $name) {
        $condition = [System.Windows.Automation.PropertyCondition]::new($at::NameProperty, $title)
        $match = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $condition)
        if ($match -and !$match.Current.IsOffscreen) { return $match }
    }
    return $null
}

function DragFileSelection($fromX, $fromY, $toX, $toY, $source, $destination, $image) {
    if ([DropEvidence]::RootAt($fromX, $fromY) -ne $source) { throw 'Drag start is not the selected Explorer window' }
    if ([DropEvidence]::RootAt($toX, $toY) -ne $destination) { throw 'Drop point is not the owned RUI window' }
    Write-Output "Pointer drag from ($fromX,$fromY) to ($toX,$toY), source HWND=$source, target HWND=$destination"
    if (![WindowPixels]::SetCursorPos($fromX, $fromY)) { throw 'Could not position the test cursor' }
    [DropEvidence]::HoldLeftButton($true)
    try {
        Start-Sleep -Milliseconds 150
        foreach ($i in 1..24) {
            $x = $fromX + [int](($toX - $fromX) * $i / 24)
            $y = $fromY + [int](($toY - $fromY) * $i / 24)
            if (![WindowPixels]::SetCursorPos($x, $y)) { throw 'Could not move test drag' }
            Start-Sleep -Milliseconds 24
        }
        Start-Sleep -Milliseconds 250
        Snap $destination $image
    } finally {
        [DropEvidence]::HoldLeftButton($false)
    }
}

$env:RUST_LOG = 'rui=info'
$log = Join-Path $out 'receiver.log'
$sourceDir = Join-Path $env:RUNNER_TEMP 'rui-330-drop-source'
New-Item -ItemType Directory -Path $sourceDir -ErrorAction Stop | Out-Null
$names = 'first.txt', 'second.txt'
foreach ($name in $names) { Set-Content -LiteralPath (Join-Path $sourceDir $name) -Value "RUI #330 synthetic $name" }
$app = Start-Process -FilePath (Join-Path $examples 'windows_drop_acceptance.exe') -RedirectStandardError $log -PassThru
$folderWindow = $null
try {
    $target = WaitFor 'the RUI window' {
        if ($app.HasExited) { throw 'The RUI process exited' }
        $h = [DropEvidence]::FindOwned('RUI Windows native file drop', $app.Id)
        if ($h -ne [IntPtr]::Zero -and (Select-String -Path $log -Pattern 'winit window presenting through' -Quiet)) { $h }
    }

    Start-Process -FilePath 'explorer.exe' -ArgumentList ('"{0}"' -f $sourceDir)
    $shell = New-Object -ComObject Shell.Application
    $folderWindow = WaitFor 'Explorer to open the unique fixture folder' {
        foreach ($window in $shell.Windows()) {
            try {
                if ($window.HWND -and $window.Document.Folder.Self.Path -eq $sourceDir) { return $window }
            } catch {}
        }
    }
    $source = [IntPtr][long]$folderWindow.HWND
    $explorerPid = [DropEvidence]::Owner($source)
    if ((Get-Process -Id $explorerPid).ProcessName -ne 'explorer') { throw 'Folder window is not owned by Explorer' }
    if (![DropEvidence]::Place($source, 12, 72, 420, 385)) { throw 'Could not place the Explorer fixture' }
    if (![DropEvidence]::Place($target, 455, 72, 0, 0)) { throw 'Could not place the RUI fixture' }
    $sourceArea = [WindowPixels]::ClientArea($source)
    $targetArea = [WindowPixels]::ClientArea($target)
    if ($sourceArea.IntersectsWith($targetArea)) { throw 'Explorer and RUI client regions overlap' }
    Write-Output "Fixture $sourceDir PID=$explorerPid HWND=$source; RUI PID=$($app.Id) HWND=$target"

    $view = $folderWindow.Document
    $view.SelectItem($view.Folder.ParseName('first.txt'), 29)
    $view.SelectItem($view.Folder.ParseName('second.txt'), 1)
    $selected = @()
    foreach ($item in $view.SelectedItems()) { $selected += [IO.Path]::GetFileName($item.Path) }
    if ((($selected | Sort-Object) -join ',') -cne 'first.txt,second.txt') {
        throw "Explorer did not select exactly both fixture files: $($selected -join ',')"
    }
    $tree = [System.Windows.Automation.AutomationElement]::FromHandle($source)
    $item = WaitFor 'the visible first Explorer item' { FindExplorerItem $tree 'first.txt' }
    $point = $item.GetClickablePoint()
    $fromX = [int]$point.X
    $fromY = [int]$point.Y
    $scale = [WindowPixels]::GetDpiForWindow($target) / 96.0
    $toX = $targetArea.X + [int](240 * $scale)
    $toY = $targetArea.Y + [int](98 * $scale)
    Snap $source 'explorer-selected.png'
    Snap $target 'rui-before.png'
    DragFileSelection $fromX $fromY $toX $toY $source $target 'rui-drag.png'
    $null = WaitFor 'the real Explorer file-drop callback' { Select-String -Path $log -Pattern '^FILE_DROP' -Quiet }
    Start-Sleep -Milliseconds 800
    Snap $target 'rui-after.png'

    $events = @(Get-Content -LiteralPath $log | Where-Object { $_ -match '^FILE_DROP ' })
    $paths = @(Get-Content -LiteralPath $log | Where-Object { $_ -match '^FILE_DROP_PATH ' } | ForEach-Object { $_.Substring(15) } | Sort-Object)
    $expected = @($names | ForEach-Object { Join-Path $sourceDir $_ } | Sort-Object)
    Write-Output ($events -join [Environment]::NewLine)
    Write-Output ($paths -join [Environment]::NewLine)
    if ($events.Count -ne 1 -or $events[0] -cne 'FILE_DROP right 2' -or (($paths -join ',') -cne ($expected -join ','))) {
        throw 'Expected one callback in the right RUI receiver with both exact Explorer fixture paths'
    }
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id }
    if ($folderWindow) { $folderWindow.Quit() }
}
