use super::*;
use vt100::Color;

const PALETTE: [u32; 16] = [
    0x1a2021, 0xe65d65, 0x49c890, 0xe6bf63, 0x62a4ed, 0xc58de0, 0x51c4c4, 0xcddbd5, 0x81908b,
    0xff8e94, 0x86efb1, 0xffdc81, 0x8ec5ff, 0xe3afff, 0x89eded, 0xffffff,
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

impl Session {
    pub(super) fn origin(&self, (r, c): Position) -> Point<Pixels> {
        self.bounds.origin + point(px(CELL * f32::from(c)), px(LINE * f32::from(r)))
    }

    pub(super) fn paint(&self, w: &mut Window, cx: &mut App) {
        let screen = self.parser.screen();
        let (rows, cols) = screen.size();
        let selection = self.selected();
        let mut run = w.text_style().to_run(0);
        run.font = font(if cfg!(windows) {
            "Consolas"
        } else {
            "DejaVu Sans Mono"
        });
        for row in 0..rows.get() {
            for col in 0..cols.get() {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    continue;
                }
                let origin = self.origin((row, col));
                let width = px(if cell.is_wide() { CELL * 2. } else { CELL });
                let mut fg = color(cell.fgcolor(), 0xdde8e2);
                let mut bg = color(cell.bgcolor(), BACKGROUND);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if selection
                    .as_ref()
                    .is_some_and(|range| range.contains(&(row, col)))
                {
                    bg = 0x245f52;
                    fg = 0xffffff;
                }
                if bg != BACKGROUND {
                    w.paint_quad(fill(Bounds::new(origin, size(width, px(LINE))), rgb(bg)));
                }
                if !cell.has_contents() || cell.contents() == " " {
                    continue;
                }
                let text = cell.contents();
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
                    px(13.),
                    std::slice::from_ref(&run),
                    None,
                );
                let _ = glyph.paint(origin, px(LINE), TextAlign::Left, None, w, cx);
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
                let line =
                    w.text_system()
                        .shape_line(self.marked.clone().into(), px(13.), &[style], None);
                w.paint_quad(fill(
                    Bounds::new(origin, size(line.width, px(LINE))),
                    rgb(0x245f52),
                ));
                let _ = line.paint(origin, px(LINE), TextAlign::Left, None, w, cx);
            } else {
                w.paint_quad(fill(
                    Bounds::new(origin, size(px(2.), px(LINE))),
                    rgb(0x83f5c2),
                ));
            }
        }
    }
}
