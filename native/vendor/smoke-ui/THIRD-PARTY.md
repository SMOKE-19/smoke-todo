# smoke-ui 0.1.0 출처와 배포 조건

**자체 저작물은 [Apache-2.0](LICENSE)이다.** 라이브러리·도구·예제·갤러리·문서·스킬·템플릿과 이들이 제공하는 생성 소스에 적용한다. 제3자 자료와 앱 작성자가 별도로 추가한 코드·데이터에 이 결정을 확대하지 않는다. 이 문서는 공개 소스의 출처표다. 소스 공개와 패키지 발행은 별개이며, **바이너리 재배포는 별도 검토가 끝날 때까지 보류**한다.

## 소스에 직접 포함하는 자료

저장소 루트, `crates/smoke-ui`, 패키지 `.crate`, 새 앱 루트와 `vendor/smoke-ui`에는 [LICENSE](LICENSE), [NOTICE](NOTICE), 이 문서, [LICENSE-APACHE-DEPENDENCIES](LICENSE-APACHE-DEPENDENCIES), [LICENSE-LUCIDE](LICENSE-LUCIDE)를 같은 내용으로 유지한다. Apache-2.0 저작물을 재배포할 때는 라이선스 전문과 적용되는 저작권·귀속 고지를 보존하고 수정한 파일에 변경 사실을 명시한다. 상표 사용권까지 부여하는 것은 아니다.

직접 동봉한 제3자 원문은 아래 두 파일이다. `vendor/smoke-ui`는 **smoke-ui 소스** 사본이지 Cargo 의존성 전체를 복사한 디렉터리가 아니다. Kit·GPUI 소스, 아래 SVG·테마 JSON·셰이더, 외부 폰트·이미지는 이 소스 묶음에 넣지 않는다. Cargo가 빌드할 때 가져오는 자료까지 묶어 배포하면 아래 조건을 별도로 검토한다.

| 파일 | 원본과 SHA-256 |
|---|---|
| `LICENSE-APACHE-DEPENDENCIES` | `gpui-base` 0.13.0의 `LICENSE-APACHE`. 같은 버전 `gpui-component`, `gpui-component-macros` 및 [Kit 고정 리비전의 원문](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/LICENSE-APACHE)과 동일하다. `d1b0449e5478c574ba4f686c2656df7fe77d66821a61f8b6ed3378a58ed9a811` |
| `LICENSE-LUCIDE` | `gpui-kit-assets` 0.13.0의 `LICENSE-LUCIDE`와 Lucide 1.43.0 아카이브 루트 `LICENSE`가 동일하다. `b495047bd93a9b06913511076f504daba17d5bbeb3e0650f3bb53a4220329c57` |

## Cargo 의존성의 코드와 자료

- [GPUI Kit 0.13.0](https://crates.io/crates/gpui-kit/0.13.0) 및 같은 버전의 Base·Component·매크로·Assets 코드는 Apache-2.0이다. `Copyright 2024 - 2026 Longbridge`. Kit 자체 `.crate`에는 라이선스 전문이 없고 Assets의 `LICENSE-LUCIDE`는 아이콘용이다. 두 패키지 모두 위 Kit 리비전에 연결된다. [LICENSE-DOCS.md](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/LICENSE-DOCS.md)의 CC BY 4.0 추가 허용은 지정된 웹 문서·삽화용이며 코드나 제3자 자산의 라이선스가 아니다.
- Kit 기본 백엔드 `gpui`는 [gpui-pre 0.3.16](https://crates.io/crates/gpui-pre/0.3.16)이다. 동명 `gpui` 0.3.0이나 선택 백엔드 `gpui-fast`가 아니다. Apache-2.0, `Copyright 2022 - 2025 Zed Industries, Inc.`. 배포본 `LICENSE-APACHE`는 머리말 등이 달라 SHA-256이 `752daf2fb234ca4a1fa372c073fe127f44b7b90fd2529ae44273a64f9d53da7a`다. Longbridge의 원문으로 Zed의 고지를 대신하지 않는다.

### 아이콘: 정본 1,818개와 Kit 유지분 12개

[gpui-kit-assets 0.13.0](https://crates.io/crates/gpui-kit-assets/0.13.0)의 `lucide.json`이 지정한 [Lucide 1.43.0 아카이브](https://api.github.com/repos/lucide-icons/lucide/tarball/1.43.0)의 실제 SHA-256은 `d57793fa27a720cf487249940c8d68544c7a0d2ed2a046baad65012a902536ed`로 선언값과 일치한다. 아카이브 `icons/*.svg` 1,818개 모두 Kit `assets/icons/`의 같은 이름 파일과 바이트가 같다. 나머지 12개는 아카이브에 같은 이름이 없고 어느 정본과도 바이트가 같지 않다. [Kit 동기화 스크립트](https://github.com/longbridge/gpui-kit/blob/24bbe05a8345e463355792e6d070f2269aec2e7a/script/sync-lucide.ts)는 이 추가 파일들을 그대로 둔다.

네이티브 `AllAssets`는 1,830개다. 예제·갤러리·앱 템플릿이 등록하는 `Assets`의 기본 목록은 README의 101개가 아니라 `build.rs`, `default-icons.txt`, `tests/icons.rs` 기준 **106개(정본 94개 + 유지분 12개 전부)**다. 화면에서 호출하지 않는다고 번들에서 빠지는 것은 아니다.

정본은 Lucide ISC(`Copyright (c) 2026 Lucide Icons and Contributors`)와 Feather 파생 목록의 MIT(`Copyright (c) 2013-present Cole Bemis`) 고지를 [LICENSE-LUCIDE](LICENSE-LUCIDE) 그대로 제공한다. 아래 표는 **도형의 일치와 출처·허가의 확정**을 구분한다. 유지분에는 개별 권리 표기가 없다. 일치하는 원본의 조건은 보존하되, 어느 판에서 가져왔는지와 변경분의 권리는 별도 확인한다.

| Kit 파일 | 대조 결과 | 적용할 고지·미확인 사항 |
|---|---|---|
| `close.svg` | Lucide `x.svg`의 두 `path d`와 일치, 클래스 추가 | ISC 및 Feather 목록 `x`의 MIT |
| `dash.svg` | `minus.svg` 경로 일치, 검은 선으로 변경 | ISC 및 Feather 목록 `minus`의 MIT |
| `inspector.svg` | `square-dashed-mouse-pointer.svg`의 경로 10개와 순서 일치 | Lucide ISC |
| `sort-ascending.svg` | `chevrons-up-down.svg` 두 경로 일치, 첫 경로 불투명도 0.2 | Lucide ISC |
| `sort-descending.svg` | 같은 두 경로, 둘째 경로 불투명도 0.2 | Lucide ISC |
| `star-fill.svg` | `lucide-star` 클래스지만 1.43.0의 `star.svg`와 다르다. [Feather v4.29.2](https://github.com/feathericons/feather/blob/v4.29.2/icons/star.svg)의 다각형 좌표와 일치하고 채움이 다르다. | [해당 판 MIT](https://github.com/feathericons/feather/blob/v4.29.2/LICENSE)는 `Copyright (c) 2013-2023 Cole Bemis`. Lucide의 Feather 목록에 `star`는 없다. 실제 경유 판과 고지 확인 필요 |
| `github.svg` | [Simple Icons 3.13.0](https://github.com/simple-icons/simple-icons/blob/3.13.0/icons/github.svg)의 GitHub 경로와 일치 | [패키지 CC0-1.0 선언](https://github.com/simple-icons/simple-icons/blob/3.13.0/package.json)만으로 로고 원권리·상표 사용 허가를 확인할 수 없다. |
| `resize-corner.svg` | `list-filter` 그룹을 회전한 선 3개. 동명 Lucide 도형과 다르다. | 원본·권리자·허가 미확인 |
| `window-close.svg` | `close` 그룹의 채운 경로. 위 `close.svg`와 다르다. | 원본·권리자·허가 미확인 |
| `window-maximize.svg` | `maximize` 그룹의 사각 경로 | 원본·권리자·허가 미확인 |
| `window-minimize.svg` | `minimize` 그룹의 가로 경로 | 원본·권리자·허가 미확인 |
| `window-restore.svg` | `restore` 그룹의 겹친 창 경로 | 원본·권리자·허가 미확인 |

### 테마·글꼴·이미지

`gpui-component` 0.13.0은 `src/theme/color.rs`와 `registry.rs`에서 다음 자료를 `include_str!`로 읽는다. 두 파일을 포함하는 배포물에는 [shadcn MIT 전문](https://github.com/shadcn-ui/ui/blob/a46eea77a6680fc40cee9fa1f209e77931068f35/LICENSE.md)과 `Copyright (c) 2023 shadcn`을 보존한다.

- `default-colors.json`: `_doc`에 고정한 [색상표](https://github.com/shadcn-ui/ui/blob/a46eea77a6680fc40cee9fa1f209e77931068f35/apps/v4/public/r/colors/index.json)와 JSON 값이 `_doc` 추가 외에는 모두 같다.
- `default-theme.json`: `author`는 `shadcn`이고 `_ref`는 `main`의 `neutral.json`이다. [위 색상표와 같은 리비전의 비교본](https://github.com/shadcn-ui/ui/blob/a46eea77a6680fc40cee9fa1f209e77931068f35/apps/v4/public/r/colors/neutral.json)과 밝은 모드의 배경·전경은 같지만 `ring` 등은 다르다. 정확한 원본 리비전과 변경 범위는 미확인이다.

`system_font.rs`의 설치된 시스템 글꼴 선택은 폰트 파일 재배포와 다르다. `gpui-pre`의 `examples/` 이미지와 `test_fonts/GpuiTestColor.ttf`는 smoke-ui 소스의 자산이 아니다. 폰트·이미지를 추가하거나 의존성 예제를 함께 묶으면 각각 다시 검토한다.

### GPUI 내부의 별도 고지

`gpui-pre` 계열 0.3.16 배포본의 파일 주석과 원본 기준이다. 해당 부분을 포함한 배포물에는 컴파일된 셰이더도 포함해 원본별 저작권과 허가문을 제공한다. 아래 링크나 `NOTICE`만으로 MIT 전문을 대신하지 않는다.

| 배포본 파일 | 원본과 조건 |
|---|---|
| `gpui-pre/src/platform.rs`의 감마 보정, `gpui-pre-apple/vendor/gpui/src/platform.rs` 사본 | Microsoft Terminal [dwrite.cpp](https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/src/renderer/atlas/dwrite.cpp). `Copyright (c) Microsoft Corporation. All rights reserved.` [MIT](https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/LICENSE) |
| `gpui-pre-d3d11/src/shaders.hlsl`, `gpui-pre-wgpu/src/shaders.wgsl`의 대비·감마 보정 | 같은 Microsoft Terminal의 [dwrite.hlsl](https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/src/renderer/atlas/dwrite.hlsl). 같은 Microsoft 저작권·MIT |
| 위 두 셰이더와 `gpui-pre-apple/src/shaders.metal`의 곡선 피복률 계산 | [SlugPixelShader.hlsl](https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/SlugPixelShader.hlsl). [저장소는 선택 허용](https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/LICENSE)이나 원본 셰이더와 GPUI 주석은 [MIT](https://github.com/EricLengyel/Slug/blob/be3c13eb7d63f9e8aa5c583e42d92c374cb91d98/LICENSE-MIT)를 명시한다. `Copyright (c) 2017 Eric Lengyel` |
| `gpui-pre-linux/src/linux/x11/clipboard.rs` | Arboard X11 파생분은 `Copyright 2022 The Arboard contributors`, Apache-2.0 또는 MIT 선택. Zed 부분은 Apache-2.0. 정확한 Arboard 리비전은 미표기 |
| `gpui-pre-linux/src/linux/x11/client.rs` | 주사율 계산은 [winit 0.29.11](https://crates.io/crates/winit/0.29.11)의 `src/platform_impl/linux/x11/monitor.rs` 103–111행에서 변형. 해당 배포본은 Apache-2.0 |

## 배포물별 판정

`scripts/cargo_notices.py`의 `all`은 잠긴 외부 Cargo 패키지 전체, `normal`은 선택한 패키지·대상·기본 기능의 일반 의존성 후보이다. 로컬 소스, 파일 내부 고지, 중첩 자료와 실제 링크·내장 여부는 자동 판정하지 않는다. 예를 들어 Assets의 아이콘 전용 원문이 발견돼도 코드와 유지분까지 해결된 것이 아니다. `missing`이 없더라도 초안은 완성된 배포용 고지가 아니다.

바이너리·번들 또는 외부 소스를 함께 내보낼 때는 실제 대상·기능·잠금 파일별로 링크된 코드, 빌드·매크로 생성물, 정적 자산, 런타임 라이브러리와 최종 파일을 대조한다. 조건부 라이선스 선택, 별도 저작권·NOTICE·전문과 소스 제공 의무를 확인하고 해당 배포물에 반영한다. **미확인 자료는 권리를 확인하거나 제외·교체한 뒤 최종 산출물에서 다시 대조한다. 해결 전에는 해당 자료를 포함한 배포물을 재배포하지 않는다.**
