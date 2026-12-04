# Remove the Chinchilla application from Windows.
[CmdletBinding()]
param(
    [switch]$Purge,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

function Remove-FileSafe {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) {
        return
    }
    if (-not (Test-Path -LiteralPath $Path)) {
        return
    }
    if ($DryRun) {
        Write-Host "Would remove: $Path"
        return
    }
    try {
        Remove-Item -LiteralPath $Path -Force -ErrorAction Stop
        Write-Host "Removed: $Path"
    } catch {
        Write-Warning ("Could not remove {0}: {1}" -f $Path, $_.Exception.Message)
    }
}

function Remove-TreeSafe {
    param([string]$Path)
    if ([string]::IsNullOrWhiteSpace($Path)) {
        return
    }
    $full = [IO.Path]::GetFullPath($Path).TrimEnd('\')
    $root = ([IO.Path]::GetPathRoot($full)).TrimEnd('\')
    if ($full -eq $root -or $full -eq $HOME) {
        Write-Warning "Skipping unsafe path: $Path"
        return
    }
    if ($full -notmatch 'chinchilla') {
        Write-Warning "Skipping unexpected path: $Path"
        return
    }
    if (-not (Test-Path -LiteralPath $full)) {
        return
    }
    if ($DryRun) {
        Write-Host "Would remove: $full"
        return
    }
    try {
        Remove-Item -LiteralPath $full -Force -Recurse -ErrorAction Stop
        Write-Host "Removed: $full"
    } catch {
        Write-Warning ("Could not remove {0}: {1}" -f $full, $_.Exception.Message)
    }
}

try {
    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
        throw 'uninstall.ps1 is for Windows. On Linux or macOS, run ./scripts/uninstall.sh.'
    }
    Write-Host "Detected: Windows $([Environment]::OSVersion.Version)"

    $userHome = [Environment]::GetFolderPath('UserProfile')
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $userHome '.cargo' }
    $candidates = New-Object System.Collections.Generic.List[string]
    $command = Get-Command chinchilla.exe -ErrorAction SilentlyContinue
    if ($command) {
        [void]$candidates.Add($command.Source)
    }
    [void]$candidates.Add((Join-Path $cargoHome 'bin\chinchilla.exe'))
    if ($env:CARGO_INSTALL_ROOT) {
        [void]$candidates.Add((Join-Path $env:CARGO_INSTALL_ROOT 'bin\chinchilla.exe'))
    }
    if ($env:LOCALAPPDATA) {
        [void]$candidates.Add((Join-Path $env:LOCALAPPDATA 'chinchilla\chinchilla.exe'))
    }
    $existing = $candidates |
        Where-Object { $_ -and (Test-Path -LiteralPath $_) } |
        Select-Object -First 1

    $configPath = $null
    $dataPath = $null
    $statePath = $null
    if ($Purge -and $existing) {
        $output = & $existing config 2>$null
        foreach ($line in @($output)) {
            if ($line -match '^config\s+(.+)$') {
                $configPath = $Matches[1].Trim()
            } elseif ($line -match '^data\s+(.+)$') {
                $dataPath = $Matches[1].Trim()
            } elseif ($line -match '^state\s+(.+)$') {
                $statePath = $Matches[1].Trim()
            }
        }
    }

    $processes = @(Get-Process -Name chinchilla -ErrorAction SilentlyContinue)
    if ($processes.Count -gt 0) {
        if ($DryRun) {
            Write-Host 'Would stop: running chinchilla processes'
        } else {
            $processes | Stop-Process -Force -ErrorAction SilentlyContinue
            Write-Host 'Stopped Chinchilla.'
        }
    }

    if (Get-Command cargo -ErrorAction SilentlyContinue) {
        if ($DryRun) {
            Write-Host 'Would run: cargo uninstall chinchilla'
        } else {
            & cargo uninstall chinchilla 2>$null
            if ($LASTEXITCODE -eq 0) {
                Write-Host 'Removed the Cargo installation.'
            } else {
                Write-Host 'No Cargo installation of chinchilla was present.'
            }
        }
    }

    Remove-FileSafe (Join-Path $cargoHome 'bin\chinchilla.exe')
    if ($env:CARGO_INSTALL_ROOT) {
        Remove-FileSafe (Join-Path $env:CARGO_INSTALL_ROOT 'bin\chinchilla.exe')
    }
    if ($env:LOCALAPPDATA) {
        Remove-FileSafe (Join-Path $env:LOCALAPPDATA 'chinchilla\chinchilla.exe')
    }

    if ($Purge) {
        $paths = @()
        foreach ($candidate in @($configPath, $dataPath, $statePath)) {
            if ($candidate) {
                $paths += $candidate
            }
        }
        if ($paths.Count -eq 0) {
            if ($env:APPDATA) {
                $paths += (Join-Path $env:APPDATA 'chinchilla')
            }
            if ($env:LOCALAPPDATA) {
                $paths += (Join-Path $env:LOCALAPPDATA 'chinchilla')
            }
        }
        Write-Host ''
        Write-Host 'Deleting application data (this cannot be undone):'
        foreach ($path in ($paths | Select-Object -Unique)) {
            Remove-TreeSafe $path
        }
    } else {
        Write-Host ''
        Write-Host 'Settings, saved chats, and credentials were kept.'
        Write-Host 'Run again with -Purge to delete them.'
    }

    if (-not $DryRun) {
        $remaining = Get-Command chinchilla.exe -ErrorAction SilentlyContinue
        if ($remaining) {
            Write-Host ''
            Write-Host "warning: another chinchilla is still on PATH at $($remaining.Source)" -ForegroundColor Yellow
            Write-Host 'Remove that file manually if it is the same application.'
        }
    }

    Write-Host ''
    if ($DryRun) {
        Write-Host 'Dry run complete; nothing was changed.'
    } else {
        Write-Host 'Uninstalled Chinchilla.'
    }
}
catch {
    Write-Host ''
    Write-Host "error: $($_.Exception.Message)" -ForegroundColor Red
    exit 1
}
