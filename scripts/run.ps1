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
    # Cargo owns mutable build output; live applications own immutable copies.
    # A separate cache also bypasses old target\release executables locked by
    # the pre-staging launcher. Do not terminate another running desktop.
    $buildDir = Join-Path $root 'target\wyndlet-build'
    & $runtime.Rustup run $runtime.Toolchain cargo build --workspace --release --locked --target-dir $buildDir
    if ($LASTEXITCODE -ne 0) { throw "Wyndlet workspace build failed (exit $LASTEXITCODE)" }
    $names = @('wyndlet.exe', 'wyndlet-xeyes.exe', 'wyndlet-minesweeper.exe', 'wyndlet-mediaslide.exe', 'wyndlet-timeline.exe')
    $release = Join-Path $buildDir 'release'
    $stageRoot = Join-Path $root 'target\wyndlet-runs'
    $null = New-Item -Path $stageRoot -ItemType Directory -Force
    $stage = Join-Path $stageRoot ([guid]::NewGuid().ToString('N'))
    $null = New-Item -Path $stage -ItemType Directory
    foreach ($name in $names) {
        Copy-Item -LiteralPath (Join-Path $release $name) -Destination (Join-Path $stage $name) -ErrorAction Stop
    }
    & (Join-Path $stage 'wyndlet.exe') @args
    $status = $LASTEXITCODE
    if ($status -ne 0) { throw "Wyndlet failed (exit $status)" }
} finally {
    Pop-Location
}
