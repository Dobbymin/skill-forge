# M6-04 수신 상태 판정 합성 검증 (#60 일부)

## 범위

GitHub #60과 Obsidian PROVIDERS, DATABASE, CONFIG 및 Q24/Q34/Q40의 실패와 재개 규칙 중, 이미 제공된 합성 상태 라벨을 분류하는 순수 함수만 구현했다. `blood/m6/receipt_plan.blood.in`의 `receipt_plan(obs)`는 결정, 제안 상태, 사유와 고정값 `dispatch=disabled`를 반환한다. 작업 키, 영수증 원문, 요청 ID, 모델 응답 내용, 실제 공급자와 프로젝트 정보는 입력하지 않는다.

신규 함수는 외부 상태를 조회하거나 기록하지 않는다. 실제 영수증 확인, 예약 또는 재예약, 외부 호출, 재전송, 결과 복구를 직접 수행하지 않는다. 기존 운영 엔진과 연결하지 않았다.

## 입력과 판정

- `state`: 제공된 작업 상태. `pre_send_transient`, `auth_failure`, `rejected`, `sent_unknown`, `received_unstored`, `stored`만 인식한다.
- `confirmation`: 요청과 수신 기록을 외부 단계에서 확인한 결과라고 가정한 합성 라벨이다. `not_checked`, `unconfirmed`, `confirmed_not_sent`, `confirmed_received`, `confirmed_rejected`, `confirmed_stored`가 있다. 이 함수는 확인 자체를 수행하거나 라벨의 사실성을 보증하지 않는다.
- `local_result`: 로컬 복구 자료에 대한 합성 확인 라벨. `verified`만 복구 자료 확인으로, `none`만 전송 전 실패에 부합하는 값으로 취급한다.
- `retries_used`, `retry_cap`: 제공한 작업당 재시도 사용 횟수와 이미 계산된 유효 상한. 상한은 초기 전역 제한 2회와 작은 값으로 적용한다. 실제 횟수나 계층별 설정을 조회하지 않는다.
- `budget_band`: 이미 제공된 예산 구간 라벨. `normal`과 `reduced`만 후보 판정에 사용할 뿐 실제 잔여 예산, 예약, 권한이 충족됐음을 뜻하지 않는다.
- `alternative_offered`: 합성 대체 경로 제공 여부. 값과 관계없이 어느 분기에서도 경로를 선택하거나 권한을 추가하지 않는다.

| 조건 | 결정 | 제안 상태 |
|---|---|---|
| 전송 전 일시 오류, 모순 없는 제공값, 알려진 상한 미만, normal/reduced | next_tick_candidate | pre_send_transient |
| 전송 전 일시 오류, 상한에 도달 또는 상한 0 | hold_limit | pre_send_transient |
| 전송 전 오류 관측 모순, 재시도 정보 미확정 또는 예산 구간 부적격 | manual_pending | pre_send_transient |
| 인증 실패 | manual_required | auth_failure |
| 거절 | terminal_rejected | rejected |
| 저장 완료 | terminal_stored | stored |
| 전송 결과 불명, 미확인 | hold_unknown | sent_unknown |
| 전송 결과 불명, 확인 중 또는 확인 라벨 불명 | hold_unknown | sent_unknown |
| 전송 결과 불명, 미전송 확인만 제공됨 | hold_unknown | sent_unknown |
| 전송 결과 불명, 수신 확인 제공됨 | local_recovery_proposal 또는 hold_local | received_unstored |
| 전송 결과 불명, 거절/저장 완료 확인 제공됨 | terminal_rejected 또는 terminal_stored | rejected 또는 stored |
| 수신했으나 저장하지 못함, 로컬 결과 검증 라벨 제공 및 수신 확인 라벨과 일치 | local_recovery_proposal | received_unstored |
| 수신했으나 저장하지 못함, 자료 미확정/상충 라벨 | hold_local | received_unstored |
| 인식하지 못하는 작업 상태 | manual_pending | unknown |

미확인 상태는 `confirmation_needed`, 확인 중이거나 결과를 해석할 수 없으면 `confirmation_pending` 사유로 구분한다. 불명 상태에서 미전송 확인만 왔을 때는 전송 전 일시 오류까지 확인한 것이 아니므로 `confirmed_not_sent_review`를 제안하고 불명 상태에 둔다. 확인된 수신, 거절, 저장 완료 라벨은 해당 상태를 **제안**할 수 있으나 실제 상태를 바꾸지 않는다. `received_unstored` 자체의 관측에서 `not_checked` 또는 `confirmed_received` 이외의 확인 라벨이 제공되면 복구 제안을 보류한다.

`next_tick_candidate`는 다음 일반 tick에서 검토할 수 있는 상태 분류일 뿐이다. 예약 시각, 재시도 횟수, 예산을 변경하지 않으며 공급자나 전송 권한을 확인하지 않는다. `local_recovery_proposal`도 저장을 재시도하지 않고 검증된 로컬 자료를 우선 검토하도록 표시한다. 동일한 입력을 다시 평가하면 동일한 비활성 계획을 반환한다. 이것은 작업 중복 방지나 외부 정확히 한 번 실행의 보장이 아니다.

## 독립 합성 검증

macOS에서 설치된 Blood 0.0.30 (#76630ce8), VM 엔진으로 실제 순수 테스트를 실행했다. 기존 의존성과 잠금 파일에는 손대지 않고, 별도 의존성 없는 임시 패키지와 빈 잠금 파일에서 `--frozen --offline`을 사용했다.

```sh
python3 -IB scripts/test-receipt-plan-preview.py
```

- 기준 커밋: `c1512032d96a819cdbea70cc7f8fae617628ccf7`
- 정확한 합성 테스트 이름 발견 14, 실제 실행 14, 통과 14, 실패 0, 건너뜀 0, 거절 0.
- 정상 전송 전 오류 및 축소 구간, 상한 0/1/2 및 초과 제공 상한, 미확정 횟수/상한, 수동/중단/미확정 구간, 상충 라벨, 인증 실패, 거절, 불명 상태와 대체 경로 제공, 확인된 수신/거절/저장 완료, 로컬 자료 확인 대기, 동일 비활성 계획의 반복 판정을 검사했다.
- 불명 상태에서 확인이 없거나 대체 경로가 있다고 제공해도 계획이 `hold_unknown`을 유지함을 합성 라벨로 확인했다. 이는 실제 모델 재호출 횟수를 측정한 것이 아니다.
- 모든 확인 결과에서 dispatch가 disabled인 것을 검사했다.
- 초기 테스트 실행에서 문자열 소유권 오류로 2건 거절을 확인했다. 테스트 반복문의 문자열 clone을 수정했으며, 최종 소스에서 14건 모두 통과했다. 임시 패키지 및 컴파일 캐시를 정리했음을 스크립트가 검사했다.

| 측정한 소스 | SHA-256 |
|---|---|
| receipt_plan.blood.in | `e53c19fea66bfe3af139b11ce23f11e459fe92d541c12333bb6be2dce4fac12b` |
| receipt_plan_tests.blood.in | `00dac1b424979f6950e03ee4d5fe0ce3fe19dd71a596b3faec519f685079f84e` |
| test-receipt-plan-preview.py | `595e644a569411476bfc7c74fafb11557060e275b0fa60e716a39d59a0b06011` |

## 미완료 범위

#60 전체 구현, T08 또는 M0 재실행 회귀 시험의 통과를 뜻하지 않는다. 선행 #58과 #59의 실제 연동은 확인하지 않았다. 유일 작업 키, 요청 전 영속 기록과 예산 예약, 실제 영수증과 요청 ID의 대조, 결과 저장 실패 후 복구, 동시 tick, 프로세스 중단, 자동 호출 횟수, 동결된 불명 상태의 영속성, 실제 공급자 전송 제한과 전체 회귀 및 운영 인수는 미구현 또는 미측정이다. 실제 데이터, 외부 전송, 운영 저장소, 공급자, 실제 고장 재현, 작업 큐, 설치 또는 Rust 엔진을 이용하지 않았다. 기존 운영 호출은 활성화하지 않았다. #60은 이 순수 상태 분류만으로 닫을 수 없다.
