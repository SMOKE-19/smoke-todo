use crate::kit::{
    component::{Theme, ThemeMode},
    *,
};

pub const TYPE_CAPTION: f32 = 12.;
pub const TYPE_BODY: f32 = 14.;
pub const TYPE_HEADING: f32 = 15.;
pub const RADIUS: f32 = 7.;

/// Consumers supply colors in the current mode; no asset files or application paths are required.
#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub foreground: Hsla,
    pub sidebar: Hsla,
    pub secondary: Hsla,
    pub muted: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub highlight: Hsla,
    pub focus: Hsla,
    pub primary: Hsla,
    pub on_primary: Hsla,
    pub hover: Hsla,
    pub success: Hsla,
    pub danger: Hsla,
    pub warning: Hsla,
    pub info: Hsla,
    pub dim: Hsla,
}

/// Use Kit's neutral mode when the application has no custom palette.
pub fn neutral(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    Theme::change(mode, window, cx);
}

pub fn apply(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App, palette: &Palette) {
    neutral(mode, window, cx);
    Theme::update(cx, |theme| {
        let c = &mut theme.colors;
        c.background = palette.background;
        c.foreground = palette.foreground;
        c.sidebar = palette.sidebar;
        c.sidebar_foreground = palette.muted;
        c.secondary = palette.secondary;
        c.secondary_foreground = palette.foreground;
        c.muted = palette.sidebar;
        c.muted_foreground = palette.muted;
        c.border = palette.border;
        c.input = palette.input;
        c.skeleton = palette.input;
        c.sidebar_border = palette.border;
        c.accent = palette.highlight;
        c.accent_foreground = palette.focus;
        c.sidebar_accent = palette.highlight;
        c.sidebar_accent_foreground = palette.focus;
        c.ring = palette.focus;
        c.caret = palette.focus;
        c.link = palette.focus;
        c.selection = palette.focus.opacity(0.32);
        c.primary = palette.primary;
        c.primary_foreground = palette.on_primary;
        c.primary_hover = palette.primary.opacity(0.9);
        c.primary_active = palette.primary.opacity(0.82);
        c.button_primary = palette.primary;
        c.button_primary_foreground = palette.on_primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button = palette.secondary;
        c.button_foreground = palette.foreground;
        c.button_hover = palette.hover;
        c.button_active = palette.highlight;
        c.list_hover = palette.hover;
        c.success = palette.success;
        c.danger = palette.danger;
        c.warning = palette.warning;
        c.info = palette.info;
        c.drag_border = palette.focus;
        c.drop_target = palette.highlight;
        c.scrollbar_thumb = palette.input;
        c.scrollbar_thumb_hover = palette.dim;
    });
}
