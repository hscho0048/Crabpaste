# Third-Party Licenses

이 문서는 서드파티 라이선스 고지를 위한 안내문입니다. 실제 배포에는 `cargo-about`로 생성한 라이선스 목록을 포함하는 것을 권장합니다.

## 생성 방법

```bash
cargo install --locked cargo-about
cargo about generate about.hbs --config about.toml > THIRD_PARTY_LICENSES.generated.md
```

## 현재 참고 대상

워크스페이스에서 확인되는 주요 직접 의존성 예시는 다음과 같습니다.

- `anyhow`
- `arboard`
- `axum`
- `eframe`
- `reqwest`
- `tray`
- `tray-menu`

정확한 라이선스는 생성된 결과를 기준으로 확인해야 합니다.

## 배포 권장 파일

- `LICENSE`
- `README.md`
- `LEGAL.md`
- `PRIVACY.md`
- `THIRD_PARTY_NOTICES.md`
- `THIRD_PARTY_LICENSES.generated.md` 또는 `THIRD_PARTY_LICENSES.md`
