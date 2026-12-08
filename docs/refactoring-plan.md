# Crabpaste 코드 분석 및 리팩토링 계획

작성일: 2026-12-07
최종 업데이트: 2026-12-08 (Phase 7 구현 완료, Phase 0~6 항목별 재감사 완료, UI 수동 확인 전)

`Crabpaste` 워크스페이스 전체(Rust 3개 크레이트 + Tauri 프론트엔드, 약 **14,000줄**)를 전수 분석하여 정리한 **① 과한 코드/죽은 코드 ② 중복 코드 ③ 모듈화 미흡(God Object·거대 파일) ④ 구조적 버그·보안 결함** 분석 및 **단계별 리팩토링 실행 계획**입니다.

> [!NOTE]
> **진행 현황 (2026-12-07 2차 검증 기준)**: Phase 0~6의 주요 작업(단일 락 통합, `peer.rs` 종료 신호/에러 처리, `clipboard.rs` `last_seen` 단순화 + `UpdateConfig`, `shield.rs` `PostMessageW`+`PeekMessageW`, `RoutingState` 통합, Tauri 선택 폴링·토스트·더블클릭 방지 등)이 구현되었습니다. 2차 검증에서 확인된 **Windows 빌드 누락(`Win32_Graphics_Gdi`), `Arc::try_unwrap` 임시파일 누수, `store.js` 선택 폴링/digest 누락 및 잔여 마감 항목**을 **Phase 7**로 추가했습니다.

---

## 0. 코드베이스 규모 요약 (초기 분석 기준)

| 영역 | 주요 파일 | 줄 수 | 핵심 진단 |
|---|---|---:|---|
| `crabpaste-core/src/agent/` | `mod.rs`(1,285), `input_control.rs`(1,332), `control_handoff.rs`(663), `transfer.rs`(373), `file_drag.rs`(278), `debug.rs`(155), `tests.rs`(2,066) | **6,159** | 32개 필드·29개 개별 Lock을 가진 `InnerState` God Object, 매 입력마다 키 재유도·중복 락, 테스트 보일러플레이트 과다 |
| `crabpaste-core/src/` (기타) | `input/platform.rs`(1,365), `types.rs`(574), `file_transfer.rs`(547), `service.rs`(378), `peer.rs`(265), `shell_drop.rs`(240), `http_api.rs`(216), `clipboard.rs`(182) 등 | **4,327** | 비활성 Raw Input이 매 입력마다 Win32 syscall 2회+힙 할당 후 폐기, WS 세션 90% 복붙, `0.0.0.0` 무인증 API 노출 |
| `crabpaste-tauri/src/` (UI) | `common.css`(1,265), `shell.js`(645), 페이지 JS 5개(1,220), HTML 6개(421) | **3,551** | `get_info` 2~3중 폴링, 카드/버튼/페어링 로직 2~6중 복붙, 5개 MPA HTML 반복, 도달 불가 CSS·미사용 키 다수 |
| `crabpaste-cli` & `src-tauri` | `cli/main.rs`(274), `commands.rs`(137), `single_instance.rs`(103), `lib.rs`(95) | **689** | 비교적 깔끔하나 미사용 의존성·`wide_null` 중복·종료 시 `RunningAgent::shutdown` 미호출 존재 |

---

## 1. 과한 코드 · 죽은 코드 · 불필요한 런타임 비용 (초기 분석)

### 1.1 실제로 비용을 태우는 죽은/과도한 로직 (최우선 제거 대상)

1. **비활성 Raw Input이 매 입력마다 시스템 콜 + 힙 할당 후 폐기**
   - `USE_RAW_MOUSE_MOVE = false`, `USE_RAW_KEYBOARD_CAPTURE = false`로 컴파일 타임에 완전히 꺼져 있는데도, `create_raw_input_window`가 숨김 창을 만들고 전역 `RIDEV_INPUTSINK`로 마우스·키보드를 모두 등록하여 매 입력마다 `GetRawInputData` syscall 2회 + 힙 할당 후 폐기.
2. **입력 핫패스에서 매 패킷마다 BLAKE3 키 유도 + `persisted` 이중 락 + `active_connections` 3중 조회**
   - 마우스 이동(초당 ~250프레임) 및 키 입력마다 `local_id()`와 `persisted.read()`를 2번 잠그고, `trusted_peers`를 선형 탐색해 BLAKE3 해시 + `ChaCha20Poly1305` cipher를 매번 새로 생성.
   - 상태 전환 시 `set_keyboard_focus` → `set_control_state` → `set_remote_control_enabled(false)`를 연달아 호출해 `set_input_blocking`이 최대 **3회 연속** 실행됨.
3. **클립보드 이미지 600ms마다 PNG + Base64 재인코딩 & 이중 버퍼 복사**
   - 변경 여부 확인만을 위해 600ms마다 전체 RGBA를 PNG·Base64 인코딩한 뒤 해시하며, `image.bytes.into_owned().to_vec()`로 이중 복사.
4. **프론트엔드 `get_info` 2~3중 폴링 + 언어 변경 시 3중 리렌더 + 매번 전체 `innerHTML` 파괴**
   - 페이지마다 3초 주기 `get_info` 중복 폴링, 언어 변경 시 3중 리렌더, `t()` 호출마다 `localStorage.getItem` 동기 호출.
5. **파일 전송 청크마다 파일 open/close 반복 + 입력 핫패스 디버그 락 경합**
   - 64KB 청크마다 `OpenOptions::open` 호출(512MB 기준 ~8,192회), 마우스 이동마다 `input_debug` 뮤텍스 경합 및 `held_input_key` 힙 문자열 할당.

### 1.2 완전한 죽은 코드 · 미사용 잔재

- **제거된 `crabpaste-gui` 잔재**: `ClipboardNotification` / `clip_notify_tx` / `subscribe_clipboard_events`, `active_pair_code`.
- **미사용 메서드/분기**: `should_initiate_outbound_to`, `RunningAgent::local_base_url`, `send_key` 내 도달 불가 분기 + `MapVirtualKeyW`, `share_changed_before`, `util.rs` IP↔String 왕복 파싱, `is_ipv6_link_local` 수동 구현.
- **미사용 HTTP 라우트 7개 & 전용 DTO 4개**: `/api/peers/preferences`, `/api/control/*`, `/api/debug/input*`, `/api/layouts` 및 `SetControlTargetRequest`, `UpdateScreenLayoutsRequest`, `DebugInjectKeyRequest`, `PeerPreferenceUpdate`.
- **미사용 의존성 & feature**: [Cargo.toml](../Cargo.toml#L27) `crossbeam-channel`, `windows-sys` 미사용 feature(`Win32_Graphics_Gdi`, `Win32_UI_Shell` 등), [src-tauri/Cargo.toml](../crates/crabpaste-tauri/src-tauri/Cargo.toml) `serde_json`·`anyhow`.
- **프론트엔드 죽은 코드**: 도달 불가 `@media (max-width: 620px)`([tauri.conf.json](../crates/crabpaste-tauri/src-tauri/tauri.conf.json#L14) `"minWidth": 900`), `.card`, `--shadow`, `.tab-panel`, `#layout-canvas`, `applyLanguage` export, `layout.position.center`, camelCase 폴백 5개, `index.html` 단순 리다이렉트, 방치된 worktree `.claude/worktrees/musing-jepsen-834097`.

---

## 2. 중복 코드 (초기 분석)

### 2.1 Rust (`crabpaste-core`, `src-tauri`)

| 중복 항목 | 위치 | 문제점 / 통합 방향 |
|---|---|---|
| **WebSocket 세션 러너 90% 복붙** | [peer.rs](../crates/crabpaste-core/src/peer.rs) (`handle_inbound_socket` vs `run_client_socket`) | 둘 다 `Sink + Stream` 제네릭 단일 함수로 통합. 인바운드만 `Ping`에 JSON `Pong`을 보내는 불일치도 해소 |
| **`RunningAgent::shutdown` vs `Drop`** | [service.rs](../crates/crabpaste-core/src/service.rs) | 60줄 중복 + 드리프트(`shutdown()`이 `set_remote_control_enabled(false)`와 `discovery` 해제를 누락) |
| **로컬/피어 설정 업데이트 + 헬퍼** | [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs) | `ShareSettingsPatch` 공통 적용 + 제네릭 `update_field<T: PartialEq>` 하나로 축약. `ShareSettings`에 `#[derive(PartialEq, Eq)]` 추가 |
| **피어 정리 & `clear_input_target` 중복** | [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs), [control_handoff.rs](../crates/crabpaste-core/src/agent/control_handoff.rs) | `remove_peer`가 `unregister_connection`을 재사용. `clear_input_target` 인라인 중복 제거 |
| **`handle_input_interrupted` vs `retry_input_recovery`** | [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs) | 6줄 완전 동일 복붙 → 단일 헬퍼로 추출 |
| **Envelope 출처/대상 검증 6곳 반복** | [control_handoff.rs](../crates/crabpaste-core/src/agent/control_handoff.rs), [transfer.rs](../crates/crabpaste-core/src/agent/transfer.rs) | 공통 검증 헬퍼로 추출 |
| **패킷 시퀀싱+암호화 & 경계 계산** | [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs), [control_handoff.rs](../crates/crabpaste-core/src/agent/control_handoff.rs) | 시퀀스+암호화 헬퍼 통합, `ScreenBounds` 메서드로 `right`/`bottom`·경계 판정 통합 |
| **파일명 중복제거 & 크기 검증** | [file_transfer.rs](../crates/crabpaste-core/src/file_transfer.rs) | `unique_file_name`과 `unique_destination_path` 중복 루프 통합(기존 `a (2) (2).txt` 버그도 동시 수정) |
| **Win32 보일러플레이트 & 양방향 VK 테이블** | `input/platform.rs`, [shell_drop.rs](../crates/crabpaste-core/src/shell_drop.rs), [single_instance.rs](../crates/crabpaste-tauri/src-tauri/src/single_instance.rs) | `windows-sys` 내장 상수 재사용, RAII 가드, 매크로 기반 단일 VK↔Key 테이블(누락된 `VK_SHIFT` 불일치도 해소) |
| **`agent/tests.rs` 테스트 중복** | [agent/tests.rs](../crates/crabpaste-core/src/agent/tests.rs) | 완전히 똑같은 4줄 테스트 3개 중복, 채널 등록 41회·핸드셰이크 5회·내부 락 직접 조작 다수 → `TestHarness`로 축약 |

### 2.2 Tauri 프론트엔드 (JS / HTML / CSS)

- **JS 중복**: 페어링 코드 생성+카운트다운, 주소 복사(값 불일치), `setControlTarget`+클릭 위임(3x), `returnLocal`(2x), `[data-pair-address]`(2x), `discoveredAddress` 재구현, 입력 채널 칩 HTML(6x), 디바이스 카드 HTML(5x), 빈 상태 마크업(9x), 복구 상태 판정(2x).
- **i18n 중복**: 동일 의미 영어 문구 11종이 26개 키(EN+KO 52개 항목)로 중복.
- **HTML 중복**: 5개 `crabpaste_ui_*.html`가 동일한 `<head>`·셸 래퍼·`.page-header`(~95줄)와 인라인 `style="padding: 16px/18px;"`(8곳) 반복.
- **CSS 중복**: 말줄임 3줄 세트 9회 반복, 세그먼트 컨트롤 중복, 카드 표면 3곳 중복, 대문자 라벨 5곳 중복, 동일 값 변수 별칭, `.grid.four/.two` 미디어쿼리 중복.

---

## 3. 모듈화 미흡 · God Object · 강한 결합 (초기 분석)

1. **`AppRuntime` / `InnerState` 분산 God Object** — [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs)
   - 단일 구조체 `InnerState`에 **32개 필드(29개 독립 `Mutex`/`RwLock`)**가 8개 도메인에 걸쳐 평탄하게 나열, 6개 서브모듈이 `use super::*;`로 직접 접근, **100줄 이상 거대 함수 5개** 존재.
2. **`input/platform.rs` (1,365줄) 모놀리식 Win32 파일 & 전역 싱글톤 결합**
   - 8개 역할 혼재 및 `agent/`에서 `crate::input::*`·`crate::shell_drop::*` 자유 함수 직접 호출로 테스트 비격리.
3. **`types.rs` (574줄) 계층 혼합 & 불일치**
   - 5개 계층 혼재, `camelCase`/`snake_case` 혼용, `ShareSettings` bool+enum 중복 표현.
4. **프론트엔드 모놀리식 구조 (`shell.js` 645L + `common.css` 1,265L + MPA 5페이지)**
   - 단일 파일에 7개 책임 집중, MPA FOUC·상태 소실, 번역 문자열 비교로 제어 상태 판정, `streams`↔`layout` 파일명 불일치.

---

## 4. 리팩토링과 함께 바로잡아야 할 구조적 버그 · 보안 결함 (초기 분석)

1. **LAN 무인증 제어 및 토큰 평문 유출**: `0.0.0.0:45811` 서버에서 15개 중 13개 라우트가 무인증(`GET /api/peers` 토큰 평문 반환, `POST /api/debug/input/key` 원격 키 주입, `peer.rs` 로그 내 URL 토큰 노출).
2. **비-Windows 빌드 실패**: `#[cfg(not(windows))] InputCaptureHandle::is_finished()` 누락.
3. **Async 워커 블로킹 & 리소스 누수/레이스**: watchdog 동기 블로킹, `clipboard.rs` 종료 채널 부재 및 설정 미반영, `peer.rs` 연결 ID 부재로 인한 unregister 레이스, `input_debug_snapshot` 락-어크로스-어웨이트, `discovery.rs` `"proto": "1"` 하드코딩, `KeyboardOnly` 핸드오프 고아 상태.

---

## 5. 단계별 리팩토링 실행 계획 (Phase 0 ~ Phase 7)

### Phase 0: 즉시 정리 · 죽은 코드 제거 · 보안/빌드 긴급 수정 (저리스크 / 고효과)

**목표**: 불필요한 런타임 비용·죽은 코드·치명적 결함을 먼저 걷어내어 이후 리팩토링의 노이즈를 제거.

- [x] `input/platform.rs`: 비활성 Raw Input 코드 전체(`USE_RAW_*`, `create_raw_input_window`, `raw_input_wnd_proc`, `handle_raw_input`, `raw_*_available`) 및 `send_key` 도달 불가 분기(`MapVirtualKeyW`) 제거
- [x] [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs), [service.rs](../crates/crabpaste-core/src/service.rs), [Cargo.toml](../Cargo.toml), [src-tauri/Cargo.toml](../crates/crabpaste-tauri/src-tauri/Cargo.toml): 미사용 `ClipboardNotification`/`subscribe_clipboard_events`/`active_pair_code`/`should_initiate_outbound_to`/`local_base_url` 및 미사용 크레이트·`windows-sys` feature 제거 *(단, `expects_inbound_from`과 `.claude/worktrees` 정리는 Phase 6으로 이관)*
- [x] [input/mod.rs](../crates/crabpaste-core/src/input/mod.rs): non-Windows `InputCaptureHandle::is_finished()` 추가
- [ ] [discovery.rs](../crates/crabpaste-core/src/discovery.rs): `PROTOCOL_VERSION` 사용 및 `JoinHandle` 보관/종료 처리 *(부분 완료: `JoinHandle` abort는 적용되었으나 `DiscoveryHandle::drop`의 `self._daemon.shutdown()` 누락 → Phase 5에서 수정)*
- [ ] [http_api.rs](../crates/crabpaste-core/src/http_api.rs) & [peer.rs](../crates/crabpaste-core/src/peer.rs):
  - [x] 미사용 7개 라우트(`debug_inject_key` 등) 제거
  - [x] 로컬 관리 API loopback 미들웨어 분리 + `PeerSummary` DTO로 토큰 필드 제외 *(단, `require_loopback`의 IPv4-mapped IPv6 `to_canonical()` 처리 → Phase 5에서 수정)*
  - [x] `peer.rs` 에러 컨텍스트에서 쿼리 토큰 마스킹

### Phase 1: Core 인프라 중복 제거 & I/O/생명주기 정리

**목표**: `agent/` 바깥의 모든 중복과 블로킹 I/O·누수 스레드를 해소.

- [ ] [peer.rs](../crates/crabpaste-core/src/peer.rs): `run_peer_session<S, M>` 제네릭 통합 및 `Ping` 처리 정상화 완료 *(부분 완료: `process_envelope(...).await?` 조기 반환 시 `writer_task` 누수 및 `ConnectionId` 분리 락 레이스 → Phase 5에서 수정)*
- [x] [service.rs](../crates/crabpaste-core/src/service.rs) & [src-tauri/src/lib.rs](../crates/crabpaste-tauri/src-tauri/src/lib.rs): `RunningAgent` teardown 공통화, watchdog의 `start_capture`/데스크톱 체크/`drop` `spawn_blocking` 격리, Tauri `RunEvent::Exit` 시 `shutdown` 보장
- [ ] [clipboard.rs](../crates/crabpaste-core/src/clipboard.rs): 종료 시그널·원본 RGBA 선행 해싱·이중 `.to_vec()` 삭제·`tracing` 통일 완료 *(부분 완료: `ClipboardCommand::UpdateConfig`가 `update_local_preferences`에 미연결 & `suppress_once` 재복사 누락 버그 → Phase 5에서 수정)*
- [ ] [file_transfer.rs](../crates/crabpaste-core/src/file_transfer.rs): 크기/개수 검증 및 이름 중복제거 통합, 열린 `File` 핸들 유지 및 Windows rename 전 닫기, 테스트 임시 디렉터리 `Drop` 정리 완료 *(부분 완료: 비-UTF8 스킵 전 quota 차감 및 Windows NTFS 대소문자 충돌 → Phase 5에서 수정)*
- [x] `types.rs` → `types/` 서브모듈 분리 (`settings.rs`, `peer.rs`, `protocol.rs`, `api.rs`, `debug.rs`): 중복 구조체(`InputDebugMousePosition`→`MousePosition`, `SetControlTargetRequest`/`RemovePeerRequest`) 통합 및 [util.rs](../crates/crabpaste-core/src/util.rs) `now_epoch_ms` 이관 *(참고: `PartialEq, Eq` 및 `#[derive(Default)]` 정리는 Phase 6에서 마무리)*
- [x] [config.rs](../crates/crabpaste-core/src/config.rs): 임시 파일 작성 후 `rename` 원자적 저장, 읽기 시 `updated_at` 무의미 변이 제거

### Phase 2: `input/platform.rs` 분할 & 플랫폼 포트(Trait) 추상화

**목표**: 1,365줄 단일 Win32 파일을 책임별로 나누고, `agent/`가 OS API에 직접 묶이지 않게 분리.

- [ ] `crates/crabpaste-core/src/input/windows/` 디렉터리로 6분할 (`mod.rs`, `hooks.rs`, `shield.rs`, `inject.rs`, `keymap.rs`, `display.rs`) *(부분 완료: 파일 분할·매크로 `keymap.rs`·`VK_SHIFT` 복구는 완료했으나, `shield.rs` 크로스-스레드 동기 Win32 호출 및 `Drop` 데드락 위험 → Phase 5에서 수정)*
- [x] `InputBackend` & `ShellDropBackend` Trait 정의 및 프로덕션(`System*Backend`) / 테스트(`Mock*Backend`) 주입으로 테스트 격리 완료
- [ ] [shell_drop.rs](../crates/crabpaste-core/src/shell_drop.rs): 공통 Win32 헬퍼·PowerShell 스크립트 중복 정리 *(Phase 6으로 이관)*

### Phase 3: `agent/` God Object 해체 & 서브시스템 캡슐화

**목표**: 29개 분산 Lock과 100줄대 거대 함수를 응집도 높은 서브시스템 단위로 재구성.

- [ ] **`InnerState` 분산 Lock 실질 통합** *(미완료: 구조체 래퍼만 도입되고 내부 락이 29→31개로 오히려 증가, `RoutingState` 등 단일 락 통합은 Phase 6으로 이관)*
- [x] `HeldInputKey` enum, `PairingManager` 공용 `reqwest::Client`, `PeerRegistry.ciphers` 키 캐시, `debug.rs` 스냅샷 락-어크로스-어웨이트 해소 *(단, `ciphers` 캐시 TOCTOU 레이스는 Phase 5에서 수정)*
- [ ] **모듈 분리 & 거대 함수 해체**:
  - [x] `agent/{crypto,pairing,clipboard_sync}.rs` 신설 및 프로덕션 서브모듈 `use super::*;` 제거
  - [ ] `mod.rs` 슬림화(상수·하위 타입 이관), 100줄 이상 거대 함수 5개 분해, `clear_input_target` 및 패킷 시퀀싱+암호화 중복 제거 *(Phase 6으로 이관)*
  - [ ] `transfer.rs` / `mod.rs` 잔여 동기 디스크 I/O `spawn_blocking` 전환 *(Phase 5에서 마무리)*
- [ ] [agent/tests.rs](../crates/crabpaste-core/src/agent/tests.rs) 정리 (중복 테스트 3개 통합, `TestHarness` 도입, `.inner` 직접 락 57곳 제거, 신규 모듈 단위 테스트 추가) *(Phase 6으로 이관)*

### Phase 4: Tauri 프론트엔드 모듈화 · 중복 제거 · 단일 셸 통합

**목표**: `shell.js`·`common.css` 모놀리스 해체, 2~3중 폴링/리렌더 제거, HTML/JS/CSS 중복 일소.

- [x] **네이티브 ES Modules 전환** (`api.js`, `store.js`, `i18n.js`, `locales/{en,ko}.js`, `components/ui.js`, `pages/{dashboard,devices,pairing,settings,layout}.js`, `utils.js`, `main.js`) 및 `streams`→`layout` 네이밍 정상화 *(단, `store.js` digest 무력화·페이지별 선택 폴링·일부 중복 정리 → Phase 5·6에서 수정)*
- [x] **단일 `index.html` 셸(hash 라우터) 도입**, `isRemoteControl` 구조적 판정, `layoutPayload()` 실제 메타데이터 보존 *(단, 페어링 카운트다운 덮어쓰기/타이머 누수 및 `layout.js`/`settings.js` UX 버그 → Phase 5에서 수정)*
- [x] **CSS 4분할** (`tokens.css` + `base.css` + `components.css` + `pages.css`) 및 `@media (max-width: 620px)`·`.card`·`--shadow`·중복 별칭 변수 삭제

---

### Phase 5: P0·P1 런타임 버그 · 레이스 · 보안/UX 회귀 수정

**목표**: Phase 0~4 리팩토링 점검에서 확인된 크래시/레이스/누수/UX 회귀와 CI 포맷 실패를 해소.

#### 5.1 Rust P0 — 치명적 레이스 · 누수 · 데드락 · 동작 버그

- [x] **연결 등록/해제 `ConnectionId` TOCTOU & WS 조기 반환 누수 수정**
  - [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L372-L416): `active_connections`를 `RwLock<HashMap<String, (u64, mpsc::Sender<WsEnvelope>)>>` 단일 락으로 통합하고 `unregister_connection_session`에서 `conn_id` 비교·제거를 원자화.
  - [peer.rs](../crates/crabpaste-core/src/peer.rs#L98-L161): `process_envelope(...).await` 에러 저장 후 루프 탈출해 `writer_task.abort()` + `unregister_connection_session` 항상 실행, `writer_done_tx`/`oneshot`으로 `reader` 즉시 깨움.
- [ ] **암호화 키 캐시 TOCTOU & 언페어 후 수신 소켓 차단**
  - [x] [agent/crypto.rs](../crates/crabpaste-core/src/agent/crypto.rs#L10-L104), [agent/pairing.rs](../crates/crabpaste-core/src/agent/pairing.rs#L195-L257): `persisted -> ciphers` 고정 락 순서 적용, `decrypt_input_packet` 실패 시 캐시 무효화, `remove_peer` 시 `screen_layouts` 정리 및 `try_send_to_peer(Unpair)` 사용.
  - [ ] *(부분 완료 → Phase 7)* `handle_received_clipboard`/`handle_control_handoff`에는 `is_trusted_peer`가 추가되었으나 `handle_received_input`/`handle_control_return`/`handle_control_cancel`/`note_peer_hello`에 미적용.
- [ ] **Windows 입력 실드 크로스-스레드 Win32 호출 · `HWND` UAF · `Drop` 데드락 수정**
  - [x] [input/windows/shield.rs](../crates/crabpaste-core/src/input/windows/shield.rs#L76-L123), [input/windows/mod.rs](../crates/crabpaste-core/src/input/windows/mod.rs#L282-L324): `PostMessageW(WM_APP_UPDATE_SHIELD)` 전환, `PeekMessageW(..., PM_NOREMOVE)` 선행, 종료 시 `shield_guard` drop 전 상태 초기화, 중복 `SetLayeredWindowAttributes` 제거.
  - [ ] *(후속 수정 → Phase 7)* `Cargo.toml` `"Win32_Graphics_Gdi"` 누락으로 Windows 컴파일 실패 및 `WM_APP_UPDATE_SHIELD`의 `wparam != 0` 동시성 레이스.
- [x] **클립보드 `suppress_once` 재복사 누락 버그 & `UpdateConfig` 연결**
  - [clipboard.rs](../crates/crabpaste-core/src/clipboard.rs#L50-L73), [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L329-L337): `suppress_once` 제거(`last_seen` 단일화), `apply_clipboard` 후 `read_raw_key` 재확인, Text 이중 해시 제거, `update_local_preferences`에서 `ClipboardCommand::UpdateConfig` 전송 연결.
- [x] **제어 핸드오프 낙관적 차단 중간 해제 · 마우스 델타 flush 유실 수정**
  - [control_handoff.rs](../crates/crabpaste-core/src/agent/control_handoff.rs#L89-L180), [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs#L986-L1315): `set_routing_targets` 원자 전이, ack 후 `share_settings()` 재검증, 죽은 `else` 제거, 제3 피어 `ControlCancel` 전송, `flush_scheduled = false` 선행 및 `TrySendError::Full` 재스케줄링.

#### 5.2 Frontend P0 — 폴링/리렌더/페어링/레이아웃 UX 회귀 수정

- [ ] **`store.js` digest 수정 & 동시 폴링 경합 방지** *(부분 완료 → Phase 7: `requestSeq` 가드는 추가되었으나 `catch` 시 `lastDigest` 미초기화로 에러 UI 영구 고착 가능, `stableDigest`에 `debug.counters`/`recent`/modifier가 남아 있음)*
- [x] **페어링 카운트다운 덮어쓰기 · 타이머 누수 · 복사 타이머 정리** ([main.js](../crates/crabpaste-tauri/src/assets/js/main.js#L164-L186), [ui.js](../crates/crabpaste-tauri/src/assets/js/components/ui.js#L55-L117))
- [ ] **`layout.js` 드래그 보호 · 저장 피드백 · 조기 클릭 가드** *(부분 완료 → Phase 7: `isDragging`·`contains`·토스트·조기 클릭 가드는 완료, 초기 드롭존 `data-i18n` 누락)*

#### 5.3 Rust & Frontend P1 — 보안 · 엣지케이스 · 포맷 · UX 보강

- [x] **CI 포맷 정렬**: `cargo fmt --all -- --check` 통과
- [ ] **네트워크/파일전송 엣지케이스**:
  - [x] [http_api.rs](../crates/crabpaste-core/src/http_api.rs#L51) `to_canonical().is_loopback()`, [discovery.rs](../crates/crabpaste-core/src/discovery.rs#L19-L41) `_daemon.shutdown()` 및 안전 슬라이싱, [file_transfer.rs](../crates/crabpaste-core/src/file_transfer.rs#L68-L71) quota 순서·Windows 대소문자 중복제거, [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L722-L725) 타임스탬프 `.max(...)`.
  - [ ] *(부분 완료 → Phase 7)* `agent/transfer.rs`·`agent/mod.rs`의 `spawn_blocking` 이관 중 `handle_file_transfer_chunk` 외부 `transfer_arc` 섀도잉으로 `Arc::try_unwrap`이 항상 실패해 `.part` 임시파일 누수, `JoinError` 시 `panic!`, `handle_file_transfer_complete` 피어 검증 누락.
- [ ] **Frontend P1 UX/정확성 보강**:
  - [x] [utils.js](../crates/crabpaste-tauri/src/assets/js/utils.js#L104-L119) `localShareAddress(info)`, `common.saved` vs `settings.saved` 분리, `dashboard.js` 위치 번역/실제 에러 출력, `settings.js` 이중 `render`·`dirty = false`·`flush-top`·조기 Save 가드, 셸 `#health-banner`·`#receive-status` 클리어·더블클릭 방지.
  - [ ] *(후속 수정 → Phase 7)* `settings.js` `showMouseSpeed`가 `if (!dirty)` 안에 있어 실패 시 슬라이더 미원복, `main.js` `#sidebar-agent-pill` 장애 시 긴 텍스트 오버플로우.

---

### Phase 6: Phase 3·4 잔여 구조 완성 & Dead Code / Clippy 정리

**목표**: Phase 3에서 미뤄진 실질적 락 통합·거대 함수 분해·테스트 하네스화와 Phase 4 선택 폴링·잔여 Dead Code 마무리.

#### 6.1 `agent/` 락 통합 및 거대 함수 분해

- [ ] **`RoutingState` & `InputPipelineState` 실질 락 통합 및 캡슐화**:
  - [x] `RoutingInner` 및 `MouseThrottleState` 통합, `incoming_control_boundaries` 캡슐화.
  - [ ] *(부분 완료 → Phase 7)* `set_routing_targets`가 4곳(`agent/mod.rs:341-342`, `input_control.rs:79-80, 111-116`, `control_handoff.rs:175-180`)에 미적용.
- [ ] **거대 함수 5개 분해 & 잔여 중복 제거**:
  - [x] `set_control_target_from_boundary`, `update_local_preferences`, `send_input_event_to_peer`, `handle_received_input` 분해 및 `clear_input_target`/`broadcast` 중복·상수·타입 이관 완료.
  - [ ] *(부분 완료 → Phase 7)* `handle_local_mouse_captured`(105L) 추가 정리 및 `release_held_inputs_matching`에서 `encrypt_and_queue_input` 재사용 미적용.

#### 6.2 `agent/tests.rs` 하네스화 & 테스트 커버리지 보강

- [ ] [agent/tests.rs](../crates/crabpaste-core/src/agent/tests.rs):
  - [x] `use super::*;` 제거, `.inner` 직접 락 57곳 제거, `TestHarness::new` 도입, `TempDir`·신규 모듈 테스트 스캐폴드 추가.
  - [ ] *(부분 완료 → Phase 7)* 동일 테스트 3개(`L349`, `L576`, `L682`) 통합, `test_runtime` `TempDir` 조기 드롭 누수 수정, `clipboard_sync` 이미지/`crypto` 회전/`pairing` 정리 단언 보강.

#### 6.3 Frontend 선택 폴링 & 잔여 정리

- [ ] [store.js](../crates/crabpaste-tauri/src/assets/js/store.js) & [main.js](../crates/crabpaste-tauri/src/assets/js/main.js):
  - [x] `activeRoute` 기반 선택 폴링 프레임, `activeRouteId`·중복 `applyTheme` 제거, `document.title` 다국어화, `localStorage` `try/catch`, `.eyebrow-label` 제거, `utils.js` export 축소.
  - [ ] *(부분 완료 → Phase 7)* `store.js` 선택 폴링에서 `layout`/`settings` 누락 및 라우트 전환 즉시 fetch 누락, `main.js` `#sidebar-device-name` ID 단순화, `en.js`/`ko.js` 잔여 중복 키 6그룹 정리.

#### 6.4 Dead Code · Clippy · 환경 정리

- [x] `clippy::derivable_impls` 수정([types/peer.rs](../crates/crabpaste-core/src/types/peer.rs), [types/settings.rs](../crates/crabpaste-core/src/types/settings.rs)), `expects_inbound_from`·`normalize_reachable_address`·`any_input_enabled`·`InputDebugMousePosition` 중복 매핑 제거, `hooks.rs`/`inject.rs` 상수 통합 및 `SC` 폴백 `KEYEVENTF_EXTENDEDKEY` 보강, `shell_drop.rs`·`wide_null` 중복 제거.
- [ ] *(부분 완료 → Phase 7)* [cli/main.rs](../crates/crabpaste-cli/src/main.rs#L88) 로그 필터 `"crabpastectl=info"` 수정(`crabpaste_cli`는 lib 이름이 아님), `git worktree prune` 실행.

---

### Phase 7: Phase 5·6 검증 후속 수정 (빌드 복구 · 누수/폴링 버그 · 잔여 마감)

**목표**: Phase 5·6 검증에서 확인된 Windows 컴파일 에러, `.part` 임시파일 누수, 선택 폴링 기능 결함 및 잔여 P1/P2 항목을 완전히 마무리.

#### 7.1 P0 — Windows 빌드 복구 & 확정 버그 수정

- [x] **Windows 빌드 Feature 복구**
  - [Cargo.toml](../Cargo.toml#L43): `windows-sys` features에 `"Win32_Graphics_Gdi"` 복구 (`windows-sys 0.60.2`에서 [shield.rs](../crates/crabpaste-core/src/input/windows/shield.rs#L10-L45)의 `WNDCLASSW`·`RegisterClassW`가 `Win32_Graphics_Gdi`에 게이트되어 있어 현재 `E0432` 컴파일 실패).
- [x] **파일 전송 `.part` 임시파일 `Arc::try_unwrap` 누수 수정**
  - [agent/transfer.rs](../crates/crabpaste-core/src/agent/transfer.rs#L292-L339): `handle_file_transfer_chunk`에서 외부 `transfer_arc`가 살아 있는 채 `if let Some(transfer_arc) = removed`로 섀도잉해 `Arc::strong_count`가 항상 2가 되어 `Arc::try_unwrap`이 100% 실패함. `transfer_arc`를 첫 `spawn_blocking`으로 `move`하고, 에러·중복 시작(`L256-L260`)·연결 해제([agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L445-L449)) 모두 공통 정리 헬퍼(`try_unwrap` 실패 시 `arc.lock()` + `std::mem::replace`로 `IncomingTransfer` 추출 후 `cleanup_transfer`)를 사용하도록 통일.
- [x] **`store.js` 선택 폴링 페이지 누락 & 라우트 전환 즉시 갱신 수정**
  - [store.js](../crates/crabpaste-tauri/src/assets/js/store.js#L81-L91), [main.js](../crates/crabpaste-tauri/src/assets/js/main.js#L155-L167): `needDiscovered`에 `"layout"` 추가, `needDebug`에 `"layout"`·`"settings"` 추가(`#layout` 기기 미표시 및 `#settings` "보안 데스크톱" 오경고 해결). `navigateFromHash()`에서 `setActiveRoute(id)` 후 `refreshNow()`를 즉시 호출해 탭 전환 시 최대 3초간 이전/빈 데이터 플래시 방지.
- [x] **`store.js` 에러 영구 고착 & `stableDigest` 무력화 수정**
  - [store.js](../crates/crabpaste-tauri/src/assets/js/store.js#L40-L61), [store.js](../crates/crabpaste-tauri/src/assets/js/store.js#L105-L110): `catch` 블록에서 `lastDigest = ""`을 초기화해 에러 복구 후에도 직전 스냅샷과 같아 `notify()`가 스킵되는 버그 해결. `stableDigest()`에서는 `debug` 전체가 아니라 UI가 실제로 소비하는 필드(`active_connection_ids`, `input_recovery_active`, `platform.{input_desktop_is_default, capture_thread_running, block_mouse, block_keyboard}`)만 프로젝션해 `counters`/`recent`/modifier 변화로 인한 3초 리렌더 방지.

#### 7.2 P1 — 레이스 · 보안 · 패닉 · UX 수정

- [x] **`shield.rs` 동시 `set_input_blocking` 역전 레이스 수정**
  - [input/windows/shield.rs](../crates/crabpaste-core/src/input/windows/shield.rs#L120-L123): `WM_APP_UPDATE_SHIELD` 처리 시 `wparam != 0`을 신뢰하지 말고 최신 `state.should_block_mouse()`를 직접 읽어 적용(`block_mouse`·`input_shield_hwnd`에 `Release`/`Acquire` 메모리 오더링 적용).
- [x] **`transfer.rs` `panic!` 제거 · 버퍼 재사용 · 완료 요청 피어 검증**
  - [agent/transfer.rs](../crates/crabpaste-core/src/agent/transfer.rs#L115), `L121-L123`, `L377-L419`: `spawn_blocking` `JoinError` 시 `panic!` 대신 `Err(anyhow!(...))` 반환, 송신 루프에서 64KB `Vec`을 매 청크 할당하지 않고 재사용, `handle_file_transfer_complete`에서 `transfer.source_peer_id == source_peer_id` 검증 추가.
- [x] **언페어 피어(`is_trusted_peer`) 수신 검증 완결**
  - [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs#L392-L453) (`handle_received_input`), [control_handoff.rs](../crates/crabpaste-core/src/agent/control_handoff.rs#L284-L378) (`handle_control_return`·`handle_control_cancel`), [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L670-L743) (`note_peer_hello`에서 비신뢰 피어가 로컬 `share_settings`/`screen_layouts`를 덮어쓰지 못하게 차단).
- [x] **CLI 로그 필터 크레이트명 수정**
  - [cli/main.rs](../crates/crabpaste-cli/src/main.rs#L88): `[[bin]] name = "crabpastectl"`에 맞춰 `"crabpastectl=info,crabpaste_core=info"`로 수정.
- [x] **Frontend P1 (`forceNotify` · 마우스 속도 원복 · 사이드바 pill 오버플로우)**
  - [store.js](../crates/crabpaste-tauri/src/assets/js/store.js#L63-L104): `pendingForceNotify` 불리언을 누적해 `requestSeq` 경합 중에도 `forceNotify: true`가 유실되지 않도록 보완.
  - [settings.js](../crates/crabpaste-tauri/src/assets/js/pages/settings.js#L158-L162): `showMouseSpeed`를 `if (!dirty)` 밖으로 이동해 기기명 편집 중 마우스 속도 저장 실패 시에도 슬라이더 원복.
  - [main.js](../crates/crabpaste-tauri/src/assets/js/main.js#L91-L106): `!health.agentOk` 시 `#sidebar-agent-pill`이 196px 사이드바를 넘치지 않도록 짧은 장애 라벨(예: `common.stopped` 또는 `truncate`) 적용.

#### 7.3 P2 — 잔여 구조 마감 및 테스트·환경 정리

- [x] **`agent/` 잔여 중복 및 락 개선**
  - [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L341-L342), [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs#L79-L80), `L111-L116`, [control_handoff.rs](../crates/crabpaste-core/src/agent/control_handoff.rs#L175-L180): 남은 4곳을 `set_routing_targets`로 통일해 `set_input_blocking` 중복 호출 제거.
  - [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs#L1363-L1385): `release_held_inputs_matching`이 `encrypt_and_queue_input`을 재사용하도록 통합.
  - [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs): `handle_local_mouse_captured`(105L)를 드래그 제스처 처리와 `route_local_mouse`(라우팅, 전송한 피어 반환)로 분리해 4번 반복되던 `is_left_up` 정리 분기를 하나로 합침. *(Phase 6 이관 항목이 Phase 7 목록에서 누락되어 있던 것을 Phase 0~6 재감사에서 발견)*
  - [agent/mod.rs](../crates/crabpaste-core/src/agent/mod.rs#L427-L435): `incoming_file_transfers` 맵 값에 `source_peer_id`를 함께 저장해 `cleanup_disconnected_peer`가 async 락 안에서 동기 `std::sync::Mutex::lock()`을 잡지 않도록 개선.
  - [input_control.rs](../crates/crabpaste-core/src/agent/input_control.rs#L1050-L1066), `L986-L1002`: `clear_input_target`을 단일 락 조건부 초기화로 변경하고, `TrySendError::Full` 시 4ms(250Hz) 무한 스핀을 완화할 백오프/폐기 조건 검토.
    - 검토 결과: 재스케줄은 대상 피어가 바뀌거나 연결이 끊기면(`flush_pending_mouse_delta_to_peer`의 대상 확인) 멈추므로 연결 타임아웃으로 상한이 있음. 백오프는 추가하지 않음.
- [x] **[agent/tests.rs](../crates/crabpaste-core/src/agent/tests.rs) 테스트 보강**
  - 동일 테스트 3개(`L349`, `L576`, `L682`) 통합, `test_runtime`(`L189-L191`) `TempDir` 조기 드롭 `%TEMP%` 누수 수정.
  - `clipboard_sync` 이미지 차단/에코 케이스, `crypto` 키 회전 무효화(`upsert_peer`/`remove_peer`), `pairing` `screen_layouts` 정리 단언 추가.
- [x] **Frontend & Git 환경 마무리**
  - [layout.js](../crates/crabpaste-tauri/src/assets/js/pages/layout.js#L36-L40): 초기 드롭존 `data-i18n` 추가, `onDragEnd`에서 잔여 `.drag-over` 클래스 정리, `dirty === true` 시 오프라인 피어가 카운트 부풀리지 않도록 보정.
  - [main.js](../crates/crabpaste-tauri/src/assets/js/main.js#L86): `#sidebar-device-name` ID로 단순화, `en.js`/`ko.js` 잔여 중복 키 6그룹(13개) 정리.
  - `git worktree prune` 실행 및 빈 `.claude/worktrees` 디렉터리 정리.

- **Phase 7 검증** (2026-12-07 완료, 수동 UI 확인 제외):
  - Windows MSVC 환경에서 `cargo check --workspace --all-targets` & `cargo test --workspace` 전체 통과
  - `cargo fmt --all -- --check` & `cargo clippy --workspace --all-targets -- -D warnings` 통과
  - `node --check` & i18n 키 일치 확인
  - [ ] Tauri UI에서 `#layout`·`#settings` 초기 진입, 탭 전환 즉시 갱신, 일시 에러 복구, 마우스 속도 롤백 수동 확인 (미실시)

---

## 6. 다음 단계 진행 전 확인 사항

1. **진행 순서**: **Phase 7.1(Windows `"Win32_Graphics_Gdi"` 빌드 복구 + `Arc::try_unwrap` 누수 + `store.js` 선택 폴링/에러 복구)** 을 최우선으로 처리한 뒤 7.2·7.3을 순서대로 마무리하는 것을 권장합니다.
2. **MSVC 빌드 환경**: 현재 샌드박스/터미널 PATH에 `cl.exe` / `link.exe`가 없어 Rust 링크 단계를 실행하지 못했으므로, Phase 7 적용 후 Visual Studio Developer PowerShell(`vcvars64.bat`) 환경에서 `cargo test --workspace`와 `cargo clippy`를 반드시 실행해 최종 검증해야 합니다.
