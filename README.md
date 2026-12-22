# Crabpaste

**언어:** [한국어](README.md) | [English](README.en.md)

Crabpaste는 같은 LAN 안의 Windows PC 여러 대에서 클립보드, 마우스, 키보드 입력을 공유하는 Rust/Tauri 데스크톱 앱입니다.

한 PC에서 다른 PC를 페어링하면, 화면 가장자리 이동이나 수동 제어 버튼으로 입력 대상을 바꿀 수 있습니다. 텍스트와 PNG 이미지 클립보드 공유도 지원합니다.

## 주요 기능

- 같은 LAN 안의 주변 기기 자동 발견
- 6자리 코드 기반 기기 페어링
- 텍스트 및 PNG 이미지 클립보드 공유
- 마우스와 키보드 입력 공유 (키보드는 커서가 있는 PC로)
- 모니터 크기와 배율까지 반영하는 픽셀 단위 화면 배치
- 파일·폴더를 끌어서 PC 사이 이동 (양방향, 진행률, 취소)
- 트레이 상주, Windows 시작 시 실행
- 키보드, 마우스, 클립보드, 파일 모두 암호화 전송
- 한국어/영어 UI 언어 선택
- Windows x64 및 Windows ARM64 MSI 빌드

## 권장 환경

- Windows 10/11
- 같은 LAN 또는 같은 Wi-Fi에 연결된 PC 2대 이상
- Windows 방화벽에서 Crabpaste 네트워크 접근 허용
- 안정적인 입력 공유를 위해 관리자 권한 실행 권장

Windows 보안 정책상 일반 권한 앱은 관리자 권한 창이나 secure desktop에 안정적으로 입력을 주입할 수 없습니다. UAC, 관리자 PowerShell, Ctrl+Alt+Delete 화면까지 고려한다면 Crabpaste를 관리자 권한으로 실행하는 것이 좋습니다.

## 설치

GitHub Releases에서 PC 아키텍처에 맞는 MSI를 내려받아 모든 PC에 설치합니다.

- 일반 Intel/AMD Windows PC: `x64`
- Snapdragon/ARM Windows PC: `arm64`

설치 후 시작 메뉴에서 `Crabpaste`를 실행합니다.

## 사용 방법

1. 공유할 모든 PC에서 Crabpaste를 실행합니다.
2. 연결을 받을 PC의 `기기`에서 `코드 만들기`를 누릅니다.
3. 연결할 PC에서 `기기`로 이동합니다.
4. 주변 기기가 보이면 선택하고, 보이지 않으면 `IP:port`를 직접 입력합니다.
5. 6자리 코드를 입력해 페어링합니다.
6. `홈`의 지도에서 PC를 실제 책상 위치대로 끌어 놓습니다.
7. 마우스를 화면 끝으로 밀면 넘어갑니다. `Ctrl+Alt+L`로 바로 돌아옵니다.

파일은 끌고 화면 끝을 넘어가 원하는 폴더 위에 놓습니다. 폴더 창이 아니면 `다운로드\Crabpaste`에 저장됩니다.

0.4.0부터 암호화 때문에 이전 버전과 연결되지 않습니다. 모든 PC를 업데이트하고 한 번 다시 연결하세요. 다른 PC는 모두 이 PC 화면에 맞닿게 배치하며, 다른 PC끼리 바로 넘어갈 수는 없습니다.

## UI 언어

`설정`의 `언어`에서 `한국어` 또는 `English`를 선택할 수 있습니다. 선택한 언어는 현재 PC에 저장되며 다음 실행 때도 유지됩니다.

## 빌드

필수 도구:

- Rust toolchain
- Tauri CLI
- .NET SDK
- Windows MSI 빌드용 WiX 도구는 Tauri가 자동으로 준비합니다.

설치 없이 실행 파일만 빌드:

```powershell
cargo tauri build --target x86_64-pc-windows-msvc --no-bundle
cargo tauri build --target aarch64-pc-windows-msvc --no-bundle
```

결과물:

```text
target\x86_64-pc-windows-msvc\release\crabpaste-tauri.exe
target\aarch64-pc-windows-msvc\release\crabpaste-tauri.exe
```

Windows x64 MSI:

```powershell
.\scripts\build-tauri-msi.ps1 -Target x86_64-pc-windows-msvc -Version 0.4.0 -OutDir dist
```

Windows ARM64 MSI:

```powershell
.\scripts\build-tauri-msi.ps1 -Target aarch64-pc-windows-msvc -Version 0.4.0 -OutDir dist
```

결과물:

```text
dist\crabpaste-tauri-0.4.0-x64.msi
dist\crabpaste-tauri-0.4.0-arm64.msi
```

## GitHub Release

`v*` 태그를 push하면 GitHub Actions가 Windows x64/ARM64 MSI를 빌드해 GitHub Release asset으로 업로드합니다.

```powershell
git tag v0.4.0
git push origin v0.4.0
```

## 개발 검증

```powershell
cargo fmt --all
cargo check --workspace
cargo test -p crabpaste-core
```

## 프로젝트 구조

```text
crates/
  crabpaste-core/              LAN 발견, 페어링, 클립보드, 입력 공유 핵심 로직
  crabpaste-tauri/src-tauri/   Tauri 백엔드
  crabpaste-tauri/src/         Tauri 정적 UI
  crabpaste-cli/               CLI
scripts/                       빌드 및 패키징 스크립트
packaging/                     systemd 서비스 패키징
docs/                          배포, 개인정보, 법적 문서
```

## 문제 해결

주변 기기가 보이지 않으면:

- 두 PC가 같은 LAN에 있는지 확인합니다.
- VPN 또는 모바일 핫스팟이 실제 LAN 주소보다 우선되는지 확인합니다.
- Windows 방화벽에서 Crabpaste 네트워크 접근을 허용합니다.
- 자동 발견이 안 되면 `기기`에서 `IP:port`를 직접 입력합니다.

키보드/마우스가 동작하지 않으면:

- 두 PC 모두 최신 빌드를 실행 중인지 확인합니다.
- Crabpaste를 관리자 권한으로 실행합니다.
- `홈`에서 마우스와 키보드가 켜져 있는지 확인합니다.
- 대상 PC가 현재 연결 가능 상태인지 확인합니다.

## 라이선스

Crabpaste는 MIT License를 따릅니다. 자세한 내용은 [LICENSE](LICENSE)를 확인하세요.
