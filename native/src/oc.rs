use super::*;
use gpui_kit::component::skeleton::Skeleton;
use smoke_todo_core::{
    Settings,
    opencode::{self, DEFAULT_MODEL, MAX_MODELS, McpServer},
};

fn label(id: &str) -> &str {
    if id == DEFAULT_MODEL {
        "OC 기본 모델"
    } else {
        id
    }
}

pub(super) struct Search {
    models: Vec<String>,
    index: usize,
    pub router: String,
    pub editor: Option<Editor>,
}

impl Search {
    pub fn new(settings: &Settings) -> Self {
        let mut search = Self {
            models: vec![],
            index: 0,
            router: String::new(),
            editor: None,
        };
        search.sync(settings);
        search
    }

    pub fn sync(&mut self, settings: &Settings) {
        let models = settings.opencode.rotation();
        if self.models != models {
            self.models = models;
            self.index = 0;
        }
        let server = &settings.opencode.rag_mcp;
        self.router = if server.is_empty() {
            String::new()
        } else {
            format!("RAG · {server}")
        };
    }

    pub fn current(&self) -> Option<&str> {
        // A single model (including legacy provider settings) is resolved by the core.
        (self.models.len() > 1).then(|| self.models[self.index].as_str())
    }

    fn advance(&mut self) {
        self.index = (self.index + 1) % self.models.len();
    }
}

pub(super) struct Editor {
    chosen: Vec<String>,
    catalog: Vec<String>,
    servers: Vec<McpServer>,
    query: Entity<InputState>,
    directory: Entity<InputState>,
    server: Entity<InputState>,
    tool: Entity<InputState>,
    agent: Entity<InputState>,
    model_status: Option<String>,
    server_status: Option<String>,
    visible: usize,
    loaded_dir: Option<String>,
}

impl Console {
    pub(super) fn model_button(&self, cx: &Cx) -> Button {
        let count = self.oc.models.len();
        let name = label(&self.oc.models[self.oc.index]);
        let caption = if count == 1 {
            format!("모델 · {name}  ⚙")
        } else {
            format!("↻ {} / {count}  {name}", self.oc.index + 1)
        };
        self.button(caption, cx, |s, w, c| {
            if s.oc.models.len() == 1 {
                s.go(Page::Settings, w, c)?;
                return s.edit_search(w, c);
            }
            s.cancel_search();
            s.oc.advance();
            s.notice.clear();
            Ok(())
        })
    }

    pub(super) fn search_model_options(&self, cx: &Cx) -> Div {
        let names = self
            .oc
            .models
            .iter()
            .map(|id| label(id))
            .collect::<Vec<_>>()
            .join("  →  ");
        let route = if self.oc.router.is_empty() {
            "OpenCode · 메일·메신저"
        } else {
            &self.oc.router
        };
        panel(cx)
            .child(
                toolbar()
                    .child(section("관련 자료 검색"))
                    .child(div().flex_1())
                    .child(self.button("모델·MCP 설정", cx, Self::edit_search)),
            )
            .child(muted(names, cx))
            .child(muted(route, cx))
    }

    fn edit_search(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        self.keys.recording = None;
        let cfg = self.store.settings()?.opencode;
        let mut input = |hint: &'static str, value: String| {
            cx.new(|c| InputState::new(w, c).placeholder(hint).default_value(value))
        };
        let chosen = if cfg.search_models.is_empty() && cfg.provider == DEFAULT_MODEL {
            vec![]
        } else {
            cfg.rotation()
        };
        let editor = Editor {
            chosen,
            catalog: vec![],
            servers: vec![],
            model_status: Some(String::new()),
            server_status: Some(String::new()),
            visible: 60,
            loaded_dir: None,
            query: input("모델 ID 검색", String::new()),
            directory: input("기본값: OpenCode 실행 환경의 홈 폴더", cfg.directory),
            server: input("비워 두면 기존 메일·메신저 검색", cfg.rag_mcp),
            tool: input(
                "선택 · 비워 두면 라우터가 제공하는 검색 도구 탐색",
                cfg.rag_tool,
            ),
            agent: input("선택 · OpenCode에 등록된 전용 에이전트 이름", cfg.rag_agent),
        };
        cx.observe(&editor.query, |_, _, cx| cx.notify()).detach();
        cx.observe(&editor.directory, |_, _, cx| cx.notify())
            .detach();
        self.notice.clear();
        self.oc.editor = Some(editor);
        self.discover(cx)
    }

    fn discover(&mut self, cx: &mut Cx) -> Result<()> {
        let mut settings = self.store.settings()?;
        let Some(edit) = self.oc.editor.as_mut() else {
            return Ok(());
        };
        if edit.loading() {
            return Ok(());
        }
        let dir = edit.directory.read(cx).value().trim().to_owned();
        settings.opencode.directory.clone_from(&dir);
        settings.opencode.validate_search()?;
        let ticket = edit.query.entity_id();
        edit.model_status = None;
        edit.server_status = None;
        edit.visible = 60;
        edit.loaded_dir = Some(dir);
        edit.catalog.clear();
        edit.servers.clear();
        let root = self.store.root().to_owned();
        let model_root = root.clone();
        let config = settings.opencode.clone();
        let models = cx
            .background_executor()
            .spawn(async move { opencode::models(&model_root, config) });
        let servers = cx
            .background_executor()
            .spawn(async move { opencode::servers(&root, &settings) });
        // A slow MCP server must not hold back the model picker.
        cx.spawn(async move |weak, cx| {
            let result = models.await;
            let _ = weak.update(cx, |s, c| {
                let Some(edit) =
                    s.oc.editor
                        .as_mut()
                        .filter(|e| e.query.entity_id() == ticket)
                else {
                    return;
                };
                edit.model_status = Some(match result {
                    Ok(value) => {
                        edit.catalog = workspace::rows(&value)
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect();
                        format!("모델 {}개", edit.catalog.len())
                    }
                    Err(e) => format!("모델 조회 실패: {e}"),
                });
                c.notify();
            });
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            let result = servers.await;
            let _ = weak.update(cx, |s, c| {
                let Some(edit) =
                    s.oc.editor
                        .as_mut()
                        .filter(|e| e.query.entity_id() == ticket)
                else {
                    return;
                };
                edit.server_status = Some(match result {
                    Ok(found) => {
                        let connected = found.iter().filter(|x| x.status == "connected").count();
                        edit.servers = found;
                        format!("MCP {connected}개 연결 / {}개", edit.servers.len())
                    }
                    Err(e) => format!("MCP 조회 실패: {e}"),
                });
                c.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn save_search(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let Some(edit) = &self.oc.editor else {
            return Ok(());
        };
        let models = edit.chosen.clone();
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let directory = read(&edit.directory);
        let server = read(&edit.server);
        let tool = read(&edit.tool);
        let agent = read(&edit.agent);
        self.submit(
            move |store| {
                let mut settings = store.settings()?;
                let cfg = &mut settings.opencode;
                cfg.provider = DEFAULT_MODEL.into();
                cfg.search_models = models;
                cfg.directory = directory;
                cfg.rag_mcp = server;
                cfg.rag_tool = tool;
                cfg.rag_agent = agent;
                command(store, "save_settings", json!({"settings":settings}))?;
                Ok(json!({"oc_saved":true,"message":"관련 자료 검색 설정을 저장했습니다."}))
            },
            w,
            cx,
        );
        Ok(())
    }
}

impl Editor {
    fn loading(&self) -> bool {
        self.model_status.is_none() || self.server_status.is_none()
    }

    fn placeholders(id: &'static str, widths: &[f32]) -> Div {
        toolbar().children(widths.iter().enumerate().map(|(i, &width)| {
            div()
                .id((id, i))
                .child(Skeleton::new().w(px(width)).h(px(28.)).rounded(px(6.)))
        }))
    }

    fn choice(&self, id: &str, s: &Console, cx: &Cx) -> Button {
        let selected = self.chosen.iter().position(|v| v == id);
        let caption = if let Some(i) = selected {
            format!("{}. {}  ×", i + 1, label(id))
        } else {
            format!("＋ {}", label(id))
        };
        let id = id.to_owned();
        let button = s.button(caption, cx, move |s, _, _| {
            if let Some(edit) = &mut s.oc.editor {
                if let Some(i) = edit.chosen.iter().position(|v| v == &id) {
                    edit.chosen.remove(i);
                } else {
                    ensure!(
                        edit.chosen.len() < MAX_MODELS,
                        "모델은 최대 {MAX_MODELS}개입니다."
                    );
                    edit.chosen.push(id.clone());
                }
                s.notice.clear();
            }
            Ok(())
        });
        if selected.is_some() {
            button.primary()
        } else {
            button
        }
    }

    pub fn view(&self, s: &Console, cx: &Cx) -> Div {
        let field = |name: &'static str, input: &Entity<InputState>| {
            toolbar()
                .child(div().w(px(105.)).child(name))
                .child(div().flex_1().min_w(px(220.)).child(Input::new(input)))
        };
        let heading = toolbar()
            .child(section("관련 자료 검색 · OpenCode"))
            .child(div().flex_1())
            .child(s.button("취소", cx, |s, w, c| {
                s.oc.editor = None;
                s.focus.focus(w, c);
                s.notice.clear();
                Ok(())
            }))
            .child(
                s.button("검색 설정 저장", cx, Console::save_search)
                    .primary(),
            );
        let stale = self
            .loaded_dir
            .as_ref()
            .is_some_and(|dir| dir != self.directory.read(cx).value().trim());
        let source = panel(cx).child(field("작업 폴더", &self.directory)).child(
            toolbar()
                .child(
                    s.button("모델·MCP 조회", cx, |s, _, c| s.discover(c))
                        .loading(self.loading()),
                )
                .child(muted(
                    if stale {
                        "작업 폴더가 변경되었습니다. 다시 조회하세요."
                    } else if self.loading() {
                        "OpenCode 조회 중…"
                    } else {
                        "조회 완료"
                    },
                    cx,
                )),
        );
        let mut chosen = toolbar();
        if self.chosen.is_empty() {
            chosen = chosen.child(muted("선택하지 않으면 OC 기본 모델을 사용합니다.", cx));
        }
        for id in &self.chosen {
            chosen = chosen.child(self.choice(id, s, cx));
        }
        let query = self.query.read(cx).value().trim().to_lowercase();
        let mut options = toolbar();
        let mut filtered = std::iter::once(DEFAULT_MODEL)
            .chain(self.catalog.iter().filter(|_| !stale).map(String::as_str))
            .filter(|id| {
                !self.chosen.iter().any(|v| v == id) && label(id).to_lowercase().contains(&query)
            });
        let mut empty = true;
        for id in filtered.by_ref().take(self.visible) {
            empty = false;
            options = options.child(self.choice(id, s, cx));
        }
        if !stale && self.model_status.is_none() {
            options = Self::placeholders(
                "model-placeholder",
                &[146., 208., 172., 120., 186., 136., 196., 154.],
            );
        } else if empty && !stale && !self.catalog.is_empty() {
            options = options.child(muted("추가할 수 있는 모델이 없습니다.", cx));
        }
        if filtered.next().is_some() {
            options = options.child(s.button("더 보기", cx, |s, _, _| {
                if let Some(edit) = &mut s.oc.editor {
                    edit.visible += 60;
                }
                Ok(())
            }));
        }
        let models = panel(cx)
            .child(section("모델 전환 순서"))
            .child(muted(
                "원하는 순서대로 추가하세요. 업무 추가 화면에서 누를 때마다 다음 모델로 바뀝니다.",
                cx,
            ))
            .child(chosen)
            .child(Input::new(&self.query))
            .children((!stale).then(|| {
                muted(
                    self.model_status
                        .as_deref()
                        .unwrap_or("모델 ID를 불러오는 중…"),
                    cx,
                )
            }))
            .child(
                div()
                    .id("search-models")
                    .max_h(px(146.))
                    .overflow_y_scroll()
                    .child(options),
            );
        let mut servers = toolbar();
        for mcp in self.servers.iter().filter(|_| !stale) {
            let name = mcp.name.clone();
            let status = match mcp.status.as_str() {
                "connected" => "연결됨",
                "disabled" => "꺼짐",
                "needs_auth" => "인증 필요",
                "pending" => "연결 중",
                _ => "연결 실패",
            };
            servers = servers.child(s.button(format!("{name} · {status}"), cx, move |s, w, c| {
                if let Some(edit) = &s.oc.editor {
                    edit.server
                        .update(c, |input, c| input.set_value(name.clone(), w, c));
                }
                Ok(())
            }));
        }
        if !stale && self.server_status.is_none() {
            servers = Self::placeholders("server-placeholder", &[160., 124., 182.]);
        }
        let router = panel(cx)
            .child(section("RAG 라우터 · MCP"))
            .child(muted(
                "서버를 선택하거나 등록 이름을 입력하세요. 주소와 인증은 OpenCode에서 관리합니다.",
                cx,
            ))
            .children((!stale).then(|| {
                muted(
                    self.server_status
                        .as_deref()
                        .unwrap_or("MCP 연결 상태를 확인하는 중…"),
                    cx,
                )
            }))
            .child(servers)
            .child(field("MCP 서버", &self.server))
            .child(field("검색 도구", &self.tool))
            .child(field("에이전트", &self.agent));
        stack()
            .gap_3()
            .child(heading)
            .child(source)
            .child(models)
            .child(router)
    }
}

#[cfg(test)]
mod tests {
    use super::{Search, Settings};

    #[test]
    fn model_switch_wraps_and_survives_unrelated_settings() {
        let mut settings = Settings::default();
        let mut search = Search::new(&settings);
        assert_eq!(search.current(), None);
        for models in [vec!["a/1", "b/2"], vec!["c/3", "opencode", "b/2"]] {
            settings.opencode.search_models = models.iter().map(|id| id.to_string()).collect();
            search.sync(&settings);
            for &model in &models {
                assert_eq!(search.current(), Some(model));
                search.advance();
                settings.capture_auto_save = !settings.capture_auto_save;
                search.sync(&settings);
            }
            assert_eq!(search.current(), Some(models[0]));
        }
    }
}
