# Skill Forge 작업 규칙

Before opening or merging a PR, or pushing a fix to one, follow .claude/skills/verify/SKILL.md.

- 이슈별 작업 브랜치, 선행 이슈 순서, 최신 Railcat 절차를 준수한다. 최신 HEAD 교차 리뷰 2건, 자체 검토, 실행 검증, 필수 CI 및 모든 리뷰 의견 처리가 완료된 PR만 병합한다.
- M0~M9 승인 설계에 따라 신규 구현은 blood/에 둔다. 운영 Rust 경로와 기존 회귀를 M9 전환 조건 충족 전까지 유지한다.
- 합성 임시 HOME/저장소만 검증에 사용한다. 실제 세션, 인증정보, 운영 DB, 설치/배포, 외부 모델 전송은 별도 사용자 승인 없이는 실행하지 않는다.

## 병합 전 증거

PR 본문에는 실제로 받은 독립 리뷰 결과와 자체 diff 검토를 각각 SHA·모델·effort와 함께 기록한다. 예시(합성 SHA)는 다음과 같다.

<!-- sf-review sha=0000000000000000000000000000000000000000 role=cross family=gpt model=gpt-6.2-astra effort=ultra verdict=PASS -->
<!-- sf-review sha=0000000000000000000000000000000000000000 role=cross family=gemini model=gemini-4-neon-high effort=high verdict=PASS -->
<!-- sf-review sha=0000000000000000000000000000000000000000 role=self family=local model=self effort=none verdict=PASS -->

예시를 실제 증거로 사용하지 않는다. 리뷰어 실제 결과를 줄 단위로 기록한다. GPT 계열을 포함한 서로 다른 독립 모델 계열 정확히 2건과 자체 검토 1건 모두 최신 HEAD에서 PASS여야 한다. 차단된 판정은 BLOCK으로 기록하며 들여쓰기·불릿·인라인 마커는 잘못된 증거로 거절한다. 증거 형식은 기록의 일관성을 검사하며 리뷰어 신원을 암호학적으로 인증하지는 않는다. 수정 후 새 SHA에서 다시 리뷰한다. 병합은 최신 Railcat GitHub 스킬 디렉터리를 RAILCAT_GITHUB_DIR로 지정해 bash scripts/railcat-merge.sh <PR>로만 수행한다. 이 래퍼는 추가 증거를 시작과 실제 병합 직전에 각각 확인하고 기존 Railcat 게이트를 실행하며 GitHub 자체 자동병합이나 직접 gh pr merge로 우회하지 않는다.
