# agentctl installer for Windows.
#
#   irm https://raw.githubusercontent.com/inhesrom/agentctl/main/install.ps1 | iex
#
# Environment:
#   AGENTCTL_VERSION      release tag to install (default: latest), e.g. v0.1.0
#   AGENTCTL_INSTALL_DIR  install directory (default: %LOCALAPPDATA%\agentctl\bin)
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $Repo = 'inhesrom/agentctl'
    $Version = if ($env:AGENTCTL_VERSION) { $env:AGENTCTL_VERSION } else { 'latest' }
    $InstallDir = if ($env:AGENTCTL_INSTALL_DIR) { $env:AGENTCTL_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'agentctl\bin' }

    $arch = $env:PROCESSOR_ARCHITECTURE
    if ($arch -ne 'AMD64' -and $arch -ne 'ARM64') { throw "agentctl: unsupported architecture $arch" }
    # ARM64 Windows runs the x64 build through emulation.
    $asset = 'agentctl-x86_64-pc-windows-msvc.zip'
    $base = if ($Version -eq 'latest') { "https://github.com/$Repo/releases/latest/download" } else { "https://github.com/$Repo/releases/download/$Version" }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('agentctl-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        Write-Host "agentctl-install: downloading $asset ($Version)"
        $zip = Join-Path $tmp $asset
        $sums = Join-Path $tmp 'SHA256SUMS'
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$asset" -OutFile $zip
        Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums

        $line = Get-Content $sums | Where-Object { $p = $_ -split '\s+'; $p.Count -ge 2 -and $p[1].TrimStart('*') -eq $asset } | Select-Object -First 1
        if (-not $line) { throw "agentctl: SHA256SUMS has no entry for $asset" }
        $expected = ($line -split '\s+')[0].ToLowerInvariant()
        $actual = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
        if ($expected -ne $actual) { throw "agentctl: checksum mismatch for $asset (expected $expected, got $actual)" }

        Expand-Archive -Path $zip -DestinationPath $tmp -Force
        New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
        $dest = Join-Path $InstallDir 'agentctl.exe'
        if (Test-Path $dest) {
            # A running exe cannot be overwritten but can be renamed.
            Move-Item -Force -Path $dest -Destination "$dest.old"
        }
        Copy-Item -Force -Path (Join-Path $tmp 'agentctl.exe') -Destination $dest
        Remove-Item -Force -ErrorAction SilentlyContinue "$dest.old"

        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (-not $userPath) { $userPath = '' }
        if (-not (($userPath -split ';') -contains $InstallDir)) {
            $newPath = (($userPath.TrimEnd(';')), $InstallDir | Where-Object { $_ }) -join ';'
            [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            Write-Host "agentctl-install: added $InstallDir to your user PATH (restart your terminal)"
        }
        if (-not (($env:Path -split ';') -contains $InstallDir)) { $env:Path = "$env:Path;$InstallDir" }
        $v = & $dest --version
        Write-Host "agentctl-install: installed $v to $dest"
        Write-Host 'agentctl-install: get started: agentctl --help'
    }
    finally {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp
    }
}
