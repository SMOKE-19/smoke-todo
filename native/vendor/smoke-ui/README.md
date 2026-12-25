# smoke-ui 0.1.0

GPUI Kit `=0.13.0`으로 데스크톱 창, 목록과 상세 패널을 구성하는 Rust 라이브러리입니다. Rust 1.100 이상(edition 2024)이 필요합니다. 데이터 저장, 전역 단축키, IPC나 별도 실행 프로세스는 제공하지 않습니다.

## 앱에 연결하기

앱 폴더와 `smoke-ui` 소스 저장소가 같은 상위 폴더에 있다면 앱의 `Cargo.toml`에 다음 의존성을 추가하세요. `path`는 이 매니페스트를 기준으로 실제 소스 위치에 맞춥니다.

```toml
[dependencies]
smoke-ui = { version = "=0.1.0", path = "../smoke-ui/crates/smoke-ui" }
```

`cargo xtask new-app`으로 만든 앱은 이미 `path = "vendor/smoke-ui"`를 사용합니다. 경로 의존성은 해당 폴더의 변경을 바로 반영하므로 버전과 앱의 `Cargo.lock`뿐 아니라 검토한 소스도 함께 보관하세요. Git 의존성으로 연결할 때는 `rev`에 검토한 커밋의 전체 SHA를 지정합니다.

## 화면 구성

- `smoke_ui::kit`의 `application`으로 시작해 `init`을 호출한 뒤 `theme::neutral`로 Kit 기본 테마를 쓰거나 `theme::apply`로 앱 팔레트를 적용합니다. `shell::AppId::open`으로 창을 엽니다.
- `shell::frame`에 탐색·상단·본문·상태 요소를 넘기고 `shell::split`으로 목록과 상세 패널을 조합합니다. `components`는 속성 행, 상태 배지와 도구 모음을 제공합니다. 편집기와 구독은 앱의 뷰에 보관하세요.
- `layout::Layout::parse`는 버전 1 JSON의 `density`(`regular` 또는 `compact`), `card`와 `inspector`의 행별 필드 ID를 검사합니다. 영역마다 허용할 ID를 지정하고, 읽기 실패 시 직전의 정상 배치를 유지하세요. 필수 정보는 숨길 수 있는 필드 목록 밖에 표시합니다.
- `commands::Commands`로 메뉴와 키에 같은 액션을 연결하고 `commands::Generation`으로 취소되거나 뒤처진 요청의 결과를 무시합니다. 편집·IME 조합 상태 전달과 실제 작업 중단은 앱이 담당합니다.

## 예제와 확인

다음 명령은 `smoke-ui` **소스 저장소 루트**에서 실행합니다. 예제 창을 열려면 데스크톱 세션이 필요합니다.

```sh
cargo test --locked -p smoke-ui
cargo run --locked -p smoke-ui --example minimal
cargo run --locked -p smoke-ui --example form
```

## 라이선스

SMOKE UI 자체 소스와 문서·예제는 [Apache-2.0](LICENSE)입니다. 수정본을 재배포할 때는 변경 사실을 표시하고 관련 저작권·고지를 보존하세요. 소스 묶음과 로컬 `.crate`에는 원문과 [NOTICE](NOTICE), [THIRD-PARTY.md](THIRD-PARTY.md), [의존성 Apache 원문](LICENSE-APACHE-DEPENDENCIES), [아이콘 원문](LICENSE-LUCIDE)을 함께 둡니다.

레지스트리 발행(`publish = false`)과 바이너리 재배포는 보류합니다. 제3자 의존성과 내장 자산은 별도 조건을 따르므로 실제 빌드 구성에 맞는 원문과 고지를 따로 확인해야 합니다.
