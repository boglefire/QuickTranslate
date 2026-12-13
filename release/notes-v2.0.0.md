QuickTranslate 2 — Rust로 처음부터 다시 만든 버전입니다 (시험판).

## 설치
- `QuickTranslate2.exe` 하나만 받아 원하는 곳(예: `C:\Tools\QuickTranslate2\`)에 두고 실행합니다.
- v1.10의 설정과 API 키(Windows 자격 증명 관리자)를 그대로 가져옵니다.
- v1과 함께 켜 두면 `Ctrl+C+C`가 두 번 반응하므로 v1은 종료해 두세요.

## 주요 기능
- `Ctrl+C+C` 번역, 화면 영역 번역(`Ctrl+Shift+X`), 같은 영역 다시(`Ctrl+Shift+R`), 이미지 번역(이미지를 그대로 AI 모델에 보냄)
- OpenRouter · DeepSeek · Claude API · Codex(ChatGPT 멤버십)
- 기본 모델이 실패할 때만 폴백(동시 요청 없음), 첫 글자 제한 시간
- 번역 창 우클릭: 다른 모델·effort와 나란히 비교, 시간·예상 비용, ☆ 즐겨찾기, 기본으로
- 최근 번역 24시간 기록(이 PC에만 암호화 보관)
- 설정 내보내기·가져오기(API 키는 비밀번호로 암호화, Argon2id + AES-256-GCM)
- 모델 정보(가격·effort·기본값)를 API에서 자동으로 갱신
- 원클릭 업데이트: 크기와 SHA-256 확인 뒤 교체, 이전 EXE는 `.previous`로 보관
