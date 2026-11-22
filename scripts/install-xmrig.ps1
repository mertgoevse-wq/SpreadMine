param(
    [string]$Version = 'v6.26.0-mo5'
)
$ErrorActionPreference = 'Stop'
$workspaceRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$installRoot = Join-Path $workspaceRoot 'tools/xmrig'
New-Item -ItemType Directory -Path $installRoot -Force | Out-Null
# Only the upstream MoneroOcean repository is used. No elevation or AV exceptions.
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/MoneroOcean/xmrig/releases/tags/$Version" -TimeoutSec 30
$asset = @($release.assets | Where-Object { $_.name -eq "xmrig-$Version-win.zip" })
if ($asset.Count -ne 1) { throw 'Exact Windows release asset not found.' }
if ($asset[0].browser_download_url -notlike 'https://github.com/MoneroOcean/xmrig/releases/download/*') { throw 'Unexpected release URL.' }
if ($asset[0].digest -notmatch '^sha256:([a-fA-F0-9]{64})$') { throw 'Release asset has no SHA-256 digest; refusing unverified install.' }
$expectedDigest = $Matches[1].ToLowerInvariant()
$archive = Join-Path $installRoot $asset[0].name
Invoke-WebRequest -Uri $asset[0].browser_download_url -OutFile $archive -TimeoutSec 120
$actualDigest = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualDigest -ne $expectedDigest) { throw 'SHA-256 mismatch.' }
Expand-Archive -LiteralPath $archive -DestinationPath $installRoot -Force
$miner = Get-ChildItem -LiteralPath $installRoot -Filter xmrig.exe -Recurse | Select-Object -First 1
if (-not $miner) { throw 'Verified archive does not contain xmrig.exe.' }
$target = Join-Path $installRoot 'xmrig.exe'
if ($miner.FullName -ne $target) { Copy-Item -LiteralPath $miner.FullName -Destination $target -Force }
Write-Output "Verified $Version installed: $target"
Write-Output "SHA-256: $actualDigest"
