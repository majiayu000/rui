param([ValidateSet('Native', 'Rui')][string]$Phase)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class RuiImeDesktop {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr handle);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr handle, int x, int y, int w, int h, bool repaint);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr handle, out Rect rect);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr handle, out uint processId);
    [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint threadId);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr handle);
    [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    public static void TapShift() {
        keybd_event(0x10, 0, 0, UIntPtr.Zero);
        keybd_event(0x10, 0, 2, UIntPtr.Zero);
    }
    public static void WinSpace() {
        keybd_event(0x5B, 0, 0, UIntPtr.Zero);
        keybd_event(0x20, 0, 0, UIntPtr.Zero);
        keybd_event(0x20, 0, 2, UIntPtr.Zero);
        keybd_event(0x5B, 0, 2, UIntPtr.Zero);
    }
}
'@

$out = 'target/windows-ime-evidence'
New-Item -ItemType Directory -Force -Path $out | Out-Null
$tip = '0804:{81D4E9C9-1D3B-41BC-9E6C-4B40BF79E35E}{FA550B04-5AD7-411F-A5AC-CA038EC515D7}'
$capability = 'Language.Basic~~~zh-CN~0.0.1.0'
$hello = [string][char]0x4F60 + [string][char]0x597D

function Wait-Desktop([int]$milliseconds) {
    $deadline = [DateTime]::UtcNow.AddMilliseconds($milliseconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        [System.Windows.Forms.Application]::DoEvents()
        Start-Sleep -Milliseconds 30
    }
}

function Select-Pinyin([IntPtr]$handle) {
    for ($attempt = 0; $attempt -lt 3; $attempt++) {
        if ([RuiImeDesktop]::GetForegroundWindow() -ne $handle) { return $false }
        $owner = [uint32]0
        $thread = [RuiImeDesktop]::GetWindowThreadProcessId($handle, [ref]$owner)
        $layout = [RuiImeDesktop]::GetKeyboardLayout($thread).ToInt64()
        Write-Host ('foreground owner={0} hkl={1:X}' -f $owner, $layout)
        if (($layout -band 0xFFFF) -eq 0x0804) { return $true }
        [RuiImeDesktop]::WinSpace()
        Wait-Desktop 550
    }
    return $false
}

function Send-Keys([IntPtr]$handle, [string]$keys) {
    if ([RuiImeDesktop]::GetForegroundWindow() -ne $handle) { throw 'Owned test window is no longer foreground' }
    [System.Windows.Forms.SendKeys]::SendWait($keys)
    Wait-Desktop 450
}

function Save-OwnWindow([IntPtr]$handle, [string]$label) {
    if ([RuiImeDesktop]::GetForegroundWindow() -ne $handle) { throw 'Owned test window is no longer foreground' }
    $rect = New-Object RuiImeDesktop+Rect
    if (-not [RuiImeDesktop]::GetWindowRect($handle, [ref]$rect)) { throw 'Own window rectangle unavailable' }
    $width = $rect.Right - $rect.Left
    $height = $rect.Bottom - $rect.Top
    $bmp = New-Object System.Drawing.Bitmap($width, $height)
    $graphics = [System.Drawing.Graphics]::FromImage($bmp)
    try {
        $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bmp.Size)
        $bmp.Save((Join-Path $out "$label.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        Write-Host ("capture $label left={0} top={1} width={2} height={3} dpi={4}" -f $rect.Left,$rect.Top,$width,$height,[RuiImeDesktop]::GetDpiForWindow($handle))
    } finally {
        $graphics.Dispose()
        $bmp.Dispose()
    }
}

function Enable-Pinyin {
    $userList = Get-WinUserLanguageList
    $chinese = @($userList | Where-Object LanguageTag -eq 'zh-CN')
    if (-not $chinese) {
        $userList.Add('zh-CN')
        $chinese = @($userList | Where-Object LanguageTag -eq 'zh-CN')
    }
    if ($chinese[0].InputMethodTips -notcontains $tip) { $chinese[0].InputMethodTips.Add($tip) }
    Set-WinUserLanguageList $userList -Force
    Set-WinDefaultInputMethodOverride -InputTip $tip
    Start-Process -FilePath "$env:SystemRoot\System32\ctfmon.exe"
    Wait-Desktop 500
    Get-WinUserLanguageList | Select-Object LanguageTag, InputMethodTips | ConvertTo-Json -Depth 4 | Write-Host
}

function Read-NativeCommit([string]$label) {
    $form = New-Object System.Windows.Forms.Form
    $form.Text = 'RUI evidence native IME control'
    $form.Width = 560
    $form.Height = 300
    $edit = New-Object System.Windows.Forms.TextBox
    $edit.Left = 40
    $edit.Top = 45
    $edit.Width = 350
    $form.Controls.Add($edit)
    try {
        $form.Show()
        [void][RuiImeDesktop]::SetForegroundWindow($form.Handle)
        [void]$edit.Focus()
        Wait-Desktop 450
        if (-not (Select-Pinyin $form.Handle)) { return $false }
        Send-Keys $form.Handle 'nihao'
        Save-OwnWindow $form.Handle "$label-composition"
        if ($edit.Text) { Write-Host "native value before selection has $($edit.Text.Length) code units" }
        Send-Keys $form.Handle '1'
        Save-OwnWindow $form.Handle "$label-selection"
        $actual = ($edit.Text.ToCharArray() | ForEach-Object { '{0:X4}' -f [int]$_ }) -join ' '
        Write-Host "native value after selection U+$actual"
        if ($edit.Text -eq $hello) { return $true }
        if ($edit.Text -ne "nihao1" -or [RuiImeDesktop]::GetForegroundWindow() -ne $form.Handle) { return $false }
        $edit.Clear()
        [RuiImeDesktop]::TapShift()
        Wait-Desktop 350
        Send-Keys $form.Handle 'nihao'
        Save-OwnWindow $form.Handle "$label-chinese-mode-composition"
        Send-Keys $form.Handle '1'
        Save-OwnWindow $form.Handle "$label-chinese-mode-selection"
        $actual = ($edit.Text.ToCharArray() | ForEach-Object { '{0:X4}' -f [int]$_ }) -join ' '
        Write-Host "native value after Shift toggled and selection U+$actual"
        return ($edit.Text -eq $hello)
    } finally {
        $form.Close()
        $form.Dispose()
    }
}

if ($Phase -eq 'Native') {
    Write-Host "image=$env:ImageVersion interactive=$([System.Environment]::UserInteractive)"
    $before = (Get-WindowsCapability -Online -Name $capability).State.ToString()
    Write-Host "Chinese Basic initial state: $before"
    $ready = $false
    try {
        Enable-Pinyin
        $ready = Read-NativeCommit 'native-existing'
    } catch {
        Write-Host "Existing native control path: $($_.Exception.Message)"
    }
    if (-not $ready -and $before -ne 'Installed') {
        Write-Host 'Starting official Chinese Basic installation in the disposable runner'
        $job = Start-Job -ArgumentList $capability -ScriptBlock {
            param($name)
            $ErrorActionPreference = 'Stop'
            try {
                $install = Add-WindowsCapability -Online -Name $name
                [pscustomobject]@{ state = (Get-WindowsCapability -Online -Name $name).State.ToString(); restart = $install.RestartNeeded; failure = $null }
            } catch {
                [pscustomobject]@{ state = $null; restart = $null; failure = $_.Exception.Message; hresult = ('0x{0:X8}' -f $_.Exception.HResult) }
            }
        }
        try {
            $deadline = [DateTime]::UtcNow.AddMinutes(10)
            while ($job.State -in @('Running','NotStarted') -and [DateTime]::UtcNow -lt $deadline) {
                Write-Host "Waiting for Windows capability result at $([DateTime]::UtcNow.ToString('o'))"
                [void](Wait-Job -Job $job -Timeout 30)
            }
            if ($job.State -eq 'Completed') {
                $install = Receive-Job -Job $job
                $install | Select-Object state,restart,failure,hresult | ConvertTo-Json | Tee-Object (Join-Path $out 'capability.json') | Write-Host
                if ($install.state -eq 'Installed' -and -not $install.restart) {
                    Enable-Pinyin
                    $ready = Read-NativeCommit 'native-installed'
                }
            } elseif ($job.State -in @('Failed','Stopped')) {
                Write-Host "Windows capability worker finished without a result: $($job.State)"
                Receive-Job -Job $job -ErrorAction Continue | Write-Host
            } else {
                Write-Host 'Ten minute installation window elapsed, with no endpoint status returned'
            }
        } finally {
            Remove-Job -Job $job -Force
        }
    }
    "ready=$($ready.ToString().ToLowerInvariant())" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
    Write-Host "Native WinForms typed nihao and selected the expected Chinese text: $ready"
    return
}

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$AE = [System.Windows.Automation.AutomationElement]
$kind = [System.Windows.Automation.ControlType]
$scope = [System.Windows.Automation.TreeScope]::Descendants
$Value = [System.Windows.Automation.ValuePattern]

function Find-Edit($window, [string]$name) {
    $condition = New-Object System.Windows.Automation.AndCondition(
        (New-Object System.Windows.Automation.PropertyCondition($AE::ControlTypeProperty, $kind::Edit)),
        (New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $name)))
    return $window.FindFirst($scope, $condition)
}

$app = Start-Process -FilePath 'target/debug/examples/interaction_acceptance.exe' -PassThru
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(20)
    do {
        $app.Refresh()
        $handle = $app.MainWindowHandle
        if ($handle -ne [IntPtr]::Zero -and $app.MainWindowTitle -eq 'RUI Interaction Acceptance') {
            $window = $AE::FromHandle($handle)
            $first = Find-Edit $window 'Filter'
            if ($first) { break }
        }
        Wait-Desktop 250
    } while ([DateTime]::UtcNow -lt $deadline)
    if (-not $first) { throw 'RUI Filter, window title or process handle unavailable' }
    $app.Refresh()
    [void][RuiImeDesktop]::SetForegroundWindow($handle)
    $draft = Find-Edit $window 'Draft'
    if (-not $draft) { throw 'Draft control unavailable' }
    $draftBefore = $draft.GetCurrentPattern($Value::Pattern).Current.Value
    $rect = New-Object RuiImeDesktop+Rect
    if (-not [RuiImeDesktop]::GetWindowRect($handle, [ref]$rect)) { throw 'RUI window rectangle unavailable' }
    $bounds = [System.Windows.Forms.Screen]::FromHandle($handle).WorkingArea
    for ($i = 0; $i -lt 2; $i++) {
        $x = $bounds.Left + 30 + 100 * $i
        $y = $bounds.Top + 30 + 55 * $i
        if (-not [RuiImeDesktop]::MoveWindow($handle, $x, $y, $rect.Right - $rect.Left, $rect.Bottom - $rect.Top, $true)) {
            throw 'Could not move owned RUI window'
        }
        Wait-Desktop 400
        $filter = Find-Edit $window 'Filter'
        $filter.SetFocus()
        Wait-Desktop 300
        if (-not $filter.Current.HasKeyboardFocus) { throw 'RUI Filter failed to take keyboard focus' }
        if (-not (Select-Pinyin $handle)) { throw 'RUI foreground window is not using the Chinese layout' }
        $editBounds = $filter.Current.BoundingRectangle
        Write-Host "RUI Filter $i bounds=$editBounds"
        Send-Keys $handle '^a{BACKSPACE}'
        Send-Keys $handle 'nihao'
        $preedit = (Find-Edit $window 'Filter').GetCurrentPattern($Value::Pattern).Current.Value
        Write-Host "RUI Filter $i before selection has $($preedit.Length) code units"
        Save-OwnWindow $handle "rui-$i-composition"
        Send-Keys $handle '1'
        Save-OwnWindow $handle "rui-$i-selection"
        $committed = (Find-Edit $window 'Filter').GetCurrentPattern($Value::Pattern).Current.Value
        $actual = ($committed.ToCharArray() | ForEach-Object { '{0:X4}' -f [int]$_ }) -join ' '
        Write-Host "RUI Filter $i after selection U+$actual"
        if ($committed -ne $hello) { throw 'RUI Filter did not commit the expected text exactly once' }
        if ((Find-Edit $window 'Draft').GetCurrentPattern($Value::Pattern).Current.Value -ne $draftBefore) {
            throw 'RUI Draft changed while committing in Filter'
        }
    }
} finally {
    Stop-Process -Id $app.Id -ErrorAction SilentlyContinue
}
