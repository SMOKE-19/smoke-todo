use super::*;
use workspace::{PAGE, rows};

impl Console {
    pub(super) fn linked_page(resource: &Value) -> Page {
        let id = text(resource, "id").to_owned();
        match text(resource, "source_type") {
            "NOTE" => Page::Note(text(resource, "source_key").to_owned()),
            "EXCEL" => Page::Excel {
                task: None,
                id,
                version: None,
                full: false,
            },
            _ => Page::Resource(id),
        }
    }

    pub(super) fn find_targets(&mut self, offset: usize, cx: &mut Cx) {
        let query = self.link_query.read(cx).value().to_string();
        let from_document = matches!(self.page, Page::Note(_));
        let generation = self.generation;
        let store = self.store.clone();
        let job = cx.background_executor().spawn(async move {
            let results = if from_document {
                store.query(
                    "note_targets",
                    json!({"q":query,"offset":offset,"limit":PAGE+1}),
                )?
            } else {
                Value::Array(
                    store
                        .notes(&query)?
                        .into_iter()
                        .skip(offset)
                        .take(PAGE + 1)
                        .map(Value::String)
                        .collect(),
                )
            };
            Ok::<_, anyhow::Error>((query, results))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |s, c| {
                if generation != s.generation {
                    return;
                }
                match result {
                    Ok((query, results))
                        if query.as_str() == s.link_query.read(c).value().as_ref() =>
                    {
                        s.ui.picks = json!({"offset":offset,"matches":results});
                    }
                    Ok(_) => return,
                    Err(e) => s.notice = e.to_string(),
                }
                c.notify();
            });
        })
        .detach();
    }

    fn link_picker(&self, cx: &Cx) -> Div {
        let label = if matches!(self.page, Page::Note(_)) {
            "업무·자료 찾기"
        } else {
            "문서 찾기"
        };
        let mut list = stack().child(
            toolbar()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(160.))
                        .child(Input::new(&self.link_query)),
                )
                .child(
                    self.button(label, cx, |s, _, c| {
                        s.find_targets(0, c);
                        Ok(())
                    })
                    .icon(IconName::Search),
                ),
        );
        let Some(hits) = self.ui.picks["matches"].as_array() else {
            return list;
        };
        if hits.is_empty() {
            return list.child(muted("검색 결과 없음", cx));
        }
        for item in hits.iter().take(PAGE) {
            let (label, args) = match &self.page {
                Page::Note(path) => {
                    let kind = text(item, "kind");
                    let title = text(item, "title");
                    let args = if kind == "task" {
                        json!({"path":path,"task":item["id"]})
                    } else {
                        json!({"path":path,"resource":item["id"]})
                    };
                    let prefix = match kind {
                        "task" => "업무",
                        "CAPTURE" => "캡처",
                        _ => "Excel",
                    };
                    (format!("{prefix} · {title}"), args)
                }
                Page::Resource(id) | Page::Excel { id, .. } => (
                    item.as_str().unwrap_or_default().to_owned(),
                    json!({"path":item,"resource":id}),
                ),
                _ => (
                    item.as_str().unwrap_or_default().to_owned(),
                    json!({"path":item,"task":self.page.task_id()}),
                ),
            };
            list = list.child(
                toolbar()
                    .child(self.operation("연결", "link_document", args, cx))
                    .child(div().flex_1().min_w_0().truncate().child(label)),
            );
        }
        let offset = self.ui.picks["offset"].as_u64().unwrap_or_default() as usize;
        let mut bar = toolbar().child(
            self.button("목록 닫기", cx, |s, _, _| {
                s.ui.picks = Value::Null;
                Ok(())
            })
            .ghost(),
        );
        if offset > 0 {
            bar = bar.child(self.button("이전 결과", cx, move |s, _, c| {
                s.find_targets(offset.saturating_sub(PAGE), c);
                Ok(())
            }));
        }
        if hits.len() > PAGE {
            bar = bar.child(self.button("다음 결과", cx, move |s, _, c| {
                s.find_targets(offset + PAGE, c);
                Ok(())
            }));
        }
        list.child(bar)
    }

    pub(super) fn note_links(&self, cx: &Cx) -> Div {
        let data = &self.data.data;
        let path = text(data, "path");
        let mut backlinks = toolbar().child(muted("백링크", cx));
        if rows(&data["backlinks"]).next().is_none() {
            backlinks = backlinks.child(muted("이 문서를 가리키는 노트가 없습니다.", cx));
        }
        for path in rows(&data["backlinks"]).filter_map(Value::as_str) {
            backlinks = backlinks.child(self.link(path, Page::Note(path.to_owned()), cx).ghost());
        }
        let mut panel = panel(cx)
            .child(backlinks)
            .child(section("연결된 업무 · 자료"));
        for task in rows(&data["tasks"]) {
            panel = panel.child(
                toolbar()
                    .child(self.link(text(task, "title"), Page::Task(text(task, "id").into()), cx))
                    .child(
                        self.operation(
                            "해제",
                            "link_document",
                            json!({"path":path,"task":task["id"],"remove":true}),
                            cx,
                        )
                        .ghost(),
                    ),
            );
        }
        for item in rows(&data["resources"]) {
            let mut line =
                toolbar().child(self.link(text(item, "title"), Self::linked_page(item), cx));
            if path.ends_with(".md") && item["resource_type"] == "IMAGE" {
                let markup = format!("\n![캡처](smoke://resource/{})\n", text(item, "id"));
                line = line.child(self.button("본문 삽입", cx, move |s, w, c| {
                    s.insert_note_text(&markup, w, c);
                    Ok(())
                }));
            }
            panel = panel.child(
                line.child(
                    self.operation(
                        "해제",
                        "link_document",
                        json!({"path":path,"resource":item["id"],"remove":true}),
                        cx,
                    )
                    .ghost(),
                ),
            );
        }
        panel.child(self.link_picker(cx))
    }

    pub(super) fn resource_notes(&self, cx: &Cx) -> Div {
        if matches!(self.page, Page::Resource(_))
            && !matches!(text(&self.data.data, "source_type"), "CAPTURE" | "EXCEL")
        {
            return div();
        }
        let mut links = panel(cx).child(section("연결 문서"));
        for path in rows(&self.data.resources).filter_map(Value::as_str) {
            links = links.child(self.link(path, Page::Note(path.into()), cx));
        }
        links.child(self.link_picker(cx))
    }

    pub(super) fn task_note_picker(&self, cx: &Cx) -> Div {
        panel(cx)
            .child(section("내부 문서 연결"))
            .child(self.link_picker(cx))
    }

    pub(super) fn external_vault_options(&self, cx: &Cx) -> Div {
        fn set(store: &Store, path: &str) -> Result<Value> {
            let mut settings = store.settings()?;
            let path = path.trim().trim_matches('"');
            if !path.is_empty() {
                let directory = std::path::Path::new(path);
                ensure!(
                    directory.is_absolute() && directory.is_dir(),
                    "실제 폴더의 전체 경로를 선택하세요."
                );
                let external = directory.canonicalize()?;
                let data = store.root().canonicalize()?;
                ensure!(
                    !external.starts_with(&data) && !data.starts_with(&external),
                    "내부 작업 데이터와 겹치지 않는 외부 폴더를 선택하세요."
                );
            }
            settings.vault = path.into();
            command(store, "save_settings", json!({"settings":settings}))
        }
        let current = text(&self.data.data, "vault");
        let mut actions = toolbar().child(self.button("폴더 선택", cx, |s, w, c| {
            s.choose_path("외부 Markdown Vault 선택", true, set, w, c);
            Ok(())
        }));
        if !current.is_empty() {
            actions = actions.child(
                self.button("연결 해제", cx, |s, w, c| {
                    s.submit(|store| set(store, ""), w, c);
                    Ok(())
                })
                .ghost(),
            );
        }
        panel(cx)
            .child(section("외부 Vault · 읽기 전용"))
            .child(muted(
                if current.is_empty() {
                    "선택한 폴더의 Markdown을 검색합니다. 원본은 복사하거나 백업하지 않습니다."
                } else {
                    current
                },
                cx,
            ))
            .child(actions)
    }
}
