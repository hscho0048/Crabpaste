# Crabpaste

**Language:** [한국어](README.md) | [English](README.en.md)

Crabpaste is a Rust/Tauri desktop app for sharing clipboard, mouse, and keyboard input across multiple Windows PCs on the same LAN.

After pairing two PCs, you can move control to another device from the screen edge or with a manual control button. Crabpaste also supports text and PNG image clipboard sharing.

## Features

- Automatic nearby device discovery on the same LAN
- 6-digit code based pairing
- Text and PNG image clipboard sharing
- Mouse and keyboard input sharing
- Directional Screen Layout for control handoff
- Separate views for available devices and saved pairings
- Korean and English app language selection
- Windows x64 and Windows ARM64 MSI builds

## Recommended Environment

- Windows 10/11
- Two or more PCs on the same LAN or Wi-Fi
- Windows Firewall access allowed for Crabpaste
- Administrator mode recommended for reliable input sharing

Because of Windows security rules, a normal user process cannot reliably inject input into administrator windows or the secure desktop. For UAC, administrator PowerShell, and Ctrl+Alt+Delete related transitions, running Crabpaste as administrator is recommended.

## Installation

Download the MSI for your PC architecture from GitHub Releases and install it on every PC you want to share.

- Regular Intel/AMD Windows PC: `x64`
- Snapdragon/ARM Windows PC: `arm64`

After installation, launch `Crabpaste` from the Start menu.

## How To Use

1. Run Crabpaste on every PC you want to share.
2. On the receiving PC, open `Pairing > Receive` and generate a 6-digit code.
3. On the connecting PC, open `Pairing > Connect`.
4. Pick a nearby device, or enter `IP:port` manually if discovery does not show it.
5. Enter the 6-digit code to pair.
6. Open `Sharing` and enable clipboard, keyboard, or mouse sharing.
7. Open `Screen Layout` and place available devices above, below, left, or right.

## App Language

Open the `Sharing` screen and choose `한국어` or `English` from `App language`. The selected language is saved on the current PC and is kept across app restarts.

## Build

Required tools:

- Rust toolchain
- Tauri CLI
- .NET SDK
- Tauri prepares the WiX tools used for MSI builds.

Plain executables (no installer):

```powershell
cargo tauri build --target x86_64-pc-windows-msvc --no-bundle
cargo tauri build --target aarch64-pc-windows-msvc --no-bundle
```

Outputs:

```text
target\x86_64-pc-windows-msvc\release\crabpaste-tauri.exe
target\aarch64-pc-windows-msvc\release\crabpaste-tauri.exe
```

Windows x64 MSI:

```powershell
.\scripts\build-tauri-msi.ps1 -Target x86_64-pc-windows-msvc -Version 0.3.2 -OutDir dist
```

Windows ARM64 MSI:

```powershell
.\scripts\build-tauri-msi.ps1 -Target aarch64-pc-windows-msvc -Version 0.3.2 -OutDir dist
```

Outputs:

```text
dist\crabpaste-tauri-0.3.2-x64.msi
dist\crabpaste-tauri-0.3.2-arm64.msi
```

## GitHub Release

Push a `v*` tag to let GitHub Actions build Windows x64/ARM64 MSI installers and upload them as GitHub Release assets.

```powershell
git tag v0.3.2
git push origin v0.3.2
```

## Development Checks

```powershell
cargo fmt --all
cargo check --workspace
cargo test -p crabpaste-core
```

## Project Layout

```text
crates/
  crabpaste-core/              LAN discovery, pairing, clipboard, and input sharing core
  crabpaste-tauri/src-tauri/   Tauri backend
  crabpaste-tauri/src/         Tauri static UI
  crabpaste-cli/               CLI
scripts/                       Build and packaging scripts
packaging/                     systemd service packaging
docs/                          Deployment, privacy, and legal documents
```

## Troubleshooting

If nearby devices do not appear:

- Make sure both PCs are on the same LAN.
- Check whether a VPN or mobile hotspot is taking priority over the actual LAN address.
- Allow Crabpaste through Windows Firewall.
- If discovery still fails, enter `IP:port` manually from `Pairing > Connect`.

If keyboard or mouse sharing does not work:

- Make sure both PCs are running the latest build.
- Run Crabpaste as administrator.
- Make sure input mode is enabled in `Sharing`.
- Make sure the target PC is currently available.

## License

Crabpaste is licensed under the MIT License. See [LICENSE](LICENSE) for details.
