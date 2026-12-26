$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
. (Join-Path $PSScriptRoot 'bootstrap.ps1')
Push-Location -LiteralPath $root
try {
    if (-not (Test-Path -LiteralPath 'Cargo.lock' -PathType Leaf)) {
        throw 'Cargo.lock is missing. Restore the reviewed lockfile from the repository.'
    }
    $runtime = Initialize-Wyndlet $root
    if ($env:WYNDLET_BOOTSTRAP_ONLY -eq '1') { Write-Host 'Wyndlet prerequisites verified.'; return }
    & $runtime.Rustup run $runtime.Toolchain cargo build --workspace --release --locked
    if ($LASTEXITCODE -ne 0) { throw "Wyndlet workspace build failed (exit $LASTEXITCODE)" }
    & $runtime.Rustup run $runtime.Toolchain cargo run -p wyndlet --release --locked -- @args
    $status = $LASTEXITCODE
    if ($status -ne 0) { throw "Wyndlet failed (exit $status)" }
} finally {
    Pop-Location
}
