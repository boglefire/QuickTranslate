# 측정 기록

번역 품질 시험(`../cases.json`)을 실제로 돌린 결과입니다. 실행마다 폴더 하나입니다.

- `run.jsonl`: 번역 한 건마다 한 줄 — 지시문(variant), 문항, 모델, effort, 첫 글자·전체 시간(ms), 토큰 수, 번역문.
- `judge.jsonl`: 같은 번역의 채점 — 정확성·자연스러움·문체·형식(1~10), 문항별 확인 항목 통과 여부, 채점 모델이 지적한 오류.
- 채점: Claude Opus 5.5(effort low)가 어느 모델·지시문인지 모르는 상태로 원문(이미지 포함)과 번역을 보고 매김.
- 개인 자료로 만든 문항(`img_chat_en`, 원본은 `../private/`)의 줄은 올리지 않았습니다. 그래서 문항 수가 하나 적습니다.

요약 표: `python eval/summarize.py [실행…] [--cases]`

| 실행 | 날짜 (KST) | 문항 | 비교한 것 | 모델 |
|---|---|---|---|---|
| r1 | 2026-12-16 | 15 | 지시문 v1(2.0.1) vs v2 | Haiku 5.5 none, DeepSeek flash(직접) none, DeepSeek v4.1 flash 1017 none, muse-ember 1.1 low |
| r2 | 2026-12-16 | 15 | v1 vs v2 vs v3 | 위와 같음 |
| r3 | 2026-12-16 | 43 | v3(앱 적용본, `app`) 기준 측정 | 위와 같음 |
| r4 | 2026-12-16 | 43 | v3 vs v4(분야 용어·은어·말투 규칙) | 위와 같음 |
| r5 | 2026-12-16 | 43 | v3 vs v5(v4 + 출력 정리) | 위와 같음 |
| r6 | 2026-12-16 | 43 | 모델 비교 (지시문 v3) | DeepSeek v4.1 flash 1214 none, Sonnet 5.5 none, Haiku 5.5 low, DeepSeek flash low, GPT-6 Luna none, Gemini 3.8 Flash low |

알아 둘 점
- r1~r6의 OpenRouter 요청은 당시 앱 설정대로 "응답 빠른 업체 우선(`sort: latency`)"으로 보냈습니다. 2026-12-16 이후 앱은 OpenRouter 기본 라우팅을 씁니다.
- 같은 v3를 세 번(r3·r4·r5) 돌린 평균이 8.01~8.11로 흔들렸습니다. 이보다 작은 차이는 차이로 보지 않습니다.
- 채점 모델이 Claude라서 Claude 모델에 유리할 수 있습니다.
