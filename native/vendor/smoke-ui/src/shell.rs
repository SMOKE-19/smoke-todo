pub use crate::app_id::AppId;
use crate::kit::{component::ActiveTheme, *};
use crate::{components::stack, theme::TYPE_BODY};

impl AppId {
    /// Open a single Kit root; the caller initializes Kit and chooses the quit policy.
    pub fn open<V: Render>(
        &self,
        title: &str,
        size: Size<Pixels>,
        cx: &mut App,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) {
        let title = title.to_owned();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
            app_id: Some(self.as_str().into()),
            ..Default::default()
        };
        crate::kit::open_window(options, cx, move |window, cx| {
            window.set_window_title(&title);
            build(window, cx)
        })
        .detach_and_log_err(cx);
    }
}

/// Accept elements rather than storing views: subscriptions and editor lifetimes belong to the app.
pub fn frame(
    root: Div,
    sidebar: impl IntoElement,
    top: impl IntoElement,
    body: impl IntoElement,
    status: impl IntoElement,
    cx: &App,
) -> Div {
    root.size_full()
        .flex()
        .text_size(px(TYPE_BODY))
        .bg(cx.theme().background)
        .text_color(cx.theme().foreground)
        .child(sidebar)
        .child(
            stack()
                .gap_0()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(top)
                .child(body)
                .child(status),
        )
}

/// Keep the list mounted when the inspector becomes a narrow-window overlay.
pub fn split(content: impl IntoElement, inspector: Option<Div>, overlay: bool, cx: &App) -> Div {
    let body = div()
        .flex()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .relative()
        .child(content);
    let Some(info) = inspector else { return body };
    let mut side = div()
        .id("inspector")
        .bg(cx.theme().sidebar)
        .border_l_1()
        .border_color(cx.theme().border)
        .w(px(300.))
        .max_w_full()
        .h_full()
        .overflow_y_scroll()
        .flex_shrink_0();
    if overlay {
        side = side.absolute().right_0().top_0().occlude();
    }
    body.child(side.child(info))
}

/// Restore keyboard navigation to the invoking control rather than the dismissed panel.
pub fn restore_focus(origin: &FocusHandle, window: &mut Window, cx: &mut App) {
    origin.focus(window, cx);
}
