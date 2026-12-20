use super::*;
use gpui_kit::component::Disableable;
use gpui_kit::prelude::FluentBuilder;

type Pt = Point<f32>;
const FONT: f32 = 20.;
const LINE: f32 = 1.15;

pub(super) fn empty() -> String {
    json!({
        "type":"excalidraw", "version":2, "source":"https://github.com/SMOKE-19/smoke-todo",
        "elements":[], "appState":{"viewBackgroundColor":"#ffffff","gridSize":null}, "files":{}
    })
    .to_string()
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pen,
    Rect,
    Arrow,
    Text,
}

#[derive(Clone)]
enum Shape {
    Pen(Vec<Pt>),
    Rect([Pt; 2], Option<Rgba>),
    Arrow(Vec<Pt>),
    Text([Pt; 2], Vec<SharedString>),
}

#[derive(Clone)]
struct Figure {
    shape: Shape,
    ink: Rgba,
    weight: f32,
}

fn number(value: &Value) -> Option<f32> {
    let n = value.as_f64()? as f32;
    n.is_finite().then_some(n)
}

fn color(value: &Value) -> Option<Rgba> {
    let s = value.as_str()?;
    if s == "transparent" {
        return Some(Rgba::default());
    }
    Rgba::try_from(s).ok()
}

impl Figure {
    fn import(v: &Value) -> Option<Self> {
        if number(&v["angle"]).unwrap_or_default() != 0. {
            return None;
        }
        let origin = point(number(&v["x"])?, number(&v["y"])?);
        let corners = || {
            Some([
                origin,
                origin + point(number(&v["width"])?, number(&v["height"])?),
            ])
        };
        let opacity = number(&v["opacity"]).unwrap_or(100.) / 100.;
        let mut weight = number(&v["strokeWidth"]).unwrap_or(2.).clamp(0.5, 100.);
        let shape = match v["type"].as_str()? {
            "rectangle" => Shape::Rect(
                corners()?,
                color(&v["backgroundColor"]).map(|c| c.opacity(opacity)),
            ),
            "arrow" | "freedraw" | "line" => {
                let points = v["points"].as_array()?;
                if points.len() < 2 {
                    return None;
                }
                let points = points
                    .iter()
                    .map(|p| Some(origin + point(number(&p[0])?, number(&p[1])?)))
                    .collect::<Option<Vec<_>>>()?;
                if v["type"] == "arrow" && v.get("endArrowhead") != Some(&Value::Null) {
                    Shape::Arrow(points)
                } else {
                    Shape::Pen(points)
                }
            }
            "text" => {
                weight = number(&v["fontSize"]).unwrap_or(FONT).clamp(1., 512.);
                Shape::Text(
                    corners()?,
                    v["text"]
                        .as_str()?
                        .lines()
                        .map(|s| s.to_owned().into())
                        .collect(),
                )
            }
            _ => return None,
        };
        let figure = Self {
            shape,
            ink: color(&v["strokeColor"])
                .unwrap_or(rgb(0x1b1b1f))
                .opacity(opacity),
            weight,
        };
        // Leave extreme coordinates in the file rather than sending them to the tessellator.
        figure
            .points()
            .iter()
            .all(|p| p.x.abs() <= 1e8 && p.y.abs() <= 1e8)
            .then_some(figure)
    }

    fn points(&self) -> &[Pt] {
        match &self.shape {
            Shape::Pen(p) | Shape::Arrow(p) => p,
            Shape::Rect(p, _) | Shape::Text(p, _) => p,
        }
    }

    fn bounds(&self) -> Bounds<f32> {
        let points = self.points();
        let (mut lo, mut hi) = (points[0], points[0]);
        for p in &points[1..] {
            lo = lo.min(p);
            hi = hi.max(p);
        }
        Bounds::from_corners(lo, hi)
    }

    fn element(&self) -> Value {
        let bounds = self.bounds();
        let id = Uuid::new_v4();
        let mut value = json!({
            "id":id.simple().to_string(), "x":bounds.origin.x, "y":bounds.origin.y,
            "width":bounds.size.width, "height":bounds.size.height, "angle":0,
            "strokeColor":format!("#{:06x}", u32::from(self.ink) >> 8), "backgroundColor":"transparent",
            "fillStyle":"solid", "strokeWidth":2, "strokeStyle":"solid", "roughness":0,
            "opacity":100, "groupIds":[], "frameId":null, "roundness":null, "boundElements":null,
            "seed":id.as_fields().0 & 0x7fffffff, "version":1, "versionNonce":id.as_u128() as u32 & 0x7fffffff,
            "updated":chrono::Utc::now().timestamp_millis(), "isDeleted":false, "link":null, "locked":false
        });
        match &self.shape {
            Shape::Rect(..) => value["type"] = json!("rectangle"),
            Shape::Pen(points) | Shape::Arrow(points) => {
                // Excalidraw paths are relative to the first point, not the bounding box.
                let start = points[0];
                value["x"] = json!(start.x);
                value["y"] = json!(start.y);
                value["points"] = Value::Array(
                    points
                        .iter()
                        .map(|p| json!([p.x - start.x, p.y - start.y]))
                        .collect(),
                );
                value["lastCommittedPoint"] = Value::Null;
                if matches!(self.shape, Shape::Arrow(_)) {
                    value["type"] = json!("arrow");
                    value["startBinding"] = Value::Null;
                    value["endBinding"] = Value::Null;
                    value["startArrowhead"] = Value::Null;
                    value["endArrowhead"] = json!("arrow");
                    value["elbowed"] = json!(false);
                } else {
                    value["type"] = json!("freedraw");
                    value["pressures"] = json!([]);
                    value["simulatePressure"] = json!(true);
                }
            }
            Shape::Text(_, lines) => {
                let label = lines
                    .iter()
                    .map(|s| s.as_ref())
                    .collect::<Vec<&str>>()
                    .join("\n");
                value["type"] = json!("text");
                value["text"] = json!(label);
                value["originalText"] = Value::String(label);
                value["fontSize"] = json!(self.weight);
                value["fontFamily"] = json!(2);
                value["textAlign"] = json!("left");
                value["verticalAlign"] = json!("top");
                value["containerId"] = Value::Null;
                value["autoResize"] = json!(true);
                value["lineHeight"] = json!(LINE);
            }
        }
        value
    }

    fn extend(&mut self, end: Pt, scale: f32) {
        match &mut self.shape {
            Shape::Rect(points, _) => points[1] = end,
            Shape::Arrow(points) => points[1] = end,
            Shape::Pen(points) => {
                let delta = end - points[points.len() - 1];
                if delta.x.hypot(delta.y) * scale >= 1. {
                    points.push(end);
                }
            }
            Shape::Text(..) => {}
        }
    }

    fn drawable(&self) -> bool {
        match &self.shape {
            Shape::Rect([a, b], _) => a.x != b.x && a.y != b.y,
            Shape::Arrow(p) => p[0] != p[1],
            Shape::Pen(p) => p.len() > 1,
            Shape::Text(..) => true,
        }
    }

    fn paint(&self, view: Viewport, w: &mut Window, cx: &mut App) {
        if !self.drawable() {
            return;
        }
        let screen = |p| view.screen(p);
        let weight = px((self.weight * view.scale).max(0.75));
        if let Shape::Text([origin, end], lines) = &self.shape {
            let mut at = screen(*origin);
            let height = (screen(*end).y - at.y) / lines.len().max(1) as f32;
            for line in lines {
                let mut run = w.text_style().to_run(line.len());
                run.color = self.ink.into();
                let glyphs = w
                    .text_system()
                    .shape_line(line.clone(), weight, &[run], None);
                let _ = glyphs.paint(at, height, TextAlign::Left, None, w, cx);
                at.y += height;
            }
            return;
        }
        let mut path = PathBuilder::stroke(weight);
        match &self.shape {
            Shape::Rect([a, b], background) => {
                let (a, b) = (screen(a.min(b)), screen(a.max(b)));
                if let Some(bg) = background
                    && bg.a > 0.
                {
                    w.paint_quad(fill(Bounds::from_corners(a, b), *bg));
                }
                path.move_to(a);
                path.line_to(point(b.x, a.y));
                path.line_to(b);
                path.line_to(point(a.x, b.y));
                path.close();
            }
            Shape::Arrow(points) | Shape::Pen(points) => {
                path.move_to(screen(points[0]));
                for &p in &points[1..] {
                    path.line_to(screen(p));
                }
                if matches!(self.shape, Shape::Arrow(_)) {
                    let tip = points[points.len() - 1];
                    let d = tip - points[points.len() - 2];
                    let len = d.x.hypot(d.y);
                    if len > 0. {
                        let back = d * (12. / len).min(0.5);
                        let side = point(-back.y, back.x) * 0.5;
                        path.move_to(screen(tip - back + side));
                        path.line_to(screen(tip));
                        path.line_to(screen(tip - back - side));
                    }
                }
            }
            Shape::Text(..) => unreachable!(),
        }
        if let Ok(path) = path.build() {
            w.paint_path(path, self.ink);
        }
    }
}

// The preview is deliberately lossy. Only append to the original document when saving;
// in particular, never rewrite imported elements from the subset that we can paint.
struct Sheet {
    document_id: String,
    original: Arc<String>,
    paper: Rgba,
    imported: Vec<Figure>,
    added: Arc<Vec<Figure>>,
    skipped: usize,
    extent: Option<Bounds<f32>>,
    stale: bool,
}

impl Sheet {
    fn open(source: String) -> Result<Self> {
        let doc: Value = serde_json::from_str(&source)
            .map_err(|e| anyhow::anyhow!("화이트보드 JSON 오류: {e}"))?;
        ensure!(doc["type"] == "excalidraw", "Excalidraw 문서가 아닙니다.");
        let elements = doc["elements"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Excalidraw 도형 목록이 올바르지 않습니다."))?;
        let mut imported = Vec::new();
        let mut skipped = 0;
        for element in elements {
            if element["isDeleted"] == true {
                continue;
            }
            match Figure::import(element) {
                Some(f) => imported.push(f),
                None => skipped += 1,
            }
        }
        let paper = color(&doc["appState"]["viewBackgroundColor"])
            .map_or(rgb(0xffffff), |c| rgb(0xffffff).blend(c));
        let extent = imported
            .iter()
            .map(Figure::bounds)
            .reduce(|a, b| a.union(&b));
        Ok(Self {
            document_id: String::new(),
            original: Arc::new(source),
            paper,
            imported,
            added: Arc::default(),
            skipped,
            extent,
            stale: false,
        })
    }

    fn append(original: &str, figures: &[Figure]) -> Result<String> {
        let mut doc: Value = serde_json::from_str(original)?;
        let elements = doc["elements"]
            .as_array_mut()
            .ok_or_else(|| anyhow::anyhow!("도형 목록을 찾을 수 없습니다."))?;
        elements.extend(figures.iter().map(Figure::element));
        Ok(serde_json::to_string(&doc)?)
    }

    fn include_draft(&mut self) {
        for f in self.added.iter() {
            let bounds = f.bounds();
            self.extent = Some(self.extent.map_or(bounds, |e| e.union(&bounds)));
        }
    }

    fn update_base(&mut self, source: String) -> Result<()> {
        let mut latest = Self::open(source)?;
        latest.added = std::mem::take(&mut self.added);
        latest.include_draft();
        *self = latest;
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct Viewport {
    bounds: Bounds<Pixels>,
    offset: Pt,
    scale: f32,
}

impl Viewport {
    fn fit(bounds: Bounds<Pixels>, extent: Option<Bounds<f32>>) -> Self {
        let mut view = Self {
            bounds,
            offset: Pt::default(),
            scale: 1.,
        };
        if let Some(area) = extent {
            let width = (f32::from(bounds.size.width) - 32.).max(1.);
            let height = (f32::from(bounds.size.height) - 32.).max(1.);
            view.scale = 1f32
                .min(width / area.size.width.max(1.))
                .min(height / area.size.height.max(1.));
            let adjust = |x: f32, len: f32, limit: f32| {
                let a = x * view.scale;
                let b = a + len * view.scale;
                if a >= 0. && b <= limit + 32. {
                    0.
                } else {
                    16. + (limit - b - a) / 2.
                }
            };
            view.offset = point(
                adjust(area.origin.x, area.size.width, width),
                adjust(area.origin.y, area.size.height, height),
            );
        }
        view
    }

    fn screen(self, p: Pt) -> Point<Pixels> {
        let local = p * self.scale + self.offset;
        self.bounds.origin + point(px(local.x), px(local.y))
    }

    fn drawing(self, mouse: Point<Pixels>) -> Pt {
        let local = mouse
            .max(&self.bounds.origin)
            .min(&self.bounds.bottom_right())
            - self.bounds.origin;
        (point(f32::from(local.x), f32::from(local.y)) - self.offset) / self.scale
    }
}

pub(super) struct Board {
    sheets: HashMap<String, Sheet>,
    error: Option<String>,
    tool: Tool,
    label: Entity<InputState>,
    view: Viewport,
    stroke: Option<Figure>,
    history: bool,
    fetching: bool,
    preview: Option<(String, Sheet)>,
}

impl Board {
    pub(super) fn new(w: &mut Window, cx: &mut Cx) -> Self {
        Self {
            sheets: HashMap::new(),
            error: None,
            tool: Tool::Pen,
            label: cx.new(|c| {
                InputState::new(w, c).placeholder("글자를 입력한 뒤 캔버스에서 위치를 클릭하세요")
            }),
            view: Viewport::default(),
            stroke: None,
            history: false,
            fetching: false,
            preview: None,
        }
    }

    fn visible(&self, path: &str) -> Option<&Sheet> {
        self.preview
            .as_ref()
            .map(|(_, sheet)| sheet)
            .or_else(|| self.sheets.get(path))
    }
}

impl Console {
    pub(super) fn board_loaded(&mut self, _: &mut Window, _: &mut Cx) {
        let board = &mut self.whiteboard;
        board.stroke = None;
        board.preview = None;
        board.history = false;
        board.fetching = false;
        board.error = None;
        board.sheets.retain(|_, s| !s.added.is_empty());
        let path = text(&self.data.data, "path");
        let document_id = text(&self.data.data, "document_id");
        if let Some(sheet) = board.sheets.get_mut(path) {
            sheet.stale = sheet.original.as_str() != text(&self.data.data, "text")
                || sheet.document_id != document_id;
            sheet.include_draft();
        } else {
            match Sheet::open(text(&self.data.data, "text").to_owned()) {
                Ok(mut sheet) => {
                    sheet.document_id = document_id.to_owned();
                    board.sheets.insert(path.into(), sheet);
                }
                Err(e) => board.error = Some(e.to_string()),
            }
        }
    }

    pub(super) fn board_submitted(&mut self, result: &Value) {
        if let Some(path) = result["saved_board"].as_str() {
            self.whiteboard.sheets.remove(path);
            self.whiteboard.preview = None;
        }
    }

    pub(super) fn save_whiteboard(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let path = text(&self.data.data, "path");
        let board = &self.whiteboard;
        ensure!(
            board.preview.is_none(),
            "이전 버전은 ‘이 버전으로 복원’을 사용하세요."
        );
        ensure!(board.stroke.is_none(), "그리기를 마친 뒤 저장하세요.");
        let sheet = board
            .sheets
            .get(path)
            .ok_or_else(|| anyhow::anyhow!("화이트보드를 열 수 없습니다."))?;
        ensure!(!sheet.added.is_empty(), "저장할 변경 사항이 없습니다.");
        ensure!(
            !sheet.stale,
            "원본이 변경되었습니다. 그림을 다시 불러오세요."
        );
        let revision = text(&self.data.data, "revision_id").to_owned();
        let expected = sheet.original.clone();
        let added = sheet.added.clone();
        let path = path.to_owned();
        self.submit(
            move |store| {
                let body = Sheet::append(&expected, &added)?;
                store.save_document_revision(&path, &expected, &revision, &body)?;
                Ok(json!({"saved_board":path, "message":"화이트보드를 저장했습니다."}))
            },
            w,
            cx,
        );
        Ok(())
    }

    fn board_version(&mut self, id: String, cx: &mut Cx) {
        let (store, ticket) = (self.store.clone(), self.generation);
        let path = text(&self.data.data, "path").to_owned();
        self.whiteboard.fetching = true;
        let job = cx.background_executor().spawn(async move {
            let source = store.note_version(&path, &id)?;
            Sheet::open(source).map(|sheet| (id, sheet))
        });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |s, c| {
                if s.generation != ticket {
                    return;
                }
                s.whiteboard.fetching = false;
                s.whiteboard.stroke = None;
                match result {
                    Ok(version) => s.whiteboard.preview = Some(version),
                    Err(e) => s.notice = e.to_string(),
                }
                c.notify();
            });
        })
        .detach();
    }

    fn restore_board(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let path = text(&self.data.data, "path");
        let board = &self.whiteboard;
        ensure!(
            !board.sheets.get(path).is_some_and(|s| !s.added.is_empty()),
            "먼저 현재 그림을 저장하세요."
        );
        let Some((_, sheet)) = &board.preview else {
            return Ok(());
        };
        let body = sheet.original.clone();
        let expected = text(&self.data.data, "text").to_owned();
        let revision = text(&self.data.data, "revision_id").to_owned();
        let path = path.to_owned();
        self.submit(
            move |store| {
                store.save_document_revision(&path, &expected, &revision, &body)?;
                Ok(json!({"saved_board":path,"message":"이전 버전으로 복원했습니다."}))
            },
            w,
            cx,
        );
        Ok(())
    }

    fn start_stroke(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Cx) {
        let board = &mut self.whiteboard;
        if self.saving || board.preview.is_some() || board.fetching {
            return;
        }
        let Some(sheet) = board.sheets.get_mut(text(&self.data.data, "path")) else {
            return;
        };
        let pos = board.view.drawing(event.position);
        let ink = if Hsla::from(sheet.paper).l < 0.45 {
            rgb(0xf5f5f5)
        } else {
            rgb(0x183842)
        };
        let shape = match board.tool {
            Tool::Rect => Shape::Rect([pos, pos], None),
            Tool::Arrow => Shape::Arrow(vec![pos, pos]),
            Tool::Pen => Shape::Pen(vec![pos]),
            Tool::Text => {
                let value = board.label.read(cx).value();
                if value.trim().is_empty() {
                    board.label.read(cx).focus_handle(cx).focus(w, cx);
                    self.notice = "캔버스에 넣을 글자를 입력하세요.".into();
                    cx.notify();
                    return;
                }
                let label = SharedString::from(value.trim());
                let run = w.text_style().to_run(label.len());
                let line = w
                    .text_system()
                    .shape_line(label.clone(), px(FONT), &[run], None);
                let end = pos + point(f32::from(line.width()), FONT * LINE);
                let shape = Shape::Text([pos, end], vec![label]);
                Arc::make_mut(&mut sheet.added).push(Figure {
                    shape,
                    ink,
                    weight: FONT,
                });
                board.label.update(cx, |input, c| input.set_value("", w, c));
                self.notice.clear();
                self.focus.focus(w, cx);
                cx.notify();
                return;
            }
        };
        self.focus.focus(w, cx);
        board.stroke = Some(Figure {
            shape,
            ink,
            weight: 2.,
        });
        cx.notify();
    }

    fn finish_stroke(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Cx) {
        let board = &mut self.whiteboard;
        if let Some(mut stroke) = board.stroke.take() {
            stroke.extend(board.view.drawing(event.position), board.view.scale);
            if stroke.drawable()
                && let Some(sheet) = board.sheets.get_mut(text(&self.data.data, "path"))
            {
                Arc::make_mut(&mut sheet.added).push(stroke);
            }
            cx.notify();
        }
    }

    fn board_canvas(&self, sheet: &Sheet, cx: &Cx) -> Div {
        let view = cx.entity();
        let paint = view.clone();
        let extent = sheet.extent;
        div()
            .h(px(420.))
            .w_full()
            .flex_shrink_0()
            .overflow_hidden()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .bg(sheet.paper)
            .when(self.whiteboard.preview.is_none(), |d| d.cursor_crosshair())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_stroke))
            .on_mouse_move(cx.listener(|s, event: &MouseMoveEvent, _, c| {
                let board = &mut s.whiteboard;
                if event.pressed_button == Some(MouseButton::Left)
                    && let Some(stroke) = &mut board.stroke
                {
                    stroke.extend(board.view.drawing(event.position), board.view.scale);
                    c.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_stroke))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_stroke))
            .child(
                canvas(
                    move |bounds, _, c| {
                        view.update(c, |s, _| s.whiteboard.view = Viewport::fit(bounds, extent));
                    },
                    move |_, _, w, c| {
                        paint.update(c, |s, c| {
                            let board = &s.whiteboard;
                            if let Some(sheet) = board.visible(text(&s.data.data, "path")) {
                                for figure in sheet
                                    .imported
                                    .iter()
                                    .chain(sheet.added.iter())
                                    .chain(board.stroke.iter())
                                {
                                    figure.paint(board.view, w, c);
                                }
                            }
                        });
                    },
                )
                .size_full(),
            )
    }

    pub(super) fn whiteboard_view(&self, cx: &Cx) -> Div {
        let board = &self.whiteboard;
        let path = text(&self.data.data, "path");
        let current = board.sheets.get(path);
        let dirty = current.is_some_and(|s| !s.added.is_empty());
        let versions = workspace::rows(&self.data.data["versions"]).filter_map(Value::as_str);
        let version_label = |id: &str| format!("{} UTC", id.get(..23).unwrap_or(id));
        let mut bar = toolbar();
        if let Some((id, _)) = &board.preview {
            bar = bar
                .child(section(format!("이전 버전 · {}", version_label(id))))
                .child(self.button("현재 그림으로", cx, |s, _, _| {
                    s.whiteboard.preview = None;
                    Ok(())
                }))
                .child(
                    self.button("이 버전으로 복원", cx, Self::restore_board)
                        .disabled(dirty || board.fetching),
                );
            if dirty {
                bar = bar.child(muted("현재 그림을 먼저 저장하세요.", cx));
            }
        } else if current.is_some() {
            for (tool, title) in [
                (Tool::Pen, "펜"),
                (Tool::Rect, "사각형"),
                (Tool::Arrow, "화살표"),
                (Tool::Text, "글자"),
            ] {
                let button = self.button(title, cx, move |s, w, c| {
                    s.whiteboard.tool = tool;
                    if tool == Tool::Text {
                        s.whiteboard.label.read(c).focus_handle(c).focus(w, c);
                    }
                    Ok(())
                });
                bar = bar.child(if board.tool == tool {
                    button.primary()
                } else {
                    button
                });
            }
            bar = bar
                .child(
                    self.button("실행 취소", cx, |s, w, c| {
                        if let Some(sheet) = s.whiteboard.sheets.get_mut(text(&s.data.data, "path"))
                        {
                            Arc::make_mut(&mut sheet.added).pop();
                            if sheet.added.is_empty()
                                && sheet.original.as_str() != text(&s.data.data, "text")
                            {
                                s.board_loaded(w, c);
                            }
                        }
                        Ok(())
                    })
                    .disabled(!dirty),
                )
                .child(
                    self.button("저장", cx, Self::save_whiteboard)
                        .primary()
                        .disabled(!dirty),
                );
        }
        if board.preview.is_none() {
            bar = bar.child(self.button("새로 고침", cx, |s, _, c| {
                s.reload(c);
                Ok(())
            }));
        }
        let count = self.data.data["versions"].as_array().map_or(0, Vec::len);
        if count > 0 {
            bar = bar.child(self.button(format!("이력 {count}"), cx, |s, _, _| {
                s.whiteboard.history = !s.whiteboard.history;
                Ok(())
            }));
        }
        let mut pane = stack().child(bar);
        if board.history {
            let mut versions_bar = toolbar();
            for id in versions {
                let id = id.to_owned();
                versions_bar = versions_bar.child(
                    self.button(version_label(&id), cx, move |s, _, c| {
                        s.board_version(id.clone(), c);
                        Ok(())
                    })
                    .disabled(board.fetching),
                );
            }
            pane = pane.child(versions_bar);
        }
        let Some(sheet) = board.visible(path) else {
            return pane.child(
                board
                    .error
                    .clone()
                    .unwrap_or_else(|| "화이트보드를 불러올 수 없습니다.".into()),
            );
        };
        if board.preview.is_none() {
            if sheet.stale {
                pane = pane.child(
                    toolbar()
                        .child("파일이 외부에서 변경됐습니다. 내 그림은 보관 중입니다.")
                        .child(self.button("최신 파일에 내 그림 추가", cx, |s, _, _| {
                            if let Some(sheet) =
                                s.whiteboard.sheets.get_mut(text(&s.data.data, "path"))
                            {
                                sheet.update_base(text(&s.data.data, "text").to_owned())?;
                            }
                            Ok(())
                        })),
                );
            }
            if board.tool == Tool::Text {
                pane = pane.child(Input::new(&board.label));
            }
            let tip = if board.tool == Tool::Text {
                "입력 후 클릭해서 글자 배치"
            } else {
                "드래그해서 그리기"
            };
            pane = pane.child(muted(
                if dirty {
                    format!("{tip} · 저장하지 않은 도형 {}개", sheet.added.len())
                } else {
                    tip.to_owned()
                },
                cx,
            ));
        }
        if sheet.skipped > 0 {
            pane = pane.child(div().text_sm().text_color(cx.theme().warning).child(format!("지원하지 않는 도형 또는 회전된 요소 {}개는 표시하지 않습니다. 저장 시 원본에 유지됩니다.",sheet.skipped)));
        }
        pane.child(self.board_canvas(sheet, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{Figure, Shape, Sheet, Viewport, empty};
    use gpui_kit::{Bounds, point, px, rgb, size};
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn figure(shape: Shape) -> Figure {
        Figure {
            shape,
            ink: rgb(0x183842),
            weight: 2.,
        }
    }

    #[test]
    fn reverse_drag_and_relative_paths_round_trip() {
        let a = point(51., 31.);
        let b = point(-8., 4.);
        let c = point(51., -23.);
        let drawn = [
            figure(Shape::Rect([a, b], None)),
            figure(Shape::Arrow(vec![a, b])),
            figure(Shape::Pen(vec![a, c, b])),
            Figure {
                shape: Shape::Text([b, a], vec!["한글 메모".into()]),
                weight: 20.,
                ink: rgb(0x183842),
            },
        ];
        let saved = Sheet::append(&empty(), &drawn).unwrap();
        let json: Value = serde_json::from_str(&saved).unwrap();
        let e = &json["elements"];
        assert_eq!(e[0]["x"], -8.);
        assert_eq!(e[0]["height"], 27.);
        assert_eq!(e[1]["x"], 51.);
        assert_eq!(e[1]["points"], json!([[0., 0.], [-59., -27.]]));
        assert_eq!(e[2]["width"], 59.);
        assert_eq!(e[2]["height"], 54.);
        let reopened = Sheet::open(saved).unwrap();
        assert_eq!(reopened.imported[1].points(), [a, b]);
        assert_eq!(reopened.imported[2].points(), [a, c, b]);
        assert!(
            matches!(&reopened.imported[3].shape,Shape::Text(_,lines) if lines[0] == "한글 메모")
        );
    }

    #[test]
    fn appending_to_an_external_revision_keeps_unpainted_data_and_undo_boundary() {
        let mut draft = Sheet::open(empty()).unwrap();
        Arc::make_mut(&mut draft.added)
            .push(figure(Shape::Arrow(vec![point(0., 0.), point(0., 20.)])));
        let doc = json!({
            "type":"excalidraw", "version":2,"custom":{"owner":"회의"},"files":{"file":{"dataURL":"data:abc"}},
            "appState":{"gridSize":18}, "elements":[
                {"id":"1","type":"image","fileId":"file"},
                {"id":"2","type":"ellipse","isDeleted":true},
                {"id":"3","type":"rectangle","x":1,"y":2,"width":40,"height":20,"customData":[1,2]},
                {"id":"4","type":"arrow","points":[[0,0],[false,0]],"x":1,"y":1}
            ]
        });
        assert!(
            draft
                .update_base("{\"type\":\"excalidraw\",\"elements\":{}}".into())
                .is_err()
        );
        draft.update_base(doc.to_string()).unwrap();
        assert_eq!(draft.skipped, 2);
        let body = Sheet::append(&draft.original, &draft.added).unwrap();
        let mut saved: Value = serde_json::from_str(&body).unwrap();
        let added = saved["elements"].as_array_mut().unwrap().pop().unwrap();
        assert_eq!(added["type"], "arrow");
        assert_eq!(saved, doc);
        Arc::make_mut(&mut draft.added).pop();
        assert_eq!(draft.imported[0].points(), [point(1., 2.), point(41., 22.)]);
    }

    #[test]
    fn negative_world_coordinates_hit_the_same_point_after_fit_and_scroll() {
        let bounds = Bounds::new(point(px(240.), px(-70.)), size(px(390.), px(420.)));
        let lo = point(-840., -512.);
        let hi = point(1150., 368.);
        let view = Viewport::fit(bounds, Some(Bounds::from_corners(lo, hi)));
        for p in [lo, hi, point(0., 0.)] {
            let screen = view.screen(p);
            assert!(bounds.contains(&screen));
            let d = view.drawing(screen) - p;
            assert!(d.x.hypot(d.y) < 0.001);
        }
        assert_eq!(
            view.drawing(point(px(0.), px(-100.))),
            view.drawing(bounds.origin)
        );
    }
}
