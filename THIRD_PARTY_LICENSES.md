# THIRD_PARTY_LICENSES.md

이 파일은 **최종 릴리스 때 자동 생성해서 교체하는 용도**의 자리표시자입니다.

현재 저장소에는 생성 규칙과 설정만 넣어두고, 실제 릴리스 직전에 아래 명령으로 생성하는 것을 권장합니다.

## 1. cargo-about 사용

설치:

```bash
cargo install --locked cargo-about
```

생성:

```bash
cargo about generate about.hbs --config about.toml > THIRD_PARTY_LICENSES.generated.md
```

이후 배포 패키지에는 아래 우선순위로 포함하면 됩니다.

1. `THIRD_PARTY_LICENSES.generated.md`
2. 없으면 현재의 `THIRD_PARTY_LICENSES.md`

## 2. 현재 직접 의존성 기준 참고

대표적인 직접 의존성 계열:

- `anyhow`: MIT OR Apache-2.0
- `arboard`: MIT OR Apache-2.0
- `axum`: MIT
- `eframe`: MIT OR Apache-2.0
- `reqwest`: MIT OR Apache-2.0
- `tray`: MIT
- `tray-menu`: MIT

위 목록은 참고용입니다. 최종 배포 판단은 반드시 생성된 전체 notice 파일 기준으로 마감하세요.

## 3. 배포물에 최소 포함 권장 파일

- `LICENSE`
- `README.md`
- `PRIVACY.md`
- `LEGAL.md`
- `THIRD_PARTY_LICENSES.generated.md` 또는 `THIRD_PARTY_LICENSES.md`
