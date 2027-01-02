# M8-01 context JSON 계약 미리보기

이 코드는 #72의 순수 합성 계약 미리보기다. Q17과 CLI/INTEGRATION 설계에 따른다. `blood/m8/context_contract.blood.in`은 미리 작성한 JSON 문자열, 예상 프로젝트 라벨, 예상 phase만 입력으로 받는다. 실제 `context --phase --json` 명령이나 Railcat 연동은 연결하지 않는다.

- `schema`는 정수 1, `status`는 `ok`, `project`는 미리 제공한 합성 매핑 라벨, `phase`는 prd/issues/scaffold/implement/review/deploy 중 하나로 정확히 일치해야 한다. 프로젝트 등록이나 UUID의 실제 소속은 판정하지 않는다.
- `items`는 배열이다. 각 항목의 id, kind, text, source는 문자열이고 id/text/source는 비어 있지 않아야 한다. version은 양의 정수다. kind는 principle/preference/correction/failure/decision/procedure/skill이다.
- `tokens`는 호출자가 작성한 비음수 정수 0~5000이다. 토큰을 직접 세거나 실제 문맥을 구성하지 않는다. 빈 items도 유효한 합성 결과다.
- 성공 시 정해진 필드의 JSON 객체 하나를 출력 값으로 반환하며 진단은 비운다. 불일치 시 출력 값은 빈 문자열, 진단은 `inactive`로 고정한다. 임의 본문이나 일부 결과를 진단에 넣지 않는다. 이는 제품 CLI의 종료 코드 구현이 아니다.
- source는 표시용 라벨일 뿐이며 경로 접근이나 실행 권한을 나타내지 않는다.

## 검증

설치된 Blood 0.0.30을 PATH에서 찾을 수 있는 환경에서 `python3 -IB scripts/test-context-contract-preview.py`를 실행한다. 이 스크립트는 소스 2개만 비공개 임시 루트 아래 패키지에 복사하고, 외부 의존성 없이 frozen/offline 빌드를 수행한다. 설치된 컴파일러의 절대 경로를 사용하며 버전 확인부터 빌드, 시험까지 명시적 `--db`로 별도 컴파일 저장소를 지정한다. 패키지 밖의 같은 임시 루트 아래에 HOME, TMPDIR와 캐시 및 XDG 디렉터리를 지정하고, 호스트 환경 변수를 상속하지 않는다. 이는 임시 상태 격리 방법이며 OS 수준 보안 샌드박스 검증은 아니다. 정해진 합성 단위 시험만 `BLOOD_NO_VERDICT_CACHE=1`로 2회 실행하고 picked/executed/pass 수를 모두 확인한 뒤 임시 패키지를 삭제한다. 캐시된 결과는 실제 실행으로 세지 않는다. 기존 메인 빌드, Rust 운영/비교 경로, 공유 검증 스크립트는 변경하지 않는다.

macOS, Blood 0.0.30, Python 3.11에서 독립 빌드와 8개 시험을 각각 실제 2회 실행했다. 컴파일 저장소 및 환경 격리를 보완한 뒤 같은 시험을 다시 두 번 실행했고 두 경우 모두 `picked=8 executed=8 passed=8 failed=0 skipped=0 refused=0`이었다. 전체 임시 루트, 패키지, HOME, TMPDIR 및 컴파일 저장소 삭제도 확인했다. 이는 합성 계약 시험의 결과다.

등록된 작업 폴더 확인, 실제 프로젝트 범위와 권한, 파일 및 DB 조회, 실제 컨텍스트 구성과 토큰 측정, 표준 출력 바이트 상한, 제품 오류 코드, Railcat 실행 및 응답 처리, 실제 모델/운영 검증과 T10 전체 검증은 수행하지 않는다. #63 선행 의존성과 M8 연동 검증이 남았으므로 #72 완료나 운영 활성화를 주장하지 않는다.
