# QuickTranslate 2

QuickTranslate를 Rust(Tauri 2) + Svelte 5로 처음부터 다시 만드는 브랜치입니다.
설계: [docs/superpowers/specs/2026-12-12-rust-rebuild-design.md](docs/superpowers/specs/2026-12-12-rust-rebuild-design.md)

## 개발

```powershell
npm install
npx tauri dev            # 개발 실행
npx tauri build --no-bundle   # src-tauri/target/release/quicktranslate.exe
cd src-tauri; cargo test
```

설정은 `%APPDATA%\QuickTranslate\settings-v2.json`(처음 실행 때 v1 settings.json에서 옮김),
로그는 같은 폴더의 `quicktranslate2.log`입니다. API 키는 v1과 같은 Windows 자격 증명 관리자 항목을 읽습니다.
