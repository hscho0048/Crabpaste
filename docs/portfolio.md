# Crabpaste Portfolio

## 프로젝트 개요

Crabpaste는 같은 LAN 안의 여러 Windows PC 사이에서 클립보드, 마우스, 키보드 입력을 공유하는 Rust/Tauri 데스크톱 앱입니다. 단순 클립보드 동기화를 넘어서 디바이스 발견, 페어링, 입력 라우팅, Windows 입력 주입, 장애 복구 UI까지 하나의 로컬 네트워크 런타임으로 구성했습니다.

## 기술 스택

- Language: Rust, JavaScript, HTML, CSS
- Desktop: Tauri 2
- Async Runtime: Tokio
- HTTP/WebSocket: Axum, tokio-tungstenite
- Serialization: serde, serde_json
- LAN Discovery: mDNS
- Clipboard: arboard, image
- Security/Crypto: chacha20poly1305, blake3, base64
- Windows Integration: windows-sys, SendInput, desktop/session state handling
- State Management: Arc, RwLock, Mutex
- Packaging: Cargo, Tauri bundler, WiX/MSI, PowerShell scripts

## Rust 런타임 구조

핵심 로직은 `crabpaste-core`에 모았습니다. Tauri UI, CLI, 과거 GUI가 동일한 core crate를 바라보게 구성해서 네트워크/입력/클립보드 로직이 UI에 종속되지 않도록 분리했습니다.

비동기 처리는 Tokio를 사용했습니다. 디바이스 발견, HTTP API, WebSocket 입력 스트림, 클립보드 폴링, 복구 타이머처럼 동시에 움직이는 작업을 각각 task로 분리하고, 앱 종료나 설정 변경 시 공유 상태를 통해 일관되게 반영되도록 구성했습니다.

공유 상태는 `Arc`, `RwLock`, `Mutex`를 조합해 관리했습니다. 읽기가 많은 설정/피어 상태는 `RwLock`으로 접근 비용을 줄이고, 입력 제어권처럼 짧고 원자적으로 갱신해야 하는 상태는 `Mutex`로 보호했습니다. 이렇게 해서 네트워크 task, 입력 capture task, Tauri command handler가 같은 런타임 상태를 안전하게 공유할 수 있게 만들었습니다.

입력 이벤트와 설정 DTO는 `serde` 기반으로 직렬화했습니다. 같은 타입을 HTTP API, WebSocket 메시지, Tauri command 응답에서 재사용해 프론트엔드와 백엔드 사이의 데이터 계약이 어긋나는 문제를 줄였습니다. 예를 들어 키보드/마우스 이벤트, 공유 설정, 디버그 카운터는 Rust 타입을 기준으로 JSON으로 변환되어 UI와 원격 피어에 전달됩니다.

## 통신 구조

Crabpaste는 중앙 서버 없이 LAN 내부에서 동작합니다. mDNS로 주변 디바이스를 발견하고, 사용자가 페어링 코드를 확인한 뒤 신뢰 디바이스로 등록합니다. 이후 클립보드와 입력 이벤트는 로컬 HTTP/WebSocket API를 통해 교환됩니다.

입력 공유는 이벤트 단위로 처리합니다. 로컬에서 캡처한 키보드/마우스 이벤트를 현재 제어 대상 피어로 전송하고, 수신 측은 Windows `SendInput`을 통해 입력을 주입합니다. 이 과정에서 local/remote 제어권, screen layout 방향, pause 상태, keyboard-only/mouse-only 설정을 함께 확인합니다.

## Windows 입력 처리

Windows에서는 권한 레벨과 secure desktop 상태가 입력 주입에 직접 영향을 줍니다. 관리자 권한 창이나 UAC 화면에서는 일반 프로세스의 입력 주입이 제한될 수 있기 때문에, 앱 실행 시 관리자 권한을 요청하고 입력 capture thread, block 상태, desktop 상태를 디버그 화면에서 확인할 수 있게 했습니다.

또한 secure desktop 전환이나 Ctrl+Alt+Delete 같은 시스템 인터럽션 이후에는 local control 복구가 필요합니다. 이를 위해 입력 복구 상태를 추적하고 Dashboard/Debug UI에 노출해 사용자가 현재 상태를 이해할 수 있게 했습니다.

## Tauri UI

UI는 정적 HTML/CSS/JavaScript 기반으로 구성했습니다. Dashboard, Pairing, Devices, Screen Layout, Sharing, Debug 화면을 분리해 사용자가 자주 쓰는 흐름을 명확히 했습니다.

- Dashboard: 현재 제어권, 페어링 코드, 복구 상태 요약
- Pairing: 코드 생성과 주변 디바이스 연결을 한 화면에서 처리
- Devices: 신뢰 디바이스와 주변 디바이스 관리
- Screen Layout: 마우스가 넘어갈 방향 지정
- Sharing: 클립보드/키보드/마우스 공유 설정
- Debug: 입력 capture, 주입, secure desktop, 복구 상태 확인

라이트/다크 테마는 CSS 변수와 `localStorage` 기반 토글로 구현했습니다. 배포 앱에서 별도 프론트엔드 빌드 도구 없이도 Tauri의 `frontendDist`에 포함되는 정적 파일만으로 동작합니다.

## 문제 해결 경험

- IPv6 link-local 주소 대신 실제 LAN IPv4 주소를 우선 사용하도록 pairing UX 개선
- 키보드 입력이 캡처/전송/수신/주입 중 어디에서 막히는지 확인할 수 있는 디버그 카운터 추가
- 관리자 권한 창, UAC, secure desktop 이후 입력 제어가 꼬이는 문제를 진단하기 위한 복구 상태 UI 추가
- Screen Layout에서 지정한 방향으로만 마우스가 넘어가도록 UX와 상태 표현 개선

## 성과

이 프로젝트는 Rust의 시스템 프로그래밍 역량, Tokio 기반 비동기 서버 구성, LAN 통신, Windows 입력 API 연동, Tauri 데스크톱 배포 경험을 함께 보여주는 포트폴리오 프로젝트입니다. 단순 CRUD 앱이 아니라 운영체제 권한, 로컬 네트워크, 실시간 입력 이벤트라는 복합적인 제약을 실제 사용 가능한 UX로 묶는 데 초점을 맞췄습니다.
