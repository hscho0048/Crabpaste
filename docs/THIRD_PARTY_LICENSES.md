# Third Party Licenses

Crabpaste는 Rust crate, Tauri, Windows API 바인딩 등 여러 서드파티 의존성을 사용합니다.

## 갱신 명령

`cargo-about` 사용 시 예시:

```powershell
cargo about generate about.hbs --config about.toml > docs/THIRD_PARTY_LICENSES.generated.md
```

## 릴리스 기준

릴리스 패키지에는 다음 중 하나를 포함합니다.

- `docs/THIRD_PARTY_LICENSES.generated.md`
- `docs/THIRD_PARTY_LICENSES.md`

생성 파일이 있으면 생성 파일을 우선 사용하고, 없으면 이 문서를 fallback으로 사용합니다.
