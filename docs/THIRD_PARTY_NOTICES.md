# Third Party Notices

이 문서는 Crabpaste 배포 시 서드파티 고지 문서를 어떻게 관리할지 정리합니다.

## 포함 기준

- Rust crate 라이선스
- Tauri 및 플러그인 라이선스
- Windows API 바인딩 관련 라이선스
- 이미지, 아이콘, 빌드 도구 등 배포물에 포함되는 외부 자산

## 갱신 방식

서드파티 의존성이 바뀌면 릴리스 전에 라이선스 생성 문서를 갱신합니다.

```powershell
cargo about generate about.hbs --config about.toml > docs/THIRD_PARTY_LICENSES.generated.md
```
