# Smoke Todo 명세·검증 플러그인 v1

## 사용 시작

업무 상세의 **명세 및 검증**을 연다.

1. **검증기 폴더 등록**으로 `verifier.json`이 있는 디렉터리를 등록한다.
2. **증거 파일 경로 추가**로 검사할 원본을 스냅샷으로 보존하거나, 업무에서 고정한 Excel 증거 ID를 확인한다.
3. 명세 수정안에 수행 조건, 검증기 버전, 파라미터, `입력 이름 → 증거 ID`를 지정한다.
4. **새 명세 버전 저장** 후 해당 버전의 **v번호 채택**을 누른다.
5. 채택 명세의 조건 ID 옆 **실행**을 누른다.

업무의 `DONE`은 사용자의 수행 완료 기록이다. 검증 결과는 별도로 기록하며, `FAIL`·`UNKNOWN`·실행 오류가 업무 상태를 자동으로 변경하지 않는다. 조건이 없거나 검증기가 미구현인 업무는 검증 완료로 간주하지 않는다.

## 현장에서 OpenCode로 검증기 작성

**검증기 예제 생성**에서 `directory`에 새로 만들 폴더를, `interpreter`에 현재 호스트의 Python 실행 파일을 절대 경로로 지정한다. 생성된 `AGENTS.md`와 스키마를 OpenCode에 전달하여 구현을 수정한다. 이미 등록한 버전의 코드를 바꿀 때는 `version`을 올려 다시 등록한다.

플러그인은 프로세스로 실행한다. v1의 런타임은 다음과 같다.

- `native`: 현재 호스트에서 실행 가능한 바이너리
- `python`: 명시적으로 지정한 절대 경로의 Python 인터프리터

Python은 앱 자체의 필수 의존성이 아니다. 검증 중 의존성을 자동 설치하지 않는다. WSL 자동 라우팅은 검증 플러그인 v1에 포함하지 않는다. OC 검색의 WSL 설정과 검증 런타임은 별도다.

등록된 파일을 앱 자산 저장소로 복사하고 패키지 해시를 고정한다. 실행 전후 패키지 해시를 검사한다. Python 패키지 환경은 작성자가 준비하며, 필요한 의존성 잠금 파일을 플러그인에 포함한다. 실행 기록에는 OS·아키텍처·인터프리터 경로와 실행 파일 해시를 남기지만, 외부 가상환경 전체를 보존하는 것은 아니다.

### 파일 구성

```text
my-verifier/
├── verifier.json
├── input.schema.json
├── main.py
└── AGENTS.md
```

```json
{
  "protocol_version": 1,
  "id": "file-size-check",
  "version": "1.0.0",
  "runtime": "python",
  "interpreter": "C:\\Python\\python.exe",
  "entrypoint": "main.py",
  "args": [],
  "input_schema": "input.schema.json",
  "timeout_seconds": 30
}
```

`interpreter`는 실제 환경에 맞춰 지정한다. `native`에서는 생략하고 `entrypoint`에 실행 파일을 지정한다. 진입점·스키마는 플러그인 내부 상대 경로여야 하며 심볼릭 링크는 허용하지 않는다.

파라미터용 JSON Schema는 로컬 참조만 지원한다. 네트워크 스키마를 자동으로 가져오지 않는다.

## 프로토콜

정식 계약:

- [플러그인 manifest](../core/protocol/verifier.schema.json)
- [검증 요청](../core/protocol/request.schema.json)
- [검증 보고서](../core/protocol/report.schema.json)
- [명세](../core/protocol/specification.schema.json)
- [Python 예제](../core/protocol/example.py)

플러그인은 stdin에서 UTF-8 JSON 요청 하나를 읽고 stdout으로 JSON 보고서 하나를 반환한다. 로그는 stderr로 출력한다. 앱이 발급한 `run_id`를 그대로 반환해야 한다.

요청의 `inputs`에는 증거 ID, 실행용 복사본 경로, SHA-256이 들어간다. 원본 작업 파일을 직접 검사하지 않는다. 입력 파일을 수정하면 결과는 실행 오류로 처리된다. 생성 파일은 `output_dir` 아래에 쓰고 보고서 `artifacts`에 상대 경로로 나열한다.

```json
{
  "protocol_version": 1,
  "run_id": "요청에서 받은 실행 ID",
  "verdict": "PASS",
  "summary": "파일 크기가 기준 이상입니다.",
  "observations": {"size_bytes": 128},
  "findings": [],
  "artifacts": []
}
```

| 출력 또는 종료 | 처리 |
|---|---|
| 종료 코드 0 + 유효한 `PASS` | 조건 충족 |
| 종료 코드 0 + 유효한 `FAIL` | 조건 미충족, 실행 자체는 정상 |
| 종료 코드 0 + 유효한 `UNKNOWN` | 증거 부족 등으로 판단 불가 |
| 비정상 종료 | 실행 오류, 출력한 PASS도 채택하지 않음 |
| 잘못된 JSON·다른 실행 ID·지원하지 않는 필드 | 프로토콜 오류 |
| 시간 초과·출력 한도 초과 | 실행 중지 및 오류 |
| 사용자 취소 | 취소 기록 |
| 앱 종료 중 실행 중단 | 다음 실행 시 INTERRUPTED 기록, 자동 재실행하지 않음 |

검증은 기존 단일 작업 큐에서 순서대로 실행한다. 같은 Job·조건에는 대기/실행 중인 요청 하나만 허용한다. 재시도는 새 실행 이력을 만든다. 결과는 업무 상태를 바꾸지 않는다.

v1 한도:

- 실행 시간: manifest에서 1~3,600초
- stdout 및 stderr: 각각 1 MiB까지 수집
- DB에 저장하는 stderr: 최대 65,536자
- 등록 패키지: 128 MiB, 파일 1,000개, 깊이 16 미만
- 개별 증거: 1 GiB
- 보고서 산출물: 최대 20개, 총 64 MiB
- 작업 체크포인트: 현재 패키지와 동일한 파일 수·크기 한도 적용

취소·종료 시 Unix 프로세스 그룹 또는 Windows Job Object로 자식 프로세스도 정리한다. 별도 프로세스는 운영상 분리이며, 플러그인의 파일·네트워크 접근을 가상화하는 샌드박스는 아니다.

## 검증기 개발 CLI

소스에서 빌드:

```sh
cargo build --locked -p smoke-todo-core --bin smoke-todo-verifier
target/debug/smoke-todo-verifier --help
```

Windows 설치 파일에는 `tools/smoke-todo-verifier.exe`와 `verifier-protocol/` 스키마가 함께 포함된다. 설치 디렉터리에서 실행한다.

```powershell
.\tools\smoke-todo-verifier.exe --help
.\tools\smoke-todo-verifier.exe init C:\work\my-verifier --python C:\Python\python.exe
.\tools\smoke-todo-verifier.exe validate-plugin C:\work\my-verifier
.\tools\smoke-todo-verifier.exe validate-request C:\work\my-verifier C:\work\request.json
.\tools\smoke-todo-verifier.exe run C:\work\my-verifier C:\work\request.json --output C:\work\new-run
.\tools\smoke-todo-verifier.exe validate-report C:\work\request.json C:\work\report.json
```

- `init`은 존재하지 않는 새 디렉터리를 생성한다.
- `run --output`은 새 실행 디렉터리를 생성하고 그 아래 `outputs/`를 사용한다. 요청의 `output_dir`는 이 경로로 대체한다.
- `run`의 stdout은 `report`, `error`, 실행 시간·환경·로그를 담은 실행 결과 JSON이다. `validate-report`에는 이 전체 결과가 아니라 내부 `report` 객체를 파일로 저장해 전달한다.
- 종료 코드 0은 CLI 작업 또는 검증 실행이 정상 수행되었다는 뜻이다. 업무 결과의 성공을 뜻하지 않는다.
- 알 수 없는 명령·잘못된 인자·검증/프로토콜/런타임 오류는 종료 코드 1이다.
- `schema manifest|request|report|specification`은 해당 JSON Schema를 출력한다.
- `example`은 stdin 요청을 처리하는 native 예제다. 이 실행 파일을 플러그인 폴더로 복사하고 `args: ["example"]`로 등록하면 Python 없이 파일 크기 검사를 실행할 수 있다.

요청 파일에는 정식 요청 스키마의 모든 필드를 제공한다. `params`는 플러그인 파라미터 스키마와 일치해야 하고, 입력 경로는 실제 파일과 SHA-256을 가리켜야 한다. 앱이 발급하지 않은 fixture ID는 CLI 로컬 실행에 사용할 수 있지만 앱의 검증 이력에 자동으로 들어가지는 않는다.

## 명세 버전과 현재 작업 파일

DB는 처음부터 Job ID·관계·업무 상태·명세 버전·검증 이력의 원본이다.

**작업 폴더 준비**는 앱 데이터의 `workspaces/<Job ID>/`에 다음 파일을 만든다.

```text
job.yaml
notes.md
AGENTS.md
inputs/
outputs/
```

`job.yaml`은 `workspace_version`, `job_id`, `base_spec_revision_id`, `specification`을 가진다. 사용자나 OpenCode는 `specification`을 수정하고 앱에서 **파일 수정안 가져오기 → 저장한 버전 채택**으로 반영한다.

- 메모·업무 상세 편집은 채택 명세를 바꾸지 않는다.
- 새 버전 저장도 기존 Job의 명세 참조를 바꾸지 않는다.
- 명세를 명시적으로 채택하면 이후 검증은 새 버전을 사용한다.
- 과거 검증은 과거 버전 기록으로 보존되며 새 명세의 결과로 표시하지 않는다.
- 수정 감지는 해당 명세 화면의 갱신 시 수행한다. 전체 작업 디렉터리를 상시 재검색하지 않는다.

완료 시 백그라운드에서 파일 체크포인트를 생성한다. 완료 선언과 체크포인트 성공은 별개이며, 파일이 검사 도중 변경되거나 한도를 넘으면 작업 상태 화면에 오류를 표시한다. 원본 파일은 자동 삭제하지 않는다.

**완료 작업 폴더 보관**은 완료·취소·보관 업무에만 사용할 수 있다. 작업 파일을 콘텐츠 해시 기반 증거 저장소에 보존하고 파일 목록을 DB에 기록한 뒤 활성 작업 디렉터리를 제거한다. **작업 폴더 준비**로 마지막 체크포인트를 복원할 수 있다. 정리 도중 중단된 경우 다음 시작 시 저널로 복구한다.

큰 증거는 파일 저장소에, 명세·검증 결과·해시·체크포인트 목록은 SQLite에 저장한다. 백업에는 등록 플러그인, 증거, 체크포인트와 아직 가져오지 않은 작업 파일도 포함된다. 인터프리터·외부 가상환경 자체는 백업하지 않는다.

## 상시 상위 Job

`lifecycle`은 `finite` 또는 `persistent`다.

- `finite`: 종료 가능한 개별 수행
- `persistent`: 하위 실행 Job을 계속 축적하는 상시 관리 대상

`persistent`의 하위 업무가 끝나도 상위를 자동 완료하지 않는다. 상위 자체의 명시적 종료는 가능하다. 반복 수행은 같은 Job을 재활용하기보다 새로운 하위 Job으로 기록한다.

`required_child`는 상위 종료를 검토할 때 필수로 보는 하위 업무 여부다. 필수 하위 업무의 미완료 개수를 표시하되, 상위 상태를 자동 변경하지 않는다.

## 저장소 개발 검증

```sh
cargo test --locked -p smoke-todo-core
cargo clippy --locked -p smoke-todo-core --all-targets -- -D warnings
npm run check
npm test
npm run build
```

디버그 실행 파일을 복사하는 플러그인 테스트는 임시 저장소 공간을 사용한다. 임시 공간 할당량이 작은 환경에서는 충분한 공간의 `TMPDIR`를 지정한다.

검증 테스트는 명세 고정, 부정적 결과와 업무 상태의 독립성, 프로토콜 오류, 취소·시간 초과, 버전 재등록 거부, DB 이전, 백업, 작업 폴더 정리와 복구를 다룬다.
