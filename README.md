# Crabpaste (🦀📋)

Crabpaste는 동일한 로컬 네트워크(LAN)에 있는 장치들 간에 클립보드를 실시간으로 동기화하는 **Rust 기반의 오픈 소스 솔루션**입니다.

강력한 Rust 생태계를 활용하여 안전하고 빠르며, 중앙 서버 없이 장치 간 직접 연결(P2P) 방식으로 동작합니다. 사용자가 명시적으로 페어링한 장치 사이에서만 데이터를 교환하므로 보안성이 높습니다.

## 🚀 주요 특징

- **mDNS 기반 자동 탐색**: 같은 네트워크에 있는 장치를 설정 없이 자동으로 찾아냅니다. (`mdns-sd`)
- **P2P 클립보드 동기화**: WebSocket을 통해 텍스트와 이미지 데이터를 실시간으로 전송합니다. (`axum`, `tokio-tungstenite`)
- **보안 페어링**: 6자리 핀코드를 통한 명시적 장치 연결을 지원합니다.
- **다양한 인터페이스**: CLI, Native GUI(egui), Modern Web UI(Tauri) 중 원하는 방식을 선택할 수 있습니다.
- **크로스 플랫폼**: Windows, Linux, macOS 등 주요 운영체제를 지원합니다.

## 📂 프로젝트 구조 (Workspace)

본 프로젝트는 Rust의 Workspace 기능을 활용하여 모듈별로 분리되어 있습니다.

- **`crabpaste-core`**: 비즈니스 로직의 핵심입니다. mDNS 탐색, HTTP API 서버, 클립보드 감시 및 동기화 엔진을 포함하며 라이브러리 형태로 제공됩니다.
- **`crabpaste-cli`**: 터미널에서 Crabpaste를 제어하거나 헤드리스(Headless) 서버로 실행할 수 있는 명령줄 도구입니다.
- **`crabpaste-gui`**: `egui/eframe`을 사용한 초경량 네이티브 GUI 앱입니다. 리소스 소모가 매우 적습니다.
- **`crabpaste-tauri`**: `Tauri` 프레임워크 기반의 현대적인 UI 앱입니다.

## 🛠️ 시작하기

### 사전 준비
- [Rust](https://rustup.rs/) (v1.88 이상 권장)

### 전체 빌드
```bash
cargo build --release
```

### 개별 구성 요소 실행

#### 1. CLI 에이전트 실행 (Headless)
에이전트를 백그라운드에서 실행해두고 클립보드 동기화 기능을 활성화합니다.
```bash
cargo run -p crabpaste-cli -- run
```

#### 2. Native GUI 실행 (egui)
시스템 트레이 중심의 가벼운 GUI를 선호할 때 사용합니다.
```bash
cargo run -p crabpaste-gui --release
```

#### 3. Tauri App 실행 (WebView)
현대적인 UI 환경이 필요할 때 사용합니다.
```bash
cargo run -p crabpaste-tauri --release
```

## ⌨️ CLI 제어 (crabpastectl)

실행 중인 에이전트의 상태를 확인하거나 페어링을 관리합니다.

```bash
# 로컬 에이전트 정보 확인
cargo run -p crabpaste-cli -- info

# 주변 탐색된 장치 목록 보기
cargo run -p crabpaste-cli -- devices

# 페어링된 장치 목록 보기
cargo run -p crabpaste-cli -- peers

# 페어링 코드 생성 (다른 장치에서 나를 등록할 때)
cargo run -p crabpaste-cli -- pairing-code

# 다른 장치와 페어링 시도
cargo run -p crabpaste-cli -- pair <target_addr> <code>
```

## ⚙️ 설정 및 데이터 저장 위치

장치 식별값(ID), 이름, 페어링 목록 등은 로컬에 JSON 형태로 저장됩니다.

- **Windows**: `%APPDATA%\crabpaste\crabpaste\state.json`
- **Linux**: `~/.config/crabpaste/state.json`

## ⚖️ 라이선스

이 프로젝트는 [MIT 라이선스](./LICENSE)를 따릅니다.
추가적인 법적 고지사항은 [LEGAL.md](./LEGAL.md) 및 [PRIVACY.md](./PRIVACY.md)를 참고하세요.
