use super::*;
use smoke_todo_core::omp::{Runtime, Settings};

// A portable vault must not be able to choose an executable. The development
// override, like vault::Startup, is supplied by the launcher, never by a vault.
pub(super) fn root() -> Result<PathBuf> {
    if let Some(data) = std::env::var_os("SMOKE_TODO_DATA") {
        return Ok(PathBuf::from(data));
    }
    vault::local()
}

pub(super) struct Editor {
    prefer_omp: bool,
    runtime: Runtime,
    executable: Entity<InputState>,
    distribution: Entity<InputState>,
    model: Entity<InputState>,
    profile: Entity<InputState>,
}

impl Editor {
    fn settings(&self, cx: &App) -> Settings {
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        Settings {
            prefer_omp: self.prefer_omp,
            runtime: self.runtime,
            executable: read(&self.executable),
            wsl_distribution: read(&self.distribution),
            model: read(&self.model),
            profile: read(&self.profile),
        }
    }
}

impl Console {
    fn edit_omp(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        self.keys.recording = None;
        self.notice.clear();
        let settings = Settings::load(&root()?).unwrap_or_else(|error| {
            self.notice = format!("{error} 다시 저장하면 기존 설정을 대체합니다.");
            Settings::default()
        });
        let mut field = |hint: &'static str, value: String| {
            cx.new(|c| InputState::new(w, c).placeholder(hint).default_value(value))
        };
        self.terminal.omp = Some(Editor {
            prefer_omp: settings.prefer_omp,
            runtime: settings.runtime,
            executable: field(
                "비우면 자동 탐색 · 직접 지정 시 전체 경로",
                settings.executable,
            ),
            distribution: field("비우면 기본 배포판", settings.wsl_distribution),
            model: field("provider/model · 비우면 omp 기본 모델", settings.model),
            profile: field("선택 · omp에 등록한 프로필 이름", settings.profile),
        });
        Ok(())
    }

    pub(super) fn omp_options(&self, cx: &Cx) -> Div {
        let mut header = toolbar()
            .child(section("AI 도우미 · omp"))
            .child(div().flex_1());
        let Some(editor) = &self.terminal.omp else {
            return panel(cx)
                .child(header.child(self.button("omp 설정", cx, Self::edit_omp)))
                .child(muted(
                    "사이드바와 터미널에서 사용합니다. OpenCode 검색 설정과는 별개입니다.",
                    cx,
                ));
        };
        header = header.child(self.button("닫기", cx, |s, w, c| {
            s.terminal.omp = None;
            s.focus.focus(w, c);
            s.notice.clear();
            Ok(())
        }));
        let field = |name: &'static str, input: &Entity<InputState>| {
            toolbar()
                .child(div().w(px(105.)).child(name))
                .child(div().flex_1().min_w(px(220.)).child(Input::new(input)))
        };
        let mut defaults = toolbar().child(div().w(px(105.)).child("기본 터미널"));
        for (prefer_omp, label) in [(false, "OpenCode"), (true, "omp")] {
            let button = self.button(label, cx, move |s, _, _| {
                if let Some(editor) = &mut s.terminal.omp {
                    editor.prefer_omp = prefer_omp;
                }
                Ok(())
            });
            defaults = defaults.child(if editor.prefer_omp == prefer_omp {
                button.primary()
            } else {
                button
            });
        }
        let body = panel(cx).child(header).child(defaults);
        #[cfg(windows)]
        let body = {
            let mut row = toolbar().child(div().w(px(105.)).child("실행 환경"));
            for (mode, label) in [
                (Runtime::Auto, "자동 · WSL 우선"),
                (Runtime::Wsl, "WSL · zsh"),
                (Runtime::PowerShell, "PowerShell"),
            ] {
                let button = self.button(label, cx, move |s, _, _| {
                    if let Some(editor) = &mut s.terminal.omp {
                        editor.runtime = mode;
                    }
                    Ok(())
                });
                row = row.child(if editor.runtime == mode {
                    button.primary()
                } else {
                    button
                });
            }
            body.child(row)
                .child(field("WSL 배포판", &editor.distribution))
                .child(muted("자동은 WSL에 zsh가 없으면 PowerShell을 사용합니다. 직접 지정한 경로가 우선합니다. Windows는 omp.exe를 선택하세요.", cx))
        };
        body.child(field("실행 파일", &editor.executable))
            .child(field("모델", &editor.model))
            .child(field("프로필", &editor.profile))
            .child(muted("이 PC에만 저장합니다. 인증은 omp에서 관리하세요. 사이드바는 도구 없이 실행되며 터미널은 일반 대화형 세션입니다.", cx))
            .child(toolbar()
                .child(self.button("설치 경로 확인", cx, |s, w, c| {
                    if let Some(editor) = &s.terminal.omp {
                        let settings = editor.settings(c);
                        s.submit(move |store| {
                             let launch = settings.terminal(vault::root(store))?;
                             Ok(json!({"message": format!("omp · {} · {}", launch.runtime, launch.executable.display())}))
                        }, w, c);
                    }
                    Ok(())
                }))
                .child(self.button("omp 설정 저장", cx, |s, w, c| {
                    if let Some(editor) = &s.terminal.omp {
                        let settings = editor.settings(c);
                         settings.save(&root()?)?;
                         s.terminal.prefer_omp = settings.prefer_omp;
                         s.check_terminals(w, c);
                         s.notice = "omp 설정을 저장했습니다. 다음 요청과 새 터미널 탭부터 적용됩니다.".into();
                    }
                    Ok(())
                }).primary()))
    }
}
