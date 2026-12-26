# Windows PowerShell 5.1 compatible. Dot-sourced by run.ps1; no work on import.
function Add-WyndletCargoPath {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
    $bin = Join-Path $cargoHome 'bin'
    if (($env:Path -split ';') -notcontains $bin) { $env:Path = "$bin;$env:Path" }
}

function Get-WyndletHost {
    $architecture = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    switch ($architecture) {
        'AMD64' { 'x86_64-pc-windows-msvc' }
        'ARM64' { 'aarch64-pc-windows-msvc' }
        default { throw "Unsupported Windows architecture: $architecture. Wyndlet requires a 64-bit desktop host." }
    }
}

function Get-WyndletPin([string] $Root) {
    $raw = Get-Content -LiteralPath (Join-Path $Root 'rust-toolchain.toml') -Raw
    if ($raw -notmatch '(?m)^\s*channel\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$') { throw 'Expected an exact Rust toolchain pin.' }
    return $Matches[1]
}

function Invoke-WyndletDownload([string] $Uri, [string] $Destination) {
    # Old Windows PowerShell otherwise inherits legacy TLS defaults.
    $previous = [Net.ServicePointManager]::SecurityProtocol
    try {
        [Net.ServicePointManager]::SecurityProtocol = $previous -bor [Net.SecurityProtocolType]::Tls12
        Invoke-WebRequest -Uri $Uri -OutFile $Destination -UseBasicParsing -ErrorAction Stop
    } finally { [Net.ServicePointManager]::SecurityProtocol = $previous }
}

function Install-WyndletRustup([string] $HostTriple, [string] $Scratch) {
    $url = "https://static.rust-lang.org/rustup/dist/$HostTriple/rustup-init.exe"
    $installer = Join-Path $Scratch 'rustup-init.exe'
    $digestFile = Join-Path $Scratch 'rustup-init.sha256'
    Write-Host 'Installing Rustup from the official Rust distribution service (current user only)...'
    Invoke-WyndletDownload $url $installer
    Invoke-WyndletDownload "$url.sha256" $digestFile
    $digest = (Get-Content -LiteralPath $digestFile -Raw).Trim() -split '\s+' | Select-Object -First 1
    if ($digest -notmatch '^[a-fA-F0-9]{64}$' -or (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ne $digest) {
        throw 'Rustup installer checksum mismatch.'
    }
    # Do not select a global default toolchain or override an existing project.
    # Rustup can offer its own interactive MSVC installation. Wyndlet owns
    # that step below, where it verifies the signature and a real linker probe.
    # This suppresses only Rustup's optional prerequisite prompt, not a build or
    # integrity check. Restore the environment immediately after installation.
    $previousMsvcCheck = $env:RUSTUP_INIT_SKIP_MSVC_CHECK
    try {
        $env:RUSTUP_INIT_SKIP_MSVC_CHECK = '1'
        $process = Start-Process -FilePath $installer -ArgumentList @('-y', '--default-host', $HostTriple, '--default-toolchain', 'none', '--profile', 'minimal') -Wait -PassThru
        if ($process.ExitCode -ne 0) { throw "Rustup installation failed ($($process.ExitCode))." }
    } finally { $env:RUSTUP_INIT_SKIP_MSVC_CHECK = $previousMsvcCheck }
    Add-WyndletCargoPath
}

function Install-WyndletMsvc([string] $HostTriple, [string] $Scratch) {
    Write-Host 'Installing missing Microsoft C++ build tools and Windows SDK. Approve the Windows UAC prompt if shown.'
    $installer = Join-Path $Scratch 'vs_BuildTools.exe'
    Invoke-WyndletDownload 'https://aka.ms/vs/17/release/vs_BuildTools.exe' $installer
    $signature = Get-AuthenticodeSignature -LiteralPath $installer
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(?:^|,\s*)O=Microsoft Corporation(?:,|$)') {
        throw 'The Visual Studio installer does not have a valid Microsoft signature.'
    }
    $arguments = @('--passive', '--wait', '--norestart', '--add', 'Microsoft.VisualStudio.Workload.VCTools', '--includeRecommended')
    if ($HostTriple -eq 'aarch64-pc-windows-msvc') { $arguments += @('--add', 'Microsoft.VisualStudio.Component.VC.Tools.ARM64') }
    # If Build Tools already exists, repair its missing workload instead of
    # trying to install a duplicate. Do not modify an unrelated IDE edition.
    if (${env:ProgramFiles(x86)}) {
        $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
        if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
            $existing = & $vswhere -latest -products Microsoft.VisualStudio.Product.BuildTools -version '[17.0,18.0)' -property installationPath | Select-Object -First 1
            if ($existing) { $arguments = @('modify', '--installPath', ('"' + $existing + '"')) + $arguments }
        }
    }
    $process = Start-Process -FilePath $installer -ArgumentList $arguments -Verb RunAs -Wait -PassThru
    if ($process.ExitCode -eq 3010 -or $process.ExitCode -eq 1641) { throw 'Visual Studio requires a Windows restart. Restart and rerun Run-Wyndlet.cmd.' }
    if ($process.ExitCode -ne 0) { throw "Visual Studio installation failed ($($process.ExitCode))." }
}

function Test-WyndletLink([string] $Rustup, [string] $Toolchain, [string] $Scratch) {
    $source = Join-Path $Scratch 'link_probe.rs'
    $binary = Join-Path $Scratch 'link_probe.exe'
    [IO.File]::WriteAllText($source, 'fn main() {}', [Text.Encoding]::ASCII)
    # Use a real linker probe rather than assuming Cargo or vswhere means the SDK exists.
    # In PS 5.1 redirected native stderr can be a terminating error under Stop.
    $previous = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        & $Rustup run $Toolchain rustc $source -o $binary 2>&1 | ForEach-Object { Write-Host $_ }
        return ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $binary -PathType Leaf))
    } finally { $ErrorActionPreference = $previous }
}

function Initialize-Wyndlet([string] $Root) {
    $noInstall = $env:WYNDLET_NO_BOOTSTRAP -eq '1'
    $hostTriple = Get-WyndletHost
    $toolchain = (Get-WyndletPin $Root) + '-' + $hostTriple
    Add-WyndletCargoPath
    if (-not $env:LOCALAPPDATA) { throw 'LOCALAPPDATA is required for private installer scratch.' }
    $parent = Join-Path $env:LOCALAPPDATA 'Wyndlet\bootstrap'
    $scratch = Join-Path $parent ([guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $scratch -ErrorAction Stop | Out-Null
    try {
        $rustup = Get-Command rustup.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $rustup) {
            if ($noInstall) { throw 'Rustup not found and WYNDLET_NO_BOOTSTRAP=1.' }
            Install-WyndletRustup $hostTriple $scratch
            $rustup = Get-Command rustup.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
        }
        $rustupPath = $rustup.Source
        $installed = & $rustupPath toolchain list
        if ($LASTEXITCODE -ne 0) { throw 'Could not inspect installed Rust toolchains.' }
        $ready = @($installed | Where-Object { ($_ -split '\s+')[0] -eq $toolchain }).Count -gt 0
        if ($ready) {
            $components = & $rustupPath component list --toolchain $toolchain --installed
            if ($LASTEXITCODE -ne 0) { throw 'Could not inspect Rust toolchain components.' }
            $ready = @($components | Where-Object { $_ -match '^rustfmt(?:-|$)' }).Count -gt 0 -and @($components | Where-Object { $_ -match '^clippy(?:-|$)' }).Count -gt 0
        }
        if (-not $ready) {
            if ($noInstall) { throw "Required toolchain $toolchain or its components are missing and bootstrap is disabled." }
            Write-Host "Installing pinned Rust toolchain $toolchain..."
            & $rustupPath toolchain install $toolchain --profile minimal --component rustfmt --component clippy --no-self-update | Out-Host
            if ($LASTEXITCODE -ne 0) { throw 'Rust toolchain installation failed.' }
        }
        if (-not (Test-WyndletLink $rustupPath $toolchain $scratch)) {
            if ($noInstall) { throw 'MSVC linker probe failed and bootstrap is disabled.' }
            Install-WyndletMsvc $hostTriple $scratch
            if (-not (Test-WyndletLink $rustupPath $toolchain $scratch)) { throw 'MSVC linker probe still fails. Check the Visual Studio installation log and Windows SDK.' }
        }
        # Return only a single object: installer/probe output goes to the host.
        return @{ Rustup = $rustupPath; Toolchain = $toolchain }
    } finally {
        Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction Stop
    }
}
