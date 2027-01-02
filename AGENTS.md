# Skill Forge 작업 규칙

Before opening or merging a PR, or pushing a fix to one, follow .claude/skills/verify/SKILL.md.

- 이슈별 작업 브랜치, 선행 이슈 순서, 최신 Railcat 절차를 준수한다. 최신 HEAD 교차 리뷰 2건, 자체 검토, 실행 검증, 필수 CI 및 모든 리뷰 의견 처리가 완료된 PR만 병합한다.
- M0~M9 승인 설계에 따라 신규 구현은 blood/에 둔다. 운영 Rust 경로와 기존 회귀를 M9 전환 조건 충족 전까지 유지한다.
- 합성 임시 HOME/저장소만 검증에 사용한다. 실제 세션, 인증정보, 운영 DB, 설치/배포, 외부 모델 전송은 별도 사용자 승인 없이는 실행하지 않는다.
