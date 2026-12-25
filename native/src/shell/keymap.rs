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
pub const LOCAL: [(&str, &str, &str); 2] = [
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
