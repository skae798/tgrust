[CmdletBinding()]
param([Parameter(Mandatory)][string]$PackageDirectory)
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ("tgrust launcher " + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $exe = Join-Path $root 'tgrust.exe'
    Copy-Item -LiteralPath (Join-Path $PackageDirectory 'tgrust-launcher.exe') -Destination $exe
    # Compare what Explorer renders, including transparency.
    $appIcon = [Drawing.Icon]::ExtractAssociatedIcon((Resolve-Path (Join-Path $PackageDirectory 'bin\tgrust.exe')).Path)
    $launcherIcon = [Drawing.Icon]::ExtractAssociatedIcon($exe)
    $expected = $appIcon.ToBitmap()
    $actual = $launcherIcon.ToBitmap()
    try {
        if ($actual.Size -ne $expected.Size) { throw 'Launcher icon size mismatch' }
        for ($y = 0; $y -lt $actual.Height; $y++) {
            for ($x = 0; $x -lt $actual.Width; $x++) {
                if ($actual.GetPixel($x,$y).ToArgb() -ne $expected.GetPixel($x,$y).ToArgb()) {
                    throw "Launcher icon differs from client at $x,$y"
                }
            }
        }
    } finally {
        $actual.Dispose()
        $expected.Dispose()
        $launcherIcon.Dispose()
        $appIcon.Dispose()
    }
    $create = Start-Process -FilePath $exe -ArgumentList '--create-shortcut' -WindowStyle Hidden -Wait -PassThru
    $link = Join-Path $root 'tgrust.lnk'
    $shell = New-Object -ComObject Shell.Application
    $id = $shell.Namespace($root).ParseName('tgrust.lnk').ExtendedProperty('System.AppUserModel.ID')
    if ($create.ExitCode -ne 0 -or $id -ne 'io.github.skae798.tgrust' -or
        (New-Object -ComObject WScript.Shell).CreateShortcut($link).TargetPath -ne $exe) {
        throw 'Wrong launcher shortcut identity or target'
    }
    # A tiny stand-in records successful startup without opening Telegram.
    $source = Join-Path $root 'probe.c'
    @'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "--prepare-media")) return 17;
    if (argc != 2 || strcmp(argv[1], "--demo") || !getenv("GSETTINGS_SCHEMA_DIR")) return 1;
    const char *scanner = getenv("GST_PLUGIN_SCANNER_1_0");
    const char *cache = getenv("GST_REGISTRY_1_0");
    if (!scanner || !strstr(scanner, "\\libexec\\gstreamer-1.0\\gst-plugin-scanner.exe")) return 3;
    if (!cache || !strstr(cache, "\\gst-registry-x86_64.bin") || strstr(cache, "\\versions\\")) return 4;
    FILE *out = fopen("started", "w");
    if (!out) return 2;
    return fclose(out);
}
'@ | Set-Content -LiteralPath $source -Encoding ascii
    $probe = Join-Path $root 'probe.exe'
    & gcc $source -o $probe
    if ($LASTEXITCODE) { throw 'Failed to compile test process' }
    $pointer = Join-Path $root 'current.txt'
    foreach ($version in @('0102abcd','update-xy1234')) {
        $base = Join-Path $root "versions\$version"
        New-Item -ItemType Directory -Path "$base\bin" -Force | Out-Null
        Copy-Item -LiteralPath $probe -Destination "$base\bin\tgrust.exe"
        Set-Content -LiteralPath $pointer -Value $version -Encoding ascii
        $prepare = Start-Process -FilePath $exe -ArgumentList '--prepare-media' -WindowStyle Hidden -Wait -PassThru
        if ($prepare.ExitCode -ne 17) { throw "Lost preparation exit code for $version" }
        $run = Start-Process -FilePath $exe -ArgumentList '--demo' -WindowStyle Hidden -Wait -PassThru
        if ($run.ExitCode -ne 0 -or !(Test-Path -LiteralPath "$base\started")) {
            throw "Failed to start $version"
        }
    }
    foreach ($invalid in @('..\other', 'a/b', '', 'bad name')) {
        Set-Content -LiteralPath $pointer -Value $invalid -Encoding ascii
        $run = Start-Process -FilePath $exe -ArgumentList '--demo' -WindowStyle Hidden -Wait -PassThru
        if ($run.ExitCode -ne 2) { throw 'Accepted invalid version pointer' }
    }
    Write-Output 'Windows launcher switch and shortcut tests passed'
} finally {
    $full = [IO.Path]::GetFullPath($root)
    if ([IO.Path]::GetDirectoryName($full) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        [IO.Path]::GetFileName($full) -match '^tgrust launcher [a-f0-9]{32}$') {
        Remove-Item -LiteralPath $full -Recurse -Force
    }
}
