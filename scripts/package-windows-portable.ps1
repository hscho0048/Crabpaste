param(
    [Parameter(Mandatory = $true)]
    [string]$Target,
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"

switch ($Target) {
    "x86_64-pc-windows-msvc" { $Arch = "x64" }
    "aarch64-pc-windows-msvc" { $Arch = "arm64" }
    default { throw "Unsupported Windows target: $Target" }
}

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DocsRoot = Join-Path $Root "docs"
$GuiBinary = Join-Path $Root ("target/{0}/release/crabpaste-tauri.exe" -f $Target)
$CliBinary = Join-Path $Root ("target/{0}/release/crabpastectl.exe" -f $Target)

if (-not (Test-Path $GuiBinary) -or -not (Test-Path $CliBinary)) {
    throw "Binaries not found under target/$Target/release.`nRun: cargo tauri build --target $Target --no-bundle; cargo build --release -p crabpaste-cli --target $Target"
}

$Stage = Join-Path $Root ("{0}/stage/crabpaste-{1}-{2}-portable" -f $OutDir, $Version, $Arch)
$ZipPath = Join-Path $Root ("{0}/crabpaste-{1}-{2}-portable.zip" -f $OutDir, $Version, $Arch)
$GeneratedLicenses = Join-Path $DocsRoot "THIRD_PARTY_LICENSES.generated.md"
$FallbackLicenses = Join-Path $DocsRoot "THIRD_PARTY_LICENSES.md"
$LicenseSource = if (Test-Path $GeneratedLicenses) { $GeneratedLicenses } else { $FallbackLicenses }

if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }

New-Item -ItemType Directory -Force -Path $Stage | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $Root $OutDir) | Out-Null

Copy-Item $GuiBinary (Join-Path $Stage "crabpaste-tauri.exe")
Copy-Item $CliBinary (Join-Path $Stage "crabpastectl.exe")
Copy-Item (Join-Path $Root "README.md") (Join-Path $Stage "README.md")
Copy-Item (Join-Path $Root "LICENSE") (Join-Path $Stage "LICENSE")
Copy-Item (Join-Path $DocsRoot "LEGAL.md") (Join-Path $Stage "LEGAL.md")
Copy-Item (Join-Path $DocsRoot "PRIVACY.md") (Join-Path $Stage "PRIVACY.md")
Copy-Item $LicenseSource (Join-Path $Stage "THIRD_PARTY_LICENSES.md")

Compress-Archive -Path (Join-Path $Stage "*") -DestinationPath $ZipPath -Force

Write-Host "created: $ZipPath"
