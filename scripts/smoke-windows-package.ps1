[CmdletBinding()]
param([Parameter(Mandatory)][string]$PackageDirectory)

$ErrorActionPreference = 'Stop'
$package = (Resolve-Path -LiteralPath $PackageDirectory).Path
$exe = Join-Path $package 'bin\tgrust.exe'
$launcher = Join-Path $package 'tgrust.cmd'
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "Missing $exe" }
if (-not (Test-Path -LiteralPath $launcher -PathType Leaf)) { throw "Missing $launcher" }
function Find-PackageProcess {
    Get-Process -Name tgrust -ErrorAction SilentlyContinue | Where-Object Path -eq $exe
}
if (Find-PackageProcess) { throw 'Close the instance of this package before running the smoke test.' }

# An installed instance can be in use with a live account. Leave its desktop
# and focus alone when verifying a different package from this user's profile.
$installed = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Programs\tgrust\versions'
$live = Get-Process -Name tgrust -ErrorAction SilentlyContinue | Where-Object {
    $_.Path -and $_.Path.StartsWith("$installed\", [StringComparison]::OrdinalIgnoreCase)
}
if ($live) {
    Write-Warning 'Portable startup check deferred while the installed client is running.'
    return
}

$tempRoot = (Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).Path
$profilePath = Join-Path $tempRoot "tgrust-smoke-$([guid]::NewGuid())"
$settings = @{
    Path = "$env:SystemRoot\System32;$env:SystemRoot"
    XDG_CONFIG_HOME = Join-Path $profilePath 'config'
    XDG_DATA_HOME = Join-Path $profilePath 'data'
    XDG_CACHE_HOME = Join-Path $profilePath 'cache'
    GST_REGISTRY = Join-Path $profilePath 'registry.bin'
}
New-Item -ItemType Directory -Path $profilePath | Out-Null
$previous = @{}
try {
    foreach ($name in $settings.Keys) {
        $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
        [Environment]::SetEnvironmentVariable($name, $settings[$name], 'Process')
    }
    Start-Process -FilePath $launcher -ArgumentList '--demo' -WindowStyle Hidden -Wait:$false
    $deadline = [DateTime]::UtcNow.AddSeconds(30)
    do {
        Start-Sleep -Milliseconds 250
        $window = Find-PackageProcess | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1
    } until ($window -or [DateTime]::UtcNow -ge $deadline)
    if (-not $window) { throw 'Portable demo did not open a Windows window within 30 seconds.' }
    # Keep a process handle open so Windows retains the exit status after shutdown.
    $null = $window.Handle
    if (-not $window.CloseMainWindow()) { throw 'Could not send a close request to the demo window.' }
    if (-not $window.WaitForExit(15000)) { throw 'Portable demo did not exit within 15 seconds.' }
    if ($window.ExitCode -ne 0) { throw "Portable demo exited with code $($window.ExitCode)." }
    Write-Output 'Portable demo opened and closed with only Windows on PATH.'
} finally {
    Find-PackageProcess | Stop-Process
    foreach ($name in $previous.Keys) {
        [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process')
    }
    $resolved = (Resolve-Path -LiteralPath $profilePath).Path
    if ((Split-Path -Parent $resolved) -eq $tempRoot -and (Split-Path -Leaf $resolved) -like 'tgrust-smoke-*') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
