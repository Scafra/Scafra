# Installs the command `scafra` on Windows:
#
#     irm https://raw.githubusercontent.com/Scafra/Scafra/main/scripts/install.ps1 | iex
#
# $env:SCAFRA_VERSION chooses a version, such as v2.0.0, and $env:SCAFRA_HOME a
# folder instead of ~\.scafra\bin. Nothing is installed when the sum does not fit.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $releases = if ($env:SCAFRA_RELEASES) { $env:SCAFRA_RELEASES } else { 'https://github.com/Scafra/Scafra/releases' }
    $from = if ($env:SCAFRA_VERSION) { "$releases/download/$env:SCAFRA_VERSION" } else { "$releases/latest/download" }
    # Windows on ARM64 runs it too.
    $file = 'scafra-x86_64-pc-windows-msvc.zip'
    $to = if ($env:SCAFRA_HOME) { $env:SCAFRA_HOME } else { Join-Path $HOME '.scafra\bin' }
    $folder = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
    New-Item -ItemType Directory -Path $folder | Out-Null
    try {
        $archive = Join-Path $folder $file
        Invoke-WebRequest -UseBasicParsing "$from/$file" -OutFile $archive
        Invoke-WebRequest -UseBasicParsing "$from/$file.sha256" -OutFile "$archive.sha256"
        $expected = ((Get-Content "$archive.sha256" -Raw) -split '\s+')[0]
        if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expected) { throw "the sum of $file is wrong" }
        Expand-Archive $archive -DestinationPath $folder
        New-Item -ItemType Directory -Force -Path $to | Out-Null
        Copy-Item (Join-Path $folder 'scafra.exe') (Join-Path $to 'scafra.exe') -Force
    } finally {
        Remove-Item -Recurse -Force $folder
    }
    $path = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($path -split ';') -notcontains $to) {
        [Environment]::SetEnvironmentVariable('Path', "$to;$path", 'User')
        Write-Host 'open a new terminal to use the command'
    }
    Write-Host "installed $(& (Join-Path $to 'scafra.exe') --version) in $to"
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { Write-Host 'Scafra needs Rust too: https://rustup.rs' }
}
