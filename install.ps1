<#
.SYNOPSIS
    Installs Macnux Pro (v1.0.0) to %LOCALAPPDATA%\MacnuxPro and creates a Start Menu shortcut.
.DESCRIPTION
    Copies Macnux-Pro.exe and Macnux-Pro-watchdog.exe (building Release binaries automatically if
    missing), creates the Custom Icon Pack folder (%APPDATA%\MacnuxPro\icons), and adds a Start
    Menu shortcut so Macnux Pro can be launched like any native Windows application.
#>

param(
    [switch]$LaunchNow = $true
)

$ErrorActionPreference = "Stop"

$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$InstallDir = Join-Path $env:LOCALAPPDATA "MacnuxPro"
$IconsDir = Join-Path $env:APPDATA "MacnuxPro\icons"
$StartMenuDir = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs"
$ShortcutPath = Join-Path $StartMenuDir "Macnux Pro.lnk"

$LocalShell = Join-Path $RepoRoot "Macnux-Pro.exe"
$LocalWatchdog = Join-Path $RepoRoot "Macnux-Pro-watchdog.exe"
$DistShell = Join-Path $RepoRoot "dist\Macnux-Pro-v1.0.0\Macnux-Pro.exe"
$DistWatchdog = Join-Path $RepoRoot "dist\Macnux-Pro-v1.0.0\Macnux-Pro-watchdog.exe"
$RelShell = Join-Path $RepoRoot "target\release\Macnux-Pro.exe"
$RelWatchdog = Join-Path $RepoRoot "target\release\Macnux-Pro-watchdog.exe"

Write-Host "=== Macnux Pro v1.0.0 Installer ===" -ForegroundColor Cyan

# 1. Stop any running instance cleanly so files can be updated
$running = Get-Process -Name "Macnux-Pro", "aether-shell" -ErrorAction SilentlyContinue
if ($running) {
    Write-Host "Stopping running Macnux Pro instance..." -ForegroundColor Yellow
    $running | Stop-Process -Force
    Start-Sleep -Milliseconds 600
}

# 2. Locate or build Release binaries
if ((Test-Path $LocalShell) -and (Test-Path $LocalWatchdog)) {
    $SrcShell = $LocalShell
    $SrcWatchdog = $LocalWatchdog
} elseif ((Test-Path $DistShell) -and (Test-Path $DistWatchdog)) {
    $SrcShell = $DistShell
    $SrcWatchdog = $DistWatchdog
} elseif ((Test-Path $RelShell) -and (Test-Path $RelWatchdog)) {
    $SrcShell = $RelShell
    $SrcWatchdog = $RelWatchdog
} else {
    Write-Host "Release binaries not found. Building with cargo build --release --workspace..." -ForegroundColor Yellow
    Push-Location $RepoRoot
    try {
        cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed." }
    } finally {
        Pop-Location
    }
    $SrcShell = $RelShell
    $SrcWatchdog = $RelWatchdog
}

# 3. Copy binaries & create Custom Icon Pack directory
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $IconsDir | Out-Null
Copy-Item -Path $SrcShell -Destination (Join-Path $InstallDir "Macnux-Pro.exe") -Force
Copy-Item -Path $SrcWatchdog -Destination (Join-Path $InstallDir "Macnux-Pro-watchdog.exe") -Force

# 4. Create Start Menu shortcut
$WshShell = New-Object -ComObject WScript.Shell
$Shortcut = $WshShell.CreateShortcut($ShortcutPath)
$Shortcut.TargetPath = Join-Path $InstallDir "Macnux-Pro.exe"
$Shortcut.WorkingDirectory = $InstallDir
$Shortcut.Description = "Macnux Pro - macOS x COSMIC Desktop Shell for Windows"
$Shortcut.Save()

Write-Host ""
Write-Host "Installed successfully!" -ForegroundColor Green
Write-Host "  App Folder : $InstallDir"
Write-Host "  Custom Icons: $IconsDir"
Write-Host "  Start Menu : $ShortcutPath"

if ($LaunchNow) {
    Write-Host "Launching Macnux Pro..." -ForegroundColor Cyan
    Start-Process -FilePath (Join-Path $InstallDir "Macnux-Pro.exe") -WorkingDirectory $InstallDir
}
