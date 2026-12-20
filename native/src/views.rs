use super::*;
use workspace::{PAGE, rows};

impl Console {
    pub(super) fn operation(
        &self,
        label: impl Into<String>,
        op: &'static str,
        args: Value,
        cx: &Cx,
    ) -> Button {
        self.button(label, cx, move |s, w, c| {
            let request = args.clone();
            s.submit(move |store| command(store, op, request), w, c);
            Ok(())
        })
    }

    pub(super) fn edit(
        &self,
        label: &'static str,
        op: &'static str,
        args: Value,
        field: &'static str,
        initial: &Value,
        cx: &Cx,
    ) -> Button {
        let is_text = initial.is_string();
        let initial = if is_text {
            initial.as_str().unwrap().to_owned()
        } else {
            serde_yaml_ng::to_string(initial).unwrap_or_default()
        };
        self.button(label, cx, move |s, w, c| {
            let args = args.clone();
            let retry_key = key();
            s.form(
                label,
                initial.clone(),
                move |store, input| {
                    let mut args = args.clone();
                    args[field] = if is_text {
                        json!(input.trim())
                    } else {
                        serde_yaml_ng::from_str(input)?
                    };
                    args["key"] = json!(retry_key);
                    command(store, op, args)
                },
                w,
                c,
            );
            Ok(())
        })
    }

    pub(super) fn page_view(&self, cx: &Cx) -> Div {
        let data = &self.data.data;
        let mut pane = stack();
        match &self.page {
            Page::Task(id)=>return self.task_view(id,data,cx),
            Page::Contract(id)=>return self.contract_view(id,data,cx),
            Page::Spec{task,..}=>return pane.child(self.link("명세 및 검증",Page::Contract(task.clone()),cx))
                .child(serde_yaml_ng::to_string(data).unwrap_or_default()),
            Page::Excel{task,id,version,full}=>return self.excel_view(task,id,version,*full,cx).child(self.resource_notes(cx)),
            Page::Notes(_)=>return self.notes_view(cx),
            Page::Note(path)=>{
                let editor = if path.ends_with(".excalidraw") {
                    pane.child(toolbar().child(self.link("문서 목록",Page::Notes(String::new()),cx)).child(path.clone()))
                        .child(self.whiteboard_view(cx))
                } else {
                    self.note_view(cx)
                };
                return editor.child(self.note_links(cx));
            }
            Page::Settings=>return self.settings_view(cx),
            Page::Palette=>{
                return pane.child(Input::new(&self.search)).child(self.button("통합 검색",cx,|s,w,c|s.go(Page::Search{scope:"search",text:s.search.read(c).value().into()},w,c)).primary()).child(self.link(self.keys.hint("업무 추가","todo"),Page::Compose(None),cx))
                    .child(self.link("업무 보드",Page::Board("INBOX".into()),cx))
                    .child(self.link("캡처 및 빠른 메모",Page::Captures,cx))
                    ;
            }
            Page::TaskTab{id,tab}=>return self.task_tab(id,tab,data,cx),
            Page::Run{task,..}=>return pane.child(self.link("검증 이력",Page::Contract(task.clone()),cx))
                .child(serde_yaml_ng::to_string(data).unwrap_or_default()),
            Page::Compose(_)=>return self.composer(cx),
            Page::Search{scope,..}=>{
                let scope=if *scope=="rag" {"search"} else {*scope};
                pane=pane.child(Input::new(&self.search)).child(toolbar()
                    .child(self.button("검색",cx,move |s,w,c|s.go(Page::Search{scope,text:s.search.read(c).value().to_string()},w,c)))
                    .child(self.button("외부 RAG 검색 · OC",cx,|s,w,c|s.go(Page::Search{scope:"rag",text:s.search.read(c).value().to_string()},w,c))));
            }
            Page::Board(_)=>return self.board(cx),
            Page::Calendar(month)=>return self.calendar(*month,cx),
            Page::Tree(Some(parent))=>pane=pane.child(self.link("상위 업무",Page::Task(parent.clone()),cx)),
            Page::Projects=>pane=pane.child(self.edit("프로젝트 만들기","create_project",json!({"color":"#5ba7c9"}),"title",&json!(""),cx)),
            Page::Captures=>{
                pane=pane.child(self.edit("빠른 메모","save_note",json!({"title":"빠른 메모","task":null}),"text",&json!(""),cx));
                #[cfg(windows)]
                {pane=pane.child(self.capture_actions(cx)).child(self.capture_options(&self.data.resources,cx));}
            }
            Page::Graph=>{
                pane=pane.child(self.relationship_map(data,cx));
                for node in rows(&data["nodes"]).take(PAGE) {
                    let mut group=toolbar().child(self.link(text(node,"title"),Page::Task(text(node,"id").into()),cx));
                    for edge in rows(&data["edges"]).filter(|e|e["from"]==node["id"]){
                        if let Some(to)=rows(&data["nodes"]).find(|n|n["id"]==edge["to"]){
                            group=group.child(format!("─ {} →",text(edge,"kind"))).child(self.link(text(to,"title"),Page::Task(text(to,"id").into()),cx));
                        }
                    }
                    pane=pane.child(group);
                }
                return pane.child(self.pager(rows(&data["nodes"]).count(),cx));
            }
            Page::Queue=>{
                pane=pane.child(format!("대기 {} · 색인 {}",data["queued"],data["indexed"]));
                for job in rows(&data["jobs"]){pane=pane.child(format!("{} · {} · {}  {}",text(job,"kind"),text(job,"target"),text(job,"state"),text(job,"error")));}
                return pane.child(self.pager(0,cx));
            }
            Page::History(id)=>{
                pane=pane.child(self.link("업무로 돌아가기",Page::Task(id.clone()),cx));
                for event in rows(data).take(PAGE){pane=pane.child(format!("{} · {} · r{}",local_time(text(event,"occurred_at")),display(text(event,"event_type")),event["new_revision"]));}
                return pane.child(self.pager(rows(data).count(),cx));
            }
            Page::Resource(id)=>{
                if data["source_type"]=="EXCEL" {pane=pane.child(self.link("Excel 표 열기",Page::Excel{task:None,id:id.clone(),version:None,full:false},cx));}
                for row in rows(&self.data.tables).take(5){
                    pane=pane.child(rows(row).take(8).map(|cell|text(cell,"text")).collect::<Vec<_>>().join(" │ "));
                }
                if let Some(image)=&self.image{pane=pane.child(img(image.clone()).max_w_full().max_h(px(420.)));}
                return pane.child(text(data,"title").to_owned()).child(text(data,"description").to_owned())
                    .child(self.resource_notes(cx))
                    .child(self.edit("업무 ID로 연결","link",json!({"resource":id}),"task",&json!(""),cx));
            }
            Page::Document(path)=>{
                return pane.child(gpui_kit::component::text::TextView::markdown("document",text(data,"text").to_owned())
                    .link(|_,_|None).image_source(|_|Arc::new(Image::empty()).into()))
                    .child(self.edit("업무에 자료 연결","save_external",json!({"source":"VAULT","source_key":path,"title":path,"description":""}),"task",&json!(""),cx));
            }
            Page::Mail(id)=>return pane.child(section(text(data,"title").to_owned()))
                .child(text(data,"text").to_owned()).child(muted(format!("출처: {}",text(data,"locator")),cx))
                .child(self.edit("업무에 자료 연결","save_external",json!({"source":"RAG","source_key":id,"title":data["title"],"description":format!("{}\n출처: {}",text(data,"text"),text(data,"locator"))}),"task",&json!(""),cx)),
            _=>{}
        }
        for row in rows(data).take(PAGE) {
            let id = text(row, "id").to_owned();
            let page = match (text(row, "source"), &self.page) {
                ("NOTE", _) => Page::Note(id.clone()),
                ("VAULT", _) => Page::Document(id.clone()),
                ("RAG", _) => Page::Mail(text(row, "source_key").to_owned()),
                ("RESOURCE", _) | (_, Page::Captures) => Page::Resource(id.clone()),
                (_, Page::Projects) => {
                    pane = pane.child(self.link(text(row, "title"), Page::Board(id), cx));
                    continue;
                }
                _ => Page::Task(id.clone()),
            };
            let mut line = toolbar()
                .border_b_1()
                .border_color(cx.theme().border)
                .py_1()
                .child(self.link(text(row, "title"), page, cx))
                .child(display(text(row, "status")).to_owned());
            for field in ["scheduled_at", "due_at"] {
                if let Some(date) = row[field].as_str() {
                    line = line.child(muted(
                        format!(
                            "{} {}",
                            if field == "due_at" {
                                "마감"
                            } else {
                                "예정"
                            },
                            local_time(date)
                        ),
                        cx,
                    ));
                }
            }
            if row["children"].as_u64().unwrap_or(0) > 0 {
                line = line.child(self.link(
                    format!("하위 {}개", row["children"]),
                    Page::Tree(Some(id)),
                    cx,
                ));
            }
            pane = pane.child(line);
        }
        if data.as_array().is_some_and(Vec::is_empty) {
            pane = pane.child("표시할 항목이 없습니다.");
        }
        pane.child(self.pager(rows(data).count(), cx))
    }

    pub(super) fn pager(&self, count: usize, cx: &Cx) -> Div {
        let mut bar = toolbar().child(self.button("새로 고침", cx, |s, _, c| {
            s.reload(c);
            Ok(())
        }));
        if self.offset > 0 {
            bar = bar.child(self.button("이전", cx, |s, _, c| {
                s.offset = s.offset.saturating_sub(PAGE);
                s.reload(c);
                Ok(())
            }));
        }
        if count > PAGE {
            bar = bar.child(self.button("다음", cx, |s, _, c| {
                s.offset += PAGE;
                s.reload(c);
                Ok(())
            }));
        }
        bar
    }

    pub(super) fn edit_task(&self, id: &str, data: &Value, cx: &Cx) -> Button {
        let args = json!({"id":id,"revision":data["revision"]});
        let mut fields = json!({});
        for key in [
            "title",
            "objective",
            "description",
            "project_id",
            "priority",
            "parent_id",
            "completion_criteria",
            "next_action",
            "scheduled_at",
            "due_at",
            "estimated_minutes",
            "lifecycle",
            "required_child",
        ] {
            fields[key] = data[key].clone();
        }
        self.edit("업무 편집", "edit_task", args, "fields", &fields, cx)
            .icon(IconName::FileText)
    }
    fn task_view(&self, id: &str, data: &Value, cx: &Cx) -> Div {
        let mut pane = stack().gap_3();
        for (label, field) in [
            ("업무 목적", "objective"),
            ("내용", "description"),
            ("다음 행동", "next_action"),
        ] {
            if !text(data, field).is_empty() {
                pane = pane
                    .child(section(label))
                    .child(text(data, field).to_owned());
            }
        }
        if rows(&data["completion_criteria"]).count() > 0 {
            pane = pane.child(section("완료 기준 · 수행 기록"));
            for item in rows(&data["completion_criteria"]) {
                pane = pane.child(format!(
                    "{}  {}",
                    if item["done"] == true { "✓" } else { "○" },
                    text(item, "text")
                ));
            }
        }
        pane = pane.child(
            toolbar()
                .child(section("하위 업무"))
                .child(div().flex_1())
                .child(
                    self.link("하위 업무 추가", Page::Compose(Some(id.into())), cx)
                        .ghost()
                        .icon(IconName::Plus),
                ),
        );
        for child in rows(&self.data.children).take(4) {
            pane = pane.child(self.link(
                format!(
                    "{}   ·   {}",
                    display(text(child, "status")),
                    text(child, "title")
                ),
                Page::Task(text(child, "id").into()),
                cx,
            ));
        }
        pane = pane.child(section("연결 자료"));
        #[cfg(windows)]
        {
            pane = pane.child(self.paste_button(id, None, cx));
        }
        for table in rows(&self.data.tables) {
            pane = pane.child(self.link(
                format!("▦ {}", text(table, "title")),
                Page::Excel {
                    task: Some(id.into()),
                    id: text(table, "id").into(),
                    version: None,
                    full: false,
                },
                cx,
            ));
            if let Some((_, img_data, preview)) = self
                .data
                .inline_tables
                .iter()
                .find(|(id, _, _)| id == text(table, "id"))
            {
                if let Some(image) = img_data {
                    pane = pane.child(img(image.clone()).max_w_full().max_h(px(220.)));
                } else {
                    pane = pane.child(preview.clone());
                }
            }
        }
        for resource in rows(&self.data.resources).filter(|r| r["source_type"] != "EXCEL") {
            pane = pane.child(self.link(text(resource, "title"), Self::linked_page(resource), cx));
        }
        if rows(&self.data.resources).next().is_none() {
            pane = pane.child(muted("연결한 자료가 없습니다.", cx));
        }
        pane.child(
            toolbar().child(
                self.operation("컨텍스트 갱신", "refresh_context", json!({"task":id}), cx)
                    .ghost(),
            ),
        )
    }

    fn task_tab(&self, id: &str, tab: &str, data: &Value, cx: &Cx) -> Div {
        let mut pane = stack();
        if tab == "하위 업무" {
            pane = pane.child(self.link("하위 업무 추가", Page::Compose(Some(id.into())), cx));
            for child in rows(data).take(PAGE) {
                pane = pane.child(self.link(
                    format!(
                        "{} · {}",
                        display(text(child, "status")),
                        text(child, "title")
                    ),
                    Page::Task(text(child, "id").into()),
                    cx,
                ));
            }
            return pane.child(self.pager(rows(data).count(), cx));
        }
        let mut tabs = toolbar();
        for name in ["자료", "관계", "컨텍스트", "제안"] {
            let btn = self.link(
                name,
                Page::TaskTab {
                    id: id.into(),
                    tab: name,
                },
                cx,
            );
            tabs = tabs.child(if tab == name { btn } else { btn.ghost() });
        }
        pane = pane.child(tabs);
        match tab {
            "관계" => {
                for (label, kind) in [
                    ("관련 업무 연결", "RELATED_TO"),
                    ("선행 업무 연결", "DEPENDS_ON"),
                    ("파생 업무 연결", "DERIVED_FROM"),
                    ("대체 대상 연결", "SUPERSEDES"),
                    ("중복 업무 연결", "DUPLICATE_OF"),
                ] {
                    pane = pane.child(self.edit(
                        label,
                        "add_relation",
                        json!({"from":id,"kind":kind}),
                        "to",
                        &json!(""),
                        cx,
                    ));
                }
                for edge in rows(data) {
                    pane = pane.child(format!(
                        "{} → {} · {}",
                        text(edge, "from_title"),
                        text(edge, "to_title"),
                        display(text(edge, "kind"))
                    ));
                }
            }
            "컨텍스트" => {
                pane = pane
                    .child(serde_yaml_ng::to_string(data).unwrap_or_default())
                    .child(self.operation(
                        "컨텍스트 갱신",
                        "refresh_context",
                        json!({"task":id}),
                        cx,
                    ));
            }
            "제안" => {
                for proposal in rows(data) {
                    pane =
                        pane.child(serde_yaml_ng::to_string(&proposal["body"]).unwrap_or_default());
                    if proposal["state"] == "PENDING" {
                        for (label, accept) in [("적용", true), ("거절", false)] {
                            pane = pane.child(self.operation(
                                format!("{} · {label}", text(proposal, "id")),
                                "decide_proposal",
                                json!({"id":proposal["id"],"accept":accept}),
                                cx,
                            ));
                        }
                    }
                }
            }
            _ => {
                #[cfg(windows)]
                {
                    pane = pane.child(self.paste_button(id, None, cx));
                }
                pane = pane.child(self.task_note_picker(cx));
                for resource in rows(data) {
                    let rid = text(resource, "id");
                    let page = if resource["source_type"] == "EXCEL" {
                        Page::Excel {
                            task: Some(id.into()),
                            id: rid.into(),
                            version: None,
                            full: false,
                        }
                    } else {
                        Self::linked_page(resource)
                    };
                    pane = pane.child(
                        toolbar()
                            .child(self.link(text(resource, "title"), page, cx))
                            .child(self.operation(
                                format!("연결 해제 · {}", text(resource, "title")),
                                "unlink",
                                json!({"task":id,"resource":rid}),
                                cx,
                            )),
                    );
                }
            }
        }
        pane.child(self.pager(rows(data).count(), cx))
    }

    fn contract_view(&self, id: &str, data: &Value, cx: &Cx) -> Div {
        let active = &data["spec_id"];
        let args = json!({"task":id,"expected_spec":active});
        let mut pane = stack()
            .gap_3()
            .child(section("검증 요약"))
            .child(muted(
                format!(
                    "채택 명세 v{}   ·   미완료 필수 하위 업무 {}건   ·   조건별 현재 상태",
                    data["number"], data["pending_children"]
                ),
                cx,
            ))
            .child(self.verdicts(data, false, cx))
            .child(muted(
                "새 실행을 요청하면 이전 판정은 이력으로만 남습니다. 현재 판정은 고정 증거가 일치하는 최신 실행의 결과입니다.",
                cx,
            ))
            .child(section("검증 조건"));
        if rows(&data["checks"]).next().is_none() {
            pane = pane.child(muted("채택 명세에 검증 조건이 없습니다.", cx));
        }
        for check in rows(&data["checks"]) {
            let run = &check["run"];
            let cid = text(check, "check_id");
            let current = text(check, "current");
            let last = &check["last_verdict"];
            let evidence = rows(&check["inputs"])
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            let mut bar = toolbar()
                .child(
                    div()
                        .min_w(px(140.))
                        .flex_1()
                        .child(text(check, "description").to_owned())
                        .child(muted(cid, cx)),
                )
                .child(
                    muted(format!("현재 · {}", detail::current_label(current)), cx)
                        .text_color(detail::verdict_color(current, cx)),
                );
            if matches!(text(run, "state"), "running" | "queued") {
                bar = bar.child(self.operation(
                    "실행 취소",
                    "contract_cancel_run",
                    json!({"run_id":run["id"]}),
                    cx,
                ));
            } else if check["configured"] == true {
                bar = bar.child(
                    self.operation(
                        "실행",
                        "contract_run_check",
                        json!({"task":id,"expected_spec":active,"check_id":cid}),
                        cx,
                    )
                    .icon(IconName::Play),
                );
            }
            if let Some(rid) = run["id"].as_str() {
                bar = bar.child(
                    self.link(
                        "상세",
                        Page::Run {
                            task: id.into(),
                            id: rid.into(),
                        },
                        cx,
                    )
                    .ghost(),
                );
            }
            let verdict = if let Some(value) = last["verdict"].as_str() {
                let label = if check["verdict"].is_null() {
                    "마지막 판정 (과거)"
                } else {
                    "마지막 판정"
                };
                format!(
                    "{label} · {value}   {}",
                    detail::verification_time(text(last, "time"))
                )
            } else {
                "마지막 판정 · 없음".into()
            };
            pane = pane.child(
                panel(cx)
                    .child(bar)
                    .child(muted(
                        format!(
                            "최신 실행 · {}   {}",
                            detail::run_state(run),
                            detail::verification_time(text(run, "time")),
                        ),
                        cx,
                    ))
                    .child(muted(verdict, cx))
                    .child(muted(
                        format!(
                            "입력 증거 · {}",
                            if evidence.is_empty() {
                                "미지정"
                            } else {
                                &evidence
                            }
                        ),
                        cx,
                    )),
            );
        }
        pane = pane.child(section("명세 버전")).child(self.edit(
            "새 명세 버전 저장",
            "contract_publish_spec",
            args.clone(),
            "specification",
            &data["specification"],
            cx,
        ));
        for revision in rows(&data["revisions"]).take(PAGE) {
            let mut row = toolbar().child(self.link(
                format!(
                    "v{} {} · 보기",
                    revision["number"],
                    if revision["id"] == *active {
                        "채택됨"
                    } else {
                        "미채택"
                    }
                ),
                Page::Spec {
                    task: id.into(),
                    id: text(revision, "id").into(),
                },
                cx,
            ));
            if revision["id"] != *active {
                row = row.child(self.operation(
                    format!(
                        "v{} 채택 · {}",
                        revision["number"],
                        local_time(text(revision, "created_at"))
                    ),
                    "contract_adopt_spec",
                    json!({"task":id,"expected_spec":active,"spec_id":revision["id"]}),
                    cx,
                ));
            }
            pane = pane.child(row);
        }
        pane = pane.child(section("증거 및 실행 이력"));
        for ev in rows(&data["evidence"]).take(PAGE) {
            let key = text(ev, "id").to_owned();
            pane = pane.child(
                toolbar()
                    .child(text(ev, "name").to_owned())
                    .child(muted(format!("{} B", ev["size"]), cx))
                    .child(
                        self.button("증거 ID 복사", cx, move |_, _, c| {
                            c.write_to_clipboard(ClipboardItem::new_string(key.clone()));
                            Ok(())
                        })
                        .ghost(),
                    ),
            );
        }
        for run in rows(&data["runs"]).take(PAGE) {
            pane = pane.child(self.link(
                format!(
                    "{} · {} · {} · {}",
                    if run["adopted_spec"] == true {
                        "채택 명세 이력"
                    } else {
                        "과거 명세 이력"
                    },
                    detail::verification_time(text(run, "time")),
                    text(run, "check_id"),
                    if run["state"] == "finished" {
                        text(run, "verdict")
                    } else {
                        detail::run_state(run)
                    }
                ),
                Page::Run {
                    task: id.into(),
                    id: text(run, "id").into(),
                },
                cx,
            ));
        }
        pane = pane.child(self.toggle("검증기 · 증거 추가 · 작업 폴더 관리", false, cx));
        if self.ui.more {
            pane = pane
                .child(self.edit(
                    "증거 파일 경로 추가",
                    "contract_add_evidence",
                    json!({"task":id,"role":"deliverable"}),
                    "path",
                    &json!(""),
                    cx,
                ))
                .child(self.edit(
                    "검증기 폴더 등록",
                    "contract_register_plugin",
                    json!({}),
                    "directory",
                    &json!(""),
                    cx,
                ))
                .child(text(&data["workspace"], "directory").to_owned());
            pane = pane.child(self.button("검증기 예제 생성", cx, |s, w, c| {
                s.form(
                    "새 플러그인 폴더와 Python 실행 파일",
                    "directory: ''\ninterpreter: ''\n".into(),
                    |store, input| {
                        let v: Value = serde_yaml_ng::from_str(input)?;
                        command(
                            store,
                            "contract_init_plugin",
                            json!({"directory":v["directory"],"interpreter":v["interpreter"]}),
                        )
                    },
                    w,
                    c,
                );
                Ok(())
            }));
            for plugin in rows(&self.data.resources) {
                pane = pane.child(format!(
                    "검증기: {} · {}",
                    text(plugin, "id"),
                    text(plugin, "version")
                ));
            }
            for (label, op) in [
                ("작업 폴더 준비", "contract_open_workspace"),
                ("파일 수정안 가져오기", "contract_import_workspace"),
                ("체크포인트 저장", "contract_checkpoint_workspace"),
                ("완료 작업 폴더 보관", "contract_archive_workspace"),
            ] {
                pane = pane.child(self.operation(label, op, args.clone(), cx));
            }
        }
        let count = ["runs", "evidence", "revisions"]
            .iter()
            .map(|name| rows(&data[name]).count())
            .max()
            .unwrap_or(0);
        pane.child(self.pager(count, cx))
    }

    fn excel_view(
        &self,
        task: &Option<String>,
        id: &str,
        version: &Option<String>,
        full: bool,
        cx: &Cx,
    ) -> Div {
        let data = &self.data.data;
        let page = |v, full| Page::Excel {
            task: task.clone(),
            id: id.into(),
            version: v,
            full,
        };
        let args =
            json!({"id":id,"task":task,"revision":data["revision"],"version":data["version_id"]});
        let mut actions = toolbar().child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(22.))
                .font_weight(FontWeight::BOLD)
                .child(text(data, "title").to_owned()),
        );
        let mut pane = stack().gap_3().flex_1().min_w_0();
        let mut preview = div()
            .id("excel-original")
            .w_full()
            .max_h(px(530.))
            .overflow_scroll();
        if let Some(image) = &self.image {
            preview = preview.child(if full {
                img(image.clone()).flex_shrink_0()
            } else {
                img(image.clone()).max_w_full().max_h(px(380.))
            });
            pane = pane.child(self.link(
                if full {
                    "작게 보기"
                } else {
                    "크게 보기"
                },
                page(version.clone(), !full),
                cx,
            ));
        } else {
            for row in rows(&data["rows"]) {
                preview = preview.child(
                    div().whitespace_nowrap().child(
                        rows(row)
                            .map(|c| text(c, "text"))
                            .collect::<Vec<_>>()
                            .join("  │  "),
                    ),
                );
            }
        }
        #[cfg(windows)]
        {
            let id = id.to_owned();
            let selected = text(data, "version_id").to_owned();
            actions = actions.child(
                self.button("서식 복사", cx, move |s, w, c| {
                    let (id, v) = (id.clone(), selected.clone());
                    s.submit(
                        move |store| {
                            let (html, text) = store.excel_clipboard(&id, Some(&v))?;
                            smoke_todo_core::excel::clipboard::write(&html, &text)?;
                            Ok(json!({"message":"Excel에 붙여넣을 수 있습니다."}))
                        },
                        w,
                        c,
                    );
                    Ok(())
                })
                .icon(IconName::Copy)
                .primary(),
            );
        }
        pane = pane.child(panel(cx).child(preview).child(muted(
            format!("v{} 조회 중   ·   {}행", data["number"], data["total_rows"]),
            cx,
        )));
        let mut side = stack()
            .gap_3()
            .bg(cx.theme().sidebar)
            .p_4()
            .rounded_md()
            .child(section("버전 이력"));
        for v in rows(&data["history"]).take(PAGE) {
            let selected = v["id"] == data["version_id"];
            let label = format!(
                "v{}{}{}{}",
                v["number"],
                if v["latest"] == 1 { " · 최신" } else { "" },
                if selected { " · 조회 중" } else { "" },
                if v["pinned"] == 1 {
                    " · 고정 증거"
                } else {
                    ""
                }
            );
            let mut row = stack().gap_1().rounded_md().p_1();
            if selected {
                row = row
                    .bg(cx.theme().accent)
                    .border_1()
                    .border_color(cx.theme().ring);
            }
            side = side.child(
                row.child(
                    self.link(label, page(Some(text(v, "id").into()), false), cx)
                        .ghost(),
                )
                .child(muted(local_time(text(v, "created_at")), cx)),
            );
        }
        if let Some(task) = task {
            #[cfg(windows)]
            {
                side = side.child(self.paste_button(task, Some(data), cx));
            }
            actions = actions
                .child(self.edit(
                    "내보내기",
                    "excel_export",
                    args.clone(),
                    "directory",
                    &json!(""),
                    cx,
                ))
                .child(self.toggle("더보기", false, cx));
            pane = pane
                .child(self.operation("이 버전을 증거로 고정", "excel_pin", args.clone(), cx))
                .child(self.link("업무로 돌아가기", Page::Task(task.clone()), cx));
            if self.ui.more {
                side = side.child(
                    self.button("표와 교체 이력 삭제", cx, move |s, w, c| {
                        let args = args.clone();
                        s.form(
                            "고정 증거는 보존합니다. 확인하려면 ‘삭제’를 입력하세요.",
                            String::new(),
                            move |store, input| {
                                ensure!(input.trim() == "삭제", "확인 문구가 다릅니다");
                                command(store, "excel_delete", args.clone())?;
                                Ok(json!({"return_to_task":args["task"]}))
                            },
                            w,
                            c,
                        );
                        Ok(())
                    })
                    .danger(),
                );
            }
        }
        side = side
            .child(muted(
                "고정한 증거는 표를 교체하거나 삭제해도 유지됩니다.",
                cx,
            ))
            .child(self.pager(rows(&data["history"]).count(), cx));
        let body = if self.ui.compact {
            stack().child(pane.flex_none()).child(side)
        } else {
            div()
                .flex()
                .items_start()
                .gap_4()
                .child(pane)
                .child(side.w(px(300.)).flex_shrink_0())
        };
        stack().gap_4().child(actions).child(body)
    }

    fn set_oc_path(store: &Store, value: &str) -> Result<Value> {
        let mut settings = store.settings()?;
        let path = value.trim().trim_matches('"');
        ensure!(!path.is_empty(), "실행 파일의 전체 경로를 입력하세요.");
        settings.opencode.executable = path.into();
        let found = smoke_todo_core::opencode::locate(store.root(), &settings)?;
        command(store, "save_settings", json!({"settings":settings}))?;
        Ok(json!({"message":"OpenCode 실행 파일을 저장했습니다.", "oc_path":found}))
    }

    pub(super) fn choose_path(
        &mut self,
        prompt: &'static str,
        directory: bool,
        apply: fn(&Store, &str) -> Result<Value>,
        w: &Window,
        cx: &mut Cx,
    ) {
        self.keys.recording = None;
        let page = self.page.clone();
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(prompt.into()),
        });
        cx.spawn_in(w, async move |weak, c| {
            let result = picker.await;
            let _ = weak.update_in(c, |s, w, c| {
                if s.page != page || s.saving {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            let path = path.to_string_lossy().into_owned();
                            s.submit(move |store| apply(store, &path), w, c);
                        }
                    }
                    Ok(Err(e)) => s.notice = e.to_string(),
                    _ => {}
                }
                c.notify();
            });
        })
        .detach();
    }

    fn oc_view(&self, cx: &Cx) -> Div {
        let config = &self.data.data["opencode"];
        let path = text(config, "executable").to_owned();
        let current = if !path.is_empty() {
            format!("직접 지정 · {path}")
        } else if let Some(found) = &self.detected_oc {
            format!("자동 탐색 · {found}")
        } else {
            match text(config, "runtime") {
                "powershell" => "자동 탐색 · Windows PowerShell",
                "wsl" => "자동 탐색 · WSL",
                _ => "자동 탐색 · WSL 우선, 실행 환경이 없으면 Windows PowerShell",
            }
            .to_owned()
        };
        let check = self.button("경로 확인", cx, |s, w, c| {
            s.keys.recording = None;
            s.detected_oc = None;
            s.submit(
                |store| {
                    let found =
                        smoke_todo_core::opencode::locate(store.root(), &store.settings()?)?;
                    Ok(json!({"message":format!("OpenCode · {found}"),"oc_path":found}))
                },
                w,
                c,
            );
            Ok(())
        });
        let manual = self.button("직접 입력", cx, move |s, w, c| {
            s.form(
                "OpenCode 실행 파일 · Windows 또는 WSL의 전체 경로",
                path.clone(),
                Self::set_oc_path,
                w,
                c,
            );
            Ok(())
        });
        let browse = self.button("파일 선택", cx, |s, w, c| {
            s.choose_path("OpenCode 실행 파일 선택", false, Self::set_oc_path, w, c);
            Ok(())
        });
        let auto = self.button("자동 탐색으로 복원", cx, |s, w, c| {
            s.keys.recording = None;
            s.detected_oc = None;
            s.submit(
                |store| {
                    let mut settings = store.settings()?;
                    settings.opencode.runtime = "auto".into();
                    settings.opencode.executable.clear();
                    command(store, "save_settings", json!({"settings":settings}))?;
                    Ok(json!({"message":"OpenCode 실행 시 자동으로 경로를 찾습니다."}))
                },
                w,
                c,
            );
            Ok(())
        });
        panel(cx)
            .child(section("OpenCode 실행 파일"))
            .child(muted(current, cx))
            .child(
                toolbar()
                    .child(check)
                    .child(browse)
                    .child(manual)
                    .child(auto.ghost()),
            )
    }

    fn theme_options(&self, cx: &Cx) -> Div {
        let mut row = toolbar().child(section("화면 테마")).child(div().flex_1());
        for (label, icon, mode, value) in [
            ("라이트", IconName::Sun, ThemeMode::Light, "light"),
            ("다크", IconName::Moon, ThemeMode::Dark, "dark"),
        ] {
            let selected = cx.theme().is_dark() == (mode == ThemeMode::Dark);
            let button = self
                .button(label, cx, move |s, w, c| {
                    s.keys.recording = None;
                    std::fs::write(s.store.root().join("theme"), value)?;
                    forest::theme(mode, Some(w), c);
                    Ok(())
                })
                .icon(icon);
            row = row.child(if selected { button.primary() } else { button });
        }
        panel(cx).child(row)
    }

    fn settings_view(&self, cx: &Cx) -> Div {
        if let Some(editor) = &self.oc.editor {
            return editor.view(self, cx);
        }
        let mut options = self.data.data.clone();
        if let Some(map) = options.as_object_mut() {
            map.remove("shortcuts");
        }
        let advanced = self.button("고급 환경 설정 · YAML", cx, move |s, w, c| {
            s.detected_oc = None;
            s.form(
                "고급 환경 설정 · 단축키는 설정 화면에서 변경하세요",
                serde_yaml_ng::to_string(&options)?,
                |store, input| {
                    let mut settings: Value = serde_yaml_ng::from_str(input)?;
                    ensure!(
                        settings.is_object() && settings.get("shortcuts").is_none(),
                        "단축키는 설정 화면에서 변경하세요."
                    );
                    settings["shortcuts"] = json!(store.settings()?.shortcuts);
                    command(store, "save_settings", json!({"settings":settings}))
                },
                w,
                c,
            );
            Ok(())
        });
        let mut actions = toolbar();
        for (label, restore) in [("백업 만들기", false), ("백업 복원", true)] {
            actions = actions.child(self.button(label, cx, move |s, w, c| {
                s.form(
                    if restore {
                        "복원할 폴더 경로 · backup.json이 들어 있는 폴더"
                    } else {
                        "백업을 저장할 폴더 경로"
                    },
                    String::new(),
                    move |store, input| {
                        ensure!(!input.trim().is_empty(), "폴더 경로를 입력하세요");
                        let path = std::path::Path::new(input.trim());
                        if restore {
                            store.prepare_restore(path)?;
                            Ok(json!({"message":"앱을 종료하고 다시 열면 복원됩니다."}))
                        } else {
                            Ok(json!({"directory":store.create_backup(path)?}))
                        }
                    },
                    w,
                    c,
                );
                Ok(())
            }));
        }
        stack().gap_4()
            .child(self.theme_options(cx))
            .child(self.vault_options(cx))
            .child(self.external_vault_options(cx))
            .child(self.omp_options(cx))
            .child(self.oc_view(cx))
            .child(self.search_model_options(cx))
            .child(self.capture_options(&self.data.data, cx))
            .child(self.shortcuts_view(cx))
            .child(panel(cx).child(section("백업 및 복원"))
                .child(muted("업무 DB, 첨부, 문서·보드와 문서 이력을 포함합니다. 외부 Vault 및 내보낸 PNG는 별도입니다. 복원은 앱을 완전히 종료한 뒤 다시 열면 적용됩니다.",cx))
                .child(actions))
            .child(toolbar().child(advanced))
    }
}
