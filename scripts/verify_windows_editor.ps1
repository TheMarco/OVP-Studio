# Operate only the packaged editor started by verify_desktop_agent.py.
using namespace System.Windows.Automation
param(
    [Parameter(Mandatory = $true)][int]$EditorId,
    [Parameter(Mandatory = $true)][string]$MediaPath,
    [Parameter(Mandatory = $true)][string]$ProjectFile
)

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
    throw 'Only run on a disposable GitHub-hosted Windows runner.'
}
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$editor = Get-Process -Id $EditorId
if ($editor.ProcessName -ne 'ovp-desktop' -or $editor.MainWindowHandle -eq [IntPtr]::Zero) {
    throw 'The test editor has no active window.'
}
$window = [AutomationElement]::FromHandle($editor.MainWindowHandle)
$descendants = [TreeScope]::Descendants
function Find-EditorControl([string]$Name, [ControlType]$Type, [bool]$Enabled = $true) {
    $condition = [AndCondition]::new(
        [PropertyCondition]::new([AutomationElement]::NameProperty, $Name),
        [PropertyCondition]::new([AutomationElement]::ControlTypeProperty, $Type)
    )
    $until = [DateTime]::UtcNow.AddSeconds(25)
    do {
        if ($editor.HasExited) { throw 'Editor exited during the UI test.' }
        try {
            $control = $window.FindFirst($descendants, $condition)
            if ($control -and ($control.Current.IsEnabled -eq $Enabled)) { return $control }
        } catch [ElementNotAvailableException] {
            # The webview replaced this control while switching views.
        }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $until)
    $buttons = [PropertyCondition]::new([AutomationElement]::ControlTypeProperty, [ControlType]::Button)
    $names = $window.FindAll($descendants, $buttons) | ForEach-Object { $_.Current.Name }
    throw "Expected $Name (enabled=$Enabled). Visible buttons included $($names -join ', ')"
}

function Invoke-EditorButton([string]$Name) {
    $button = Find-EditorControl $Name ([ControlType]::Button)
    $action = $null
    if (-not $button.TryGetCurrentPattern([InvokePattern]::Pattern, [ref]$action)) {
        $patterns = $button.GetSupportedPatterns() | ForEach-Object { $_.ProgrammaticName }
        throw "Cannot invoke button $Name. Available patterns: $($patterns -join ', ')"
    }
    $action.Invoke()
    Write-Output "Clicked $Name"
}

function Select-EditorTab([string]$Name) {
    $tab = Find-EditorControl $Name ([ControlType]::TabItem)
    $action = $null
    if ($tab.TryGetCurrentPattern([SelectionItemPattern]::Pattern, [ref]$action)) {
        $action.Select()
    } elseif ($tab.TryGetCurrentPattern([InvokePattern]::Pattern, [ref]$action)) {
        $action.Invoke()
    } else {
        $patterns = $tab.GetSupportedPatterns() | ForEach-Object { $_.ProgrammaticName }
        throw "Cannot select tab $Name. Available patterns: $($patterns -join ', ')"
    }
    Write-Output "Selected $Name"
}

function Set-EditorText([string]$Name, [string]$Value) {
    $inputField = Find-EditorControl $Name ([ControlType]::Edit)
    $inputField.SetFocus()
    $inputField.GetCurrentPattern([ValuePattern]::Pattern).SetValue($Value)
}

function Read-EditorProject {
    return (Get-Content -LiteralPath $ProjectFile -Raw -Encoding UTF8 | ConvertFrom-Json)
}

function Wait-EditorSave([int]$Revision, [int]$ExpectedTakes) {
    $until = [DateTime]::UtcNow.AddSeconds(25)
    do {
        $doc = Read-EditorProject
        if ($doc.revision -eq $Revision) {
            $take = $doc.assets.a_Windows_Take_1
            $placed = @($doc.sequences.main.clips.PSObject.Properties |
                Where-Object { $_.Value.source.assetId -eq 'a_Windows_Take_1' })
            if ([bool]$take -ne ($ExpectedTakes -eq 1) -or $placed.Count -ne $ExpectedTakes) {
                throw "Revision $Revision has the wrong assets or clips."
            }
            if ($placed.Count -and $placed[0].Value.length -ne 48000) {
                throw 'The placed take does not have exactly one second of audio.'
            }
            Write-Output "Verified saved revision $Revision with $ExpectedTakes test takes."
            return
        }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $until)
    throw "Expected saved revision $Revision, got $($doc.revision)."
}

$original = Read-EditorProject
if ($original.revision -ne 0 -or $original.assets.a_Windows_Take_1) {
    throw 'Expected a fresh demo in the disposable editor.'
}
Invoke-EditorButton 'Cuts'
Invoke-EditorButton ('New Alternate Cut' + [char]0x2026)
Set-EditorText 'Cut name' 'win_take'
Invoke-EditorButton 'Create Cut'
$null = Find-EditorControl 'win_take' ([ControlType]::Button)
Invoke-EditorButton 'Import Media'
Set-EditorText 'Media file' $MediaPath
Invoke-EditorButton 'Import'
# WebView2 can split the visible revision badge into multiple text nodes.
# Each commit adds a button for its parent. Restore must stay disabled on a draft.
Select-EditorTab 'History'
$null = Find-EditorControl 'Restore r0' ([ControlType]::Button) $false
Invoke-EditorButton 'Append Windows Take #1.wav (a_Windows_Take_1) to timeline'
$null = Find-EditorControl 'Restore r1' ([ControlType]::Button) $false
Write-Output 'Verified two draft commits with restore disabled.'
Wait-EditorSave 0 0
Select-EditorTab 'Cuts'
Invoke-EditorButton 'Merge into Original Cut'
$null = Find-EditorControl 'Approve & Commit' ([ControlType]::Button)
Wait-EditorSave 0 0
Invoke-EditorButton 'Approve & Commit'
Wait-EditorSave 3 1
Invoke-EditorButton 'Undo'
Wait-EditorSave 4 0
Invoke-EditorButton 'Redo'
Wait-EditorSave 5 1
# Windows uses the bundled numbered clip. Only the VideoToolbox demo is HD.
$canvas = $original.sequences.main
if ($canvas.width -le $canvas.height -or $canvas.height -le 0) {
    throw 'Expected a landscape demo before testing the canvas swap.'
}
Invoke-EditorButton 'Project Settings'
Invoke-EditorButton 'Swap width and height'
Invoke-EditorButton 'Apply Settings'
Wait-EditorSave 6 1
$vertical = (Read-EditorProject).sequences.main
if ($vertical.width -ne $canvas.height -or $vertical.height -ne $canvas.width) {
    throw "Expected $($canvas.height)x$($canvas.width) after swapping. Got $($vertical.width)x$($vertical.height)."
}
Invoke-EditorButton 'Undo'
Wait-EditorSave 7 1
$originalSize = (Read-EditorProject).sequences.main
if ($originalSize.width -ne $canvas.width -or $originalSize.height -ne $canvas.height) {
    throw "Expected $($canvas.width)x$($canvas.height) after undo. Got $($originalSize.width)x$($originalSize.height)."
}
Write-Output "Verified canvas swap to $($vertical.width)x$($vertical.height) and undo to $($canvas.width)x$($canvas.height)."
