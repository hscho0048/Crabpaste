# Crabpaste

Crabpaste는 같은 LAN에 있는 신뢰된 기기 사이에서 클립보드, 마우스, 키보드 입력을 공유하는 Rust/Tauri 데스크톱 앱입니다.

현재 제품 방향은 Tauri 앱 중심입니다. `crabpaste-core`는 기기 탐색, 페어링, 클립보드 동기화, 입력 라우팅, 로컬 HTTP/WebSocket 에이전트를 담당하고, Tauri 앱은 Windows 배포용 사용자 인터페이스를 제공합니다.

## 주요 기능

- mDNS 기반 LAN 기기 자동 탐색
- 페어링 코드 기반 신뢰 기기 등록
- 텍스트 및 PNG 이미지 클립보드 공유
- Screen Layout에서 지정한 방향으로 마우스/키보드 제어 이동
- Windows `SendInput` 기반 키보드/마우스 입력 주입
- 페어링된 기기 간 입력 패킷 암호화
- Devices, Screen Layout, Sharing, Security 화면을 포함한 Tauri UI
- Windows MSI 패키징

## Windows 권한 안내

Windows는 낮은 권한의 앱이 높은 권한의 창에 키보드 입력을 주입하는 것을 막습니다. 안정적인 키보드 공유를 위해 Crabpaste Windows 빌드는 관리자 권한을 요청하는 매니페스트를 포함합니다.

앱 실행 시 UAC 확인창을 승인해야 합니다. 두 기기 모두 같은 최신 빌드를 실행하는 것을 권장합니다.

## 저장소 구조

```text
crates/
  crabpaste-core/        에이전트, 탐색, 페어링, 클립보드, 입력 공유 핵심 로직
  crabpaste-tauri/       Tauri 데스크톱 앱과 웹 UI
  crabpaste-cli/         CLI 및 디버그 클라이언트
  crabpaste-gui/         레거시 egui GUI
packaging/              설치 패키지 관련 파일
scripts/                빌드 보조 스크립트
```

## 요구 사항

- `rust-toolchain.toml`에 명시된 Rust toolchain
- Windows 빌드용 MSVC toolchain
- Cargo에서 실행 가능한 Tauri CLI

필요한 Windows 타깃 설치:

```powershell
rustup target add x86_64-pc-windows-msvc
rustup target add aarch64-pc-windows-msvc
```

## 개발 실행

Tauri 앱 실행:

```powershell
cd C:\Users\choho\Crabpaste\crates\crabpaste-tauri\src-tauri
cargo tauri dev
```

저장소 루트에서 기본 검증:

```powershell
cd C:\Users\choho\Crabpaste
cargo fmt --all
cargo check --workspace
cargo test -p crabpaste-core
cargo clippy --workspace --all-targets -- -D warnings
```

## 빌드

Windows x64 MSI:

```powershell
cd C:\Users\choho\Crabpaste\crates\crabpaste-tauri\src-tauri
cargo tauri build --target x86_64-pc-windows-msvc
```

Windows ARM64 MSI:

```powershell
cd C:\Users\choho\Crabpaste\crates\crabpaste-tauri\src-tauri
cargo tauri build --target aarch64-pc-windows-msvc
```

## 로컬 디버그 API

내장 에이전트는 기본적으로 `45811` 포트를 사용합니다.

입력 공유 상태 확인:

```powershell
Invoke-RestMethod http://127.0.0.1:45811/api/debug/input | ConvertTo-Json -Depth 8
```

현재 PC에 테스트 키 입력 주입:

```powershell
Invoke-RestMethod `
  -Method Post `
  -Uri http://127.0.0.1:45811/api/debug/input/key `
  -ContentType "application/json" `
  -Body '{"key":"A","delayMs":3000}'
```

## 데이터 위치

Windows 로컬 상태 파일:

```text
%APPDATA%\crabpaste\crabpaste\config\state.json
```

## 라이선스

Crabpaste는 MIT License를 따릅니다. 자세한 내용은 `LICENSE`, `LEGAL.md`, `PRIVACY.md`, `THIRD_PARTY_LICENSES.md`, `THIRD_PARTY_NOTICES.md`를 확인하세요.
