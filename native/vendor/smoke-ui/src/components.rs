use crate::kit::{component::ActiveTheme, *};
use crate::theme::{RADIUS, TYPE_CAPTION, TYPE_HEADING};

pub fn stack() -> Div {
    div().flex().flex_col().gap_2()
}

/// Wrapping container for app-provided filters and actions.
pub fn toolbar() -> Div {
    div().flex().min_w_0().flex_wrap().gap_2().items_center()
}

pub fn panel(cx: &App) -> Div {
    stack()
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(RADIUS))
        .p_3()
}

pub fn muted(label: impl Into<String>, cx: &App) -> Div {
    div()
        .text_size(px(TYPE_CAPTION))
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}

pub fn section(label: impl Into<String>) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(TYPE_HEADING))
        .child(label.into())
}

pub fn property(label: impl Into<String>, value: impl Into<String>, cx: &App) -> Div {
    div()
        .flex()
        .min_w_0()
        .child(muted(label, cx).w(px(78.)).flex_shrink_0())
        .child(div().flex_1().min_w_0().child(value.into()))
}

/// Keep the semantic label visible in both densities; never encode state in color alone.
pub fn badge(label: impl Into<String>, color: Hsla, compact: bool, cx: &App) -> Div {
    let label = muted(label, cx).text_color(color);
    if compact {
        label
    } else {
        label.rounded_md().bg(cx.theme().secondary).p_2()
    }
}

/// Empty/loading state or an error message with an application-supplied retry button.
pub fn feedback(label: impl Into<String>, cx: &App) -> Div {
    stack().min_w_0().child(muted(label, cx))
}
