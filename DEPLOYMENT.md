# DEPLOYMENT.md

`crabpaste`를 GitHub 기준으로 배포하는 방법입니다.

이 저장소는 **Rust workspace** 입니다.

- `crabpaste-core`: 라이브러리
- `crabpaste-gui`: 최종 사용자용 GUI + 트레이 앱 (`crabpaste`)
- `crabpaste-cli`: 제어용 CLI (`crabpastectl`)

배포 산출물:

- Windows x64: `crabpaste-<version>-x64-portable.zip`
- Windows ARM64: `crabpaste-<version>-arm64-portable.zip`
- Windows x64: `crabpaste-<version>-x64.msi`
- Windows ARM64: `crabpaste-<version>-arm64.msi`
- Linux x64: `crabpaste-<version>-linux-x86_64.tar.gz`
- Linux ARM64: `crabpaste-<version>-linux-aarch64.tar.gz`

각 패키지에는 아래 두 바이너리가 같이 들어갑니다.

- `crabpaste` — GUI / tray
- `crabpastectl` — CLI / headless helper

## 1. 저장소 구조

```text
crabpaste/
├── .github/workflows/
├── crates/
│   ├── crabpaste-core/
│   ├── crabpaste-cli/
│   └── crabpaste-gui/
├── packaging/
│   ├── systemd/
│   └── wix/
├── scripts/
├── LICENSE
├── LEGAL.md
├── PRIVACY.md
├── THIRD_PARTY_LICENSES.md
├── about.toml
├── deny.toml
├── README.md
└── DEPLOYMENT.md
```

## 2. 권장 릴리스 방식

- 개발 브랜치: `main`
- 태그: `v0.2.0`, `v0.2.1` 형식
- GitHub Release 제목도 태그와 맞추는 것을 권장

예시:

```bash
git add .
git commit -m "release: prepare v0.2.0"
git tag -a v0.2.0 -m "v0.2.0"
git push origin main
git push origin v0.2.0
```

## 3. 로컬 빌드

### Linux

```bash
rustup target add x86_64-unknown-linux-gnu
rustup target add aarch64-unknown-linux-gnu

cargo build --release -p crabpaste-gui -p crabpaste-cli --target x86_64-unknown-linux-gnu
cargo build --release -p crabpaste-gui -p crabpaste-cli --target aarch64-unknown-linux-gnu
```

### Windows

```powershell
rustup target add x86_64-pc-windows-msvc
rustup target add aarch64-pc-windows-msvc

cargo build --release -p crabpaste-gui -p crabpaste-cli --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-gui -p crabpaste-cli --target aarch64-pc-windows-msvc
```

## 4. Linux tar.gz 패키지

x64:

```bash
./scripts/package-linux.sh x86_64-unknown-linux-gnu 0.2.0
```

ARM64:

```bash
./scripts/package-linux.sh aarch64-unknown-linux-gnu 0.2.0
```

생성 예시:

```text
dist/crabpaste-0.2.0-linux-x86_64.tar.gz
dist/crabpaste-0.2.0-linux-aarch64.tar.gz
```

tar.gz 안에는 다음이 들어갑니다.

```text
bin/crabpaste
bin/crabpastectl
README.md
LICENSE
LEGAL.md
PRIVACY.md
THIRD_PARTY_LICENSES.md
packaging/systemd/crabpaste.service
```

## 5. Windows portable ZIP

x64:

```powershell
.\scripts\package-windows-portable.ps1 -Target x86_64-pc-windows-msvc -Version 0.2.0
```

ARM64:

```powershell
.\scripts\package-windows-portable.ps1 -Target aarch64-pc-windows-msvc -Version 0.2.0
```

생성 예시:

```text
dist\crabpaste-0.2.0-x64-portable.zip
dist\crabpaste-0.2.0-arm64-portable.zip
```

ZIP 안에는 다음이 들어갑니다.

```text
crabpaste.exe
crabpastectl.exe
README.md
LICENSE
LEGAL.md
PRIVACY.md
THIRD_PARTY_LICENSES.md
```

## 6. Windows MSI

사전 준비:
- .NET SDK
- WiX Toolset SDK 사용 가능 환경
- Rust toolchain
- 대상 target 설치

x64:

```powershell
.\scriptsuild-msi.ps1 -Target x86_64-pc-windows-msvc -Version 0.2.0
```

ARM64:

```powershell
.\scriptsuild-msi.ps1 -Target aarch64-pc-windows-msvc -Version 0.2.0
```

생성 예시:

```text
dist\crabpaste-0.2.0-x64.msi
dist\crabpaste-0.2.0-arm64.msi
```

MSI 기본 동작:
- `crabpaste.exe` 설치
- `crabpastectl.exe` 설치
- Start Menu shortcut 생성
- README / LICENSE / PRIVACY / LEGAL / third-party licenses 포함

## 7. Linux headless 서비스

GUI가 아닌 상주 실행이 필요하면:

```bash
sudo cp packaging/systemd/crabpaste.service /etc/systemd/system/crabpaste.service
sudo systemctl daemon-reload
sudo systemctl enable --now crabpaste.service
```

현재 서비스 예시는 `crabpastectl run` 을 사용합니다.

## 8. GitHub Actions

### `ci.yml`
- Linux x64 / Windows x64 기준 기본 check
- `cargo fmt --all -- --check`
- `cargo check --workspace`

### `release.yml`
- `v*` 태그 푸시 시 실행
- Windows x64 / Windows ARM64 / Linux x64 / Linux ARM64 빌드
- portable ZIP / MSI / tar.gz 생성
- GitHub Release 업로드

### `compliance.yml`
- `cargo-deny` 라이선스 / 소스 정책 점검

## 9. 코드 서명과 권장 추가 항목

초기 테스트 배포는 unsigned 로도 가능하지만, 공개 배포로 가면 아래를 권장합니다.

### Windows
- Authenticode 서명
- MSI와 EXE 모두 서명

### Linux
- tarball과 함께 SHA256 체크섬 배포
- 필요하면 별도 `.sha256` 파일도 업로드

추가 권장:
- changelog 자동 생성
- SBOM
- release notes
- crash log / debug log 분리

## 10. 버전 올릴 때 수정할 곳

- 루트 `Cargo.toml` 의 `[workspace.package] version`
- Git 태그
- 필요하면 MSI / README 에서 예시 버전 문자열
