# Build and install Chinchilla from this checkout on Windows.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

try {
    $Root = Split-Path -Parent $PSScriptRoot
    if (-not (Test-Path -LiteralPath (Join-Path $Root 'Cargo.toml'))) {
        throw "$Root does not look like the Chinchilla checkout."
    }

    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
        throw 'install.ps1 is for Windows. On Linux or macOS, run ./scripts/install.sh.'
    }
    Write-Host "Detected: Windows $([Environment]::OSVersion.Version)"

    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if (-not $cargo) {
        throw 'cargo is not installed. Install Rust 1.88+ from https://rustup.rs, then run this script again.'
    }
    $rustc = Get-Command rustc -ErrorAction SilentlyContinue
    if (-not $rustc) {
        throw 'rustc is not installed. Install Rust from https://rustup.rs.'
    }

    $rustVersionOutput = & rustc --version 2>$null
    if ($LASTEXITCODE -ne 0) {
        throw 'Could not run rustc --version.'
    }
    $rustVersion = ($rustVersionOutput -split '\s+')[1] -replace '-.*$', ''
    if ([version]$rustVersion -lt [version]'1.88') {
        throw "Rust 1.88 or newer is required (found $rustVersion). Run: rustup update stable"
    }

    $running = Get-Process -Name chinchilla -ErrorAction SilentlyContinue
    if ($running) {
        throw 'Chinchilla is running. Quit it with Ctrl+Q, then run this script again.'
    }

    Write-Host "Building and installing from $Root"
    & cargo install --locked --path $Root --force
    if ($LASTEXITCODE -ne 0) {
        throw 'cargo install failed. Install the Visual Studio C++ build tools and try again.'
    }

    $userHome = [Environment]::GetFolderPath('UserProfile')
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $userHome '.cargo' }
    $binDir = if ($env:CARGO_INSTALL_ROOT) {
        Join-Path $env:CARGO_INSTALL_ROOT 'bin'
    } else {
        Join-Path $cargoHome 'bin'
    }
    $exe = Join-Path $binDir 'chinchilla.exe'

    if (-not (Test-Path -LiteralPath $exe)) {
        throw "cargo finished, but $exe was not created."
    }
    & $exe version
    if ($LASTEXITCODE -ne 0) {
        throw "Installed binary did not run: $exe"
    }

    $pathParts = @($env:Path -split ';')
    if ($pathParts -notcontains $binDir) {
        $env:Path = "$binDir;$env:Path"
        Write-Host ''
        Write-Host "warning: $binDir is not on PATH in this PowerShell session." -ForegroundColor Yellow
        Write-Host "Added it for this session. To make it permanent, add this folder to your user Path:"
        Write-Host "  $binDir"
    }

    $resolved = Get-Command chinchilla.exe -ErrorAction SilentlyContinue
    if ($resolved -and $resolved.Source -ne $exe) {
        Write-Host ''
        Write-Host "warning: chinchilla currently resolves to $($resolved.Source), not $exe." -ForegroundColor Yellow
        Write-Host 'Put the install directory first in PATH, or remove the older copy.'
    }

    Write-Host ''
    Write-Host "Installed: $exe"
    Write-Host ''
    Write-Host 'Next steps:'
    Write-Host '  chinchilla doctor'
    Write-Host '  chinchilla'
    Write-Host '  Press Ctrl+Alt+A to toggle the panel.'
}
catch {
    Write-Host ''
    Write-Host "error: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
}
