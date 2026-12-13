use super::*;
use vt100::Color;

// Windows Terminal's Campbell palette. Explicit RGB colors still come from the PTY.
const PALETTE: [u32; 16] = [
    0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x0037da, 0x881798, 0x3a96dd, 0xcccccc, 0x767676,
    0xe74856, 0x16c60c, 0xf9f1a5, 0x3b78ff, 0xb4009e, 0x61d6d6, 0xf2f2f2,
];
fn color(value: Color, default: u32) -> u32 {
    match value {
        Color::Default => default,
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        Color::Idx(i @ 0..=15) => PALETTE[i as usize],
        Color::Idx(i @ 16..=231) => {
            let i = i - 16;
            let channel = |x: u8| if x == 0 { 0 } else { 55 + 40 * x };
            u32::from_be_bytes([0, channel(i / 36), channel(i / 6 % 6), channel(i % 6)])
        }
        Color::Idx(i) => u32::from(8 + (i - 232) * 10) * 0x010101,
    }
}

// Box strokes and block elements span the cell, including the font's leading.
// Snap the endpoints to physical pixels so adjacent rows share the same edge.
fn paint_graphic(w: &mut Window, bounds: Bounds<Pixels>, text: &str, fg: u32) -> bool {
    let mut chars = text.chars();
    let Some(ch @ '\u{2500}'..='\u{259f}') = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }
    let scale = w.scale_factor();
    let x = f32::from(bounds.origin.x) * scale;
    let y = f32::from(bounds.origin.y) * scale;
    let width = f32::from(bounds.size.width) * scale;
    let height = f32::from(bounds.size.height) * scale;
    let mut quad = |l: f32, t: f32, r: f32, b: f32| {
        let left = px((x + l).round() / scale);
        let top = px((y + t).round() / scale);
        let right = px((x + r).round() / scale);
        let bottom = px((y + b).round() / scale);
        w.paint_quad(fill(
            Bounds::new(point(left, top), size(right - left, bottom - top)),
            rgb(fg),
        ));
    };
    match ch {
        '▀' => quad(0., 0., width, height / 2.),
        '▁'..='█' => quad(
            0.,
            height * (('█' as u32 - ch as u32) as f32 / 8.),
            width,
            height,
        ),
        '▉'..='▏' => quad(
            0.,
            0.,
            width * (('▐' as u32 - ch as u32) as f32 / 8.),
            height,
        ),
        '▐' => quad(width / 2., 0., width, height),
        '▔' => quad(0., 0., width, height / 8.),
        '▕' => quad(width * 7. / 8., 0., width, height),
        '▖'..='▟' => {
            // Top left, top right, bottom left, bottom right.
            let mask = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][ch as usize - '▖' as usize];
            for i in 0..4 {
                if mask & (1 << i) != 0 {
                    let l = (i % 2) as f32 * width / 2.;
                    let t = (i / 2) as f32 * height / 2.;
                    quad(l, t, l + width / 2., t + height / 2.);
                }
            }
        }
        _ => {
            let (left, right, up, down) = match ch {
                '│' | '┃' => (false, false, true, true),
                '─' | '━' => (true, true, false, false),
                '┌' | '┏' => (false, true, false, true),
                '┐' | '┓' => (true, false, false, true),
                '└' | '┗' => (false, true, true, false),
                '┘' | '┛' => (true, false, true, false),
                '├' | '┣' => (false, true, true, true),
                '┤' | '┫' => (true, false, true, true),
                '┬' | '┳' => (true, true, false, true),
                '┴' | '┻' => (true, true, true, false),
                '┼' | '╋' => (true, true, true, true),
                _ => return false,
            };
            let heavy = "┃━┏┓┗┛┣┫┳┻╋".contains(ch);
            let stroke = (width / 8.).round().max(1.) * if heavy { 2. } else { 1. };
            let (l, t) = ((width - stroke) / 2., (height - stroke) / 2.);
            if up || down {
                quad(
                    l,
                    if up { 0. } else { t },
                    l + stroke,
                    if down { height } else { t + stroke },
                );
            }
            if left || right {
                quad(
                    if left { 0. } else { l },
                    t,
                    if right { width } else { l + stroke },
                    t + stroke,
                );
            }
        }
    }
    true
}

impl Session {
    pub(super) fn origin(&self, (r, c): Position) -> Point<Pixels> {
        self.bounds.origin + point(px(self.cell * f32::from(c)), px(self.line * f32::from(r)))
    }

    pub(super) fn paint(&self, w: &mut Window, cx: &mut App) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let selection = self.selected();
        let mut run = w.text_style().to_run(0);
        run.font = font(self.face.name());
        let line_height = px(self.line);
        for row in 0..rows.get() {
            for col in 0..cols.get() {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let origin = self.origin((row, col));
                let width = px(if cell.is_wide() {
                    self.cell * 2.
                } else {
                    self.cell
                });
                let bounds = Bounds::new(origin, size(width, line_height));
                let mut fg = color(cell.fgcolor(), 0xcccccc);
                let mut bg = color(cell.bgcolor(), BACKGROUND);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if selection
                    .as_ref()
                    .is_some_and(|range| range.contains(&(row, col)))
                {
                    bg = 0x264f78;
                    fg = 0xffffff;
                }
                if bg != BACKGROUND {
                    w.paint_quad(fill(bounds, rgb(bg)));
                }
                if !cell.has_contents() || cell.contents() == " " {
                    continue;
                }
                let text = cell.contents();
                if paint_graphic(w, bounds, text, fg) {
                    continue;
                }
                run.len = text.len();
                run.color = rgb(fg).into();
                run.font.weight = if cell.bold() {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                };
                run.font.style = if cell.italic() {
                    FontStyle::Italic
                } else {
                    FontStyle::Normal
                };
                run.underline = cell.underline().then(UnderlineStyle::default);
                let glyph = w.text_system().shape_line(
                    text.to_owned().into(),
                    px(self.font_size),
                    std::slice::from_ref(&run),
                    None,
                );
                let _ = glyph.paint(origin, line_height, TextAlign::Left, None, w, cx);
            }
        }
        if self.focus.is_focused(w)
            && screen.scrollback() == 0
            && !screen.hide_cursor()
            && self.status.is_none()
        {
            let origin = self.origin(screen.cursor_position());
            if !self.marked.is_empty() {
                let mut style = run;
                style.len = self.marked.len();
                style.color = rgb(0xffffff).into();
                style.underline = Some(UnderlineStyle::default());
                let line = w.text_system().shape_line(
                    self.marked.clone().into(),
                    px(self.font_size),
                    &[style],
                    None,
                );
                w.paint_quad(fill(
                    Bounds::new(origin, size(line.width, line_height)),
                    rgb(0x264f78),
                ));
                let _ = line.paint(origin, line_height, TextAlign::Left, None, w, cx);
            } else {
                w.paint_quad(fill(
                    Bounds::new(origin, size(px(2.), line_height)),
                    rgb(0xffffff),
                ));
            }
        }
    }
}
