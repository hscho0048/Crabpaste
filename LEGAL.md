# Legal

이 문서는 Crabpaste의 라이선스와 배포 시 주의할 점을 정리합니다. 법률 자문은 아닙니다.

## 현재 라이선스

현재 workspace의 기본 라이선스는 MIT입니다.

- `Cargo.toml`의 `[workspace.package] license = "MIT"`
- 루트 `LICENSE` 파일

## 배포 시 포함 권장 파일

- `LICENSE`
- `README.md`
- `PRIVACY.md`
- `THIRD_PARTY_NOTICES.md`
- `THIRD_PARTY_LICENSES.md`

## 서드파티 의존성

Crabpaste는 여러 Rust crate를 사용합니다. 의존성의 라이선스는 각 crate의 라이선스를 따릅니다. 배포 전에는 `cargo-about` 또는 동등한 도구로 서드파티 고지를 생성하는 것을 권장합니다.

## 릴리스 문구 예시

배포 페이지나 릴리스 노트에는 최소한 아래 내용을 명시하는 것이 안전합니다.

- 소프트웨어는 현 상태 그대로 제공됨
- 로컬 네트워크 기반 동기화라는 점
- 기본값 기준으로 중앙 서버/클라우드 릴레이가 없다는 점
- 개인정보가 포함된 클립보드가 오갈 수 있으므로 신뢰할 수 있는 장치에서만 페어링해야 한다는 점

## 향후 라이선스 변경 시

Apache-2.0을 추가하거나 듀얼 라이선스로 바꾸려면 아래를 함께 갱신해야 합니다.

- `Cargo.toml`
- `LICENSE`
- 필요한 경우 `NOTICE`
- 서드파티 고지 문서
