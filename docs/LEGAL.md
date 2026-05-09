# Legal

이 문서는 Crabpaste 배포 시 확인해야 할 라이선스와 고지 항목을 정리합니다. 법률 자문이 아니라 프로젝트 관리용 문서입니다.

## 프로젝트 라이선스

Crabpaste는 MIT License를 따릅니다.

- 루트 `Cargo.toml`의 `[workspace.package] license = "MIT"`
- 루트 `LICENSE`

## 배포 시 포함 권장 파일

- `README.md`
- `LICENSE`
- `docs/LEGAL.md`
- `docs/PRIVACY.md`
- `docs/THIRD_PARTY_LICENSES.md`
- `docs/THIRD_PARTY_NOTICES.md`

## 서드파티 의존성

Rust crate 및 Tauri 관련 의존성은 각 패키지의 라이선스를 따릅니다. 릴리스 전에는 `cargo-about` 같은 도구로 최신 서드파티 라이선스 문서를 갱신하는 것을 권장합니다.
