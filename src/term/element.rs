//! Desenha a grade do terminal.

use alacritty_terminal::{
    grid::Dimensions as _,
    index::Point as GridPoint,
    term::{cell::Flags, TermMode},
    vte::ansi::CursorShape,
};
use gpui::{
    fill, font, outline, point, px, relative, size, App, BorderStyle, Bounds, ContentMask,
    CursorStyle, Element, ElementId, ElementInputHandler, Entity, FontFeatures, FontStyle,
    FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    Pixels, ShapedLine, SharedString, StrikethroughStyle, Style, TextAlign, TextRun,
    UnderlineStyle, Window,
};

use super::{boxes, palette, session::Dims, view::TerminalView};
use crate::ui::theme;

const PAD_X: f32 = 14.;
const PAD_Y: f32 = 10.;

#[derive(Clone, Copy, Debug, Default)]
pub struct Metrics {
    pub origin: gpui::Point<Pixels>,
    pub cell_width: Pixels,
    pub line_height: Pixels,
}

pub struct TerminalElement {
    pub view: Entity<TerminalView>,
}

struct Text {
    row: usize,
    col: usize,
    line: ShapedLine,
}

pub struct Frame {
    metrics: Metrics,
    hitbox: Hitbox,
    backgrounds: Vec<(usize, usize, usize, Hsla)>,
    texts: Vec<Text>,
    drawn: Vec<(usize, usize, char, Hsla)>,
    cursor: Option<(usize, usize, usize, CursorShape, Hsla)>,
    marked: Option<(usize, usize, ShapedLine)>,
    thumb: Option<Bounds<Pixels>>,
    mouse_mode: bool,
}

/// Trecho da linha em montagem: caracteres seguidos que podem ir num só desenho.
#[derive(Default)]
struct Batch {
    row: usize,
    col: usize,
    text: String,
    runs: Vec<TextRun>,
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let font_size = px(self.view.read(cx).font_size);
        let mut base = font(theme::MONO);
        base.features = FontFeatures::disable_ligatures();
        let scale = window.scale_factor();
        let font_id = window.text_system().resolve_font(&base);
        let cell_width =
            window.text_system().ch_advance(font_id, font_size).unwrap_or(font_size * 0.6);
        let line_height = px((f32::from(font_size) * 1.42 * scale).round() / scale);
        let origin = bounds.origin + point(px(PAD_X), px(PAD_Y));
        let metrics = Metrics { origin, cell_width, line_height };
        let dims = Dims {
            cols: (((bounds.size.width - px(PAD_X * 2.)) / cell_width) as usize).clamp(2, 1000),
            rows: (((bounds.size.height - px(PAD_Y * 2.)) / line_height) as usize).clamp(1, 500),
        };

        let focused = self.view.read(cx).focus.is_focused(window) && window.is_window_active();
        let marked_text = self.view.read(cx).marked.clone();
        self.view.update(cx, |view, cx| {
            view.layout(metrics, dims);
            view.check_search((dims.cols, dims.rows), cx);
        });

        let mut frame = Frame {
            metrics,
            hitbox,
            backgrounds: vec![],
            texts: vec![],
            drawn: vec![],
            cursor: None,
            marked: None,
            thumb: None,
            mouse_mode: false,
        };
        let mut batches: Vec<Batch> = Vec::new();
        let mut current: Option<Batch> = None;

        let term = self.view.read(cx).term();
        {
            let term = term.lock();
            let history = term.grid().history_size();
            let screen = term.grid().screen_lines();
            let content = term.renderable_content();
            let offset = content.display_offset as i32;
            frame.mouse_mode = content.mode.intersects(TermMode::MOUSE_MODE);

            if offset > 0 {
                let total = (history + screen) as f32;
                let track = f32::from(bounds.size.height) - 8.;
                let height = (track * screen as f32 / total).max(28.);
                let top = (track - height) * (history as f32 - offset as f32) / history as f32;
                frame.thumb = Some(Bounds::new(
                    point(bounds.right() - px(7.), bounds.top() + px(4. + top)),
                    size(px(4.), px(height)),
                ));
            }

            let cursor = content.cursor;
            let cursor_row = cursor.point.line.0 + offset;
            let show_cursor = cursor.shape != CursorShape::Hidden
                && (0..dims.rows as i32).contains(&cursor_row)
                && marked_text.is_none();
            let cursor_color = palette::resolve(
                alacritty_terminal::vte::ansi::Color::Named(
                    alacritty_terminal::vte::ansi::NamedColor::Cursor,
                ),
                content.colors,
            );
            let mut cursor_cells = 1;
            let marks = self.view.read(cx).marks(&term);

            for indexed in content.display_iter {
                let GridPoint { line, column } = indexed.point;
                let row = (line.0 + offset) as usize;
                let col = column.0;
                if row >= dims.rows || col >= dims.cols {
                    continue;
                }
                let cell = indexed.cell;
                let flags = cell.flags;
                let mut fg = palette::resolve(cell.fg, content.colors);
                let mut bg = palette::resolve(cell.bg, content.colors);
                let mut has_bg = !palette::is_default_background(cell.bg);
                if flags.contains(Flags::DIM) {
                    fg = fg.opacity(0.62);
                }
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                    has_bg = true;
                }
                if content.selection.is_some_and(|s| s.contains(indexed.point)) {
                    bg = gpui::rgb(0x303034).into();
                    has_bg = true;
                }
                // Os resultados da busca: o atual claro, os outros num cinza que ainda lê bem.
                if let Some(&current) = marks.get(&(row, col)) {
                    (fg, bg) = if current {
                        (theme::on_accent(), theme::accent())
                    } else {
                        (theme::text(), gpui::rgb(0x45454b).into())
                    };
                    has_bg = true;
                }
                let wide = flags.contains(Flags::WIDE_CHAR);
                let on_cursor = show_cursor && indexed.point == cursor.point;
                if on_cursor {
                    cursor_cells = 1 + wide as usize;
                    if focused && cursor.shape == CursorShape::Block {
                        fg = gpui::rgb(palette::BACKGROUND).into();
                    }
                }
                if has_bg {
                    match frame.backgrounds.last_mut() {
                        Some((r, c, n, color)) if *r == row && *c + *n == col && *color == bg => {
                            *n += 1
                        }
                        _ => frame.backgrounds.push((row, col, 1, bg)),
                    }
                }
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    batches.extend(current.take());
                    continue;
                }
                let c = if flags.contains(Flags::HIDDEN) { ' ' } else { cell.c };
                let link = cell.hyperlink().is_some();
                let underlined = flags.intersects(Flags::ALL_UNDERLINES) || link;
                let struck = flags.contains(Flags::STRIKEOUT);
                if boxes::is_drawn(c) {
                    batches.extend(current.take());
                    frame.drawn.push((row, col, c, fg));
                    continue;
                }
                if (c == ' ' || c == '\0' || c == '\t') && !underlined && !struck {
                    // Espaço não desenha nada, mas pode continuar o trecho.
                    if let Some(b) = current.as_mut().filter(|b| b.row == row) {
                        b.text.push(' ');
                        let last = b.runs.last_mut().unwrap();
                        if last.underline.is_none() && last.strikethrough.is_none() {
                            last.len += 1;
                        } else {
                            let plain = TextRun {
                                len: 1,
                                underline: None,
                                strikethrough: None,
                                ..last.clone()
                            };
                            b.runs.push(plain);
                        }
                    }
                    continue;
                }

                let mut style = base.clone();
                if flags.contains(Flags::BOLD) {
                    style.weight = FontWeight::BOLD;
                }
                if flags.contains(Flags::ITALIC) {
                    style.style = FontStyle::Italic;
                }
                let mut run = TextRun {
                    len: c.len_utf8(),
                    font: style,
                    color: fg,
                    background_color: None,
                    underline: underlined.then(|| UnderlineStyle {
                        thickness: px(1.),
                        color: Some(
                            cell.underline_color()
                                .map_or(fg, |c| palette::resolve(c, content.colors)),
                        ),
                        wavy: flags.contains(Flags::UNDERCURL),
                    }),
                    strikethrough: struck
                        .then(|| StrikethroughStyle { thickness: px(1.), color: Some(fg) }),
                };
                let extra: String = cell.zerowidth().into_iter().flatten().collect();
                run.len += extra.len();

                // Símbolos podem vir de outra fonte, com outra largura: cada um
                // vai sozinho para não empurrar os vizinhos.
                let alone = wide || !extra.is_empty() || c as u32 >= 0x2000;
                if alone || current.as_ref().is_some_and(|b| b.row != row) {
                    batches.extend(current.take());
                }
                let batch = current.get_or_insert_with(|| Batch { row, col, ..Default::default() });
                batch.text.push(c);
                batch.text.push_str(&extra);
                match batch.runs.last_mut() {
                    Some(last)
                        if last.color == run.color
                            && last.font == run.font
                            && last.underline == run.underline
                            && last.strikethrough == run.strikethrough =>
                    {
                        last.len += run.len
                    }
                    _ => batch.runs.push(run),
                }
                if alone {
                    batches.extend(current.take());
                }
            }
            batches.extend(current.take());

            if show_cursor {
                let shape = if focused { cursor.shape } else { CursorShape::HollowBlock };
                frame.cursor = Some((
                    cursor_row as usize,
                    cursor.point.column.0,
                    cursor_cells,
                    shape,
                    cursor_color,
                ));
            }
            if let Some(text) = marked_text.filter(|t| !t.is_empty()) {
                let run = TextRun {
                    len: text.len(),
                    font: base.clone(),
                    color: gpui::rgb(palette::FOREGROUND).into(),
                    background_color: None,
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(cursor_color),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(text.into(), font_size, &[run], None);
                frame.marked = Some((cursor_row.max(0) as usize, cursor.point.column.0, line));
            }
        }

        // Fora do lock: medir texto é a parte lenta e não pode travar a leitura.
        frame.texts = batches
            .into_iter()
            .map(|b| Text {
                row: b.row,
                col: b.col,
                line: window.text_system().shape_line(
                    SharedString::from(b.text),
                    font_size,
                    &b.runs,
                    Some(cell_width),
                ),
            })
            .collect();
        frame
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.view.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.view.clone()), cx);
        let style = if frame.mouse_mode { CursorStyle::Arrow } else { CursorStyle::IBeam };
        window.set_cursor_style(style, &frame.hitbox);
        TerminalView::listen_mouse(&self.view, &frame.hitbox, window);

        let Metrics { origin, cell_width, line_height } = frame.metrics;
        let at = |row: usize, col: usize| {
            origin + point(cell_width * col as f32, line_height * row as f32)
        };
        window.with_content_mask(Some(ContentMask { bounds, ..Default::default() }), |window| {
            for (row, col, n, color) in frame.backgrounds.drain(..) {
                let area = Bounds::new(at(row, col), size(cell_width * n as f32, line_height));
                window.paint_quad(fill(area, color));
            }
            if let Some((row, col, cells, shape, color)) = frame.cursor {
                let full = Bounds::new(at(row, col), size(cell_width * cells as f32, line_height));
                match shape {
                    CursorShape::Block => window.paint_quad(fill(full, color)),
                    CursorShape::Beam => {
                        window.paint_quad(fill(
                            Bounds::new(full.origin, size(px(2.), line_height)),
                            color,
                        ));
                    }
                    CursorShape::Underline => {
                        window.paint_quad(fill(
                            Bounds::new(
                                full.origin + point(px(0.), line_height - px(2.)),
                                size(full.size.width, px(2.)),
                            ),
                            color,
                        ));
                    }
                    _ => window.paint_quad(outline(full, color.opacity(0.7), BorderStyle::Solid)),
                }
            }
            for (row, col, c, color) in frame.drawn.drain(..) {
                let cell = Bounds::new(at(row, col), size(cell_width, line_height));
                boxes::paint(c, cell, color, window);
            }
            for text in frame.texts.drain(..) {
                text.line
                    .paint(at(text.row, text.col), line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
            if let Some((row, col, line)) = frame.marked.take() {
                let origin = at(row, col);
                window.paint_quad(fill(
                    Bounds::new(origin, size(line.width(), line_height)),
                    gpui::rgb(palette::BACKGROUND),
                ));
                line.paint(origin, line_height, TextAlign::Left, None, window, cx).ok();
            }
            if let Some(thumb) = frame.thumb {
                window.paint_quad(fill(thumb, gpui::rgba(0xffffff40)).corner_radii(px(2.)));
            }
        });
    }
}
