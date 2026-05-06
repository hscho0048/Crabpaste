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
$TauriDir = Join-Path $Root "crates/crabpaste-tauri/src-tauri"
$BundleDir = Join-Path $Root ("target/{0}/release/bundle/msi" -f $Target)
$OutDirAbs = Join-Path $Root $OutDir

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw "Rust toolchain (cargo) is required to build the MSI."
}

$hasTauriCli = $false
if (Get-Command cargo-tauri -ErrorAction SilentlyContinue) {
    $hasTauriCli = $true
} else {
    & cargo tauri --version 2>$null | Out-Null
    if ($LASTEXITCODE -eq 0) { $hasTauriCli = $true }
}
if (-not $hasTauriCli) {
    throw "Tauri CLI (cargo-tauri) is required to build the MSI."
}

if (-not (Get-Command dotnet -ErrorAction SilentlyContinue)) {
    throw ".NET SDK (dotnet) is required to build the MSI."
}

Push-Location $TauriDir
try {
    cargo tauri build --target $Target --bundles msi
}
finally {
    Pop-Location
}

if (-not (Test-Path $BundleDir)) {
    throw "Tauri MSI bundle directory was not created: $BundleDir"
}

$Candidate = Get-ChildItem -Path $BundleDir -Filter "*.msi" |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1

if (-not $Candidate) {
    throw "Tauri build finished but no .msi file was found under $BundleDir"
}

New-Item -ItemType Directory -Force -Path $OutDirAbs | Out-Null

$FinalPath = Join-Path $OutDirAbs ("crabpaste-tauri-{0}-{1}.msi" -f $Version, $Arch)
Copy-Item $Candidate.FullName $FinalPath -Force

Write-Host "created: $FinalPath"
