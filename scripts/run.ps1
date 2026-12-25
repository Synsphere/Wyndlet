$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '..')
try {
    if (-not (Test-Path Cargo.lock)) {
        cargo generate-lockfile
        if ($LASTEXITCODE -ne 0) { throw "Cargo lockfile generation failed ($LASTEXITCODE)" }
    }
    cargo run --release --locked @args
    if ($LASTEXITCODE -ne 0) { throw "Desktop failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}
