[CmdletBinding()]
param(
    [string]$MsysRoot = 'C:\msys64',
    [string]$OutputDirectory,
    [ValidateSet('release', 'debug')][string]$Profile = 'release',
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$prefix = Join-Path (Resolve-Path -LiteralPath $MsysRoot).Path 'ucrt64'
if (-not (Test-Path -LiteralPath (Join-Path $prefix 'bin\cargo.exe'))) {
    throw 'Install the MSYS2 UCRT64 dependencies documented in docs/windows.md.'
}
$env:Path = (Join-Path $prefix 'bin') + ';' + $env:Path
$env:PKG_CONFIG_PATH = Join-Path $prefix 'lib\pkgconfig'
$env:LIBCLANG_PATH = Join-Path $prefix 'bin'
$env:CMAKE_GENERATOR = 'Ninja'
$revision = (& git -C $root rev-parse HEAD)
if ($LASTEXITCODE -ne 0) { throw 'Cannot determine source revision' }
$changes = & git -C $root status --porcelain --untracked-files=normal
if ($LASTEXITCODE -ne 0) { throw 'Cannot determine source checkout status' }
$dirty = [bool]$changes
$env:TGRUST_SOURCE_REVISION = $revision.Substring(0, 12) + $(if ($dirty) { '-dirty' })
if (-not $OutputDirectory) { $OutputDirectory = Join-Path $root 'dist\tgrust-windows-x86_64' }
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $OutputDirectory) {
    throw "Output already exists: $OutputDirectory. Choose a fresh directory to avoid stale runtime files."
}
Push-Location $root
try {
    if (-not $SkipBuild) {
        $buildArgs = @('build', '--locked', '-j', '3')
        if ($Profile -eq 'release') { $buildArgs += '--release' }
        & cargo @buildArgs
        if ($LASTEXITCODE -ne 0) { throw 'Windows compilation failed' }
    }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    $executable = Join-Path $target "$Profile\tgrust.exe"
    if (-not (Test-Path -LiteralPath $executable)) { throw "No executable: $executable" }
    $bin = Join-Path $OutputDirectory 'bin'
    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    Copy-Item -LiteralPath $executable -Destination $bin

    # The installed shortcut must never point inside versions\<id>.
    $scratch = Join-Path $OutputDirectory 'launcher-build'
    New-Item -ItemType Directory -Path $scratch | Out-Null
    # Match build.rs: preserve the full 256px RGBA PNG. Saving a shell
    # thumbnail via System.Drawing.Icon can quantize it to a 16-color palette.
    $png = [IO.File]::ReadAllBytes((Join-Path $root 'data\icons\hicolor\256x256\apps\io.github.skae798.tgrust.png'))
    $ico = [IO.BinaryWriter]::new([IO.File]::Create((Join-Path $scratch 'launcher.ico')))
    try {
        $ico.Write([byte[]](0,0,1,0,1,0, 0,0,0,0,1,0,32,0))
        $ico.Write([uint32]$png.Length)
        $ico.Write([uint32]22)
        $ico.Write($png)
    } finally { $ico.Dispose() }
    Push-Location $scratch
    try {
        '1 ICON "launcher.ico"' | Set-Content launcher.rc -Encoding ascii
        & windres -i launcher.rc -o launcher.o -O coff
        if ($LASTEXITCODE) { throw 'Launcher icon compilation failed' }
        & gcc -std=c11 -Wall -Wextra -Werror -Os -s -mwindows -municode (Join-Path $root 'src\windows_launcher.c') launcher.o -lole32 -luuid -o ..\tgrust-launcher.exe
        if ($LASTEXITCODE) { throw 'Windows launcher compilation failed' }
        Remove-Item -LiteralPath 'launcher.ico','launcher.rc','launcher.o'
    } finally { Pop-Location }
    Remove-Item -LiteralPath $scratch
    # Preserve the runtime layout used by GTK/GIO/GStreamer, without compilers,
    # MSYS POSIX emulation, package databases or the developer's credentials.
    foreach ($relative in @('lib\gio\modules', 'lib\gdk-pixbuf-2.0',
        'libexec\gstreamer-1.0', 'share\glib-2.0\schemas', 'share\icons\Adwaita',
        'share\icons\hicolor', 'share\mime', 'share\fontconfig', 'etc\fonts',
        'share\fonts', 'share\locale', 'share\licenses')) {
        $source = Join-Path $prefix $relative
        if (Test-Path -LiteralPath $source) {
            $destination = Join-Path $OutputDirectory $relative
            New-Item -ItemType Directory -Path (Split-Path $destination -Parent) -Force | Out-Null
            Copy-Item -LiteralPath $source -Destination $destination -Recurse
        }
    }
    & (Join-Path $PSScriptRoot 'stage-windows-codecs.ps1') -MsysRoot $MsysRoot `
        -Destination (Join-Path $OutputDirectory 'lib\gstreamer-1.0')
    # Windows Pixbuf resolves the relative DLL entries from the bundled prefix.
    Get-ChildItem -LiteralPath (Join-Path $OutputDirectory 'lib\gdk-pixbuf-2.0') -Recurse -Filter 'loaders.cache' |
        ForEach-Object {
            $cache = $_
            $entries = Get-Content -LiteralPath $cache.FullName | ForEach-Object {
                if ($_ -match '^"(?:[A-Za-z]:|[\\/])[^"]*[\\/](?<name>[^"\\/]+\.dll)"$') {
                    $loader = Join-Path $cache.DirectoryName "loaders\$($Matches.name)"
                    if (-not (Test-Path -LiteralPath $loader -PathType Leaf)) {
                        throw "Missing packaged Pixbuf module: $loader"
                    }
                    '"' + [IO.Path]::GetRelativePath($OutputDirectory, $loader).Replace('\', '\\') + '"'
                } elseif ($_ -notlike '# LoaderDir =*') {
                    $_
                }
            }
            $entries | Set-Content -LiteralPath $cache.FullName -Encoding utf8
        }
    $appIcon = Join-Path $OutputDirectory 'share\icons\hicolor\256x256\apps'
    New-Item -ItemType Directory -Path $appIcon -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $root 'data\icons\hicolor\256x256\apps\io.github.skae798.tgrust.png') -Destination $appIcon

    # Read PE import tables, including delayed imports, and bundle their native
    # dependencies recursively. No executable from the MSYS /usr/bin is copied.
    function Get-PeImports([string]$Path) {
        $bytes = [IO.File]::ReadAllBytes($Path)
        $pe = [BitConverter]::ToInt32($bytes, 0x3c)
        if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550) { throw "Not PE: $Path" }
        $sections = [BitConverter]::ToUInt16($bytes, $pe + 6)
        $optionalSize = [BitConverter]::ToUInt16($bytes, $pe + 20)
        $optional = $pe + 24
        $directory = if ([BitConverter]::ToUInt16($bytes, $optional) -eq 0x20b) { $optional + 112 } else { $optional + 96 }
        function Offset([uint32]$Rva) {
            for ($i = 0; $i -lt $sections; $i++) {
                $section = $optional + $optionalSize + 40 * $i
                $address = [BitConverter]::ToUInt32($bytes, $section + 12)
                $length = [Math]::Max([BitConverter]::ToUInt32($bytes, $section + 8), [BitConverter]::ToUInt32($bytes, $section + 16))
                if ($Rva -ge $address -and $Rva -lt $address + $length) {
                    return [int]($Rva - $address + [BitConverter]::ToUInt32($bytes, $section + 20))
                }
            }
            throw "Invalid PE RVA in $Path"
        }
        foreach ($table in @(@(1, 20, 12), @(13, 32, 4))) {
            $rva = [BitConverter]::ToUInt32($bytes, $directory + 8 * $table[0])
            if ($rva -eq 0) { continue }
            $position = Offset $rva
            while ($true) {
                $nameRva = [BitConverter]::ToUInt32($bytes, $position + $table[2])
                if ($nameRva -eq 0) { break }
                if ($table[0] -eq 13 -and ([BitConverter]::ToUInt32($bytes, $position) -band 1) -eq 0) {
                    throw "Unsupported VA-based delayed imports: $Path"
                }
                $start = Offset $nameRva
                $end = $start
                while ($bytes[$end] -ne 0) { $end++ }
                [Text.Encoding]::ASCII.GetString($bytes, $start, $end - $start)
                $position += $table[1]
            }
        }
    }
    $queue = [Collections.Generic.Queue[string]]::new()
    Get-ChildItem -LiteralPath $OutputDirectory -Recurse -File | Where-Object Extension -in '.exe', '.dll' | ForEach-Object { $queue.Enqueue($_.FullName) }
    $visited = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    while ($queue.Count -gt 0) {
        $file = $queue.Dequeue()
        if (-not $visited.Add($file)) { continue }
        foreach ($name in (Get-PeImports $file)) {
            $source = Join-Path $prefix "bin\$name"
            $destination = Join-Path $bin $name
            if (Test-Path -LiteralPath $source) {
                if (-not (Test-Path -LiteralPath $destination)) {
                    Copy-Item -LiteralPath $source -Destination $destination
                    $queue.Enqueue($destination)
                }
            } elseif ($name -notmatch '^(api-ms-|ext-ms-)' -and -not (Test-Path -LiteralPath (Join-Path $env:SystemRoot "System32\$name"))) {
                throw "Missing runtime dependency $name (imported by $file)"
            }
        }
    }
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'install-windows.ps1') -Destination $OutputDirectory
    Copy-Item -LiteralPath (Join-Path $root 'data/noto-emoji/OFL.txt') -Destination (Join-Path $OutputDirectory 'share/licenses/NotoEmoji-OFL.txt')
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE') -Destination $OutputDirectory
    Copy-Item -LiteralPath (Join-Path $root 'docs\windows.md') -Destination (Join-Path $OutputDirectory 'WINDOWS.md')
    @'
@echo off
setlocal
set "PATH=%~dp0bin;%SystemRoot%\System32;%SystemRoot%"
set "XDG_DATA_DIRS=%~dp0share"
set "GSETTINGS_SCHEMA_DIR=%~dp0share\glib-2.0\schemas"
set "GST_PLUGIN_PATH_1_0=%~dp0lib\gstreamer-1.0"
set "GST_PLUGIN_SYSTEM_PATH_1_0=%~dp0lib\gstreamer-1.0"
set "GST_PLUGIN_SCANNER=%~dp0libexec\gstreamer-1.0\gst-plugin-scanner.exe"
set "GST_PLUGIN_SCANNER_1_0=%GST_PLUGIN_SCANNER%"
if defined XDG_CACHE_HOME (
    set "GST_REGISTRY_1_0=%XDG_CACHE_HOME%\tgrust\gst-portable-x86_64.bin"
) else (
    set "GST_REGISTRY_1_0=%LOCALAPPDATA%\tgrust\gst-portable-x86_64.bin"
)
set "GIO_MODULE_DIR=%~dp0lib\gio\modules"
start "" "%~dp0bin\tgrust.exe" %*
'@ | Set-Content -LiteralPath (Join-Path $OutputDirectory 'tgrust.cmd') -Encoding ascii
    & (Join-Path $root 'scripts/stage-windows-calls.ps1') -Package $OutputDirectory
    $manifest = [ordered]@{ revision=$(if (-not $SkipBuild) { $revision }); sourceDirty=$(if (-not $SkipBuild) { $dirty }); reusedBinary=[bool]$SkipBuild; updateBuild=$(if (-not $SkipBuild -and $env:TGRUST_WINDOWS_UPDATE_BUILD) { [uint64]$env:TGRUST_WINDOWS_UPDATE_BUILD }); profile=$Profile; target='x86_64-pc-windows-gnu'; runtime='MSYS2 UCRT64'; files=@() }
    $manifest.files = @(Get-ChildItem -LiteralPath $OutputDirectory -Recurse -File | ForEach-Object {
        @{ path=[IO.Path]::GetRelativePath($OutputDirectory, $_.FullName); sha256=(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant() }
    })
    $manifest | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath (Join-Path $OutputDirectory 'build-manifest.json') -Encoding utf8
    Write-Output "Portable Windows GTK client: $OutputDirectory"
    Write-Output "Launch: $(Join-Path $OutputDirectory 'tgrust.cmd')"
} finally { Pop-Location }
