@echo off
setlocal
set "SMOKE_UPDATE_SCRIPT=%~f0"
powershell.exe -NoLogo -NoProfile -Command "$s=[IO.File]::ReadAllText($env:SMOKE_UPDATE_SCRIPT); & ([scriptblock]::Create($s.Substring($s.LastIndexOf('# POWERSHELL ENTRY')+18)))"
if errorlevel 1 (
  pause
  exit /b 1
)
exit /b 0
# POWERSHELL ENTRY
$ErrorActionPreference = 'Stop'
$base = 'https://github.com/SMOKE-19/smoke-todo/releases/'
$ProgressPreference = 'SilentlyContinue'
$dir = Join-Path $env:LOCALAPPDATA 'SmokeTodoUpdater'
$stamp = Join-Path $dir 'installed.sha256'
$lock = $null
$work = $null
try {
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    $lock = [IO.File]::Open((Join-Path $dir 'update.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    $work = Join-Path $dir ([guid]::NewGuid().ToString())
    [IO.Directory]::CreateDirectory($work) | Out-Null
    $json = Join-Path $work 'latest.json'
    Invoke-WebRequest -UseBasicParsing -Uri ($base + 'latest/download/latest.json') -OutFile $json -TimeoutSec 30
    $manifest = [IO.File]::ReadAllText($json) | ConvertFrom-Json
    $hash = [string]$manifest.sha256
    $version = [string]$manifest.version
    if ($manifest.product -cne 'smoke-todo' -or $manifest.platform -cne 'windows-x64' -or $manifest.ui -cne 'gpui' -or
        $version -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+\z' -or $hash -cnotmatch '^[0-9a-f]{64}\z' -or
        ([string]$manifest.exeSha256) -cnotmatch '^[0-9a-f]{64}\z') {
        throw 'Invalid Smoke Todo update manifest.'
    }
    $installedVersion = ''
    $installedExe = Join-Path $env:LOCALAPPDATA 'Smoke Todo\smoke-todo.exe'
    $registry = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', 'Registry64')
    try {
        $entry = $registry.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo')
        if ($entry) {
            try {
                $location = ([string]$entry.GetValue('InstallLocation')).Trim('"')
                if ($location) {
                    $existing = Join-Path $location 'smoke-todo.exe'
                    if (Test-Path -LiteralPath $existing -PathType Leaf) {
                        $installedExe = $existing
                        $installedVersion = [string]$entry.GetValue('DisplayVersion')
                    }
                }
            } finally { $entry.Dispose() }
        }
    } finally { $registry.Dispose() }
    if ($installedVersion -eq $version -or (!$installedVersion -and (Test-Path -LiteralPath $installedExe -PathType Leaf) -and
        (Get-FileHash -LiteralPath $installedExe).Hash -eq $manifest.exeSha256)) {
        throw "Smoke Todo $version is already installed. No changes were made."
    }
    if ($installedVersion -match '^[0-9]+\.[0-9]+\.[0-9]+$') {
        if ([version]$installedVersion -gt [version]$version) {
            throw "Installed version $installedVersion is newer than $version. Downgrade cancelled."
        }
    }
    $name = "smoke-todo-$version-gpui-windows-x64-setup.exe"
    $file = Join-Path $work $name
    Write-Host ('Downloading Smoke Todo {0} ({1})...' -f $manifest.version, $manifest.ui)
    Invoke-WebRequest -UseBasicParsing -Uri ($base + "download/v$version/$name") -OutFile $file -TimeoutSec 180
    if ((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash -ne $hash) {
        throw 'Installer checksum mismatch; nothing was run.'
    }
    $running = @(Get-Process -Name 'smoke-todo','smoke-todo-gpui' -ErrorAction SilentlyContinue)
    if ($running.Count) {
        Write-Host 'Save your work and choose Quit in the Smoke Todo tray menu. Installation will continue automatically.'
        foreach ($app in $running) {
            if (!$app.WaitForExit(300000)) { throw 'Timed out waiting for Smoke Todo to quit; nothing was installed.' }
        }
    }
    $process = Start-Process -FilePath $file -ArgumentList '/S' -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Installer exit code: $($process.ExitCode)" }
    if (!(Test-Path -LiteralPath $installedExe)) { throw 'Installed executable not found.' }
    $actual = (Get-FileHash -LiteralPath $installedExe).Hash
    if ($actual -ne $manifest.exeSha256) { throw 'Installed executable checksum mismatch.' }
    [IO.File]::WriteAllLines($stamp, [string[]]@($hash, $actual))
    Write-Host 'Smoke Todo updated.'
} catch {
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
} finally {
    if ($work -and (Test-Path -LiteralPath $work)) { Remove-Item -LiteralPath $work -Force -Recurse }
    if ($lock) { $lock.Dispose() }
}
