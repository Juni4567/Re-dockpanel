param(
    [switch]$PurgeRuntimes,
    [switch]$PurgeConfig
)

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host "Administrative privileges required. Requesting elevation..." -ForegroundColor Yellow
    $fwdArgs = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"")
    if ($PurgeRuntimes) { $fwdArgs += "-PurgeRuntimes" }
    if ($PurgeConfig) { $fwdArgs += "-PurgeConfig" }
    Start-Process powershell.exe -ArgumentList $fwdArgs -Verb RunAs
    exit
}

$ErrorActionPreference = "Continue"

Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host "  Uninstalling DockPanel Desktop..." -ForegroundColor Cyan
Write-Host "==========================================================" -ForegroundColor Cyan

# 1. Stop and remove Host Helper Windows service
Write-Host "`n[1/4] Stopping and removing Host Helper service..." -ForegroundColor Yellow
Get-Process -Name "dockpanel", "DockPanel Desktop", "dockpanel-host-helper" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
sc.exe stop DockPanelHostHelper 2>&1 | Out-Null
sc.exe delete DockPanelHostHelper 2>&1 | Out-Null
Write-Host "[OK] Host Helper service removed." -ForegroundColor Green

# 2. Clean up DockPanel domains from hosts file
Write-Host "`n[2/4] Cleaning up local domain mappings in hosts file..." -ForegroundColor Yellow
$hostsPath = "$env:SystemRoot\System32\drivers\etc\hosts"
if (Test-Path $hostsPath) {
    $lines = Get-Content $hostsPath
    $cleaned = $lines | Where-Object { $_ -notmatch "# dockpanel-desktop" }
    $cleaned | Set-Content $hostsPath
    Write-Host "[OK] Hosts file cleaned." -ForegroundColor Green
}

# 3. Remove shortcuts & program files
Write-Host "`n[3/4] Removing shortcuts and program files..." -ForegroundColor Yellow
Remove-Item -Force "$env:PUBLIC\Desktop\DockPanel Desktop.lnk" -ErrorAction SilentlyContinue
Remove-Item -Recurse -Force "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\DockPanel" -ErrorAction SilentlyContinue
$InstallDir = "$env:ProgramFiles\DockPanel Desktop"
if (Test-Path $InstallDir) {
    Remove-Item -Recurse -Force $InstallDir -ErrorAction SilentlyContinue
}
Write-Host "[OK] Program files and shortcuts removed." -ForegroundColor Green

# 4. Clean safe machine-local caches, WebView2 profiles, and optional runtimes/config
#    (Never deletes user websites or databases)
Write-Host "`n[4/4] Cleaning safe DockPanel caches & WebView2 profiles..." -ForegroundColor Yellow
$safeCachePaths = @(
    "$env:LOCALAPPDATA\DockPanel\cache",
    "$env:LOCALAPPDATA\DockPanel\updates",
    "$env:LOCALAPPDATA\DockPanel\webview2",
    "$env:LOCALAPPDATA\com.dockpanel.desktop",
    "$env:APPDATA\DockPanel\cache",
    "$env:APPDATA\DockPanel\updates",
    "$env:APPDATA\DockPanel\webview2"
)
foreach ($p in $safeCachePaths) {
    if (Test-Path $p) {
        Remove-Item -Recurse -Force $p -ErrorAction SilentlyContinue
    }
}

if ($PurgeRuntimes) {
    $binDir = "$env:USERPROFILE\DockPanel\bin"
    if (Test-Path $binDir) {
        Remove-Item -Recurse -Force $binDir -ErrorAction SilentlyContinue
        Write-Host "[OK] Removed DockPanel runtime binaries ($binDir)." -ForegroundColor Green
    }
}
if ($PurgeConfig) {
    $cfgDir = "$env:APPDATA\DockPanel"
    if (Test-Path $cfgDir) {
        Remove-Item -Recurse -Force $cfgDir -ErrorAction SilentlyContinue
        Write-Host "[OK] Removed DockPanel configuration ($cfgDir)." -ForegroundColor Green
    }
}
Write-Host "[OK] Safe caches cleaned. Websites and databases were preserved." -ForegroundColor Green

Write-Host "`n==========================================================" -ForegroundColor Green
Write-Host "  Uninstallation Complete." -ForegroundColor Green
Write-Host "==========================================================" -ForegroundColor Green
