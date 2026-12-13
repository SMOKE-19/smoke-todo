use super::*;
use std::collections::BTreeMap;

pub type Map = BTreeMap<String, String>;
pub const GLOBAL: [(&str, &str, &str); 8] = [
    ("todo", "업무 추가", "Ctrl+Alt+T"),
    ("board", "업무 보드", "Ctrl+Alt+B"),
    ("search", "통합 검색", "Ctrl+Alt+F"),
    ("capture", "전체 화면 캡처", "PrintScreen"),
    ("region", "영역 지정 캡처", "Ctrl+Shift+R"),
    ("repeat", "마지막 영역 다시 캡처", "Ctrl+Shift+K"),
    ("note", "빠른 메모", "Ctrl+Alt+N"),
    ("palette", "빠른 실행", "Ctrl+Alt+K"),
];
const LOCAL: [(&str, &str, &str); 2] = [
    ("quick", "빠른 실행", "Ctrl+K"),
    ("suggest", "업무 작성 중 관련 자료 검색", "Ctrl+1"),
];

pub fn binding<'a>(map: &'a Map, id: &str) -> &'a str {
    map.get(id).map(String::as_str).unwrap_or_else(|| {
        GLOBAL
            .iter()
            .chain(&LOCAL)
            .find(|row| row.0 == id)
            .unwrap()
            .2
    })
}

pub struct Bindings {
    pub saved: Map,
    pub draft: Option<Map>,
    pub recording: Option<&'static str>,
}

fn key_label(value: &str) -> &str {
    if value.eq_ignore_ascii_case("PrintScreen") {
        "PrtSc"
    } else {
        value
    }
}

fn combination(key: &Keystroke) -> Option<String> {
    let m = key.modifiers;
    if !m.platform
        && !m.control
        && !m.alt
        && !m.shift
        && matches!(key.key.as_str(), "printscreen" | "print-screen" | "prtsc")
    {
        return Some("PrintScreen".into());
    }
    let function = key
        .key
        .strip_prefix('f')
        .and_then(|v| v.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n));
    if m.platform
        || (!function && !(m.control || m.alt))
        || !(function || key.key.len() == 1 && key.key.as_bytes()[0].is_ascii_alphanumeric())
    {
        return None;
    }
    let mut result = String::new();
    if m.control {
        result.push_str("Ctrl+");
    }
    if m.alt {
        result.push_str("Alt+");
    }
    if m.shift {
        result.push_str("Shift+");
    }
    result.push_str(&key.key.to_ascii_uppercase());
    Some(result)
}

impl Bindings {
    pub fn new(saved: Map) -> Self {
        Self {
            saved,
            draft: None,
            recording: None,
        }
    }
    pub fn hint(&self, label: &str, id: &str) -> String {
        let value = key_label(binding(&self.saved, id));
        if value.is_empty() {
            label.into()
        } else {
            format!("{label}   {value}")
        }
    }
    pub fn matches(&self, id: &str, key: &Keystroke) -> bool {
        combination(key).is_some_and(|v| v.eq_ignore_ascii_case(binding(&self.saved, id)))
    }
    fn current(&self) -> &Map {
        self.draft.as_ref().unwrap_or(&self.saved)
    }
    fn set(&mut self, id: &'static str, value: Option<String>) {
        self.recording = None;
        let draft = self.draft.get_or_insert_with(|| self.saved.clone());
        if let Some(value) = value {
            draft.insert(id.into(), value);
        } else {
            draft.remove(id);
        }
    }
    fn conflict(&self) -> Option<String> {
        let mut used = HashMap::new();
        for (id, label, _) in GLOBAL.into_iter().chain(LOCAL) {
            let value = binding(self.current(), id);
            if !value.is_empty()
                && let Some(other) = used.insert(value.to_ascii_uppercase(), label)
            {
                return Some(format!(
                    "{value} 중복: {other} / {label} · 한쪽을 바꾸거나 해제하세요."
                ));
            }
        }
        None
    }
}

impl Console {
    pub fn record_shortcut(&mut self, key: &Keystroke) {
        if key.key == "escape" {
            self.keys.recording = None;
            self.notice.clear();
        } else if let Some(value) = combination(key) {
            self.finish_recording(value);
        } else {
            self.notice = "PrtSc, F1~F24 또는 Ctrl·Alt와 영문·숫자 조합을 사용하세요.".into();
        }
    }

    pub fn finish_recording(&mut self, value: String) {
        if let Some(id) = self.keys.recording {
            self.keys.set(id, Some(value));
            self.notice.clear();
        }
    }

    fn save_shortcuts(&mut self, w: &Window, cx: &mut Cx) -> Result<()> {
        ensure!(
            self.keys.recording.is_none(),
            "단축키를 입력하거나 Esc로 취소하세요."
        );
        if let Some(error) = self.keys.conflict() {
            anyhow::bail!(error);
        }
        let Some(draft) = self.keys.draft.clone() else {
            return Ok(());
        };
        #[cfg(windows)]
        self.shell
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Windows 단축키 관리자에 연결할 수 없습니다."))?
            .reserve(&draft)?;
        self.submit(
            move |store| {
                let mut settings = store.settings()?;
                settings.shortcuts = draft;
                command(store, "save_settings", json!({"settings":settings}))?;
                Ok(json!({"shortcuts_saved":true,"message":"단축키를 저장했습니다."}))
            },
            w,
            cx,
        );
        Ok(())
    }

    pub fn shortcuts_view(&self, cx: &Cx) -> Div {
        let keys = &self.keys;
        let mut pane = panel(cx)
            .child(toolbar().child(section("단축키")).child(div().flex_1())
                .child(self.button("전체 기본값",cx,|s,_,_| {
                    s.keys.recording=None;
                    s.keys.draft=Some(Map::new());
                    s.notice.clear();
                    Ok(())
                }).ghost())
                .child(self.button("취소",cx,|s,_,_| {
                    s.keys.recording=None;
                    s.keys.draft=None;
                    s.notice.clear();
                    Ok(())
                }))
                .child(self.button("단축키 저장",cx,|s,w,c|s.save_shortcuts(w,c)).primary()))
            .child(muted("키 버튼을 누르고 새 조합을 입력하세요. Ctrl 또는 Alt + 영문·숫자, Shift 조합, F1~F24, PrtSc 지원 · Esc 취소",cx));
        #[cfg(windows)]
        {
            pane = pane.children(self.shortcut_warning(false, cx));
        }
        for (scope, actions) in [
            ("Windows 전역 · 다른 앱 사용 중에도 실행", GLOBAL.as_slice()),
            ("Smoke Todo 안에서만 실행", LOCAL.as_slice()),
        ] {
            pane = pane.child(muted(scope, cx).mt_1().text_color(cx.theme().ring));
            for &(id, label, _) in actions {
                let value = binding(keys.current(), id);
                let recording = keys.recording == Some(id);
                let button = self
                    .button(
                        if recording {
                            "키 입력 중…"
                        } else if value.is_empty() {
                            "지정 안 함"
                        } else {
                            key_label(value)
                        },
                        cx,
                        move |s, w, c| {
                            s.keys.recording = (!recording).then_some(id);
                            s.notice.clear();
                            s.focus.focus(w, c);
                            Ok(())
                        },
                    )
                    .w(px(158.));
                pane = pane.child(
                    toolbar()
                        .child(div().flex_1().child(label))
                        .children((value != binding(&keys.saved, id)).then(|| muted("변경됨", cx)))
                        .child(if recording { button.primary() } else { button })
                        .child(
                            self.button("해제", cx, move |s, _, _| {
                                s.keys.set(id, Some(String::new()));
                                s.notice.clear();
                                Ok(())
                            })
                            .ghost(),
                        )
                        .child(
                            self.button("기본값", cx, move |s, _, _| {
                                s.keys.set(id, None);
                                s.notice.clear();
                                Ok(())
                            })
                            .ghost(),
                        ),
                );
            }
        }
        if let Some(error) = keys.conflict() {
            pane = pane.child(div().text_color(cx.theme().danger).child(error));
        } else if keys.draft.is_some() {
            pane = pane.child(muted("단축키 저장을 누르면 바로 적용됩니다.", cx));
        }
        pane
    }
}
