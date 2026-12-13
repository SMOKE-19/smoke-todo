@echo off
setlocal
set "SMOKE_UPDATE_SCRIPT=%~f0"
powershell.exe -NoLogo -NoProfile -Command "$s=[IO.File]::ReadAllText($env:SMOKE_UPDATE_SCRIPT); & ([scriptblock]::Create($s.Substring($s.LastIndexOf('# POWERSHELL ENTRY')+18)))"
if errorlevel 1 (
  echo Update failed. The installed version has been kept unless the installer reported an error.
  pause
  exit /b 1
)
exit /b 0
# POWERSHELL ENTRY
$ErrorActionPreference = 'Stop'
$base = ''
$dir = Join-Path $env:LOCALAPPDATA 'SmokeTodoUpdater'
$stamp = Join-Path $dir 'installed.sha256'
$lock = $null
$work = $null
try {
    if (!$base) { $base = $env:SMOKE_TODO_UPDATE_BASE_URL }
    if (!$base) { throw 'Set SMOKE_TODO_UPDATE_BASE_URL to your trusted HTTPS update directory.' }
    $uri = [Uri]::new($base, [UriKind]::Absolute)
    if ($uri.Scheme -ne 'https' -or !$uri.Host -or $uri.UserInfo -or $uri.Query -or $uri.Fragment) {
        throw 'Expected an HTTPS update directory without credentials, query or fragment.'
    }
    $base = $uri.AbsoluteUri.TrimEnd('/') + '/'
    [IO.Directory]::CreateDirectory($dir) | Out-Null
    $lock = [IO.File]::Open((Join-Path $dir 'update.lock'), 'OpenOrCreate', 'ReadWrite', 'None')
    $manifest = (Invoke-WebRequest -UseBasicParsing -MaximumRedirection 0 -Uri ($base + 'latest.json')).Content | ConvertFrom-Json
    $hash = [string]$manifest.sha256
    if ($manifest.product -cne 'smoke-todo' -or $manifest.platform -cne 'windows-x64' -or $hash -cnotmatch '^[0-9a-f]{64}$') {
        throw 'Invalid Smoke Todo update manifest.'
    }
    if ($manifest.ui -ceq 'gpui' -and ([string]$manifest.exeSha256) -cnotmatch '^[0-9a-f]{64}$') { throw 'Invalid GPUI executable checksum.' }
    $installedExe = Join-Path $env:LOCALAPPDATA 'Smoke Todo\smoke-todo.exe'
    $registry = [Microsoft.Win32.RegistryKey]::OpenBaseKey('CurrentUser', 'Registry64')
    try {
        $entry = $registry.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Uninstall\Smoke Todo')
        if ($entry) {
            try {
                $location = ([string]$entry.GetValue('InstallLocation')).Trim('"')
                if ($location) {
                    $existing = Join-Path $location 'smoke-todo.exe'
                    if (Test-Path -LiteralPath $existing -PathType Leaf) { $installedExe = $existing }
                }
            } finally { $entry.Dispose() }
        }
    } finally { $registry.Dispose() }
    if ((Test-Path -LiteralPath $installedExe) -and (Test-Path -LiteralPath $stamp)) {
        $installed = [IO.File]::ReadAllLines($stamp)
        if ($installed.Count -eq 2 -and $installed[0] -eq $hash -and (Get-FileHash -LiteralPath $installedExe).Hash -eq $installed[1]) {
            Write-Host 'Smoke Todo is up to date.'
            return
        }
    }
    $work = Join-Path $dir ([guid]::NewGuid().ToString())
    [IO.Directory]::CreateDirectory($work) | Out-Null
    $file = Join-Path $work 'smoke-todo-latest-windows-x64-setup.exe'
    Write-Host ('Downloading Smoke Todo {0} ({1})...' -f $manifest.version, $manifest.ui)
    Invoke-WebRequest -UseBasicParsing -MaximumRedirection 0 -Uri ($base + $hash + '.exe') -OutFile $file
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
    if ($manifest.exeSha256 -and $actual -ne $manifest.exeSha256) { throw 'Installed executable checksum mismatch.' }
    [IO.File]::WriteAllLines($stamp, [string[]]@($hash, $actual))
    Write-Host 'Smoke Todo updated.'
} catch {
    Write-Host $_.Exception.Message
    exit 1
} finally {
    if ($work -and (Test-Path -LiteralPath $work)) { Remove-Item -LiteralPath $work -Force -Recurse }
    if ($lock) { $lock.Dispose() }
}
