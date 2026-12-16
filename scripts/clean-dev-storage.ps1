<#
.SYNOPSIS
    Audits and optionally cleans heavy developer build caches for Re-dockpanel.
.DESCRIPTION
    Reports disk usage of Rust target/ folders, Vite/TypeScript build caches, and stale
    %TEMP%\dockpanel* test directories. Run with -Clean to reclaim them safely without
    touching git history, source code, user websites, or databases.
.EXAMPLE
    .\scripts\clean-dev-storage.ps1
    .\scripts\clean-dev-storage.ps1 -Clean
#>
param(
    [switch]$Clean
)

$ErrorActionPreference = "Continue"
$RepoRoot = Split-Path -Parent $PSScriptRoot

function Get-DirBytes([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return 0L }
    $sum = (Get-ChildItem -LiteralPath $Path -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
    if ($null -eq $sum) { return 0L }
    return [int64]$sum
}

function Format-MB([int64]$Bytes) {
    return "{0:N2} MB" -f ($Bytes / 1MB)
}

$targets = @(
    @{ Label = "Desktop unified target/";       Path = Join-Path $RepoRoot "desktop\target" },
    @{ Label = "Legacy desktop/dockpanel-app";  Path = Join-Path $RepoRoot "desktop\dockpanel-app\target" },
    @{ Label = "Legacy desktop/dockpanel-cli";  Path = Join-Path $RepoRoot "desktop\dockpanel-cli\target" },
    @{ Label = "Legacy desktop/host-helper";    Path = Join-Path $RepoRoot "desktop\host-helper\target" },
    @{ Label = "Legacy desktop/runtime";        Path = Join-Path $RepoRoot "desktop\dockpanel-runtime\target" },
    @{ Label = "Cloud panel/backend target/";   Path = Join-Path $RepoRoot "panel\backend\target" },
    @{ Label = "Cloud panel/agent target/";     Path = Join-Path $RepoRoot "panel\agent\target" },
    @{ Label = "Cloud panel/cli target/";       Path = Join-Path $RepoRoot "panel\cli\target" },
    @{ Label = "Cloud panel/mcp target/";       Path = Join-Path $RepoRoot "panel\mcp\target" },
    @{ Label = "Frontend Vite cache";           Path = Join-Path $RepoRoot "panel\frontend\node_modules\.vite" }
)

Write-Host "=== Re-dockpanel Developer Build Storage Audit ===" -ForegroundColor Cyan
[int64]$totalBytes = 0
foreach ($item in $targets) {
    $b = Get-DirBytes $item.Path
    if ($b -gt 0) {
        $totalBytes += $b
        Write-Host ("  {0,-32} {1,12}  ({2})" -f $item.Label, (Format-MB $b), $item.Path)
        if ($Clean) {
            Remove-Item -LiteralPath $item.Path -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$tempMatches = Get-ChildItem -Path $env:TEMP -ErrorAction SilentlyContinue | Where-Object {
    $_.Name -match '^(dockpanel[_-]|dp_pull_|dp_push_|dp_sync_|dp_rt_|dp_log_|dp_sqlite_)'
}
[int64]$tempBytes = 0
foreach ($tm in $tempMatches) {
    $b = if ($tm.PSIsContainer) { Get-DirBytes $tm.FullName } else { $tm.Length }
    $tempBytes += $b
    if ($Clean) {
        Remove-Item -LiteralPath $tm.FullName -Recurse -Force -ErrorAction SilentlyContinue
    }
}
if ($tempBytes -gt 0 -or $tempMatches.Count -gt 0) {
    $totalBytes += $tempBytes
    Write-Host ("  {0,-32} {1,12}  ({2} items in %TEMP%)" -f "Stale %TEMP% DockPanel items", (Format-MB $tempBytes), $tempMatches.Count)
}

Write-Host ("--------------------------------------------------")
if ($Clean) {
    Write-Host ("Reclaimed approximately {0}." -f (Format-MB $totalBytes)) -ForegroundColor Green
} else {
    Write-Host ("Total reclaimable dev/temp storage: {0}" -f (Format-MB $totalBytes)) -ForegroundColor Yellow
    Write-Host "Run with -Clean to delete these build caches and stale temp items." -ForegroundColor Gray
}
