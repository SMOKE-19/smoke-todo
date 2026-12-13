# Smoke Todo

Windows용 업무 관리 앱입니다. 업무를 한 번 등록하면 보드에서 상태를 바꾸고, 달력에서 예정일을 정하고, 같은 업무에 Excel 표와 검증 기록을 남길 수 있습니다. Rust와 GPUI로 만들었으며 업무 데이터는 로컬 SQLite와 파일에 저장합니다.

[Windows x64 설치 파일 받기](https://github.com/SMOKE-19/smoke-todo/releases/latest) · [업데이트 CMD 받기](https://github.com/SMOKE-19/smoke-todo/releases/latest/download/Update-SmokeTodo.cmd)

## Dark Forest Green · R02

![실제 GPUI 보드와 프로젝트별 업무 카드](docs/r02/media/board.webp)

보드에서 카드를 선택하면 오른쪽에 업무 속성과 검증 결과가 표시됩니다. **Esc**로 닫거나 **업무 상세 열기**로 이동하세요. 완료·취소·보관 업무는 보드 상단에서 표시할 수 있습니다. **Ctrl+K**로 검색과 빠른 실행을 열고, 오른쪽 위에서 밝은 테마로 바꿀 수 있습니다.

[화면별 설계와 사용법](docs/r02/DESIGN.md) · [R02 실측 결과와 미확인 항목](docs/r02/UX-CHECKLIST.md)

## Windows 11에서 실제로 사용하기

아래 GIF는 R02 적용 전 **Smoke Todo 0.2.0**을 Windows 11 VM에서 촬영했습니다. 예제 업무를 사용했고, 원은 마우스 위치와 누름을 표시합니다. 현재 화면에서는 표 복사 버튼이 **서식 복사**, 영역 저장 버튼이 **캡처 저장**으로 표시됩니다.

### 1. 업무를 등록하고 날짜 정하기

`주간 리포트 검토`를 등록합니다. 제목에서 **Tab**을 눌러 내용을 작성하고 **YAML 편집**으로 같은 초안을 확인한 뒤 저장합니다. 보드에서 **미분류 → 실행 예정**으로 옮기고, 달력에서 **미배정 업무**를 날짜 위에 놓습니다.

![업무 입력, YAML 전환, 저장, 보드 상태 변경과 달력 날짜 배정](docs/media/task-workflow.gif)

### 2. 업무에 Excel 표 붙여넣기

Excel에서 복사한 범위를 **주간 리포트 검토 → Excel 표 붙여넣기**로 추가합니다. 업무 상세에 나타난 표 제목을 누르면 미리보기와 버전 목록이 열립니다.

![Excel 표를 업무에 첨부하고 미리보기에서 상세 화면 열기](docs/media/excel-preview.gif)

### 3. 검토에 사용한 표를 남기고 수치 갱신하기

**서식 있는 HTML 복사**로 표를 Excel에 다시 붙여넣을 수 있습니다. **이 버전을 증거로 고정**한 뒤 수정된 범위를 복사하고 **이력 남기고 교체**를 누릅니다. 이번 주 방문자 수가 14,230명에서 15,230명으로 바뀌어도 검토에 사용한 v1은 별도 증거로 남습니다.

![Excel 표의 서식 복사, v1 증거 고정, 확정 수치로 v2 생성](docs/media/excel-versions.gif)

Excel 16.0의 새 시트에 붙여넣어 셀 값과 병합, 채우기, 굵게, 테두리, 숫자 서식, 음수를 대조했습니다. v2로 교체한 뒤에도 v1을 선택해 복사하면 원래 수치인 14,230명이 붙여넣어졌습니다.

### 4. 고정한 증거로 검증하기

**명세 및 검증**에서 채택한 명세의 조건을 실행합니다. 예제 검증기는 고정한 표의 HTML 파일 크기만 검사합니다. 4,302바이트 파일에 최소 1바이트를 요구하면 `PASS`, 4,303바이트를 요구하면 `FAIL`, 파일을 지정하지 않으면 `UNKNOWN`입니다. 세 결과가 기록된 뒤에도 업무는 **실행 예정**입니다.

![같은 명세의 조건 세 개를 실행하고 업무 상세에서 TODO 상태 확인](docs/media/spec-checks.gif)

### 5. 화면에서 필요한 부분만 저장하기

**Ctrl+Alt+S**를 누른 뒤 미리보기에서 필요한 영역을 드래그하고 **적용**을 누릅니다. 아래 예제는 1280×800 테스트 화면의 가운데 640×400만 잘라 캡처함에 저장합니다.

![미리보기에서 가운데 두 색상 영역을 선택하고 픽셀 좌표를 확인해 저장](docs/media/capture-area.gif)

[Windows 실기 검증표](docs/WINDOWS-GPUI-CHECKLIST.md)에서 각 촬영의 확인 방법, 백업·복원과 업데이트 결과, 추가로 확인할 항목을 볼 수 있습니다.

## 실행

Windows에 설치한 뒤 시작 메뉴에서 **Smoke Todo**를 엽니다. 창을 닫으면 트레이에 남습니다. 완전히 종료하려면 트레이 메뉴의 **종료**를 선택하세요.

### 업데이트

1. 작업을 저장하고 트레이 메뉴에서 **종료**를 선택하세요.
2. 시작 메뉴의 **Smoke Todo 업데이트**를 실행하거나 [Update-SmokeTodo.cmd](https://github.com/SMOKE-19/smoke-todo/releases/latest/download/Update-SmokeTodo.cmd)를 내려받아 더블클릭하세요.
3. 설치에 성공하면 창이 자동으로 닫힙니다. 시작 메뉴에서 앱을 다시 여세요.

이미 같은 버전이 설치되어 있으면 설치 파일을 받지 않고 `already installed` 오류를 표시합니다. 오류가 나면 키를 누를 때까지 창이 열려 있습니다. 더 오래된 버전으로 자동 전환하지 않습니다.

0.2.0 이하에서 전환할 때는 위 링크의 새 CMD나 최신 설치 파일을 한 번 실행하세요. 설치하면 시작 메뉴의 업데이트 명령도 바뀝니다. 별도 폴더에 복사해 둔 이전 CMD는 새 파일로 교체하세요.

[CMD 소스](scripts/Update-SmokeTodo.cmd)는 GitHub Releases에서 최신 정식 버전의 `latest.json`을 읽고 해당 태그의 설치 파일을 받습니다. 설치 전에는 설치 파일을, 설치 후에는 앱 실행 파일을 SHA-256으로 확인합니다. 앱 자체는 시작할 때 업데이트를 확인하지 않습니다.

| 작업 | 기본 단축키 |
|---|---|
| 업무 추가 / 업무 보드 | `Ctrl+Alt+T` / `Ctrl+Alt+B` |
| 통합 검색 / 빠른 실행 | `Ctrl+Alt+F` / `Ctrl+Alt+K` |
| 화면 캡처 / 빠른 메모 | `Ctrl+Alt+S` / `Ctrl+Alt+N` |
| 작성 중 관련 자료 검색 | `Ctrl+1` |

관련 자료 검색은 OpenCode가 설정되어 있을 때 사용합니다. 제목·내용 또는 선택한 문구로 검색하고, 직접 선택한 자료만 초안에 추가합니다. 검증기는 업무가 채택한 명세를 기준으로 실행합니다. 업무 완료와 검증 결과는 별도로 기록됩니다.

## 소스에서 실행하기

Rust 개발 환경에서 프로젝트 루트의 `cargo run --locked -p smoke-todo-gpui`로 실행합니다. Windows 개발 빌드에는 MSVC와 Windows SDK가 필요합니다. `SMOKE_TODO_DATA`를 새 폴더로 지정하면 기존 데이터와 분리해 시험할 수 있습니다.

### Windows 릴리스 수동 빌드

1. `package.json`과 `native/Cargo.toml`의 버전을 함께 올리고 `Cargo.lock`을 갱신합니다. 설치된 버전과 비교하므로 같은 버전의 파일을 바꿔 배포하지 않습니다.
2. Windows에서 Node.js, NSIS, Rust MSVC와 Windows SDK를 준비한 뒤 `npm run desktop:build -- --candidate`를 실행합니다. MinGW·NSIS·D3D11 셰이더가 준비된 Linux에서는 `npm run desktop:build:windows -- --candidate`를 사용합니다.
3. `artifacts/candidates/`에서 해당 버전의 `smoke-todo-<버전>-gpui-windows-x64-setup.exe`, `latest.json`, `Update-SmokeTodo.cmd` 세 파일을 확인합니다. PowerShell의 `Get-FileHash`로 설치 파일과 설치된 `smoke-todo.exe`를 각각 `sha256`, `exeSha256`과 대조합니다.
4. 빌드한 커밋을 대상으로 GitHub Releases에 `v<버전>` 초안을 만들고 세 파일을 원래 이름으로 첨부한 뒤 최신 정식 릴리스로 게시합니다. 빌드와 업로드는 모두 수동으로 진행합니다.

### 프로젝트 구성

- [native/](native/) — GPUI 화면, Windows 트레이·단축키, 설치 프로그램
- [core/](core/) — SQLite 저장소, 업무 이력, Excel 자산, 검증기와 백업
- [Excel 사용법](docs/EXCEL.md) · [명세와 검증기](docs/VERIFIERS.md)
