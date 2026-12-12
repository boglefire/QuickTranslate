# QuickTranslate

Windows 백그라운드에서 실행되며, 클립보드의 텍스트나 이미지를 AI 모델로 번역해
가벼운 팝업으로 보여주는 데스크톱 앱입니다.

[![Latest release](https://img.shields.io/github/v/release/yoonch9009/QuickTranslate)](https://github.com/yoonch9009/QuickTranslate/releases/latest)
[![Windows](https://img.shields.io/badge/platform-Windows-0078D4)](https://github.com/yoonch9009/QuickTranslate/releases/latest)
[![License](https://img.shields.io/github/license/yoonch9009/QuickTranslate)](LICENSE)

## 다운로드

[최신 Windows EXE 다운로드](https://github.com/yoonch9009/QuickTranslate/releases/latest)

별도 Python 설치 없이 릴리즈의 `QuickTranslate.exe`를 실행하면 됩니다. 현재 릴리즈는
`v1.10.0`이며, Windows 64비트용 단일 실행 파일입니다.

## 번역 상태와 동시 실행

번역창은 대기·작성 중에도 요청 모델과 reasoning 수준을 표시합니다. 기본 모델 실패로
폴백이 시작되면 기존 부분 문장을 초기화하고 새 모델과 전환 사유를 표시합니다.
Codex 서버가 모델 전환 이벤트를 보내는 경우에도 해당 모델을 표시합니다.

번역은 최대 2건까지 동시 실행하며 이후 요청은 대기합니다. 창을 닫으면 해당 기본·비교
작업에 취소 신호를 보냅니다. Codex는 진행 중인 턴을 중단하고, HTTP 제공자는 다음
스트리밍 청크 또는 응답·타임아웃 시점에 취소를 확인합니다. 취소된 작업은 폴백을 시작하지
않습니다. Codex 안전 정책으로 중단된 요청은 오류로 표시하고 폴백하지 않습니다.

`%APPDATA%\QuickTranslate\quicktranslate.log`에는 작업 ID별 요청·전환·완료·실패·취소,
최종 모델, 대기·전체 소요 시간과 글자 수를 기록합니다. 새 작업 기록에는 원문·번역문·이미지
데이터·API 키를 포함하지 않습니다. 로그의 모델명은 제공자 요청 및 제공자가 알린 전환에
근거하며 서버 내부 실행 모델을 독립적으로 검증하는 것은 아닙니다.

## 원클릭 업데이트

트레이 아이콘을 우클릭하고 `원클릭 업데이트`를 선택하세요. 최신 정식 GitHub 릴리즈를
확인하고 EXE를 내려받아 파일 크기와 SHA-256을 검증한 뒤 교체·재실행합니다.
다운로드 중에는 취소할 수 있으며, 진행 중인 번역은 먼저 완료해야 합니다.

설정은 `%APPDATA%\QuickTranslate`에 유지됩니다. 기존 EXE는 같은 위치의
`QuickTranslate.exe.previous`에 보관되며, 교체 후 실행 명령이 실패하면 복원합니다.
새 버전 실행 이후의 모든 런타임 오류를 자동 복구하는 기능은 아닙니다.
실행 파일이 있는 폴더에 쓰기 권한이 필요합니다.
업데이트 실패 시 표시되는 오류를 확인하고 릴리즈 페이지에서 수동 다운로드할 수 있습니다.

1.7.1 이하에는 업데이트 메뉴가 없으므로 최초 한 번은 새 EXE를 직접 내려받아 교체하세요.
소스로 실행할 때는 Git으로 업데이트합니다.

## 기본 구성

| 용도 | 기본 모델 | 제공자 |
| --- | --- | --- |
| 기본 번역 | `openrouter/deepseek/deepseek-v4.1-flash-1017` | OpenRouter |
| 폴백 번역 | `openrouter/tencent/hy4-flash` | OpenRouter |

기본 구성은 OpenRouter 키 하나로 동작합니다. 설정 화면의 모델 목록은 2026-12-12 기준
OpenRouter·DeepSeek·Codex의 현행 모델이며, 목록에 없는 모델 ID도 직접 입력할 수 있습니다.
제공자가 폐기한 모델(`deepseek/deepseek-v4-flash-vision-exp`, `deepseek/deepseek-v4-flash`,
`openrouter/tencent/hy3-preview` 등)은 실행 시 후속 모델로 자동 변경됩니다.

모델 ID 앞에 다음 접두사를 붙여 제공자를 선택합니다.

- `openrouter/<모델 ID>`: OpenRouter API
- `deepseek/<모델 ID>`: DeepSeek API 직접 호출
- `codex/<모델 ID>`: 설치된 Codex의 ChatGPT 로그인 사용

예: `openrouter/qwen/qwen3.8-flash`, `deepseek/deepseek-flash`, `codex/gpt-6-luna`

## 주요 기능

- 시스템 트레이 상주 및 글로벌 `Ctrl+C+C` 번역
- 클립보드 텍스트와 이미지 OCR 번역
- OpenRouter, DeepSeek, ChatGPT 구독 Codex 모델 지원
- 스트리밍 결과 실시간 표시
- 기본 모델 실패 시 같은 모델을 재시도하지 않고 설정된 폴백 모델 사용
- 번역 작성 중에도 기본·폴백 번역을 2열로 비교
- 모델별 reasoning, `temperature`, `top_p`, 추가 파라미터 설정
- OpenRouter 모델 메타데이터 기반 reasoning 및 지원 파라미터 자동 판단
- 기본·폴백 모델명과 모든 파라미터를 한 번에 교환
- 모델 설정 조합을 프리셋으로 저장·불러오기·삭제
- OpenRouter 모델을 가격·context·latency·throughput과 함께 보고 고르는 모델 선택 창
- 결과 길이에 맞춘 팝업 자동 크기 조절과 사용자 크기 보존
- 스트리밍 중 사용자가 옮긴 스크롤 위치 보존
- 팝업 이동, 수동 크기 조절, 복사 및 닫기
- 개별 고정과 이후 새 창까지 적용되는 상시 고정
- 고정된 번역창을 유지하면서 여러 번역을 별도 창에서 동시 실행

## 사용 방법

1. 처음 실행한 뒤 트레이 메뉴의 `설정`에서 사용할 제공자의 API 키와 모델을 지정합니다.
2. 텍스트를 선택하고 `Ctrl+C`를 빠르게 두 번 누릅니다.
3. 이미지는 클립보드에 복사한 뒤 트레이 메뉴의 `클립보드 번역`을 누릅니다. 이미지가 유지되는 앱에서는 `Ctrl+C+C`도 사용할 수 있습니다.
4. 번역 팝업이 커서 근처에 나타나고 결과가 실시간으로 표시됩니다.

팝업 상단에서는 다음 기능을 사용할 수 있습니다.

- `비교`: 같은 원문을 폴백 모델로 한 번 번역해 오른쪽 열에 표시
- `상시`: 현재 창을 고정하고 이후 새 번역창도 고정 상태로 생성
- `고정`: 현재 창만 외부 클릭으로 닫히지 않도록 유지
- `복사`: 현재 번역 또는 비교 결과 복사
- `닫기`: 현재 팝업 닫기

`Esc`는 현재 선택된 번역창 하나만 닫습니다. 다른 창에서 누른 Esc는 고정된 번역창에
영향을 주지 않으며, Esc를 길게 눌러도 다른 번역창까지 연달아 닫히지 않습니다.

팝업을 직접 크게 조절하면 번역이 완성되어도 사용자가 정한 크기를 유지합니다. 팝업이
열리자마자 드래그해도 이동 중 자동 닫기나 스트리밍 자동 크기 조절과 충돌하지 않습니다.

## 모델 및 파라미터 설정

`자동(속도·가격 우선)` reasoning 모드는 OpenRouter 모델 메타데이터를 확인해 reasoning을
끌 수 있으면 명시적으로 끄고, 필수인 모델이면 지원되는 가장 낮은 effort를 보냅니다.
필요하면 `none`, `low`, `max` 등의 effort 또는 reasoning JSON을 직접 지정할 수 있습니다.

파라미터 모드가 `자동(모델 권장값)`이면 알려진 모델과 thinking 모드에 맞는 권장값을
사용하고, OpenRouter가 지원한다고 알린 파라미터만 전송합니다. 예를 들어 Qwen3.8 Flash
비사고 모드에는 `temperature=0.7`, `top_p=0.8`, `top_k=20`,
`presence_penalty=1.5`를 적용합니다. 지원 여부를 확인할 수 없는 선택 파라미터는 보내지
않습니다.

`codex/gpt-6-luna` 같은 `codex/` 모델은 별도 OpenAI API 키 대신 설치된 Codex의 ChatGPT 로그인 상태를
사용합니다. 자동 reasoning은 `max`이며 `temperature`와 `top_p`는 Codex app-server
요청에 보내지 않습니다.

### 모델 선택 창

설정의 기본·폴백 모델 옆 `목록에서 선택…`을 누르면 OpenRouter 전체 모델을 표로 보여 줍니다.
검색, 열 정렬, `무료만`·`이미지 입력` 필터를 쓸 수 있고, 더블클릭이나 `선택`으로 해당 칸에
`openrouter/<모델 ID>`가 들어갑니다. 가격은 1M 토큰당 USD입니다. Latency(첫 토큰까지 ms)와
Throughput(초당 토큰)은 OpenRouter가 API Key로 인증된 요청에만 주는 최근 30분 p50 값이며,
정상 상태인 제공자 중 가장 좋은 값입니다. 실제 요청은 OpenRouter의 기본 라우팅에 따라 더
느린 제공자로 갈 수 있습니다. 속도는 선택한 모델과 `보이는 모델 속도 조회`로 고른 최대
40개 모델만 조회하고 10분간 재사용합니다.

## 소스에서 실행

개발에는 Python 3.14.2가 필요합니다.

```powershell
py -3.14 -m venv .venv314
.\.venv314\Scripts\Activate.ps1
python -m pip install --upgrade pip
pip install -e . pytest ruff nuitka ordered-set zstandard
python -m quicktranslate.app
```

콘솔 없이 실행하려면 다음 명령을 사용합니다.

```powershell
pythonw .\QuickTranslate.pyw
```

## 빌드

Qt 공식 `pyside6-deploy`와 Nuitka를 사용해 단일 EXE를 만듭니다. PyInstaller 또는 복원된
Qt DLL은 사용하지 않습니다.

```powershell
.\build.ps1
```

빌드 전에 Ruff와 전체 pytest 검사가 실행되며, 결과물은
`release\QuickTranslate.exe`에 생성됩니다.

## 설정 및 개인정보

설정과 로그는 로컬의 다음 폴더에 저장되며 Git 저장소에는 포함되지 않습니다.

```text
%APPDATA%\QuickTranslate\
```

OpenRouter와 DeepSeek 직접 호출에는 해당 API 키가 필요합니다. 1.10.0부터 API 키는
`settings.json`이 아니라 Windows 자격 증명 관리자에 `QuickTranslate/openrouter_api_key`,
`QuickTranslate/deepseek_api_key` 이름으로 저장되며, Windows가 현재 사용자 로그인으로
암호화합니다. 이전 버전의 `settings.json`에 있던 키는 첫 실행 때 자동으로 옮겨지고 파일에서
지워집니다. 자격 증명 관리자를 쓸 수 없는 환경에서는 키를 잃지 않도록 기존처럼 설정 파일에
남깁니다.

자격 증명 관리자는 설정 파일 복사·백업·공유로 키가 새는 것을 막지만, 같은 Windows 사용자로
실행되는 악성 프로그램까지 막지는 못합니다. 제공자 화면에서 키별 사용 한도를 함께 설정하는
것을 권장합니다. 키는 PC마다 따로 저장되므로 여러 PC에서 쓰려면 각 PC의 설정 화면에서
입력합니다.

## 참고

- 글로벌 키 입력 감지는 `keyboard` 라이브러리를 사용합니다.
- 일부 관리자 권한 프로그램 위에서는 전역 키 감지가 제한될 수 있습니다.
- 지원 모델과 파라미터는 제공자의 API 지원 범위에 따라 달라질 수 있습니다.
