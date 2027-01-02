# Skill Forge

Claude Code 세션에서 프로젝트에 다시 쓸 작업 방법을 찾아 스킬 후보로 만드는 Rust CLI입니다.

## Why

| Skill Forge 없이 | Skill Forge와 함께 |
| --- | --- |
| 세션에 남은 작업 방법을 직접 찾아 정리합니다. | 등록한 프로젝트의 세션에서 스킬 후보를 모읍니다. |
| 반복된 교정의 근거를 따로 확인해야 합니다. | 서로 다른 세션의 근거를 모아 승인할 후보를 보여줍니다. |
| 스킬을 프로젝트마다 직접 배치합니다. | 승인한 스킬을 해당 프로젝트에 연결합니다. |

## Quick Start

Rust와 Git, 로그인된 Claude CLI가 필요합니다. 먼저 Skill Forge 소스 폴더에서 설치합니다.

```sh
cargo install --locked --path .
```

Cargo의 bin 디렉터리를 PATH에 추가한 뒤 분석할 Git 작업 폴더로 이동합니다.

```sh
cd /path/to/project
skill-forge init
skill-forge run --project "$PWD" --show-input
```

출력에서 모델에 보낼 내용의 형식과 범위를 확인합니다. 미리보기는 처리 이력을 반영하지 않아 다음 `run`이 보낼 목록과 다를 수 있습니다. `run`은 처리를 마친 세션을 건너뛰고 미리보기에 없던 세션을 보낼 수 있습니다. 처리한 뒤 기록이 늘었거나 처리 완료를 저장하지 못한 세션은 다시 보냅니다.

`run`과 `run --dry-run`은 세션 외에 가림 처리한 프로젝트 `CLAUDE.md` 일부와 기존 스킬, 후보의 이름과 설명, 증류 프롬프트(`~/.skill-forge/prompts/distill.md`)도 모델에 보냅니다. 증류 프롬프트는 직접 고칠 수 있지만 `--show-input`에는 나오지 않습니다. 가림은 완전하지 않으므로 모든 세션과 이 자료의 공유가 허용된 프로젝트에서만 실행합니다.

```sh
skill-forge run --project "$PWD"
skill-forge list
skill-forge promote <name>
```

`list`에서 후보 이름과 근거 수를 확인하고 `<name>`을 그 이름으로 바꿉니다. 서로 다른 근거 세션이 2개 이상인 후보만 승격할 수 있습니다. 부족하면 해당 프로젝트에서 별도 세션을 더 사용하고, 수집 조건을 충족한 뒤 다시 `run`합니다. 후보가 만들어지지 않을 수도 있습니다.

`promote`가 보여주는 내용을 검토한 뒤 `approve <name>`을 입력하면 적용됩니다. 일반 `run`은 등록한 모든 저장소를 처리하므로 하나만 선택하려면 위처럼 `--project`를 사용합니다.

## 동작 방식

1. `init`으로 현재 Git 저장소를 등록합니다.
2. 최근 7일 안에 수정되고 6시간 이상 조용한 세션을 한 번에 최대 10개 수집합니다.
3. 세션에서 추출한 내용과 프로젝트 지침 일부, 기존 스킬 정보를 가린 뒤 Claude 모델에 보내 스킬 후보를 만듭니다.
4. 서로 다른 세션 2개 이상의 근거가 모이면 후보를 검토할 수 있습니다.
5. 사람이 승인하면 프로젝트에 스킬을 연결합니다. 프로젝트당 활성 스킬은 최대 10개입니다.

## Commands

| 명령 | 주요 옵션과 동작 |
| --- | --- |
| `skill-forge init` | 현재 Git 저장소를 등록합니다. |
| `skill-forge run` | 등록한 모든 저장소의 세션을 수집합니다. `--project <경로>`로 하나만 선택합니다. |
| `skill-forge run --show-input` | 처리 이력과 관계없이 최근 세션의 입력을 출력합니다. 모델을 호출하지 않습니다. |
| `skill-forge run --dry-run` | 모델에 입력을 보내고 결과를 출력하지만 저장하지 않습니다. 이미 처리한 세션도 다시 보냅니다. |
| `skill-forge run --auto --project <경로>` | 수집 후 후보를 자동 검사하고 적용하며 미사용 스킬을 보관합니다. |
| `skill-forge list` | 현재 프로젝트의 후보와 스킬을 보여줍니다. `--all`은 모든 등록 프로젝트를 보여줍니다. |
| `skill-forge promote <name>` | 근거가 충분한 후보의 내용을 보여주고 승인을 받습니다. |
| `skill-forge remove <name>` | 관리 중인 후보 또는 스킬을 확인 후 제거합니다. `--kind draft`로 초안을 선택할 수 있습니다. 원본 세션, 처리 기록, 이전 버전과 보관한 스킬은 남습니다. |

`run --model <모델>`로 기본 Sonnet을 바꿀 수 있습니다. `--include-user-context`는 사용자 스킬과 `CLAUDE.md`를 입력에 포함합니다. `--plugin-root <경로>`는 명시한 플러그인의 스킬 정보를 포함하며 여러 번 지정할 수 있습니다.

## 자동화

### 자동 적용

```sh
skill-forge run --auto --project "$PWD"
```

`--auto`는 `--project`가 필요하며 `--dry-run`, `--show-input`과 함께 쓸 수 없습니다. 모델 검사를 통과한 후보를 사람 승인 없이 설치합니다. 모델 검사는 잘못된 규칙이나 악성 지시를 모두 막지 못하므로 설치된 스킬을 확인해야 합니다.

자동 검사는 수집과 별도로 모델을 호출하며 `--show-input`에 나오지 않는 내용도 보냅니다. 후보와 바꾸기 전 본문, 설치된 다른 스킬의 본문, 가림 처리한 `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.md`, `.claude/CLAUDE.md`, `.claude/rules/`와 여기서 `@경로`로 가져온 저장소 안 파일의 전문이 포함됩니다. 비공개 지침이 있으면 `--auto`를 쓰지 마세요.

일부 세션의 수집이 실패해 명령이 오류로 끝나도 기존 후보의 설치와 스킬 보관은 진행됩니다. 오류가 나면 `skill-forge list`로 바뀐 내용을 확인하세요. 검사에서 거절된 후보의 본문도 보관됩니다.

설치하거나 고친 지 14일이 지났고 최근 14일 Claude Code 호출 기록이 없는 스킬은 보관 대상입니다. 직접 `promote`한 스킬도 포함하며 Codex 사용은 세지 않습니다. 기록을 읽지 못하거나 최근 14일 기록이 하나도 없으면 보관하지 않습니다. 보관한 스킬을 되돌리는 명령은 없습니다.

### macOS launchd 예약

등록한 프로젝트의 절대 경로를 `PROJECT`에 지정하고 Skill Forge 소스 폴더에서 실행합니다.

```sh
PROJECT=/path/to/project
python3 scripts/launchd.py install --project "$PROJECT" --binary "$(command -v skill-forge)" --claude "$(command -v claude)"
python3 scripts/launchd.py start
python3 scripts/launchd.py status
```

`install`은 설정만 준비하고 `start`가 예약을 등록합니다. 기본 시각은 현지 04:15이며 `install`에 `--hour`와 `--minute`을 지정해 바꿀 수 있습니다. 예약은 지정한 프로젝트를 수집만 하고 자동 적용하지 않습니다.

| 명령 | 동작 |
| --- | --- |
| `python3 scripts/launchd.py run-now` | 등록된 작업의 수집을 요청합니다. |
| `python3 scripts/launchd.py stop` | 예약을 중지합니다. |
| `python3 scripts/launchd.py uninstall` | 예약 설정을 제거하고 학습 기록은 보존합니다. |

## Safety와 현재 한계

- `--dry-run`도 입력을 모델로 보냅니다. `--show-input`은 외부로 보내지 않지만 다음 `run`의 전송 목록이나 `--auto` 검사 입력을 그대로 보여주지는 않습니다.
- 가림은 패턴 검사이며 익명화를 보장하지 않습니다. 공유가 허용되지 않은 실제 세션, 프로젝트 지침, 비밀값을 보내지 마세요. 미리보기 출력도 주의해서 다루세요.
- 승인된 스킬은 해당 프로젝트의 `.claude/skills`와 `.agents/skills`에 링크됩니다. 전역 스킬은 만들지 않습니다.
- 실제 후보 품질과 하루 운영은 아직 확인하지 못했습니다. [검증 결과와 확인 방법](docs/v1-verification.md)을 참고하세요.

## Requirements

| 항목 | 용도 |
| --- | --- |
| Rust 안정판, Git | CLI 설치와 프로젝트 등록 |
| 로그인된 Claude CLI와 구독 | 모델 호출. 기본 모델은 Sonnet입니다. |
| macOS 또는 Linux | 모델 실행과 `list`, `promote`, `remove`. Windows에서는 지원하지 않습니다. |
| Python 3 | macOS launchd 예약과 관련 검사 |

`SKILL_FORGE_HOME`은 등록 정보와 작업 데이터의 위치를 바꾸며 기본값은 `~/.skill-forge/`입니다. `CLAUDE_CONFIG_DIR`은 읽을 Claude 자료의 위치를 바꾸며 기본값은 `~/.claude/`입니다. 모델 호출은 Claude CLI의 기본 로그인 계정을 사용합니다.

## Development

저장소 루트에서 검사합니다.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo check --locked --all-targets
cargo test --locked
```

현재 사용하는 CLI는 Rust입니다. `blood/`는 기존 동작 비교와 v2 검증용이며 `bash scripts/check-blood.sh`로 비교 검사합니다.
