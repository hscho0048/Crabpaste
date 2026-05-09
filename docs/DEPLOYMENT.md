# Deployment

Crabpaste는 Tauri 앱을 기준으로 배포합니다. 명령어는 저장소 루트 또는 Tauri crate 위치를 구분해서 실행해야 합니다.

## 개발 실행

```powershell
cd C:\Users\choho\Crabpaste\crates\crabpaste-tauri\src-tauri
cargo tauri dev
```

## 기본 검증

저장소 루트에서 실행합니다.

```powershell
cd C:\Users\choho\Crabpaste
cargo fmt --all
cargo check --workspace
cargo test -p crabpaste-core
```

## Windows 타깃 설치

```powershell
rustup target add x86_64-pc-windows-msvc
rustup target add aarch64-pc-windows-msvc
```

## Windows x64 MSI

```powershell
cd C:\Users\choho\Crabpaste\crates\crabpaste-tauri\src-tauri
cargo tauri build --target x86_64-pc-windows-msvc
```

## Windows ARM64 MSI

```powershell
cd C:\Users\choho\Crabpaste\crates\crabpaste-tauri\src-tauri
cargo tauri build --target aarch64-pc-windows-msvc
```

## 빌드 결과 위치

Tauri 기본 MSI 출력 위치:

```text
C:\Users\choho\Crabpaste\target\<target>\release\bundle\msi\
```

예시:

```text
C:\Users\choho\Crabpaste\target\x86_64-pc-windows-msvc\release\bundle\msi\
C:\Users\choho\Crabpaste\target\aarch64-pc-windows-msvc\release\bundle\msi\
```

## 권한 안내

Windows는 일반 권한 프로세스가 관리자 권한 창에 안정적으로 키보드/마우스 입력을 주입하는 것을 제한합니다. Crabpaste는 Windows 빌드에서 관리자 권한 실행을 요청하도록 구성되어 있으며, UAC 확인 후 실행하는 것을 권장합니다.

## 로컬 디버그 API

기본 포트는 `45811`입니다.

```powershell
Invoke-RestMethod http://127.0.0.1:45811/api/debug/input | ConvertTo-Json -Depth 8
```

테스트 키 입력:

```powershell
Invoke-RestMethod `
  -Method Post `
  -Uri http://127.0.0.1:45811/api/debug/input/key `
  -ContentType "application/json" `
  -Body '{"key":"A","delayMs":3000}'
```
