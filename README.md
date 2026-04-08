# Crabpaste

Crabpaste는 같은 로컬 네트워크 안의 장치끼리 클립보드를 동기화하는 Rust 프로젝트입니다. 기본 동작은 로컬 전용이며, 사용자가 직접 페어링한 장치 사이에서만 데이터를 주고받습니다.

## 구성

- `crabpaste-core`: 동기화 로직, mDNS 탐색, 페어링, WebSocket 처리
- `crabpaste-gui`: `egui/eframe` 기반 데스크톱 UI
- `crabpaste-tauri`: `Tauri` 기반 데스크톱 UI
- `crabpaste-cli`: CLI 제어 도구

## UI 방식

### egui

`crabpaste-gui`는 `egui/eframe` 기반의 네이티브 Rust UI입니다. 트레이 중심 앱에 가깝고, 빠르게 실행하고 디버깅하기 좋습니다.

실행:

```bash
cargo run -p crabpaste-gui --release
```

### Tauri

`crabpaste-tauri`는 HTML/CSS/JS로 화면을 만들고 Rust 백엔드와 `invoke`로 연결하는 방식입니다. 화면 구조를 바꾸기 쉽고 웹 UI 감각으로 작업할 수 있습니다.

실행:

```bash
cargo run -p crabpaste-tauri --release
```

## CLI

```bash
cargo run -p crabpaste-cli --release -- info
cargo run -p crabpaste-cli --release -- devices
cargo run -p crabpaste-cli --release -- peers
```

페어링 예시:

```bash
cargo run -p crabpaste-cli --release -- pairing-code --ttl 300
cargo run -p crabpaste-cli --release -- pair <target> <code>
```

## 빠른 시작

전체 workspace 빌드:

```bash
cargo build --release
```

개별 패키지 빌드:

```bash
cargo build --release -p crabpaste-gui
cargo build --release -p crabpaste-tauri
cargo build --release -p crabpaste-cli
```

## Windows 빌드

### x64

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --release -p crabpaste-gui --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-tauri --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-cli --target x86_64-pc-windows-msvc
```

### ARM64

```powershell
rustup target add aarch64-pc-windows-msvc
cargo build --release -p crabpaste-gui --target aarch64-pc-windows-msvc
cargo build --release -p crabpaste-tauri --target aarch64-pc-windows-msvc
cargo build --release -p crabpaste-cli --target aarch64-pc-windows-msvc
```

## 동작 방식

- 같은 LAN 안에서 장치를 탐색합니다.
- 페어링 코드로 장치를 연결합니다.
- 페어링된 장치끼리 클립보드를 교환합니다.
- 설정은 로컬에 저장됩니다.

## 저장 위치

- Linux: `~/.config/crabpaste/state.json`
- Windows: `%APPDATA%\crabpaste\crabpaste\state.json`

저장 항목:

- 로컬 장치 ID
- 장치 이름
- 포트
- 이미지 허용 여부
- 페어링된 장치 목록

## 관련 문서

- [DEPLOYMENT.md](./DEPLOYMENT.md)
- [LEGAL.md](./LEGAL.md)
- [PRIVACY.md](./PRIVACY.md)
- [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md)
- [THIRD_PARTY_LICENSES.md](./THIRD_PARTY_LICENSES.md)
