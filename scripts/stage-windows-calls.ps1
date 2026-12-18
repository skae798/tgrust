param([Parameter(Mandatory)][string]$Package)
$ErrorActionPreference = 'Stop'
$zip = Join-Path ([IO.Path]::GetTempPath()) 'ntgcalls-3.0.7-windows-x64.zip'
$url = 'https://github.com/pytgcalls/ntgcalls/releases/download/v3.0.7/ntgcalls.windows-x86_64-shared_libs.zip'
$expected = '6141e736ba7fa718917b411893209d9266f11b26d0fb6560d3720d25264b48d4'
if (!(Test-Path -LiteralPath $zip) -or (Get-FileHash $zip -Algorithm SHA256).Hash -ne $expected) {
    Invoke-WebRequest -Uri $url -OutFile $zip
}
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne $expected) { throw 'Unexpected NTgCalls archive' }
$licenses = New-Item -ItemType Directory -Force -Path (Join-Path $Package 'share/licenses/ntgcalls')
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
try {
    foreach ($file in @('LICENSE','THIRD_PARTY_NOTICES.md','lib/ntgcalls.dll')) {
        $dir = if ($file.EndsWith('.dll')) { Join-Path $Package 'bin' } else { $licenses.FullName }
        $dest = Join-Path $dir ([IO.Path]::GetFileName($file))
        [IO.Compression.ZipFileExtensions]::ExtractToFile($archive.GetEntry($file),$dest,$true)
    }
} finally { $archive.Dispose() }
