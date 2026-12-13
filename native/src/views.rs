use super::*;
use workspace::{PAGE, rows};

impl Console {
    fn operation(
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

    fn edit(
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
            Page::Spec{task,id}=>return pane.child(self.link("명세 및 검증",Page::Contract(task.clone()),cx))
                .child(id.clone()).child(serde_yaml_ng::to_string(data).unwrap_or_default()),
            Page::Excel{task,id,version,full}=>return self.excel_view(task,id,version,*full,cx),
            Page::Settings=>return self.settings_view(cx),
            Page::Palette=>{
                return pane.child(self.link("업무 추가 · Ctrl+Alt+T",Page::Compose(None),cx))
                    .child(self.link("업무 보드",Page::Board("INBOX".into()),cx))
                    .child(self.link("캡처 및 빠른 메모",Page::Captures,cx))
                    .child(self.link("통합 검색",Page::Search{scope:"search",text:String::new()},cx));
            }
            Page::TaskTab{id,tab}=>return self.task_tab(id,tab,data,cx),
            Page::Run{task,..}=>return pane.child(self.link("검증 이력",Page::Contract(task.clone()),cx))
                .child(serde_yaml_ng::to_string(data).unwrap_or_default()),
            Page::Compose(_)=>return self.composer(cx),
            Page::Search{scope,..}=>{
                let scope=*scope;
                pane=pane.child(Input::new(&self.search)).child(toolbar()
                    .child(self.button("검색",cx,move |s,w,c|s.go(Page::Search{scope,text:s.search.read(c).value().to_string()},w,c)))
                    .child(self.button("외부 RAG 검색",cx,|s,w,c|s.go(Page::Search{scope:"rag",text:s.search.read(c).value().to_string()},w,c))));
            }
            Page::Board(_)=>return self.board(cx),
            Page::Calendar(week)=>return self.calendar(*week,cx),
            Page::Tree(Some(parent))=>pane=pane.child(self.link("상위 업무",Page::Task(parent.clone()),cx)),
            Page::Projects=>pane=pane.child(self.edit("프로젝트 만들기","create_project",json!({"color":"#5ba7c9"}),"title",&json!(""),cx)),
            Page::Captures=>{
                pane=pane.child(self.edit("빠른 메모","save_note",json!({"title":"빠른 메모","task":null}),"text",&json!(""),cx));
                #[cfg(windows)]
                {pane=pane.child(self.capture_actions(cx));}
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
                for event in rows(data).take(PAGE){pane=pane.child(format!("{} · {} · r{}",text(event,"occurred_at"),text(event,"event_type"),event["new_revision"]));}
                return pane.child(self.pager(rows(data).count(),cx));
            }
            Page::Resource(id)=>{
                if data["source_type"]=="EXCEL" {pane=pane.child(self.link("Excel 표 열기",Page::Excel{task:None,id:id.clone(),version:None,full:false},cx));}
                for row in rows(&self.data.tables).take(5){
                    pane=pane.child(rows(row).take(8).map(|cell|text(cell,"text")).collect::<Vec<_>>().join(" │ "));
                }
                if let Some(image)=&self.image{pane=pane.child(img(image.clone()).max_w_full().max_h(px(420.)));}
                return pane.child(text(data,"title").to_owned()).child(text(data,"description").to_owned())
                    .child(self.edit("업무 ID로 연결","link",json!({"resource":id}),"task",&json!(""),cx));
            }
            Page::Document(path)=>{
                return pane.child(gpui_kit::component::text::TextView::markdown("document",text(data,"text").to_owned())
                    .link(|_,_|None).image_source(|_|Arc::new(Image::empty()).into()))
                    .child(self.edit("업무에 자료 연결","save_external",json!({"source":"VAULT","source_key":path,"title":path,"description":""}),"task",&json!(""),cx));
            }
            Page::Mail(id)=>return pane.child(serde_yaml_ng::to_string(data).unwrap_or_default())
                .child(self.edit("업무에 메일 연결","save_external",json!({"source":"RAG","source_key":id,"title":data["title"].as_str().unwrap_or(id),"description":""}),"task",&json!(""),cx)),
            _=>{}
        }
        for row in rows(data).take(PAGE) {
            let id = text(row, "id").to_owned();
            let page = match (text(row, "source"), &self.page) {
                ("VAULT", _) => Page::Document(id.clone()),
                ("RAG", _) => Page::Mail(id.clone()),
                ("RESOURCE", _) | (_, Page::Captures) => Page::Resource(id.clone()),
                (_, Page::Projects) => {
                    pane = pane.child(self.link(text(row, "title"), Page::Board(id), cx));
                    continue;
                }
                _ => Page::Task(id.clone()),
            };
            let mut line = toolbar()
                .child(self.link(text(row, "title"), page, cx))
                .child(text(row, "status").to_owned());
            for field in ["scheduled_at", "due_at"] {
                if let Some(date) = row[field].as_str() {
                    line = line.child(date.to_owned());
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

    fn task_view(&self, id: &str, data: &Value, cx: &Cx) -> Div {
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
        let mut pane = stack()
            .child(div().text_xl().child(text(data, "title").to_owned()))
            .child(text(data, "description").to_owned())
            .child(format!(
                "{} · {} · r{} · {}",
                text(data, "status"),
                text(data, "lifecycle"),
                data["revision"],
                id
            ))
            .child(
                toolbar()
                    .child(self.edit(
                        "업무 편집",
                        "edit_task",
                        args.clone(),
                        "fields",
                        &fields,
                        cx,
                    ))
                    .child(self.link("하위 업무 추가", Page::Compose(Some(id.into())), cx))
                    .child(self.link("하위 업무 목록", Page::Tree(Some(id.into())), cx))
                    .child(self.link("명세 및 검증", Page::Contract(id.into()), cx))
                    .child(self.link("변경 이력", Page::History(id.into()), cx)),
            );
        pane = pane.child(self.edit(
            "다른 업무로 병합 · 대상 ID",
            "merge_task",
            args.clone(),
            "into",
            &json!(""),
            cx,
        ));
        let transitions: &[&str] = match text(data, "status") {
            "INBOX" => &["TODO", "IN_PROGRESS", "CANCELLED"],
            "TODO" => &["IN_PROGRESS", "WAITING", "CANCELLED"],
            "WAITING" => &["TODO", "IN_PROGRESS", "DONE", "CANCELLED"],
            "IN_PROGRESS" => &["TODO", "WAITING", "DONE", "CANCELLED"],
            "DONE" => &["IN_PROGRESS", "ARCHIVED"],
            "CANCELLED" => &["TODO", "ARCHIVED"],
            _ => &[],
        };
        let mut moves = toolbar();
        for status in transitions.iter().copied().chain(
            data["archived_from"]
                .as_str()
                .filter(|_| data["status"] == "ARCHIVED"),
        ) {
            let mut req = args.clone();
            req["status"] = json!(status);
            moves = moves.child(self.operation(format!("→ {status}"), "move_task", req, cx));
        }
        pane = pane.child(moves).child("연결 자료");
        let mut tabs = toolbar();
        for tab in ["자료", "관계", "컨텍스트", "제안"] {
            tabs = tabs.child(self.link(tab, Page::TaskTab { id: id.into(), tab }, cx));
        }
        pane = pane.child(tabs);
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
            pane = pane.child(self.link(
                text(resource, "title"),
                Page::Resource(text(resource, "id").into()),
                cx,
            ));
        }
        pane.child(self.operation("컨텍스트 갱신", "refresh_context", json!({"task":id}), cx))
    }

    fn task_tab(&self, id: &str, tab: &str, data: &Value, cx: &Cx) -> Div {
        let mut pane = stack().child(self.link("업무 상세", Page::Task(id.into()), cx));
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
                        text(edge, "kind")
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
                        Page::Resource(rid.into())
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
            .child(self.link("업무 상세", Page::Task(id.into()), cx))
            .child(format!(
                "채택 명세 {} · 필수 미완료 하위 업무 {}",
                active, data["pending_children"]
            ))
            .child(self.edit(
                "새 명세 버전 저장",
                "contract_publish_spec",
                args.clone(),
                "specification",
                &data["specification"],
                cx,
            ));
        for revision in rows(&data["revisions"]) {
            pane = pane.child(self.link(
                format!("v{} 명세 보기", revision["number"]),
                Page::Spec {
                    task: id.into(),
                    id: text(revision, "id").into(),
                },
                cx,
            ));
            if revision["id"] != *active {
                pane = pane.child(self.operation(
                    format!(
                        "v{} 채택 · {}",
                        revision["number"],
                        text(revision, "created_at")
                    ),
                    "contract_adopt_spec",
                    json!({"task":id,"expected_spec":active,"spec_id":revision["id"]}),
                    cx,
                ));
            }
        }
        for check in rows(&data["checks"]) {
            let run = &check["run"];
            let check_id = text(check, "check_id");
            let mut bar = toolbar().child(format!(
                "{check_id} · {} {}",
                text(run, "state"),
                text(run, "verdict")
            ));
            if matches!(text(run, "state"), "running" | "queued") {
                bar = bar.child(self.operation(
                    "검증 취소",
                    "contract_cancel_run",
                    json!({"run_id":run["id"]}),
                    cx,
                ));
            } else if check["configured"] == true {
                bar = bar.child(self.operation(
                    format!("{check_id} 실행"),
                    "contract_run_check",
                    json!({"task":id,"expected_spec":active,"check_id":check_id}),
                    cx,
                ));
            }
            pane = pane.child(bar);
        }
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
        for evidence in rows(&data["evidence"]) {
            pane = pane.child(format!(
                "증거: {} · {} · {}",
                text(evidence, "role"),
                text(evidence, "name"),
                text(evidence, "id")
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
        for run in rows(&data["runs"]) {
            pane = pane.child(self.link(
                format!(
                    "{} · {} · {} {} · {}",
                    text(run, "created_at"),
                    text(run, "check_id"),
                    text(run, "state"),
                    text(run, "verdict"),
                    text(run, "error")
                ),
                Page::Run {
                    task: id.into(),
                    id: text(run, "id").into(),
                },
                cx,
            ));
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
        let mut pane = stack().child(format!("{} · v{}", text(data, "title"), data["number"]));
        if let Some(image) = &self.image {
            pane = pane
                .child(
                    img(image.clone())
                        .max_w_full()
                        .max_h(px(if full { 1200. } else { 350. })),
                )
                .child(self.link(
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
                pane = pane.child(
                    rows(row)
                        .map(|c| text(c, "text"))
                        .collect::<Vec<_>>()
                        .join("  │  "),
                );
            }
        }
        #[cfg(windows)]
        {
            let id = id.to_owned();
            let selected = text(data, "version_id").to_owned();
            pane = pane.child(self.button("서식 있는 HTML 복사", cx, move |s, w, c| {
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
            }));
        }
        for v in rows(&data["history"]) {
            pane = pane.child(self.link(
                format!("v{} · {}", v["number"], text(v, "created_at")),
                page(Some(text(v, "id").into()), false),
                cx,
            ));
        }
        if let Some(task) = task {
            #[cfg(windows)]
            {
                pane = pane.child(self.paste_button(task, Some(data), cx));
            }
            pane = pane
                .child(self.operation("이 버전을 증거로 고정", "excel_pin", args.clone(), cx))
                .child(self.edit(
                    "파일 내보내기 · 대상 폴더",
                    "excel_export",
                    args.clone(),
                    "directory",
                    &json!(""),
                    cx,
                ))
                .child(self.link("업무로 돌아가기", Page::Task(task.clone()), cx));
            pane = pane.child(self.button("표와 교체 이력 삭제", cx, move |s, w, c| {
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
            }));
        }
        pane.child(self.pager(rows(&data["history"]).count(), cx))
    }

    fn settings_view(&self, cx: &Cx) -> Div {
        let mut pane = stack().child(self.edit(
            "환경 설정 편집",
            "save_settings",
            json!({}),
            "settings",
            &self.data.data,
            cx,
        ));
        pane=pane.child(self.button("등록된 OC 모델 조회",cx,|s,w,c|{
            s.submit(|store|{
                let value=store.query("assistant_models",json!({"configuration":store.settings()?.opencode}))?;
                Ok(json!({"message": rows(&value).filter_map(Value::as_str).collect::<Vec<_>>().join("\n")}))
            },w,c);Ok(())
        }));
        for (label, restore) in [
            ("백업할 폴더", false),
            ("복원할 백업 폴더 · 재시작 시 적용", true),
        ] {
            pane = pane.child(self.button(label, cx, move |s, w, c| {
                s.form(
                    label,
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
        pane
    }
}
