# Deployment

이 문서는 Crabpaste의 빌드와 배포 기준을 정리합니다. 현재 workspace는 `crabpaste-core`, `crabpaste-gui`, `crabpaste-tauri`, `crabpaste-cli`로 구성되어 있습니다.

## 산출물

- Windows x64 portable ZIP
- Windows ARM64 portable ZIP
- Windows x64 MSI
- Windows ARM64 MSI
- Linux tar.gz 패키지

## 일반 빌드

```bash
cargo build --release
```

개별 패키지:

```bash
cargo build --release -p crabpaste-gui
cargo build --release -p crabpaste-tauri
cargo build --release -p crabpaste-cli
```

## Windows x64

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --release -p crabpaste-gui --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-tauri --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-cli --target x86_64-pc-windows-msvc
```

### Portable ZIP

```powershell
.\scripts\package-windows-portable.ps1 -Target x86_64-pc-windows-msvc -Version 0.2.0
```

### MSI for egui app

```powershell
.\scripts\build-msi.ps1 -Target x86_64-pc-windows-msvc -Version 0.2.0
```

### MSI for Tauri app

```powershell
.\scripts\build-tauri-msi.ps1 -Target x86_64-pc-windows-msvc -Version 0.2.0
```

## Windows ARM64

```powershell
rustup target add aarch64-pc-windows-msvc
cargo build --release -p crabpaste-gui --target aarch64-pc-windows-msvc
cargo build --release -p crabpaste-tauri --target aarch64-pc-windows-msvc
cargo build --release -p crabpaste-cli --target aarch64-pc-windows-msvc
```

### Portable ZIP

```powershell
.\scripts\package-windows-portable.ps1 -Target aarch64-pc-windows-msvc -Version 0.2.0
```

### MSI for egui app

```powershell
.\scripts\build-msi.ps1 -Target aarch64-pc-windows-msvc -Version 0.2.0
```

### MSI for Tauri app

```powershell
.\scripts\build-tauri-msi.ps1 -Target aarch64-pc-windows-msvc -Version 0.2.0
```

## 릴리스 전 체크

- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`

## 배포에 포함할 파일

- `README.md`
- `LICENSE`
- `LEGAL.md`
- `PRIVACY.md`
- `THIRD_PARTY_NOTICES.md`
- `THIRD_PARTY_LICENSES.md`

## 참고

배포 스크립트와 MSI 설정이 바뀌면 이 문서의 버전 예시와 출력 경로도 함께 맞춰야 합니다.
