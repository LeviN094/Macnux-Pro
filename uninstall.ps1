<#
.SYNOPSIS
    Cleanly uninstalls Macnux Pro and removes startup entries and Start Menu shortcuts.
#>

param(
    [switch]$RemoveSettings = $false
)

$ErrorActionPreference = "Stop"

$InstallDir = Join-Path $env:LOCALAPPDATA "MacnuxPro"
$SettingsDir = Join-Path $env:APPDATA "MacnuxPro"
$ShortcutPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Macnux Pro.lnk"
$RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"

Write-Host "=== Macnux Pro Uninstaller ===" -ForegroundColor Cyan

# 1. Stop running process gracefully so Macnux-Pro-watchdog restores native Windows Taskbar
$running = Get-Process -Name "Macnux-Pro", "aether-shell" -ErrorAction SilentlyContinue
if ($running) {
    Write-Host "Closing Macnux Pro..." -ForegroundColor Yellow
    $running | ForEach-Object { $_.CloseMainWindow() | Out-Null }
    Start-Sleep -Milliseconds 800
    $still = Get-Process -Name "Macnux-Pro", "aether-shell" -ErrorAction SilentlyContinue
    if ($still) {
        $still | Stop-Process -Force
        Start-Sleep -Milliseconds 600
    }
}

# 2. Remove Windows Startup registry value if present
if (Get-ItemProperty -Path $RunKey -Name "MacnuxPro" -ErrorAction SilentlyContinue) {
    Remove-ItemProperty -Path $RunKey -Name "MacnuxPro" -ErrorAction SilentlyContinue
    Write-Host "Removed Windows Startup entry." -ForegroundColor Gray
}

# 3. Remove Start Menu shortcut
if (Test-Path $ShortcutPath) {
    Remove-Item -Path $ShortcutPath -Force
    Write-Host "Removed Start Menu shortcut." -ForegroundColor Gray
}

# 4. Remove installed binaries
if (Test-Path $InstallDir) {
    Remove-Item -Path $InstallDir -Recurse -Force
    Write-Host "Removed $InstallDir." -ForegroundColor Gray
}

if ($RemoveSettings -and (Test-Path $SettingsDir)) {
    Remove-Item -Path $SettingsDir -Recurse -Force
    Write-Host "Removed user settings & custom icons in $SettingsDir." -ForegroundColor Gray
} else {
    Write-Host "Kept your settings & custom icons in $SettingsDir (pass -RemoveSettings to delete them too)." -ForegroundColor DarkGray
}

Write-Host ""
Write-Host "Macnux Pro has been uninstalled cleanly." -ForegroundColor Green
