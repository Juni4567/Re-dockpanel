@echo off
setlocal EnableExtensions EnableDelayedExpansion

cd /d "%~dp0"

echo ============================================================
echo   DockPanel Production Build ^& GitHub Release
echo ============================================================
echo.

REM --- 1. Check required tools ---
for %%T in (git npm cargo gh powershell) do (
    where %%T >nul 2>&1
    if errorlevel 1 (
        echo [ERROR] Required tool not found in PATH: %%T
        exit /b 1
    )
)

REM --- 2. Auto-bump version from highest of Cargo.toml / latest git tag (default: patch) ---
set "BUMP_KIND=%~1"
if "%BUMP_KIND%"=="" set "BUMP_KIND=patch"

for /f "usebackq delims=" %%V in (`powershell -NoProfile -Command ^
    "$q = [char]34;" ^
    "$content = Get-Content 'desktop\dockpanel-app\Cargo.toml' -Raw;" ^
    "$base = [version]'0.0.0';" ^
    "if ($content -match ('version\s*=\s*' + $q + '(\d+\.\d+\.\d+)' + $q)) { $base = [version]$matches[1] }" ^
    "$tags = @(git tag -l 'v*' | ForEach-Object { $_ -replace '^v','' } | Where-Object { $_ -match '^\d+\.\d+\.\d+$' } | ForEach-Object { [version]$_ });" ^
    "if ($tags.Count -gt 0) { $maxTag = ($tags | Sort-Object -Descending | Select-Object -First 1); if ($maxTag -gt $base) { $base = $maxTag } }" ^
    "$k = '%BUMP_KIND%';" ^
    "if ($k -match '^\d+\.\d+\.\d+$') { $next = [version]$k }" ^
    "elseif ($k -eq 'major') { $next = [version]('{0}.0.0' -f ($base.Major+1)) }" ^
    "elseif ($k -eq 'minor') { $next = [version]('{0}.{1}.0' -f $base.Major, ($base.Minor+1)) }" ^
    "else { $next = [version]('{0}.{1}.{2}' -f $base.Major, $base.Minor, ($base.Build+1)) }" ^
    "while ($tags -contains $next) { $next = [version]('{0}.{1}.{2}' -f $next.Major, $next.Minor, ($next.Build+1)) }" ^
    "Write-Output $next.ToString()"`) do set "NEW_VERSION=%%V"

if "%NEW_VERSION%"=="" (
    echo [ERROR] Could not determine version from desktop\dockpanel-app\Cargo.toml
    exit /b 1
)

set "TAG=v%NEW_VERSION%"
echo [1/6] Target release version: %TAG% (%BUMP_KIND%)

REM --- 3. Collect commit titles since last tag for changelog ---
set "LAST_TAG="
for /f "usebackq delims=" %%T in (`git describe --tags --abbrev=0 2^>nul`) do set "LAST_TAG=%%T"

set "NOTES_FILE=%TEMP%\dockpanel-release-notes-%NEW_VERSION%.md"
powershell -NoProfile -Command ^
    "$lastTag = '%LAST_TAG%';" ^
    "$range = if ($lastTag) { \"$lastTag..HEAD\" } else { 'HEAD' };" ^
    "$commits = @(git log $range --no-merges --pretty=format:'- %%s');" ^
    "if (-not $commits -or $commits.Count -eq 0) { $commits = @('- Maintenance and production build release') }" ^
    "$notes = ($commits -join \"`n\") + \"`n\";" ^
    "Set-Content -Path '%NOTES_FILE%' -Value $notes -Encoding UTF8;" ^
    "Write-Host 'Changelog entries:';" ^
    "Write-Host $notes"
if errorlevel 1 (
    echo [ERROR] Failed to collect commit titles for changelog.
    exit /b 1
)

REM --- 4. Bump version in manifests & prepend CHANGELOG.md ---
echo [2/6] Bumping version to %NEW_VERSION% across manifests...
powershell -NoProfile -Command ^
    "$q = [char]34;" ^
    "$ver = '%NEW_VERSION%';" ^
    "$utf8NoBom = New-Object System.Text.UTF8Encoding($false);" ^
    "$cargoFiles = @(" ^
    "  'desktop\dockpanel-app\Cargo.toml'," ^
    "  'desktop\dockpanel-cli\Cargo.toml'," ^
    "  'desktop\dockpanel-runtime\Cargo.toml'," ^
    "  'desktop\host-helper\Cargo.toml'," ^
    "  'panel\agent\Cargo.toml'," ^
    "  'panel\backend\Cargo.toml'," ^
    "  'panel\cli\Cargo.toml'," ^
    "  'panel\mcp\Cargo.toml'" ^
    ");" ^
    "foreach ($f in $cargoFiles) {" ^
    "  if (Test-Path $f) {" ^
    "    $p = (Resolve-Path $f).Path;" ^
    "    $c = [System.IO.File]::ReadAllText($p);" ^
    "    $c = [regex]::Replace($c, ('(?m)^version\s*=\s*' + $q + '[^' + $q + ']+' + $q), ('version = ' + $q + $ver + $q), 1);" ^
    "    [System.IO.File]::WriteAllText($p, $c, $utf8NoBom);" ^
    "  }" ^
    "}" ^
    "if (Test-Path 'panel\frontend\package.json') {" ^
    "  $p = (Resolve-Path 'panel\frontend\package.json').Path;" ^
    "  $c = [System.IO.File]::ReadAllText($p);" ^
    "  $c = [regex]::Replace($c, ($q + 'version' + $q + '\s*:\s*' + $q + '[^' + $q + ']+' + $q), ($q + 'version' + $q + ': ' + $q + $ver + $q), 1);" ^
    "  [System.IO.File]::WriteAllText($p, $c, $utf8NoBom);" ^
    "}" ^
    "if (Test-Path 'desktop\installer\setup.iss') {" ^
    "  $p = (Resolve-Path 'desktop\installer\setup.iss').Path;" ^
    "  $c = [System.IO.File]::ReadAllText($p);" ^
    "  $c = [regex]::Replace($c, ('#define MyAppVersion\s+' + $q + '[^' + $q + ']+' + $q), ('#define MyAppVersion ' + $q + $ver + $q), 1);" ^
    "  [System.IO.File]::WriteAllText($p, $c, $utf8NoBom);" ^
    "}" ^
    "$date = Get-Date -Format 'yyyy-MM-dd';" ^
    "$notes = [System.IO.File]::ReadAllText('%NOTES_FILE%');" ^
    "$section = ('## [' + $ver + '] - ' + $date + [Environment]::NewLine + [Environment]::NewLine + $notes + [Environment]::NewLine);" ^
    "if (Test-Path 'CHANGELOG.md') {" ^
    "  $p = (Resolve-Path 'CHANGELOG.md').Path;" ^
    "  $cl = [System.IO.File]::ReadAllText($p);" ^
    "  if ($cl -notmatch [regex]::Escape('## [' + $ver + ']')) {" ^
    "    if ($cl -match '(?m)^## \[') {" ^
    "      $idx = $cl.IndexOf('## [');" ^
    "      $cl = $cl.Insert($idx, $section);" ^
    "    } else {" ^
    "      $cl = $cl + [Environment]::NewLine + $section;" ^
    "    }" ^
    "    [System.IO.File]::WriteAllText($p, $cl, $utf8NoBom);" ^
    "  }" ^
    "} else {" ^
    "  [System.IO.File]::WriteAllText((Join-Path (Get-Location).Path 'CHANGELOG.md'), ('# Changelog' + [Environment]::NewLine + [Environment]::NewLine + $section), $utf8NoBom);" ^
    "}"
if errorlevel 1 (
    echo [ERROR] Version bump failed.
    exit /b 1
)

REM --- 5. Build production frontend & desktop binaries ---
echo [3/6] Building production frontend (panel\frontend)...
pushd panel\frontend
call npm run build
if errorlevel 1 (
    popd
    echo [ERROR] Frontend production build failed.
    exit /b 1
)
popd

echo [4/6] Building production Rust binaries...
pushd desktop\dockpanel-app
cargo build --release
if errorlevel 1 (
    popd
    echo [ERROR] dockpanel-app release build failed.
    exit /b 1
)
popd

pushd desktop\dockpanel-cli
cargo build --release
if errorlevel 1 (
    popd
    echo [ERROR] dockpanel-cli release build failed.
    exit /b 1
)
popd

pushd desktop\host-helper
cargo build --release
if errorlevel 1 (
    popd
    echo [ERROR] host-helper release build failed.
    exit /b 1
)
popd

if not exist "desktop\installer\bin" mkdir "desktop\installer\bin"
copy /Y "desktop\dockpanel-app\target\release\dockpanel.exe" "desktop\installer\bin\dockpanel.exe" >nul
copy /Y "desktop\dockpanel-cli\target\release\dockpanel-cli.exe" "desktop\installer\bin\dockpanel-cli.exe" >nul
copy /Y "desktop\host-helper\target\release\dockpanel-host-helper.exe" "desktop\installer\bin\dockpanel-host-helper.exe" >nul

set "SETUP_ASSET="
set "ISCC_EXE="
where iscc >nul 2>&1 && set "ISCC_EXE=iscc"
if "%ISCC_EXE%"=="" if exist "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" set "ISCC_EXE=%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
if "%ISCC_EXE%"=="" if exist "%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe" set "ISCC_EXE=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if "%ISCC_EXE%"=="" if exist "%ProgramFiles%\Inno Setup 6\ISCC.exe" set "ISCC_EXE=%ProgramFiles%\Inno Setup 6\ISCC.exe"
if "%ISCC_EXE%"=="" (
    echo [ERROR] Inno Setup 6 ^(ISCC.exe^) not found. Cannot build DockPanel-Desktop-Setup.exe.
    exit /b 1
)
echo Compiling Inno Setup installer...
"%ISCC_EXE%" "desktop\installer\setup.iss"
if errorlevel 1 (
    echo [ERROR] ISCC.exe failed to build DockPanel-Desktop-Setup.exe.
    exit /b 1
)
if exist "desktop\installer\DockPanel-Desktop-Setup.exe" set "SETUP_ASSET=desktop\installer\DockPanel-Desktop-Setup.exe"

REM --- 6. Commit & push release manifest changes (never `git add -A`) ---
echo [5/6] Staging, committing, and pushing release files...
git add -- CHANGELOG.md panel\frontend\package.json desktop\installer\setup.iss desktop\dockpanel-app\Cargo.toml desktop\dockpanel-cli\Cargo.toml desktop\dockpanel-runtime\Cargo.toml desktop\host-helper\Cargo.toml panel\agent\Cargo.toml panel\backend\Cargo.toml panel\cli\Cargo.toml panel\mcp\Cargo.toml
git diff --cached --quiet
if errorlevel 1 (
    git commit -m "chore(release): %TAG%"
    if errorlevel 1 (
        echo [ERROR] git commit failed.
        exit /b 1
    )
)
git push origin HEAD
if errorlevel 1 (
    echo [ERROR] git push failed.
    exit /b 1
)

REM --- 7. Append SHA-256 checksums & Create GitHub Release ---
echo [6/6] Computing SHA-256 checksums and creating GitHub Release %TAG%...
powershell -NoProfile -Command ^
    "$notesPath = $env:NOTES_FILE;" ^
    "$setupAsset = $env:SETUP_ASSET;" ^
    "$binAsset = 'desktop\installer\bin\dockpanel.exe';" ^
    "$extra = \"`n## Checksums (SHA-256)`n\";" ^
    "if ($setupAsset -and (Test-Path $setupAsset)) {" ^
    "  $h = (Get-FileHash -Path $setupAsset -Algorithm SHA256).Hash.ToUpper();" ^
    "  $extra += \"- ``DockPanel-Desktop-Setup.exe``: ``$h```n\";" ^
    "}" ^
    "if (Test-Path $binAsset) {" ^
    "  $h2 = (Get-FileHash -Path $binAsset -Algorithm SHA256).Hash.ToUpper();" ^
    "  $extra += \"- ``dockpanel.exe``: ``$h2```n\";" ^
    "}" ^
    "Add-Content -Path $notesPath -Value $extra -Encoding UTF8"
if errorlevel 1 (
    echo [ERROR] Failed to compute release SHA-256 checksums.
    exit /b 1
)

if defined SETUP_ASSET (
    gh release create "%TAG%" "desktop\installer\bin\dockpanel.exe" "%SETUP_ASSET%" --title "%TAG%" --notes-file "%NOTES_FILE%"
) else (
    gh release create "%TAG%" "desktop\installer\bin\dockpanel.exe" --title "%TAG%" --notes-file "%NOTES_FILE%"
)
if errorlevel 1 (
    echo [ERROR] gh release create failed.
    exit /b 1
)

del /Q "%NOTES_FILE%" >nul 2>&1
echo.
echo ============================================================
echo   Release %TAG% built, pushed, and published on GitHub!
echo ============================================================
exit /b 0
