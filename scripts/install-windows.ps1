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
} finally {
    $lock.Dispose()
}

$programs = [Environment]::GetFolderPath('Programs')
$shortcutPath = Join-Path $programs 'tgrust.lnk'
$shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcutPath)
$shortcut.TargetPath = $launcher
$shortcut.WorkingDirectory = $install
$shortcut.IconLocation = "$(Join-Path $destination 'bin\tgrust.exe'),0"
$shortcut.Description = 'tgrust - Telegram'
$shortcut.WindowStyle = 7
$shortcut.Save()
Write-Output "Installed tgrust in $destination"
Write-Output "Start menu shortcut: $shortcutPath"
