# QuickTranslate

Windows 트레이에 상주하면서, 복사한 글이나 화면의 한 영역을 AI 모델로 번역해
작은 창에 보여 주는 데스크톱 앱입니다. 외국어는 한국어로, 한국어는 영어(설정 가능)로
옮깁니다.

[![Latest release](https://img.shields.io/github/v/release/yoonch9009/QuickTranslate)](https://github.com/yoonch9009/QuickTranslate/releases/latest)
[![Windows](https://img.shields.io/badge/platform-Windows-0078D4)](https://github.com/yoonch9009/QuickTranslate/releases/latest)
[![License](https://img.shields.io/github/license/yoonch9009/QuickTranslate)](LICENSE)

> v2는 Rust(Tauri 2) + Svelte 5로 처음부터 다시 만든 버전입니다. v1(Python) 코드는
> [`v1` 브랜치](https://github.com/yoonch9009/QuickTranslate/tree/v1)와
> [`v1.10.0` 태그](https://github.com/yoonch9009/QuickTranslate/releases/tag/v1.10.0)에 남아 있습니다.

## 설치

1. [최신 릴리스](https://github.com/yoonch9009/QuickTranslate/releases/latest)에서
   `QuickTranslate2.exe`를 받습니다(Windows 64비트, 설치 프로그램 없음).
2. 원하는 폴더(예: `C:\Tools\QuickTranslate2\`)에 두고 실행합니다.
3. 트레이 아이콘을 더블클릭해 설정을 열고 API 키와 모델을 정합니다.

- 기본으로 Windows 시작 시 실행됩니다(설정 → 화면 → 시작 시 실행).
- v1을 쓰던 PC에서는 v1의 설정과 API 키를 그대로 가져옵니다. v1은 종료하고 시작프로그램의
  v1 바로가기를 지워 주세요(`Ctrl+C+C`가 두 번 반응하지 않도록).
- 업데이트는 트레이 메뉴 **업데이트 확인** 또는 설정 → 버전에서 합니다. 받은 파일의 크기와
  SHA-256이 릴리스 정보와 맞을 때만 교체하고, 이전 EXE는 `.previous`로 남깁니다.

## 쓰는 법

| 동작 | 단축키 |
|---|---|
| 복사한 글·이미지 번역 | `Ctrl+C` 두 번 |
| 화면 영역 번역 (드래그, `Esc`·우클릭 취소) | `Ctrl+Shift+X` |
| 같은 영역 다시 번역 | `Ctrl+Shift+R` |

- **번역 창**: 글이 써지는 대로 보입니다. 버튼(복사·고정·닫기)은 마우스를 올렸을 때만 나타납니다.
  `Esc`나 ✕로 닫고, 가장자리를 끌어 옮기며, `Ctrl+휠`로 글자 크기를 바꿉니다.
- **고정**: 새 창은 기본으로 고정(채워진 핀)이라 바깥을 클릭해도 닫히지 않습니다. 고정을 풀면
  바깥 클릭에 닫히고 진행 중인 번역도 취소됩니다.
- **영역 번역**: Snipaste처럼 화면을 멈춘 뒤 그 위에서 고릅니다. 여러 모니터에 걸쳐 끌 수 있고,
  번역 창은 마우스를 놓은 자리에 뜹니다.
- **이미지 번역**: 글자 인식(OCR) 없이 이미지를 그대로 모델에 보냅니다. 이미지를 읽을 수 없는
  모델은 건너뜁니다.
- **비교**: 번역 창을 우클릭하면 같은 원문을 다른 모델·effort로 번역해 나란히 보여 줍니다.
  칸마다 첫 글자·전체 시간과 예상 비용이 나오고, ☆로 조합을 즐겨찾기하거나 **기본으로** 지정합니다.
- **최근 번역**: 트레이 메뉴에서 24시간 동안의 번역을 다시 열 수 있습니다.

## 모델과 API 키

| 제공자 | 필요한 것 |
|---|---|
| OpenRouter | API 키 |
| DeepSeek (직접 호출) | API 키 |
| Claude API | API 키 |
| Codex | Codex 앱 설치와 ChatGPT 로그인 |

- 설정에서 기본·폴백·이미지 모델과 effort를 정합니다. 폴백 모델은 기본 모델이 실패했을 때만
  씁니다(동시에 보내지 않음). 첫 글자가 제한 시간 안에 오지 않으면 요청을 취소하고 폴백합니다.
- 모델 목록·가격·지원 effort·권장 파라미터는 각 제공자 API에서 자동으로 받아 6시간마다 갱신합니다.
- **모델 고르기**: 제공자·제작사·공개 시기·출력 가격(직접 입력)·context로 거르고, 이미지 입력·무료·effort 지원·
  생각 끄기 가능·빠른 모델·★ 즐겨찾기·사용 중·변형 숨기기 칩을 켜고 끕니다(필터는 기억). 줄의 ☆로 비교 즐겨찾기에 넣고 빼며,
  ★ 즐겨찾기 칩으로 즐겨찾기한 모델만 모아 봅니다.
  effort를 따로 고르지 않으면 그 모델이 지원하는 가장 낮은 단계로 보냅니다.
- API 키는 Windows 자격 증명 관리자에만 저장합니다.
- **OpenRouter 업체 선택**(설정 → 고급): 기본은 OpenRouter의 자동 라우팅입니다. 업체를 고르는
  기준(가격·처리량·첫 응답), 정밀도(4비트 제외·16비트 이상), 글을 저장하지 않는 업체만 쓰기를
  고를 수 있습니다. **업체 고정**(기본 켬)은 PC마다 정해진 세션 ID를 보내 같은 업체를 계속 쓰게
  해서 프롬프트 캐시를 살립니다(세션 ID는 컴퓨터·사용자 이름의 해시라 개인정보를 담지 않음).
- **프롬프트 캐시**: 매번 같은 번역 지시문은 캐시로 읽어 입력 비용을 줄입니다(Claude는 지시문에
  캐시 표시를 붙이고, OpenRouter·DeepSeek는 자동). 로그에 응답한 업체와 캐시 토큰이 남습니다.

## 번역 품질

번역 지시문은 오픈소스 번역기(read-frog, Easydict, openai-translator, kiss-translator)를 참고해
"형식보다 의미, 번역투 없애기, 장르별 문체, 정착된 용어, 숫자·형식 그대로, 속으로 검토 후 최종본만"
규칙으로 쓰고, 시험 세트로 고쳤습니다.

- 시험 세트: [eval/](eval/README.md) — 뉴스·기술 문서·코드·AI·트레이딩·투자·부동산·게임·방송 등
  43문항(이미지 7개 포함)을 모델 이름을 가린 채 채점합니다.
- 측정 기록: [eval/runs/](eval/runs/README.md) — 지시문 비교와 모델 비교의 원자료와 요약.

## 설정 옮기기

설정 → 설정 파일에서 `.qtsettings` 파일로 내보내고 다른 PC에서 가져옵니다. **API 키 포함**을
고르면 키는 직접 정한 비밀번호(12자 이상)로 암호화됩니다(Argon2id + AES-256-GCM).
비밀번호는 어디에도 저장되지 않습니다.

## 데이터와 개인정보

| 항목 | 위치 |
|---|---|
| 설정 | `%APPDATA%\QuickTranslate\settings-v2.json` |
| 로그 (원문·번역문·키는 남기지 않음) | `%APPDATA%\QuickTranslate\quicktranslate2.log` |
| 최근 번역 (24시간, 이 PC의 Windows 사용자만 열 수 있게 암호화) | `%APPDATA%\QuickTranslate\history.dat` |

원문과 이미지는 선택한 모델 제공자에게만 보냅니다.

## 개발

Rust(stable), Node.js, WebView2가 필요합니다.

```powershell
npm install
npx tauri dev                   # 개발 실행
npx tauri build --no-bundle     # src-tauri\target\release\quicktranslate.exe
cd src-tauri; cargo test        # 실제 API를 부르는 시험은 --ignored로 따로 실행
```

설계 문서: [docs/superpowers/specs/2026-12-12-rust-rebuild-design.md](docs/superpowers/specs/2026-12-12-rust-rebuild-design.md)

릴리스는 `QuickTranslate2.exe` 하나를 `v2.x.y` 태그 릴리스에 올립니다. 앱의 업데이트 기능은
이 이름과 GitHub가 알려 주는 SHA-256을 확인합니다.

## 라이선스

[Apache License 2.0](LICENSE)
