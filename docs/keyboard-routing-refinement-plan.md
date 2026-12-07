# 키보드 라우팅 정교화 계획

작성일: 2026-12-07
상태: 1~5단계 구현됨 (2026-12-07). 단위 테스트 통과, 실기기 확인 전.

근거는 코드 리딩이다. 실기기 재현과 테스트 실행은 하지 않았다. 아래 원인 1~2는 코드 경로상 확정이고, 3~5는 타이밍·환경 조건이 맞아야 드러난다.

## 전제 (유지되는 모델)

- 활성 마우스가 있는 PC가 모든 공유 키보드의 단일 목적지다.
- `keyboard_focus = Some(X)`는 "내 키보드를 X로 전달", `None`은 "목적지는 나"를 뜻한다.
- 마우스 주입은 여전히 `incoming_control_boundaries`에 있는 피어에게만 허용한다.

## 원인

### 1. 차단 결정과 전달 결정의 시점이 다르다 (확정)

- 훅은 키가 눌린 순간의 플래그로 로컬 차단 여부를 정한다 (`input/platform.rs:930`).
- 전달 여부는 나중에 브리지 태스크가 그 시점의 `keyboard_focus`로 정한다 (`agent/input_control.rs:374`).
- 그 사이에 목적지가 바뀌면 결과가 어긋난다.

| 훅의 결정 | 브리지 처리 시점의 목적지 | 결과 |
|---|---|---|
| 통과 (로컬 입력됨) | `Some(peer)` | 양쪽에 중복 입력 |
| 차단 (로컬 입력 안 됨) | `None` | 어느 쪽에도 입력 안 됨 |

- 핸드오프 ack를 브리지 안에서 최대 1.2초 기다리므로 (`agent/control_handoff.rs:75`) 간격이 크게 벌어질 수 있다.
- 피어의 claim은 수신 태스크에서 임의 시점에 `keyboard_focus`를 바꾼다.
- 키를 누른 채 목적지가 바뀌면 KeyDown은 로컬, KeyUp은 상대로 가서 Shift/Ctrl이 눌린 채 남는다.
- 미커밋 상태인 "ack 대기 중 선차단"은 핸드오프 경로만 다루고, 실패하면 그 사이의 키를 버린다.

### 2. 받는 쪽이 KeyUp까지 라우팅 게이트로 버린다 (확정)

- `input_receive_block_reason`은 KeyDown과 KeyUp을 구분하지 않는다 (`agent/input_control.rs:766`).
- 재현 경로:
  1. A의 커서가 B 화면에 있고, A에서 수식키를 누른 상태다. B에는 KeyDown이 주입돼 있다.
  2. 커서가 경계로 돌아간다. B는 `finish_boundary_return`에서 먼저 `keyboard_focus = Some(A)`로 바꾼다 (`agent/control_handoff.rs:535`).
  3. A는 `ControlReturn`을 받고 해제용 KeyUp을 B로 보낸다.
  4. B는 `keyboard_destination_elsewhere`로 그 KeyUp을 버린다. B에 키가 눌린 채 남는다.
- `local_is_controlling_remote` 게이트도 같은 방식으로 KeyUp을 버린다.
- 마우스 버튼 Up도 `no_active_control_handoff`로 버려져, 드래그한 채 경계를 넘으면 버튼이 눌린 채 남는다.
- 피어 연결이 끊길 때 받는 쪽에서 주입된 키를 해제하는 코드가 없다.

### 3. 시퀀스 번호 발급과 큐 삽입이 원자적이지 않다 (경합)

- `next_input_sequence` 호출 뒤 암호화를 거쳐 `try_send`한다 (`agent/input_control.rs:604`, `:635`).
- 동시에 보내는 주체가 셋이다: 입력 브리지, 4ms 마우스 플러시 태스크, 수신 태스크의 키 해제.
- 큐에 들어간 순서와 번호 순서가 뒤집히면, 받는 쪽은 번호가 낮은 패킷을 버린다 (`agent/input_control.rs:720`).
- 버려진 것이 키 이벤트면 글자가 빠지거나 키가 눌린 채 남는다. 마우스를 움직이며 키를 누를 때만 해당한다.

### 4. 1px 움직임도 목적지를 가져간다 (설계 약점)

- `ControlState::Local`에서 0이 아닌 모든 마우스 이벤트가 claim을 일으킨다 (`agent/input_control.rs:389`).
- 타이핑 중 손바닥이 트랙패드에 닿거나 마우스가 미세하게 떨리면 단어 중간에 목적지가 넘어간다.

### 5. claim 중재가 시간창에 의존한다 (설계 약점)

- 수락 조건이 "내 마우스가 최근 250ms 안에 안 움직였음"이다 (`LOCAL_MOUSE_ACTIVE_WINDOW_MS`).
- 지연이 250ms를 넘으면 양쪽이 서로의 claim을 수락해, 둘 다 `keyboard_focus = Some(상대)`가 된다.
- 이 상태에서는 양쪽 게이트가 모두 키를 버린다. 다음 마우스 이동 전까지 키보드가 어디에도 입력되지 않는다.
- LAN에서는 드물고, Wi-Fi 지연이나 TCP 재전송 때 가능하다.

## 수정 계획

### 1단계. 키 단위 래치로 정확히 한 번만 전달

- 훅이 KeyDown 시점의 차단 결정을 가상 키별로 기억한다. 반복 입력과 KeyUp에는 같은 결정을 적용한다.
- `CapturedInput`에 `swallowed: bool`을 추가해 훅의 결정을 브리지로 전달한다.
- 브리지 규칙:
  - `swallowed == false`: 전달하지 않는다. 이미 로컬에 입력됐다.
  - `swallowed == true`, 목적지 있음: 목적지로 전달한다.
  - `swallowed == true`, 목적지 없음, KeyDown: 로컬에 다시 주입한다.
  - `swallowed == true`, 목적지 없음, KeyUp: 버린다. 해제는 `release_held_keyboard_inputs`가 이미 보냈다.
- 수정 파일: `input/platform.rs`, `input/mod.rs`, `agent/input_control.rs`.

### 2단계. 받는 쪽 KeyUp/ButtonUp 보호

- KeyUp과 MouseButtonUp은 라우팅 게이트를 통과시킨다. 신뢰 검사, 공유 설정 검사, `pause_all`은 유지한다.
- 피어별로 주입한 눌림 상태를 기록한다.
- 연결 해제(`unregister_connection`)와 `ControlCancel` 수신 때 해당 피어의 눌림을 로컬에서 해제한다.
- 수정 파일: `agent/input_control.rs`, `agent/mod.rs`, `agent/control_handoff.rs`.

### 3단계. 시퀀스 원자화

- `input_sequence` 락을 번호 발급부터 `try_send`까지 유지한다.
- `send_input_event_to_peer`와 `release_held_inputs_matching` 두 곳에 적용한다.
- 수정 파일: `agent/input_control.rs`.

### 4단계. claim 정교화

- 의도 임계값: 약 400ms 안에 누적 24px 이상 움직였거나 클릭/휠일 때만 claim한다.
- 타이핑 가드: 로컬 물리 키 입력 후 약 500ms 동안은 움직임만으로 claim하지 않는다. 클릭은 예외다.
- 중재를 Lamport 방식으로 바꾼다.
  - 각 PC는 지금까지 본 최대 epoch를 기억한다.
  - 목적지를 바꾸는 쪽은 `epoch = 최대값 + 1`로 보낸다.
  - 받는 쪽은 `(epoch, device_id)`가 현재 값보다 클 때만 수락한다.
  - 지연과 무관하게 양쪽이 같은 목적지로 수렴한다.
- 삭제 대상: `last_local_mouse_activity_ms`, `last_claim_activity_ms`, `LOCAL_MOUSE_ACTIVE_WINDOW_MS`.
- `activity_epoch_ms` 필드와 `PROTOCOL_VERSION = 6`은 아직 커밋 전이다. 필드 의미만 epoch로 바꾸고 버전은 6으로 둔다.
- 임계값(24px, 400ms, 500ms)은 실기기에서 조정해야 하므로 상수로 둔다.
- 수정 파일: `agent/input_control.rs`, `agent/control_handoff.rs`, `agent/mod.rs`, `types.rs`.

### 5단계 (선택). 키 충실도

- 좌우 Shift/Ctrl/Alt를 구분해 전달한다. 지금은 모두 왼쪽 키로 주입된다.
- 주입할 때 `wVk`와 함께 원본 스캔코드를 `wScan`에 넣는다. 지금은 0이다.
- 오른쪽 Alt를 한/영으로 쓰는 키보드에서 의미가 있다.
- 수정 파일: `input/platform.rs`.

## 검증

- 단계마다 `agent/tests.rs`에 실패하는 테스트를 먼저 추가한다.

| 단계 | 테스트가 확인하는 것 |
|---|---|
| 1 | 통과된 키는 목적지가 바뀌어도 전달되지 않는다 |
| 1 | 삼킨 KeyDown은 목적지가 없으면 로컬에 다시 주입된다 |
| 2 | `keyboard_focus = Some`인 상태에서도 KeyUp은 주입된다 |
| 2 | 피어 연결이 끊기면 그 피어가 누른 키가 해제된다 |
| 3 | 동시 전송에서 큐 순서와 시퀀스 순서가 일치한다 |
| 4 | 임계값 미만의 움직임은 claim을 보내지 않는다 |
| 4 | 양쪽이 동시에 claim해도 한쪽만 목적지가 된다 |

- 게이트: `cargo fmt --all`, `cargo test -p crabpaste-core`, `cargo check --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`.
- 훅 래치(1단계)는 Win32 훅 안에서 동작하므로 단위 테스트로 다 덮이지 않는다. 실기기 확인이 필요하다.

## 실기기 확인 시나리오

1. Shift를 누른 채 커서를 상대 화면으로 넘겼다가 돌아온다. 양쪽 모두 Shift가 남지 않아야 한다.
2. 커서를 경계로 넘기는 순간에 빠르게 타이핑한다. 글자가 중복되거나 빠지지 않아야 한다.
3. 노트북 키보드로 데스크톱에 타이핑하면서 트랙패드를 손바닥으로 스친다. 목적지가 바뀌지 않아야 한다.
4. 좌클릭 드래그 상태로 경계를 넘어 돌아온다. 상대 PC에 버튼이 눌린 채 남지 않아야 한다.

## 미정 사항

- 실제 증상이 중복 입력, 누락, 수식키 고정, 엉뚱한 PC로 입력 중 어느 것인지 확인되지 않았다. 확인되면 단계 순서를 바꾼다.
- 목적지가 바뀔 때 눌려 있던 수식키를 새 목적지에 다시 눌러 줄지는 정하지 않았다. 1단계만으로는 누른 채 넘어간 Shift가 새 목적지에 적용되지 않는다.
