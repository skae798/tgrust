[CmdletBinding()]
param([string]$PackageDirectory = $PSScriptRoot)

$ErrorActionPreference = 'Stop'
$package = (Resolve-Path -LiteralPath $PackageDirectory).Path
$manifest = Get-Content -LiteralPath (Join-Path $package 'build-manifest.json') -Raw | ConvertFrom-Json
if ($manifest.target -ne 'x86_64-pc-windows-gnu' -or $manifest.profile -ne 'release') {
    throw 'The package must be a Windows x86-64 release build.'
}
$install = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\tgrust'
$versions = Join-Path $install 'versions'
New-Item -ItemType Directory -Path $versions -Force | Out-Null

# Keep each runtime intact. An already running client can finish using its version.
$version = [Guid]::NewGuid().ToString('N')
$destination = Join-Path $versions $version
Copy-Item -LiteralPath $package -Destination $destination -Recurse
foreach ($file in $manifest.files) {
    $path = [IO.Path]::GetFullPath((Join-Path $destination $file.path))
    if (-not $path.StartsWith("$destination\", [StringComparison]::OrdinalIgnoreCase)) {
        throw "Manifest path leaves the package: $($file.path)"
    }
    if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $file.sha256) {
        throw "Package file does not match its manifest: $($file.path)"
    }
}

$launcher = Join-Path $install 'tgrust.cmd'
@"
@echo off
setlocal
set /p "version="<"%~dp0current.txt"
if not defined version exit /b 1
call "%~dp0versions\%version%\tgrust.cmd" %*
"@ | Set-Content -LiteralPath $launcher -Encoding ascii
# Keep the shell target stable across both manual and in-app updates.
$native = Join-Path $install 'tgrust.exe'
$next = Join-Path $install "launcher-$version.exe"
Copy-Item -LiteralPath (Join-Path $destination 'tgrust-launcher.exe') -Destination $next
if ([IO.File]::Exists($native)) {
    [IO.File]::Replace($next, $native, [NullString]::Value)
} else {
    [IO.File]::Move($next, $native)
}
$process = Start-Process -FilePath $native -ArgumentList '--create-shortcut' -WindowStyle Hidden -PassThru -Wait
$template = Join-Path $install 'tgrust.lnk'
if ($process.ExitCode -ne 0 -or !(Test-Path -LiteralPath $template)) {
    throw 'Failed to create the Windows application shortcut'
}
$pointer = Join-Path $install "current-$version.txt"
Set-Content -LiteralPath $pointer -Value $version -Encoding ascii
$current = Join-Path $install 'current.txt'
$lock = [IO.File]::Open((Join-Path $install 'update.lock'), 'OpenOrCreate', 'Write', 'ReadWrite')
try {
    $lock.Lock(0, 1)
    if ([IO.File]::Exists($current)) {
        [IO.File]::Replace($pointer, $current, [NullString]::Value)
    } else {
        [IO.File]::Move($pointer, $current)
    }
    # Scan codecs in their final location before the first client start.
    try {
        $prepare = Start-Process -FilePath $native -ArgumentList '--prepare-media' -WindowStyle Hidden -PassThru
        if (!$prepare.WaitForExit(40000) -or $prepare.ExitCode -ne 0) {
            Write-Warning 'Media initialization deferred to the first launch.'
        }
    } catch {
        Write-Warning 'Media initialization deferred to the first launch.'
    }
} finally {
    $lock.Dispose()
}

$programs = [Environment]::GetFolderPath('Programs')
$shortcutPath = Join-Path $programs 'tgrust.lnk'
Copy-Item -LiteralPath $template -Destination $shortcutPath -Force
# Migrate only existing tgrust shortcuts owned by this installation.
$startup = [Environment]::GetFolderPath('Startup')
$pins = Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar'
$links = @(Get-ChildItem -LiteralPath $startup -Filter 'tgrust - *.lnk' -File | Select-Object -ExpandProperty FullName)
if (Test-Path -LiteralPath $pins) {
    $links += @(Get-ChildItem -LiteralPath $pins -Filter 'tgrust*.lnk' -File | Select-Object -ExpandProperty FullName)
}
$shell = New-Object -ComObject WScript.Shell
foreach ($path in $links) {
    if (!(Test-Path -LiteralPath $path)) { continue }
    $link = $shell.CreateShortcut($path)
    if (!$link.Arguments -and ($link.TargetPath -eq $launcher -or $link.TargetPath -eq $native -or
        $link.TargetPath -match ('^' + [regex]::Escape($versions) + '\\[a-z0-9-]+\\bin\\tgrust\.exe$'))) {
        Copy-Item -LiteralPath $template -Destination $path -Force
    }
}
Write-Output "Installed tgrust in $destination"
Write-Output "Start menu shortcut: $shortcutPath"
