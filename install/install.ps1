<#
.SYNOPSIS
  Downloads a prebuilt ruqam-eye-map binary for Windows from GitHub Releases.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File install.ps1
  powershell -ExecutionPolicy Bypass -File install.ps1 -Repo owner/name -Version v0.1.0
#>
param(
    [string]$Repo = "hamode2020/ruqam-eye-map",
    [string]$Version = "latest",
    [string]$InstallDir = (Join-Path $HOME ".local\bin")
)

$ErrorActionPreference = "Stop"

$arch = switch ($env:PROCESSOR_ARCHITECTURE) {
    "AMD64" { "x86_64" }
    "ARM64" { "aarch64" }
    default { throw "Unsupported architecture: $env:PROCESSOR_ARCHITECTURE" }
}
$target = "$arch-pc-windows-msvc"
$asset = "ruqam-eye-map-$target.zip"

if ($Version -eq "latest") {
    $url = "https://github.com/$Repo/releases/latest/download/$asset"
} else {
    $url = "https://github.com/$Repo/releases/download/$Version/$asset"
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("ruqam-eye-map-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force $tmp | Out-Null
$zip = Join-Path $tmp $asset
Write-Host "Downloading $url"
try {
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
} catch {
    throw "Download failed. If the repository slug differs, pass -Repo owner/name. $_"
}
Expand-Archive -Path $zip -DestinationPath $tmp -Force
New-Item -ItemType Directory -Force $InstallDir | Out-Null
$exe = Join-Path $InstallDir "ruqam-eye-map.exe"
Copy-Item -Path (Join-Path $tmp "ruqam-eye-map.exe") -Destination $exe -Force
Remove-Item -Recurse -Force $tmp

Write-Host ""
Write-Host "Installed $exe"
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($userPath -split ';' | Where-Object { $_ -eq $InstallDir })) {
    Write-Host "Add it to your PATH (once):"
    Write-Host "  setx PATH `"$userPath;$InstallDir`""
}
Write-Host ""
Write-Host "Next steps:"
Write-Host "  cd <your-project>; ruqam-eye-map ensure"
Write-Host "  ruqam-eye-map setup            # prints the plan for detected agents"
Write-Host "  ruqam-eye-map setup --yes      # applies it"
