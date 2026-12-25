# Smoke Todo

Windows에서 업무를 보드와 캘린더로 관리하고, 문서·화면 캡처·Excel 표를 업무에 연결하는 데스크톱 앱입니다. 검토에 사용한 자료를 증거로 고정하고 명세의 조건별로 검증 결과를 남길 수 있습니다. 업무 완료 여부는 검증 결과와 별도로 직접 결정합니다.

**0.2.6에서 기존 DB를 열면 형식이 v4로 변경됩니다.** v0.2.5로는 갱신된 DB를 열 수 없습니다. 이전 앱을 트레이에서 종료하고 백업한 다음, 빈 폴더에서 시작하거나 **이전 데이터 복사 후 열기**로 사본을 사용하세요.

[사용 안내](docs/USAGE.md) · [Excel 표와 증거](docs/EXCEL.md) · [명세와 검증기](docs/VERIFIERS.md)

## 소스에서 실행

Windows x64에서 Rust 안정 버전의 MSVC 도구 체인(`x86_64-pc-windows-msvc`), Visual Studio Build Tools의 **C++를 사용한 데스크톱 개발** 워크로드와 Windows SDK를 준비하세요. 프로젝트 루트에서 PowerShell로 실행합니다.

```powershell
cargo build --locked -p smoke-todo-gpui
cargo run --locked -p smoke-todo-gpui
```

1. **폴더 선택 → 열기 / 새로 만들기**로 워크스페이스를 엽니다. 기존 워크스페이스는 `data`가 들어 있는 상위 폴더입니다.
2. **업무 추가**에서 제목을 쓰고 `Tab`으로 내용 칸으로 이동한 뒤 **업무 저장**을 누릅니다. 보드에서는 카드를 끌어 상태를, 캘린더에서는 날짜를 바꿉니다.
3. 업무 상세의 **자료**에서 문서나 표를 연결하고 **명세 · 검증**에서 증거와 판정을 확인합니다. `Ctrl+K`로 빠른 실행을 엽니다.
4. 창을 닫아도 앱은 Windows 트레이에 남습니다. 완전히 끝내려면 트레이 메뉴에서 **종료**를 선택하세요.

업무와 설정은 로컬 SQLite에, 문서와 첨부 원본은 파일에 저장합니다. **설정 → 백업 만들기**로 백업하세요. 외부 Vault 원본과 별도로 내보낸 PNG는 따로 보관해야 합니다. 일반 업무 관리에는 AI나 Python이 필요 없습니다. [선택 기능과 데이터 전송 범위](docs/USAGE.md)를 확인한 뒤 외부 도구를 연결하세요. 검증기는 PC에서 실행되는 프로그램이므로 신뢰하는 것만 등록하세요.

## 구성과 테스트

- [native/](native/) — GPUI 화면, Windows 트레이·단축키·캡처
- [core/](core/) — 로컬 데이터, 업무·문서·Excel 이력, 백업과 검증기 CLI

```powershell
cargo test --locked -p smoke-todo-gpui
cargo test --locked -p smoke-todo-core
cargo build --locked -p smoke-todo-core --bin smoke-todo-verifier
```

기본 빌드 결과는 `target/debug/`에 생성됩니다. 검증기 CLI의 명령과 입출력은 [검증기 안내](docs/VERIFIERS.md)를 참고하세요.

## Windows x64 설치 파일 만들기

위 MSVC 환경에 Rust 1.100.0(표준 라이브러리 `COPYRIGHT-library.html` 포함), Node.js 22 이상, Python 3.11 이상, NSIS와 7-Zip을 준비하세요. `makensis`, `7z`, `python`이 `PATH`에 있어야 합니다.

```powershell
cargo fetch --locked
node scripts/build-native.mjs --candidate
```

`artifacts/candidates/`에 `smoke-todo-0.2.6-gpui-windows-x64-setup.exe`와 `latest.json`이 생성됩니다. 빌드는 게시하거나 설치하지 않습니다. `Get-FileHash`로 설치 파일은 `sha256`, 설치된 `smoke-todo.exe`는 `exeSha256`과 비교하세요. 업데이트 전에는 트레이에서 앱을 종료하세요.

## 라이선스와 고지

Smoke Todo가 자체 작성한 코드와 문서는 [Apache License 2.0](LICENSE)으로 제공합니다. 외부 코드·글꼴·아이콘 등의 조건은 [제3자 고지](THIRD_PARTY_NOTICES.txt)를 확인하세요. 동봉한 Smoke UI 0.1.0은 별도 구성품입니다. 자체 코드의 [라이선스](native/vendor/smoke-ui/LICENSE), [NOTICE](native/vendor/smoke-ui/NOTICE), [제3자 고지](native/vendor/smoke-ui/THIRD-PARTY.md)를 함께 확인하세요.

[Windows Rust 보충 고지](LICENSE-RUST-SUPPLEMENT.txt)에는 `fxhash`와 `mac`의 Apache-2.0 선택 근거, `seahash`의 MIT 원문, `selectors`의 MPL-2.0 전문과 [해당 버전 소스](https://static.crates.io/crates/selectors/selectors-0.31.0.crate) 안내가 있습니다. 재배포 시 `LICENSE`, `THIRD_PARTY_NOTICES.txt`와 보충 고지를 함께 제공하세요. `selectors`를 수정했다면 수정본 소스를 제공하고 안내도 변경해야 합니다.

설치 파일에는 [화면·셰이더 고지](LICENSE-GPUI-ASSETS.txt), `vendor/smoke-ui/`의 고지, Rust 표준 라이브러리 고지와 `THIRD-PARTY-RUST.txt`도 포함됩니다. MinGW 빌드는 런타임 고지를 추가합니다. 재배포 시 이 파일들을 함께 유지하세요. GPUI Kit의 원본 대조가 끝나지 않은 아이콘 12개는 Lucide 아이콘으로 대체합니다.

고지 초안을 만들려면 Python 3.11 이상에서 다음을 실행하세요. `--output`에는 소스 폴더 밖의 **아직 없는** 폴더를 지정합니다.

```powershell
cargo fetch --locked
python scripts/cargo_notices.py --package smoke-todo-gpui --pins scripts/license-pins.toml --require-normal-text --binary-notices --expect-lock (Get-Content scripts/reviewed-lock.sha256) --output ..\smoke-todo-notices
```

생성된 `evidence.json`에서 출처와 누락 항목을, `THIRD-PARTY-NOTICES.all.txt`와 `THIRD-PARTY-NOTICES.normal.txt`에서 전체 및 Windows x64 MSVC 일반 의존성의 후보 고지를 검토하세요. 이 초안은 기존 고지나 실제 배포 구성에 대한 검토를 대신하지 않습니다.

`--binary-notices`는 앱과 검증기의 Windows 일반 의존성과 [내장 코드 고지](LICENSE-RUST-EMBEDDED.txt)를 대상으로 설치용 `THIRD-PARTY-RUST.txt`를 별도로 만듭니다. `Cargo.lock` 변경 시 의존성과 고지를 검토한 후에만 [기준 SHA-256](scripts/reviewed-lock.sha256)을 갱신하세요. 감사 자료와 초안은 배포하지 마세요.

`bundled-review`는 배포 패키지에서 직접 찾은 원문이 아니라 [고정한 해시](scripts/license-pins.toml)와 일치하는 보충 고지입니다. `--require-normal-text`는 대상 일반 의존성, `--require-text`는 전체 의존성에 원문 후보가 하나라도 없으면 1로 종료합니다. 수집 오류나 보충 고지 해시 불일치는 2입니다. MinGW는 `--target x86_64-pc-windows-gnu`와 다른 출력 폴더를 사용하세요.
