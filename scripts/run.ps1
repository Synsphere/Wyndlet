$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
Get-Command cargo -ErrorAction Stop | Out-Null
Push-Location -LiteralPath $root
try {
    if (-not (Test-Path -LiteralPath 'Cargo.lock' -PathType Leaf)) {
        throw 'Cargo.lock is missing. Run cargo generate-lockfile explicitly, review it, then retry.'
    }
    & cargo run --release --locked -- @args
    $status = $LASTEXITCODE
    if ($status -ne 0) { throw "Wyndlet failed (exit $status)" }
} finally {
    Pop-Location
}
