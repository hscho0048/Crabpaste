# Third-Party Notices

이 문서는 서드파티 고지 문서의 생성 방식과 배포 기준을 정리한 안내문입니다. 실제 릴리스에는 생성된 고지 파일을 포함하는 것을 권장합니다.

## 생성 방법

```bash
cargo install --locked cargo-about
cargo about generate about.hbs --config about.toml > THIRD_PARTY_NOTICES.generated.md
```

생성된 파일이 있으면 그 파일을 릴리스에 포함하고, 없으면 이 문서를 대체 문서로 사용할 수 있습니다.

## 포함 권장 항목

- `README.md`
- `LICENSE`
- `LEGAL.md`
- `PRIVACY.md`
- `THIRD_PARTY_NOTICES.generated.md` 또는 `THIRD_PARTY_NOTICES.md`

## 참고

의존성 목록과 라이선스 조합은 워크스페이스 구성에 따라 달라집니다. 릴리스 전에 반드시 생성된 결과를 확인하세요.
