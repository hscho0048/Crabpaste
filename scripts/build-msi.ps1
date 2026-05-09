param(
    [Parameter(Mandatory = $true)]
    [string]$Target,
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [string]$OutDir = "dist",
    [switch]$SkipCargoBuild
)

$ErrorActionPreference = "Stop"

switch ($Target) {
    "x86_64-pc-windows-msvc" {
        $Arch = "x64"
        $InstallerPlatform = "x64"
    }
    "aarch64-pc-windows-msvc" {
        $Arch = "arm64"
        $InstallerPlatform = "Arm64"
    }
    default {
        throw "Unsupported Windows target: $Target"
    }
}

$Root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DocsRoot = Join-Path $Root "docs"
$GuiBinary = Join-Path $Root ("target/{0}/release/crabpaste.exe" -f $Target)
$CliBinary = Join-Path $Root ("target/{0}/release/crabpastectl.exe" -f $Target)
$WixProj = Join-Path $Root "packaging/wix/crabpaste.wixproj"
$WixOutputRoot = Join-Path $Root "packaging/wix/bin"
$WixObjRoot = Join-Path $Root "packaging/wix/obj"
$OutDirAbs = Join-Path $Root $OutDir
$GeneratedLicenses = Join-Path $DocsRoot "THIRD_PARTY_LICENSES.generated.md"
$FallbackLicenses = Join-Path $DocsRoot "THIRD_PARTY_LICENSES.md"
$ThirdPartyLicensePath = if (Test-Path $GeneratedLicenses) {
    (Resolve-Path $GeneratedLicenses).Path
} else {
    (Resolve-Path $FallbackLicenses).Path
}

if (-not $SkipCargoBuild -and (-not (Test-Path $GuiBinary) -or -not (Test-Path $CliBinary))) {
    cargo build --release -p crabpaste-gui -p crabpaste-cli --target $Target
}

if (-not (Test-Path $GuiBinary) -or -not (Test-Path $CliBinary)) {
    throw "Expected GUI and CLI binaries under target/$Target/release"
}

if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) {
    throw ".NET SDK (dotnet) is required to build the MSI."
}

New-Item -ItemType Directory -Force -Path $OutDirAbs | Out-Null

if (Test-Path $WixOutputRoot) { Remove-Item $WixOutputRoot -Recurse -Force }
if (Test-Path $WixObjRoot) { Remove-Item $WixObjRoot -Recurse -Force }

dotnet build $WixProj `
    -c Release `
    -p:Version=$Version `
    -p:Platform=$InstallerPlatform `
    -p:GuiTargetPath="$GuiBinary" `
    -p:CliTargetPath="$CliBinary" `
    -p:ThirdPartyLicensePath="$ThirdPartyLicensePath" `
    -p:OutputName="crabpaste-$Version-$Arch" `
    -o $OutDirAbs

$Candidate = Get-ChildItem -Path $OutDirAbs -Filter "*.msi" |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1

if (-not $Candidate) {
    throw "MSI build finished but no .msi file was found under $OutDirAbs"
}

$FinalPath = Join-Path $OutDirAbs ("crabpaste-{0}-{1}.msi" -f $Version, $Arch)
if ($Candidate.FullName -ne $FinalPath) {
    Copy-Item $Candidate.FullName $FinalPath -Force
}

Write-Host "created: $FinalPath"
