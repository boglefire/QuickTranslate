# 번역 품질 시험 세트

번역 지시문(프롬프트)이나 모델을 바꿀 때, 감이 아니라 점수로 비교하려고 만든 시험 세트입니다.

- `cases.json`: 시험 문항 15개. 문항마다 장르와 확인 항목(checks)이 있습니다.
  - 텍스트 12개: 영어 뉴스·기술 문서·게임 채팅·실적 발표·약관·앱 문구, 일본어 RPG 대사·뉴스,
    중국어 SNS, 한국어 업무 메일·메신저(영어로), 지시문처럼 생긴 원문
  - 이미지 3개: 일본어 게임 대화창, 영문 설정 화면, 영문 AI 채팅 캡처
- `cases/`: 원문. 모두 이 저장소에서 직접 쓰거나 그린 것입니다.
- `private/`: 개인 자료(저장소에 올리지 않음). 파일이 없으면 그 문항은 건너뜁니다.
- `results/`: 실행 결과(저장소에 올리지 않음).

## 실행

실제 API를 부르므로 요금이 듭니다. 키는 앱과 같은 Windows 자격 증명 관리자 항목을 씁니다.

```powershell
cd src-tauri
# 1) 번역: 문항 × 모델
$env:QT_EVAL_OUT = "..\eval\results\r3"
$env:QT_EVAL_VARIANT = "app"   # 앱의 현재 지시문. 후보는 src/eval.rs의 prompts()에 추가
$env:QT_EVAL_MODELS = "claude/claude-haiku-5-5|none;deepseek/deepseek-flash|none"
cargo test --lib eval_run -- --ignored --nocapture
# 2) 채점: 채점 모델이 어느 모델·지시문인지 모른 채 원문(이미지 포함)과 번역을 보고 점수를 매김
$env:QT_EVAL_JUDGE = "claude/claude-opus-5-5|low"
cargo test --lib eval_judge -- --ignored --nocapture
```

`QT_EVAL_CASES=news_en,game_ja`로 일부 문항만 돌릴 수 있습니다. 채점은 정확성·자연스러움·문체·형식을
1~10점으로 매기고, 확인 항목의 통과율을 셉니다.

## 결과 기록

### 2026-12-16: 지시문 v1 → v3 (앱에 적용)

모델 4개(Claude Haiku 5.5 none, DeepSeek flash 직접 none, DeepSeek v4.1 flash(OpenRouter) none,
muse-ember 1.1 low), 채점 Claude Opus 5.5(low). v1·v2는 2회, v3는 1회 실행한 평균입니다.

| 지시문 | 정확성 | 자연스러움 | 문체 | 형식 | 평균 | 확인 항목 |
|---|---|---|---|---|---|---|
| v1 (2.0.1) | 7.95 | 7.13 | 6.97 | 9.05 | 7.78 | 78% |
| v2 | 7.87 | 7.51 | 7.43 | 9.08 | 7.97 | 83% |
| **v3 (현재)** | **7.95** | **7.53** | **7.42** | 8.98 | **7.97** | 82% |

- v2: 오픈소스 번역기의 규칙을 넣었습니다(read-frog의 "Meaning over Form / Eradicate Translationese /
  조용한 초안·검토", kiss-translator·Easydict의 용어·형식 규칙). 여기에 장르별 한국어 문체(뉴스 ~했다,
  앱 문구, 업무 메일, 채팅·게임 대사의 말투)를 더했습니다.
- v3: v2에서 정확성이 조금 떨어진 원인(billion·quintillion 같은 수 단위 환산 오류, 대사 형식 변경)을 고치는
  규칙을 더했습니다. 정확성은 v1 수준을 유지하면서 자연스러움과 문체가 올랐습니다.
- 크게 좋아진 문항: 업무 메일(7.4 → 8.4), 메신저(7.7 → 8.2~8.7), 게임 채팅, 기술 문서, 중국어 SNS.
- 그대로인 약점: 일본어 RPG 대사의 인물별 말투(6.4), 영어 정치 뉴스의 관용구·직함(약 7), 긴 표가 있는
  채팅 캡처 이미지(4점대, 모델이 숫자를 잘못 읽음).

**한계**
- 채점 모델이 Claude라서 Claude Haiku에 유리할 수 있습니다.
- 문항이 15개뿐이라 문항별 차이는 실행마다 0.5점 안팎으로 흔들립니다. 전체 평균은 두 번 실행해도 0.03점
  이내로 같았습니다.
