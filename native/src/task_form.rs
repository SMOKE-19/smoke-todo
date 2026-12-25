use gpui_kit::{
    Div, Entity, ParentElement,
    component::input::{Input, InputState, Textarea, TextareaState},
};

pub(super) fn task_inputs(
    pane: Div,
    title: &Entity<InputState>,
    contents: &Entity<TextareaState>,
) -> Div {
    pane.child("제목")
        .child(Input::new(title).id("compose-title"))
        .child("내용")
        .child(Textarea::new(contents))
}
