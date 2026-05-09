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
$WixDir = Join-Path $Root ("target/{0}/release/wix" -f $Target)
$OutDirAbs = Join-Path $Root $OutDir
$WixToolsDir = Join-Path $env:LOCALAPPDATA "tauri/WixTools314"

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

if (Test-Path $BundleDir) { Remove-Item -LiteralPath $BundleDir -Recurse -Force }
if (Test-Path $WixDir) { Remove-Item -LiteralPath $WixDir -Recurse -Force }

Push-Location $TauriDir
try {
    cargo tauri build --target $Target --bundles msi
}
finally {
    Pop-Location
}

New-Item -ItemType Directory -Force -Path $BundleDir | Out-Null

$Candidate = $null
if (Test-Path $BundleDir) {
    $Candidate = Get-ChildItem -Path $BundleDir -Filter "*.msi" |
        Sort-Object LastWriteTime -Descending |
        Select-Object -First 1
}

if (-not $Candidate) {
    $WixWorkDir = Join-Path $WixDir $Arch
    $WixObj = Join-Path $WixWorkDir "main.wixobj"
    $Locale = Join-Path $WixWorkDir "locale.wxl"
    $FallbackMsi = Join-Path $BundleDir ("Crabpaste_{0}_{1}_en-US.msi" -f $Version, $Arch)
    $Light = Join-Path $WixToolsDir "light.exe"

    if (-not (Test-Path $WixObj) -or -not (Test-Path $Locale) -or -not (Test-Path $Light)) {
        throw "Tauri build did not produce a complete WiX workspace for fallback MSI creation."
    }

    & $Light -ext WixUIExtension -cultures:en-US -loc $Locale -out $FallbackMsi -sval $WixObj
    if ($LASTEXITCODE -ne 0) {
        throw "WiX fallback MSI creation failed with exit code $LASTEXITCODE."
    }

    $Candidate = Get-Item $FallbackMsi
}

if (-not $Candidate) {
    throw "Tauri build finished but no .msi file was found under $BundleDir"
}

New-Item -ItemType Directory -Force -Path $OutDirAbs | Out-Null

$FinalPath = Join-Path $OutDirAbs ("crabpaste-tauri-{0}-{1}.msi" -f $Version, $Arch)
Copy-Item $Candidate.FullName $FinalPath -Force

Write-Host "created: $FinalPath"
