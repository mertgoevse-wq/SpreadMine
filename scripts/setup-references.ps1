<#
.SYNOPSIS
Klont alle Referenz-Repositories, die fuer SpreadMine genutzt wurden.

.DESCRIPTION
Die Repos liegen nicht im SpreadMine-Repo, sondern werden bei Bedarf nach
SpreadMine\references geklont und auf den dokumentierten Commit gesetzt.

.PARAMETER Target
Zielordner (Standard: ..\references relativ zu diesem Skript).
#>
param(
    [string]$Target = (Join-Path $PSScriptRoot '..\references')
)

$ErrorActionPreference = 'Stop'

$repos = @(
    @{ Name = 'BTCRig';                                    Url = 'https://github.com/lxzcl/BTCRig.git';                                    Commit = '01b9558bebd3a551da6145db79c0d1ca417bb45b' }
    @{ Name = 'Claude-Code-Game-Studios';                  Url = 'https://github.com/Donchitos/Claude-Code-Game-Studios.git';              Commit = 'abc0de79d6ceb0b5d7aa693945849b3937afbe6a' }
    @{ Name = 'ESP-Miner';                                 Url = 'https://github.com/bitaxeorg/ESP-Miner.git';                             Commit = '6175c2272b8e1f59378b2cd1731d8af1e6b72dda' }
    @{ Name = 'Hope-Hash';                                 Url = 'https://github.com/devAsmodeus/Hope-Hash.git';                           Commit = 'ec494e1145c88ff6fea32832298202faf4fa7d0e' }
    @{ Name = 'NerdMiner_v2';                              Url = 'https://github.com/BitMaker-hub/NerdMiner_v2.git';                       Commit = '2175ca638af77311bf6db6d81c21b5a6284209d0' }
    @{ Name = 'OmniRoute';                                 Url = 'https://github.com/cheaper-inference/OmniRoute.git';                     Commit = 'a61261846f87bfbc5bb63a01c7d2a26a6d06831d' }
    @{ Name = 'PythonSHA256dMiner';                        Url = 'https://github.com/HugoXOX3/PythonSHA256dMiner.git';                     Commit = '73a8c22cbb996880dcb8178e6eed5702a910219a' }
    @{ Name = 'cpuminer';                                  Url = 'https://github.com/KelvinJones/cpuminer.git';                            Commit = '827f34dcdf122f71fce5a89e693f328cd58b983d' }
    @{ Name = 'deep-audit';                                Url = 'https://github.com/Speedrunlab/deep-audit.git';                          Commit = '72ed232f39906461634bef70e2989db324bc90d2' }
    @{ Name = 'gemini-cli';                                Url = 'https://github.com/google-gemini/gemini-cli.git';                        Commit = 'eecccfcd5aff25de5e78135ca20f7abe3f566955' }
    @{ Name = 'leafminer';                                 Url = 'https://github.com/matteocrippa/leafminer.git';                          Commit = 'feae75544685a3f42ebd48d953eb631f094e29e6' }
    @{ Name = 'mempool';                                   Url = 'https://github.com/mempool/mempool.git';                                 Commit = '69e5340d3a3e8267b35eb3a2d3f7172548589f51' }
    @{ Name = 'no-slop-writing';                           Url = 'https://github.com/Speedrunlab/no-slop-writing.git';                     Commit = 'a74e91bb413ff0b50fe3df5263f60708e55d1f73' }
    @{ Name = 'public-pool';                               Url = 'https://github.com/benjamin-wilson/public-pool.git';                     Commit = '96a9202c11de2c6fc8d41155e2e779912a476dc7' }
    @{ Name = 'rea';                                       Url = 'https://github.com/morluto/rea.git';                                     Commit = '41e99972894ddb509a4335b4bca82881816866da' }
    @{ Name = 'read-before-write';                         Url = 'https://github.com/Speedrunlab/read-before-write.git';                   Commit = 'bf9ad55d0208e717200182bdf393d4d38ef493d9' }
    @{ Name = 'reverse-engineer-anything';                 Url = 'https://github.com/Speedrunlab/reverse-engineer-anything.git';          Commit = '315d033c94acb08cf2155a7cf08144c138f15136' }
    @{ Name = 'reverse-engineer-anything-self-learning-loop'; Url = 'https://github.com/Speedrunlab/reverse-engineer-anything-self-learning-loop.git'; Commit = 'a0b4f1ecff591100d207ddcc799bcb5bb769f031' }
    @{ Name = 'rust-bitcoin';                              Url = 'https://github.com/rust-bitcoin/rust-bitcoin.git';                       Commit = 'dc20ce97b3d0838063464d61d0ab7e225de23256' }
    @{ Name = 'solominer';                                 Url = 'https://github.com/iceland2k14/solominer.git';                           Commit = '7ce008ddbe856430341f8dfd18f166cc269109c9' }
    @{ Name = 'stratum';                                   Url = 'https://github.com/stratum-mining/stratum.git';                          Commit = 'e14803c993ad32ce2d371deeb05deb6499857f3f' }
    @{ Name = 'sv2-apps';                                  Url = 'https://github.com/stratum-mining/sv2-apps.git';                         Commit = 'b0701a1edb8588c878d174536319b75ef2432c44' }
)

New-Item -ItemType Directory -Force -Path $Target | Out-Null

foreach ($repo in $repos) {
    $dir = Join-Path $Target $repo.Name
    if (Test-Path (Join-Path $dir '.git')) {
        Write-Host "vorhanden: $($repo.Name)"
        continue
    }
    Write-Host "klone: $($repo.Name)"
    git clone --quiet $repo.Url $dir
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "Klon fehlgeschlagen: $($repo.Name)"
        continue
    }
    git -C $dir checkout --quiet --detach $repo.Commit
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "Commit nicht gefunden: $($repo.Name) $($repo.Commit)"
    }
}

Write-Host 'Fertig.'
