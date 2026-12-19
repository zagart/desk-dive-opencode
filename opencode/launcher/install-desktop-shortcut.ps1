# Creates a Desktop shortcut for the launcher using paths relative to this script.
# Run from anywhere: powershell -ExecutionPolicy Bypass -File opencode\launcher\install-desktop-shortcut.ps1

param([switch]$IfMissing)

$ErrorActionPreference = 'Stop'

$launcherDir = $PSScriptRoot
$launchBat = Join-Path $launcherDir 'launch.bat'
if (-not (Test-Path -LiteralPath $launchBat)) {
    throw "launch.bat not found next to this script: $launchBat"
}

$exe = Join-Path $launcherDir 'target\release\deskdive-opencode-launcher.exe'
$desktop = [Environment]::GetFolderPath('Desktop')
if (-not $desktop) {
    throw 'Could not resolve the Desktop folder.'
}

$shortcutPath = Join-Path $desktop 'DeskDive OpenCode.lnk'
if ($IfMissing -and (Test-Path -LiteralPath $shortcutPath)) {
    exit 0
}
$shell = New-Object -ComObject WScript.Shell
$shortcut = $shell.CreateShortcut($shortcutPath)
$shortcut.TargetPath = $launchBat
$shortcut.WorkingDirectory = $launcherDir
if (Test-Path -LiteralPath $exe) {
    $shortcut.IconLocation = "$exe,0"
}
$shortcut.WindowStyle = 7
$shortcut.Description = 'DeskDive + OpenCode launcher'
$shortcut.Save()

Write-Output "Created $shortcutPath -> $launchBat"
