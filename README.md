# Crabpaste

같은 LAN / 같은 Wi‑Fi 안에서 동작하는 Rust 기반 클립보드 공유 앱입니다.

이번 구조는 아래처럼 나뉩니다.

- `crabpaste-core`: 클립보드 감지, mDNS 발견, 페어링, WebSocket 동기화 엔진
- `crabpaste-gui`: 시스템 트레이 + 설정 창
- `crabpaste-cli`: 헤드리스 실행 / 자동화 / 디버깅용 보조 CLI (`crabpastectl`)

구현 범위:

1. PC 전용 텍스트 공유
2. mDNS 자동 발견 + 6자리 페어링 코드
3. 이미지 클립보드 공유
4. CLI + 트레이 GUI 구조

지원 플랫폼:

- Windows x64 (`x86_64-pc-windows-msvc`)
- Windows on ARM (`aarch64-pc-windows-msvc`)
- Linux x64 (`x86_64-unknown-linux-gnu`)
- Linux ARM64 (`aarch64-unknown-linux-gnu`)

macOS 코드는 넣지 않았습니다.

## 저장소 구조

```text
crabpaste/
├── crates/
│   ├── crabpaste-core/
│   │   └── src/
│   ├── crabpaste-cli/
│   │   └── src/main.rs
│   └── crabpaste-gui/
│       └── src/
├── packaging/
│   ├── systemd/
│   └── wix/
├── scripts/
├── .github/workflows/
├── LICENSE
├── LEGAL.md
├── PRIVACY.md
├── THIRD_PARTY_LICENSES.md
├── README.md
└── DEPLOYMENT.md
```

## 바이너리

- `crabpaste`: 일반 사용자용 GUI + 트레이 앱
- `crabpastectl`: CLI 제어기 / 헤드리스 에이전트 실행기

## 빠른 시작

### 1) GUI 실행

```bash
cargo run -p crabpaste-gui --release
```

실행하면:
- 로컬 에이전트가 자동으로 같이 뜹니다.
- 설정 창이 열립니다.
- 창을 닫으면 종료 대신 트레이로 최소화됩니다.
- 트레이 아이콘 좌클릭은 창 복구, 우클릭은 메뉴를 엽니다.

### 2) CLI로 상태 확인

다른 터미널에서:

```bash
cargo run -p crabpaste-cli --release -- info
cargo run -p crabpaste-cli --release -- devices
cargo run -p crabpaste-cli --release -- peers
```

### 3) GUI에서 페어링 코드 생성

상단의 **페어링 코드 생성** 버튼을 누르면 현재 기기에서 6자리 코드가 생성됩니다.

또는 CLI로:

```bash
cargo run -p crabpaste-cli --release -- pairing-code --ttl 300
```

### 4) 다른 기기에서 페어링

GUI에서는:
- 발견된 기기 목록에서 **타겟으로 넣기**
- 상대가 만든 6자리 코드를 입력
- **페어링** 버튼

CLI에서는:

```bash
cargo run -p crabpaste-cli --release -- pair <device-id|device-name|host:port> <6자리코드>
```

예시:

```bash
cargo run -p crabpaste-cli --release -- pair pc-1 483920
cargo run -p crabpaste-cli --release -- pair 192.168.0.24:45811 483920
```

### 5) 이미지 테스트

가장 쉬운 테스트는 스크린샷 복사입니다.

Windows:
- `Win + Shift + S`
- 영역 캡처
- 다른 기기에서 그림판 / Word / PowerPoint / 채팅 입력창 등에 붙여넣기

Linux:
- 데스크톱 캡처 도구로 이미지를 클립보드에 넣은 뒤
- 이미지 붙여넣기가 가능한 앱에서 테스트

주의:
- 탐색기/파일 관리자에서 파일 자체를 복사하는 것과
- 앱이 이미지 데이터를 클립보드에 올리는 것은 다릅니다.
- 초기 테스트는 작은 이미지로 하는 편이 좋습니다.

## GUI 동작 메모

- 창을 닫으면 앱 종료 대신 트레이로 최소화됩니다.
- 트레이 메뉴의 **Generate Pairing Code** 는 기본 TTL 300초로 코드 하나를 만듭니다.
- 설정 창에서 변경한 `device_name`, `poll_interval_ms`, `allow_images` 는 `state.json` 에 저장됩니다.
- 현재 구현에서는 클립보드 폴링 간격과 mDNS 광고값의 완전 반영에 **재시작이 필요**합니다.

## CLI 명령

### 헤드리스 실행

```bash
crabpastectl run [--bind 0.0.0.0] [--port 45811] [--name NAME] [--poll-ms 600] [--disable-images]
```

### 로컬 에이전트 조회

```bash
crabpastectl info
crabpastectl devices
crabpastectl peers
```

### 페어링

```bash
crabpastectl pairing-code --ttl 300
crabpastectl pair <target> <code>
crabpastectl unpair <device-id>
```

### 다른 로컬 포트 제어

```bash
crabpastectl peers --local http://127.0.0.1:50001
```

## 빌드

### 전체 기본 빌드

```bash
cargo build --release
```

이 경우 `default-members` 로 GUI와 CLI를 같이 빌드합니다.

### 패키지별 빌드

```bash
cargo build --release -p crabpaste-gui
cargo build --release -p crabpaste-cli
```

### 크로스 타깃 빌드

```bash
rustup target add x86_64-pc-windows-msvc
rustup target add aarch64-pc-windows-msvc
rustup target add x86_64-unknown-linux-gnu
rustup target add aarch64-unknown-linux-gnu

cargo build --release -p crabpaste-gui -p crabpaste-cli --target x86_64-pc-windows-msvc
cargo build --release -p crabpaste-gui -p crabpaste-cli --target aarch64-pc-windows-msvc
cargo build --release -p crabpaste-gui -p crabpaste-cli --target x86_64-unknown-linux-gnu
cargo build --release -p crabpaste-gui -p crabpaste-cli --target aarch64-unknown-linux-gnu
```

## 설정 파일 위치

`directories` 규칙을 따릅니다.

대략 아래 위치에 저장됩니다.

- Linux: `~/.config/crabpaste/state.json`
- Windows: `%APPDATA%\crabpaste\crabpaste\state.json`

저장 내용:
- 로컬 device id
- 로컬 이름 / 포트 / 이미지 사용 여부
- 신뢰된 peer 목록
- 방향별 토큰

## Linux 메모

- 클립보드 데이터는 이를 마지막으로 소유한 프로세스가 계속 살아 있어야 유지되는 환경이 많습니다.
- GUI가 아니라 백그라운드 상주가 필요하면 `crabpastectl run` 과 systemd 예시를 사용할 수 있습니다.
- Linux 트레이는 데스크톱 환경에 따라 동작 차이가 있을 수 있으므로, 초기 테스트는 X11 환경을 우선 권장합니다.

## 보안 모델

현재 구현된 수준:

- 같은 LAN 내 자동 검색
- 6자리 페어링 코드 승인
- 페어링 후 방향별 토큰 인증
- 페어링되지 않은 peer의 WebSocket 차단

아직 하지 않은 것:

- TLS
- 인증서 핀닝
- 키 교환 기반 종단간 암호화
- 파일 전송
- HTML / 파일 목록 같은 고급 클립보드 포맷
- 서비스 관리자 통합 UI
- Wayland/X11 별 세부 옵션 자동 조정

즉, **신뢰된 내부망 기준 MVP + 트레이 GUI** 에 가깝습니다.

## 패키징 / 배포

- Linux tar.gz / systemd 예시
- Windows portable ZIP
- Windows MSI (GUI 기본 실행, CLI 포함)

자세한 절차는 `DEPLOYMENT.md` 를 참고하세요.

## 라이선스 / 법적 문서

- `LICENSE`
- `LEGAL.md`
- `PRIVACY.md`
- `THIRD_PARTY_LICENSES.md`
- `deny.toml`
- `about.toml`
- `.github/workflows/compliance.yml`
