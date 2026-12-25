# 명세와 검증기 v1

업무 상세의 **명세 · 검증**에서 검사할 조건과 증거를 정하고 실행 이력을 확인합니다. 업무 완료(`DONE`)와 검증 통과(`PASS`)는 별개입니다. 검증을 실행해도 업무 상태는 바뀌지 않습니다.

**신뢰하는 검증기만 등록하고 실행하세요.** 검증기는 별도 프로세스이지만 샌드박스가 아닙니다. 실행 계정의 파일과 네트워크에 접근할 수 있습니다. 플러그인, 인터프리터, 의존성과 백업의 출처를 확인하세요. 해시 검사는 등록 후 변경 여부를 확인할 뿐 코드의 안전성을 보증하지 않습니다.

## 예제: 첨부한 표가 비어 있지 않은지 확인하기

1. **검증기 · 증거 추가 · 작업 폴더 관리 → 검증기 예제 생성**을 엽니다. `directory`에는 아직 없는 폴더, `interpreter`에는 이 PC의 Python 실행 파일을 절대 경로로 입력합니다. 생성된 [Python 예제](../core/protocol/example.py)는 파일 크기만 검사하며 표의 값이나 서식을 판단하지 않습니다.
2. **검증기 폴더 등록**에서 생성된 `verifier.json`이 들어 있는 폴더를 등록합니다.
3. 업무에서 [Excel 표의 검토 버전을 증거로 고정](EXCEL.md)합니다. 다른 파일은 **증거 파일 경로 추가**로 사본을 보존할 수 있습니다. **증거 및 실행 이력**에서 원하는 파일(예: `Excel v1 · table.html`)의 **증거 ID 복사**를 누릅니다.
4. **새 명세 버전 저장**에서 기존 명세의 `acceptance`에 아래 조건을 추가합니다. `file` 값은 이 업무에서 복사한 실제 증거 ID로 바꾸세요. 같은 명세 안에서 조건 ID는 중복할 수 없습니다.

```yaml
acceptance:
  - id: file-present
    description: 검토한 표의 HTML 파일이 비어 있지 않다
    required: true
    verifier: {id: file-size-check, version: '1.0.0'}
    params: {min_bytes: 1}
    inputs:
      file: '복사한 증거 ID'
```

5. 저장한 버전의 **v번호 채택**을 누른 뒤 조건 옆 **실행**을 선택합니다. 저장만 해서는 채택 명세가 바뀌지 않습니다. 파일 크기가 1바이트 이상이면 `PASS`, 0바이트이면 `FAIL`입니다. `inputs: {}`로 `file`을 생략하면 이 예제는 `UNKNOWN`을 반환합니다. 잘못된 증거 ID는 실행을 요청할 수 없습니다.

## 현재 판정과 과거 이력

- 채택한 명세의 조건별로 가장 최근 실행 요청을 봅니다. 새 요청이 들어오면 이전 결과는 과거 이력에만 남습니다. 다른 명세의 결과를 이어받지 않으며 시간만 지나서 만료되지는 않습니다.
- 검증기가 없으면 **미설정**, 설정하고 실행한 적이 없으면 **미실행**입니다. 조건이 없거나 판정 불가(`UNKNOWN`)인 경우를 통과로 보지 않습니다.
- 한 업무의 같은 조건에는 대기·실행 중인 요청을 하나만 둘 수 있습니다. **실행 취소** 후 재시도하면 별도 이력이 생깁니다. 실행 중 앱이 중단되면 다음 시작 시 `INTERRUPTED`로 기록하고 해당 실행을 자동으로 반복하지 않습니다.
- 오류·취소·시간 초과 또는 고정 증거 불일치 시 재확인이 필요합니다. 고정한 파일을 읽을 수 있는지 확인하세요. 작업용 표를 교체하거나 최신 문서를 편집해도 기존 증거는 바뀌지 않습니다. 새 자료를 검사하려면 새 증거 ID로 명세를 저장하고 채택하세요.

## 검증기 패키지

`verifier.json` 예시입니다. `interpreter`는 실제 경로로 바꾸세요.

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

- `python`은 현재 운영체제에서 실행 가능한 Python의 절대 경로가 필요합니다. 필요한 패키지를 미리 준비하세요. 앱은 의존성을 자동 설치하거나 WSL로 전환하지 않습니다. `native`는 `interpreter`를 생략하고 `entrypoint`에 실행 파일을 지정합니다.
- `entrypoint`와 `input_schema`는 패키지 내부의 상대 경로입니다. 경로 구분자는 `/`를 쓰고 심볼릭 링크는 사용하지 마세요. `input_schema`는 요청의 `params`를 검사하며 `#`로 시작하는 문서 내부 참조만 지원합니다.
- 앱은 등록한 패키지를 복사하고 실행 전후 해시를 대조합니다. 수정한 패키지는 `version`을 올려 다시 등록한 뒤 명세에서도 버전을 바꾸세요. 외부 인터프리터와 가상환경은 앱 백업에 포함되지 않습니다.

## 요청과 보고서

[플러그인 선언](../core/protocol/verifier.schema.json) · [요청](../core/protocol/request.schema.json) · [보고서](../core/protocol/report.schema.json) · [명세](../core/protocol/specification.schema.json)

표준 입력에서 UTF-8 JSON 요청 하나를 읽고 표준 출력에 JSON 보고서 하나만 씁니다. 로그는 표준 오류로 보냅니다. 요청의 `run_id`를 그대로 반환하세요. 보고서 예시:

```json
{
  "protocol_version": 1,
  "run_id": "run-1",
  "verdict": "PASS",
  "summary": "파일 크기가 기준 이상입니다.",
  "observations": {"size_bytes": 128},
  "findings": [],
  "artifacts": []
}
```

명세의 `inputs`는 입력 이름과 증거 ID의 대응표입니다. 반면 실행 요청의 각 입력은 `evidence_id`, `path`, `sha256`을 가집니다. 앱에서 실행하면 `path`는 실행용 사본입니다. 입력은 수정하지 말고 산출물은 `output_dir` 아래에 생성한 뒤 `artifacts`에 상대 경로 `path`와 제목 `title`을 기록하세요.

정상 종료와 유효한 보고서가 모두 필요합니다. `PASS`는 충족, `FAIL`은 미충족, `UNKNOWN`은 판단 불가입니다. 비정상 종료, 잘못된 JSON, 실행 ID 불일치, 입력 변경, 시간·출력 한도 초과는 판정이 아니라 오류입니다.

| 항목 | 한도 |
|---|---|
| 실행 시간 | `timeout_seconds` 1~3,600초 |
| 표준 출력·표준 오류 | 각각 1 MiB, 앱에 저장하는 표준 오류는 최대 65,536자 |
| 등록 패키지 | 128 MiB, 파일 1,000개, 하위 폴더 깊이 16 미만 |
| 개별 증거 | 1 GiB |
| 보고서 산출물 | 최대 20개, 합계 64 MiB |

## 소스에서 검증기 CLI 사용하기

[빌드 환경](../README.md)에서 프로젝트 루트를 기준으로 실행합니다. 첫 두 명령만으로 도움말을 볼 수 있습니다.

```powershell
cargo build --locked -p smoke-todo-core --bin smoke-todo-verifier
.\target\debug\smoke-todo-verifier.exe --help
```

아래는 Python 예제 패키지를 만드는 순서입니다. `$work`는 소스와 별도의 작업 경로로 바꾸세요. `python`은 실제로 사용할 Python 실행 파일이어야 합니다.

```powershell
$cli = '.\target\debug\smoke-todo-verifier.exe'
$work = 'C:\work\verify'
& $cli init "$work\my-verifier" --python (Get-Command python.exe).Source
& $cli validate-plugin "$work\my-verifier"
& $cli schema request
```

[요청 스키마](../core/protocol/request.schema.json)에 맞춰 `$work\request.json`을 UTF-8로 준비하세요. 예제의 경우 아래처럼 입력을 생략하면 파일 없이 `UNKNOWN` 응답을 확인할 수 있습니다.

```json
{
  "protocol_version": 1, "run_id": "run-1", "job_id": "job-1",
  "spec_revision_id": "spec-1", "check_id": "file-present",
  "inputs": {}, "params": {"min_bytes": 1}, "output_dir": "outputs"
}
```

```powershell
& $cli validate-request "$work\my-verifier" "$work\request.json"
& $cli run "$work\my-verifier" "$work\request.json" --output "$work\run-1"
```

- `init`과 `run --output`에는 아직 없는 폴더를 지정합니다. `run`은 `output_dir`를 새 실행 폴더 아래 `outputs/`로 대체합니다. 앱과 달리 CLI는 요청의 입력 파일을 직접 사용합니다. 실제 검사에는 원본 대신 사본의 절대 경로와 일치하는 SHA-256을 넣으세요.
- `run`은 보고서와 오류, 실행 시간·환경·로그가 담긴 JSON을 출력합니다. `report` 객체만 UTF-8 `report.json`으로 저장하면 `& $cli validate-report "$work\request.json" "$work\report.json"`으로 형식과 실행 ID를 확인할 수 있습니다.
- 종료 코드 `0`은 정상 실행을 뜻하며 `FAIL`과 `UNKNOWN`도 포함합니다. 인자·검증·프로토콜·실행 오류는 `1`입니다. CLI 실행은 앱의 업무 상태나 검증 이력에 반영되지 않습니다.
- `schema manifest|request|report|specification`으로 각 스키마를 출력할 수 있습니다. Python 없이 같은 크기 검사를 하려면 실행 파일을 플러그인 폴더에 복사하고 `runtime`을 `native`, `entrypoint`를 `smoke-todo-verifier.exe`, `args`를 `["example"]`로 지정하세요.

## 명세 수정안과 작업 폴더

**작업 폴더 준비**는 `data/workspaces/<업무 ID>/`에 `job.yaml`, `notes.md`, `AGENTS.md`, `inputs/`, `outputs/`를 준비합니다. `job.yaml`의 `workspace_version`, `job_id`, `base_spec_revision_id`는 그대로 두고 `specification`만 편집하세요. **파일 수정안 가져오기**로 새 버전을 만들고 명시적으로 채택해야 이후 검사에 적용됩니다. 업무 설명이나 메모만 바꾸면 검사 기준은 그대로입니다.

**체크포인트 저장**으로 현재 작업 파일을 보존할 수 있습니다. 완료 시점의 자동 체크포인트에 실패해도 완료 기록은 별개이므로 **작업 상태**에서 오류를 확인하세요. 완료·취소·보관 업무에서 **완료 작업 폴더 보관**을 누르면 파일을 보존한 뒤 활성 폴더가 제거됩니다. **작업 폴더 준비**로 마지막 체크포인트를 복원할 수 있습니다. [앱 백업](USAGE.md)에는 체크포인트와 아직 가져오지 않은 작업 파일도 포함됩니다.
