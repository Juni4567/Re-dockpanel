@echo off
setlocal EnableExtensions EnableDelayedExpansion

cd /d "%~dp0"

set "GH_REPO=Juni4567/Re-dockpanel"
set "ISCC_MAX_ATTEMPTS=5"

echo ============================================================
echo   DockPanel Production Build ^& GitHub Release
echo ============================================================
echo.

REM --- 1. Preflight checks (before mutating any files) ---
set "BUMP_KIND=%~1"
if "%BUMP_KIND%"=="" set "BUMP_KIND=patch"
if /I "%BUMP_KIND%"=="-h" goto :usage
if /I "%BUMP_KIND%"=="--help" goto :usage

for %%T in (git npm cargo gh powershell) do (
    where %%T >nul 2>&1
    if errorlevel 1 (
        echo [ERROR] Required tool not found in PATH: %%T
        exit /b 1
    )
)

set "ISCC_EXE="
where iscc >nul 2>&1 && set "ISCC_EXE=iscc"
if "%ISCC_EXE%"=="" if exist "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe" set "ISCC_EXE=%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
if "%ISCC_EXE%"=="" if exist "%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe" set "ISCC_EXE=%ProgramFiles(x86)%\Inno Setup 6\ISCC.exe"
if "%ISCC_EXE%"=="" if exist "%ProgramFiles%\Inno Setup 6\ISCC.exe" set "ISCC_EXE=%ProgramFiles%\Inno Setup 6\ISCC.exe"
if "%ISCC_EXE%"=="" (
    echo [ERROR] Inno Setup 6 ^(ISCC.exe^) not found. Cannot build DockPanel-Desktop-Setup.exe.
    exit /b 1
)

git remote get-url origin >nul 2>&1
if errorlevel 1 (
    echo [ERROR] Git remote 'origin' is not configured.
    exit /b 1
)

gh auth status >nul 2>&1
if errorlevel 1 (
    echo [ERROR] GitHub CLI is not authenticated. Run 'gh auth login' first.
    exit /b 1
)

set "DIRTY_TRACKED="
for /f "delims=" %%L in ('git status --porcelain -uno') do set "DIRTY_TRACKED=1"
if defined DIRTY_TRACKED (
    echo [ERROR] Working tree has uncommitted tracked changes. Commit or stash them before releasing.
    git status --short -uno
    exit /b 1
)

REM --- 2. Compute target version from highest of Cargo.toml / latest git tag ---
set "NEW_VERSION="
for /f "usebackq delims=" %%V in (`powershell -NoProfile -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "try {" ^
    "  $q = [char]34;" ^
    "  $content = [System.IO.File]::ReadAllText((Resolve-Path 'desktop\dockpanel-app\Cargo.toml').Path);" ^
    "  $base = [version]'0.0.0';" ^
    "  if ($content -match ('(?m)^version\s*=\s*' + $q + '(\d+\.\d+\.\d+)' + $q)) { $base = [version]$matches[1] }" ^
    "  $tags = @(git tag -l 'v*' | ForEach-Object { $_ -replace '^v','' } | Where-Object { $_ -match '^\d+\.\d+\.\d+$' } | ForEach-Object { [version]$_ });" ^
    "  if ($tags.Count -gt 0) { $maxTag = ($tags | Sort-Object -Descending | Select-Object -First 1); if ($maxTag -gt $base) { $base = $maxTag } }" ^
    "  $k = $env:BUMP_KIND;" ^
    "  if ($k -match '^\d+\.\d+\.\d+$') {" ^
    "    $next = [version]$k;" ^
    "    if ($tags -contains $next) { throw ('Tag v' + $k + ' already exists.') }" ^
    "  } elseif ($k -eq 'major') {" ^
    "    $next = [version]('{0}.0.0' -f ($base.Major + 1));" ^
    "  } elseif ($k -eq 'minor') {" ^
    "    $next = [version]('{0}.{1}.0' -f $base.Major, ($base.Minor + 1));" ^
    "  } elseif ($k -eq 'patch') {" ^
    "    $next = [version]('{0}.{1}.{2}' -f $base.Major, $base.Minor, ($base.Build + 1));" ^
    "  } else {" ^
    "    throw ('Unsupported bump argument: ' + $k + ' (expected patch, minor, major, or X.Y.Z)');" ^
    "  }" ^
    "  if ($k -ne $next.ToString()) {" ^
    "    while ($tags -contains $next) { $next = [version]('{0}.{1}.{2}' -f $next.Major, $next.Minor, ($next.Build + 1)) }" ^
    "  }" ^
    "  Write-Output $next.ToString();" ^
    "} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }"`) do set "NEW_VERSION=%%V"
if errorlevel 1 exit /b 1

if "%NEW_VERSION%"=="" (
    echo [ERROR] Could not determine target release version.
    exit /b 1
)

set "TAG=v%NEW_VERSION%"
git rev-parse -q --verify "refs/tags/%TAG%" >nul 2>&1
if not errorlevel 1 (
    echo [ERROR] Git tag %TAG% already exists.
    exit /b 1
)

echo [1/7] Target release version: %TAG% ^(%BUMP_KIND%^) -^> %GH_REPO%

REM --- 3. Collect commit titles since last tag (UTF-8 no BOM, LF) ---
set "NOTES_FILE=%TEMP%\dockpanel-release-notes-%NEW_VERSION%.md"
powershell -NoProfile -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "try {" ^
    "  $utf8NoBom = New-Object System.Text.UTF8Encoding($false);" ^
    "  $lastTag = '';" ^
    "  $prevEap = $ErrorActionPreference; $ErrorActionPreference = 'Continue';" ^
    "  $desc = & git describe --tags --abbrev=0 2>$null;" ^
    "  $descRc = $LASTEXITCODE; $ErrorActionPreference = $prevEap;" ^
    "  if ($descRc -eq 0 -and $desc) { $lastTag = ('' + $desc).Trim() }" ^
    "  $range = if ($lastTag) { $lastTag + '..HEAD' } else { 'HEAD' };" ^
    "  $fmt = '--pretty=format:- ' + [char]37 + 's';" ^
    "  $commits = @(& git log $range --no-merges $fmt | Where-Object { $_ -and $_.Trim().Length -gt 0 });" ^
    "  if ($commits.Count -eq 0) { $commits = @('- Maintenance and production build release') }" ^
    "  $notes = ($commits -join [char]10) + [char]10;" ^
    "  [System.IO.File]::WriteAllText($env:NOTES_FILE, $notes, $utf8NoBom);" ^
    "  if ($lastTag) { Write-Host ('Changes since ' + $lastTag + ':') } else { Write-Host 'Changelog entries:' }" ^
    "  Write-Host $notes;" ^
    "} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }"
if errorlevel 1 (
    echo [ERROR] Failed to collect commit titles for changelog.
    exit /b 1
)

REM --- 4. Bump all 17 version files & safely prepend CHANGELOG.md ---
echo [2/7] Bumping version to %NEW_VERSION% across all 17 manifests/lockfiles...
powershell -NoProfile -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "try {" ^
    "  $q = [char]34; $d = [char]36; $lf = [string][char]10;" ^
    "  $ver = $env:NEW_VERSION;" ^
    "  $utf8NoBom = New-Object System.Text.UTF8Encoding($false);" ^
    "  function Replace-Exact([string]$rel, [string]$pattern, [int]$expected) {" ^
    "    if (-not (Test-Path -LiteralPath $rel)) { throw ('Missing version file: ' + $rel) }" ^
    "    $p = (Resolve-Path -LiteralPath $rel).Path;" ^
    "    $orig = [System.IO.File]::ReadAllText($p, $utf8NoBom);" ^
    "    $script:cnt = 0;" ^
    "    $eval = [System.Text.RegularExpressions.MatchEvaluator]{ param($m) $script:cnt++; return ($m.Groups[1].Value + $ver + $m.Groups[2].Value) };" ^
    "    $updated = ([regex]::new($pattern)).Replace($orig, $eval, $expected);" ^
    "    if ($script:cnt -ne $expected) { throw ('Expected ' + $expected + ' match(es) in ' + $rel + ', found ' + $script:cnt) }" ^
    "    [System.IO.File]::WriteAllText($p, $updated, $utf8NoBom);" ^
    "  }" ^
    "  $cargoTomls = @(" ^
    "    'desktop\dockpanel-app\Cargo.toml'," ^
    "    'desktop\dockpanel-cli\Cargo.toml'," ^
    "    'desktop\dockpanel-runtime\Cargo.toml'," ^
    "    'desktop\host-helper\Cargo.toml'," ^
    "    'panel\agent\Cargo.toml'," ^
    "    'panel\backend\Cargo.toml'," ^
    "    'panel\cli\Cargo.toml'," ^
    "    'panel\mcp\Cargo.toml'" ^
    "  );" ^
    "  foreach ($f in $cargoTomls) { Replace-Exact $f ('(?m)^(version\s*=\s*' + $q + ')[^' + $q + ']+(' + $q + ')') 1 }" ^
    "  $cargoLocks = @(" ^
    "    @{ file = 'desktop\Cargo.lock'; pkgs = @('dockpanel-app','dockpanel-cli','dockpanel-host-helper','dockpanel-runtime') }," ^
    "    @{ file = 'panel\agent\Cargo.lock'; pkgs = @('dockpanel-agent') }," ^
    "    @{ file = 'panel\backend\Cargo.lock'; pkgs = @('dockpanel-api') }," ^
    "    @{ file = 'panel\cli\Cargo.lock'; pkgs = @('dockpanel') }," ^
    "    @{ file = 'panel\mcp\Cargo.lock'; pkgs = @('dockpanel-mcp') }" ^
    "  );" ^
    "  foreach ($entry in $cargoLocks) {" ^
    "    foreach ($pkg in $entry.pkgs) {" ^
    "      $pat = '(?m)(^\[\[package\]\]\r?\nname = ' + $q + [regex]::Escape($pkg) + $q + '\r?\nversion = ' + $q + ')[^' + $q + ']+(' + $q + ')';" ^
    "      Replace-Exact $entry.file $pat 1;" ^
    "    }" ^
    "  }" ^
    "  Replace-Exact 'panel\frontend\package.json' ('(' + $q + 'version' + $q + '\s*:\s*' + $q + ')[^' + $q + ']+(' + $q + ')') 1;" ^
    "  Replace-Exact 'panel\frontend\package-lock.json' ('(' + $q + 'name' + $q + ':\s*' + $q + 'dockpanel-frontend' + $q + ',\r?\n\s*' + $q + 'version' + $q + ':\s*' + $q + ')[^' + $q + ']+(' + $q + ')') 2;" ^
    "  Replace-Exact 'desktop\installer\setup.iss' ('(?m)^(#define MyAppVersion\s+' + $q + ')[^' + $q + ']+(' + $q + ')') 1;" ^
    "  Replace-Exact 'desktop\installer\install.ps1' ('(?m)^(\' + $d + 'AppVersion\s*=\s*' + $q + ')[^' + $q + ']+(' + $q + ')') 1;" ^
    "  $clPath = (Resolve-Path -LiteralPath 'CHANGELOG.md').Path;" ^
    "  $origBytes = [System.IO.File]::ReadAllBytes($clPath);" ^
    "  if ($origBytes.Length -eq 0) { throw 'CHANGELOG.md is empty; refusing to modify.' }" ^
    "  $cl = $utf8NoBom.GetString($origBytes);" ^
    "  $heading = '## [' + $ver + ']';" ^
    "  if ($cl -notmatch ('(?m)^' + [regex]::Escape($heading))) {" ^
    "    $eol = if ($cl.IndexOf([char]13) -ge 0) { [string][char]13 + $lf } else { $lf };" ^
    "    $date = Get-Date -Format 'yyyy-MM-dd';" ^
    "    $notesRaw = [System.IO.File]::ReadAllText($env:NOTES_FILE, $utf8NoBom).TrimEnd();" ^
    "    $notesNorm = ($notesRaw -split '\r?\n') -join $eol;" ^
    "    $section = $heading + ' - ' + $date + $eol + $eol + $notesNorm + $eol + $eol;" ^
    "    $m = [regex]::Match($cl, '(?m)^## \[');" ^
    "    if (-not $m.Success) { throw 'Could not find existing release heading (## [) in CHANGELOG.md.' }" ^
    "    $updatedCl = $cl.Insert($m.Index, $section);" ^
    "    $newBytes = $utf8NoBom.GetBytes($updatedCl);" ^
    "    if ($newBytes.Length -le $origBytes.Length) { throw ('CHANGELOG.md unexpectedly shrank (' + $origBytes.Length + ' -> ' + $newBytes.Length + ' bytes).') }" ^
    "    $tmp = $clPath + '.tmp';" ^
    "    [System.IO.File]::WriteAllBytes($tmp, $newBytes);" ^
    "    [System.IO.File]::Copy($tmp, $clPath, $true);" ^
    "    [System.IO.File]::Delete($tmp);" ^
    "  }" ^
    "} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }"
if errorlevel 1 (
    echo [ERROR] Version bump or CHANGELOG update failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

echo Verifying locked Cargo metadata across all 5 workspaces...
for %%M in (desktop\Cargo.toml panel\agent\Cargo.toml panel\backend\Cargo.toml panel\cli\Cargo.toml panel\mcp\Cargo.toml) do (
    cargo metadata --locked --no-deps --manifest-path "%%M" >nul
    if errorlevel 1 (
        echo [ERROR] cargo metadata --locked failed for %%M
        del /Q "%NOTES_FILE%" >nul 2>&1
        exit /b 1
    )
)

REM --- 5. Build production frontend ---
echo [3/7] Building production frontend ^(panel\frontend^)...
pushd panel\frontend
call npm run build
set "FE_RC=%ERRORLEVEL%"
popd
git checkout -- panel\frontend\tsconfig.tsbuildinfo >nul 2>&1
if not "%FE_RC%"=="0" (
    echo [ERROR] Frontend production build failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

REM --- 6. Build desktop workspace & Inno Setup installer ---
echo [4/7] Building Desktop Rust workspace ^(--release --locked^)...
cargo build --release --locked --manifest-path desktop\Cargo.toml --workspace
if errorlevel 1 (
    echo [ERROR] Desktop workspace release build failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

if not exist "desktop\installer\bin" mkdir "desktop\installer\bin"
for %%B in (dockpanel.exe dockpanel-cli.exe dockpanel-host-helper.exe) do (
    if not exist "desktop\target\release\%%B" (
        echo [ERROR] Expected workspace binary not found: desktop\target\release\%%B
        del /Q "%NOTES_FILE%" >nul 2>&1
        exit /b 1
    )
    copy /Y "desktop\target\release\%%B" "desktop\installer\bin\%%B" >nul
    if errorlevel 1 (
        echo [ERROR] Failed to stage desktop\target\release\%%B
        del /Q "%NOTES_FILE%" >nul 2>&1
        exit /b 1
    )
)

set "APP_ASSET=desktop\installer\bin\dockpanel.exe"
set "CLI_ASSET=desktop\installer\bin\dockpanel-cli.exe"
set "SETUP_ASSET=desktop\installer\DockPanel-Desktop-Setup.exe"
set "SHA_ASSET=desktop\installer\DockPanel-Desktop-Setup.exe.sha256"

set "CLI_VER="
for /f "usebackq delims=" %%V in (`"%CLI_ASSET%" --version`) do set "CLI_VER=%%V"
if /I not "%CLI_VER%"=="dockpanel %NEW_VERSION%" (
    echo [ERROR] Unexpected dockpanel-cli.exe version: '%CLI_VER%' ^(expected 'dockpanel %NEW_VERSION%'^)
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

echo [5/7] Compiling Inno Setup installer ^(up to %ISCC_MAX_ATTEMPTS% attempts for transient AV file locks^)...
set "ISCC_OK="
for /L %%A in (1,1,%ISCC_MAX_ATTEMPTS%) do (
    if not defined ISCC_OK (
        echo   ISCC attempt %%A/%ISCC_MAX_ATTEMPTS%...
        "%ISCC_EXE%" "desktop\installer\setup.iss"
        if not errorlevel 1 (
            set "ISCC_OK=1"
        ) else (
            if %%A LSS %ISCC_MAX_ATTEMPTS% (
                echo   [WARN] ISCC.exe exited non-zero ^(often transient EndUpdateResource 110 lock^); retrying in 3s...
                ping -n 4 127.0.0.1 >nul
            )
        )
    )
)
if not defined ISCC_OK (
    echo [ERROR] ISCC.exe failed after %ISCC_MAX_ATTEMPTS% attempts.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)
if not exist "%SETUP_ASSET%" (
    echo [ERROR] Installer was not produced at %SETUP_ASSET%.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

powershell -NoProfile -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "$pv = ('' + (Get-Item -LiteralPath $env:SETUP_ASSET).VersionInfo.ProductVersion).Trim();" ^
    "if ($pv -ne $env:NEW_VERSION) { [Console]::Error.WriteLine('Installer ProductVersion mismatch: ' + $pv + ' (expected ' + $env:NEW_VERSION + ')'); exit 1 }"
if errorlevel 1 (
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

REM --- 7. Generate SHA-256 manifest (kept untracked) & append checksums to release notes ---
powershell -NoProfile -Command ^
    "$ErrorActionPreference = 'Stop';" ^
    "try {" ^
    "  $utf8NoBom = New-Object System.Text.UTF8Encoding($false);" ^
    "  $lf = [string][char]10; $bt = [string][char]96;" ^
    "  function Sha256-Hex([string]$rel) {" ^
    "    $p = (Resolve-Path -LiteralPath $rel).Path;" ^
    "    $sha = [System.Security.Cryptography.SHA256]::Create();" ^
    "    try { $fs = [System.IO.File]::OpenRead($p); try { return [System.BitConverter]::ToString($sha.ComputeHash($fs)).Replace('-', '').ToLowerInvariant() } finally { $fs.Dispose() } }" ^
    "    finally { $sha.Dispose() }" ^
    "  }" ^
    "  $hSetup = Sha256-Hex $env:SETUP_ASSET;" ^
    "  $hCli = Sha256-Hex $env:CLI_ASSET;" ^
    "  $hApp = Sha256-Hex $env:APP_ASSET;" ^
    "  $shaBody = ($hSetup + '  DockPanel-Desktop-Setup.exe' + $lf + $hCli + '  dockpanel-cli.exe' + $lf + $hApp + '  dockpanel.exe' + $lf);" ^
    "  $shaPath = Join-Path (Get-Location).Path $env:SHA_ASSET;" ^
    "  [System.IO.File]::WriteAllText($shaPath, $shaBody, $utf8NoBom);" ^
    "  $notes = [System.IO.File]::ReadAllText($env:NOTES_FILE, $utf8NoBom);" ^
    "  $extra = ($lf + '## Checksums (SHA-256)' + $lf" ^
    "    + '- ' + $bt + 'DockPanel-Desktop-Setup.exe' + $bt + ': ' + $bt + $hSetup + $bt + $lf" ^
    "    + '- ' + $bt + 'dockpanel-cli.exe' + $bt + ': ' + $bt + $hCli + $bt + $lf" ^
    "    + '- ' + $bt + 'dockpanel.exe' + $bt + ' (bundled in setup): ' + $bt + $hApp + $bt + $lf);" ^
    "  [System.IO.File]::WriteAllText($env:NOTES_FILE, $notes + $extra, $utf8NoBom);" ^
    "} catch { [Console]::Error.WriteLine($_.Exception.Message); exit 1 }"
if errorlevel 1 (
    echo [ERROR] Failed to write SHA-256 checksums.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

REM --- 8. Stage ONLY the 18 release files, commit, tag, and push to origin ---
echo [6/7] Staging 18 release files, committing, tagging %TAG%, and pushing to origin...
git add -- ^
    CHANGELOG.md ^
    desktop\Cargo.lock ^
    desktop\dockpanel-app\Cargo.toml ^
    desktop\dockpanel-cli\Cargo.toml ^
    desktop\dockpanel-runtime\Cargo.toml ^
    desktop\host-helper\Cargo.toml ^
    desktop\installer\install.ps1 ^
    desktop\installer\setup.iss ^
    panel\agent\Cargo.lock ^
    panel\agent\Cargo.toml ^
    panel\backend\Cargo.lock ^
    panel\backend\Cargo.toml ^
    panel\cli\Cargo.lock ^
    panel\cli\Cargo.toml ^
    panel\frontend\package-lock.json ^
    panel\frontend\package.json ^
    panel\mcp\Cargo.lock ^
    panel\mcp\Cargo.toml
if errorlevel 1 (
    echo [ERROR] git add failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

git diff --cached --quiet
if errorlevel 1 (
    git commit -m "chore(release): %TAG%"
    if errorlevel 1 (
        echo [ERROR] git commit failed.
        del /Q "%NOTES_FILE%" >nul 2>&1
        exit /b 1
    )
) else (
    echo [ERROR] No staged release changes found; refusing to tag.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

git tag -a "%TAG%" -m "Release %TAG%"
if errorlevel 1 (
    echo [ERROR] git tag failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

git push origin HEAD "%TAG%"
if errorlevel 1 (
    echo [ERROR] git push to origin failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

REM --- 9. Create GitHub Release with 3-asset layout ---
echo [7/7] Publishing GitHub Release %TAG% on %GH_REPO%...
gh release create "%TAG%" "%SETUP_ASSET%" "%CLI_ASSET%" "%SHA_ASSET%" ^
    -R "%GH_REPO%" ^
    --title "%TAG%" ^
    --notes-file "%NOTES_FILE%" ^
    --latest ^
    --verify-tag
if errorlevel 1 (
    echo [ERROR] gh release create failed.
    del /Q "%NOTES_FILE%" >nul 2>&1
    exit /b 1
)

del /Q "%NOTES_FILE%" >nul 2>&1
echo.
echo ============================================================
echo   Release %TAG% built, pushed, and published on GitHub!
echo ============================================================
exit /b 0

:usage
echo Usage: %~nx0 [patch^|minor^|major^|X.Y.Z]
exit /b 0
