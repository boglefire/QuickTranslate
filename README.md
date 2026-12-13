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

## 쓰는 법

| 동작 | 단축키 |
|---|---|
| 클립보드 번역 (텍스트·이미지) | `Ctrl+C+C` |
| 화면 영역 번역 (드래그, Esc·우클릭 취소) | `Ctrl+Shift+X` |
| 같은 영역 다시 번역 | `Ctrl+Shift+R` |

이미지는 글자 인식 없이 이미지 그대로 모델에 보냅니다. 영역·반복 단축키는
settings-v2.json의 `region_hotkey`·`repeat_hotkey`로 바꿀 수 있고, `image_model`을
정하면 이미지 번역만 그 모델로 보냅니다(비워 두면 기본 모델).
