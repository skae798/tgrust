[CmdletBinding()]
param(
    [string]$MsysRoot = 'C:\msys64',
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$msys = (Resolve-Path -LiteralPath $MsysRoot).Path
$packages = @('gstreamer', 'gst-plugins-base', 'gst-plugins-good', 'gst-libav') |
    ForEach-Object { "mingw-w64-ucrt-x86_64-$_" }
$files = & (Join-Path $msys 'usr\bin\pacman.exe') -Ql @packages
if ($LASTEXITCODE -ne 0) { throw 'Cannot enumerate UCRT64 GStreamer plugins' }
$plugins = @($files | ForEach-Object {
    if ($_ -match ' /ucrt64/lib/gstreamer-1\.0/(libgst[^/]+\.dll)$') { $Matches[1] }
})
# Add the bad plugins used for alpha, codec parsing and native playback. Probing
# every installed hardware plugin can block registry creation (observed with QSV).
$plugins += 'libgstcodecalpha.dll', 'libgstaudioparsers.dll',
    'libgstvideoparsersbad.dll', 'libgstwasapi2.dll'
New-Item -ItemType Directory -Path $Destination -Force | Out-Null
foreach ($name in ($plugins | Sort-Object -Unique)) {
    Copy-Item -LiteralPath (Join-Path $msys "ucrt64\lib\gstreamer-1.0\$name") -Destination $Destination
}
