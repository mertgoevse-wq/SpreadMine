$ErrorActionPreference = 'Stop'
$workspaceRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
Push-Location -LiteralPath $workspaceRoot
try {
    $executable = Join-Path $workspaceRoot 'target/release/spreadmine.exe'
    if (-not (Test-Path -LiteralPath $executable)) {
        & cargo build --release -p spreadmine-cli
        if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
    }
    Write-Host 'SpreadMine: http://127.0.0.1:8080 — Ctrl+C beendet Dienst und CPU-Miner.'
    & $executable run --cpu-mode auto --auto-provision false
    if ($LASTEXITCODE -ne 0) { throw "SpreadMine exited with code $LASTEXITCODE" }
} finally {
    Pop-Location
}
