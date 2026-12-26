//! ターミナルの格子を描く要素。
//!
//! 描く前に、要素の大きさから行と列の数を決めてターミナルの大きさを合わせ、その時点の画面を
//! [`Frame`] として受け取る。文字は [`Run`] ごとに、格子の列の位置へ描く。

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, Bounds, ElementId, ElementInputHandler, Entity, Font, FontStyle, FontWeight,
    GlobalElementId, Hsla, InspectorElementId, LayoutId, Pixels, Rgba, ShapedLine, SharedString,
    Size, StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window, fill, font,
    outline, point, px, size,
};
use libghostty_vt::color::Rgb;

use super::TerminalView;
use super::colors::ansi_colors;
use super::emulator::{CellSize, Colors, CursorShape, Frame, Look, Run, Span};

/// 行の高さ。フォントの大きさに対する比。
const LINE_HEIGHT: f32 = 1.3;
/// 薄い文字（SGR 2）の不透明度。
const FAINT_ALPHA: f32 = 0.6;

/// 格子のフォントと、1 つのセルの大きさ。
#[derive(Clone, Debug, PartialEq)]
pub struct Metrics {
    pub font: Font,
    pub font_size: Pixels,
    pub cell: Size<Pixels>,
}

impl Metrics {
    /// テーマの等幅フォントで測る。
    pub fn measure(window: &mut Window, cx: &App) -> Self {
        let theme = cx.theme();
        let font = font(theme.mono_font_family.clone());
        let font_size = theme.mono_font_size;
        let text_system = window.text_system();
        let font_id = text_system.resolve_font(&font);
        let width = text_system
            .advance(font_id, font_size, 'm')
            .map_or(font_size * 0.6, |advance| advance.width);
        Self {
            font,
            font_size,
            cell: size(width, (font_size * LINE_HEIGHT).round()),
        }
    }

    pub fn cell_size(&self) -> CellSize {
        CellSize {
            width: f32::from(self.cell.width),
            height: f32::from(self.cell.height),
        }
    }

    /// `bounds` に入る列と行の数。少なくとも 1。
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "画面に入る数なので u16 に収まり、負にならない"
    )]
    pub fn grid_size(&self, bounds: Size<Pixels>) -> (u16, u16) {
        let cols = (f32::from(bounds.width) / f32::from(self.cell.width)).floor();
        let rows = (f32::from(bounds.height) / f32::from(self.cell.height)).floor();
        (cols.max(1.) as u16, rows.max(1.) as u16)
    }
}

pub struct TerminalElement {
    view: Entity<TerminalView>,
    focused: bool,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>, focused: bool) -> Self {
        Self { view, focused }
    }
}

pub struct Prepaint {
    metrics: Metrics,
    frame: Option<Frame>,
    /// 描く位置（左上）と、組んだ文字。
    lines: Vec<(gpui_kit::Point<Pixels>, ShapedLine)>,
    /// ブロックのカーソルの上に、背景の色で描き直す文字。
    cursor_text: Option<ShapedLine>,
    /// IME で変換中の文字。
    marked: Option<ShapedLine>,
    /// 下線で示すリンク。
    link: Vec<Span>,
}

impl gpui_kit::Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Prepaint;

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
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = gpui_kit::relative(1.).into();
        style.size.height = gpui_kit::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let metrics = Metrics::measure(window, cx);
        let (cols, rows) = metrics.grid_size(bounds.size);
        let theme = cx.theme();
        let dark = theme.is_dark();
        let colors = Colors {
            foreground: to_rgb(theme.foreground),
            background: to_rgb(theme.background),
            ansi: ansi_colors(theme, dark).map(to_rgb),
        };
        let (frame, marked, link) = self.view.update(cx, |view, _| {
            view.layout(bounds.origin, &metrics, cols, rows);
            view.set_theme(&colors, dark);
            (
                view.frame(),
                view.marked_text().map(ToOwned::to_owned),
                view.highlighted_link().to_vec(),
            )
        });

        let mut lines = Vec::new();
        let mut cursor_text = None;
        let mut marked_line = None;
        if let Some(frame) = &frame {
            for (row, line) in (0u16..).zip(&frame.lines) {
                let y = bounds.origin.y + metrics.cell.height * f32::from(row);
                for run in &line.runs {
                    let x = bounds.origin.x + metrics.cell.width * f32::from(run.col);
                    lines.push((point(x, y), shape_run(run, &metrics, window)));
                }
            }
            if let Some(cursor) = &frame.cursor
                && !cursor.text.is_empty()
            {
                let look = Look {
                    color: frame.background,
                    bold: false,
                    italic: false,
                    faint: false,
                    underline: false,
                    strikethrough: false,
                };
                let run = Run {
                    col: cursor.col,
                    text: cursor.text.clone(),
                    look,
                };
                cursor_text = Some(shape_run(&run, &metrics, window));
            }
            if let Some(text) = marked.filter(|text| !text.is_empty()) {
                let color = to_hsla(frame.foreground);
                let run = TextRun {
                    len: text.len(),
                    font: metrics.font.clone(),
                    color,
                    background_color: Some(to_hsla(frame.background)),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(color),
                        wavy: false,
                    }),
                    strikethrough: None,
                };
                marked_line = Some(window.text_system().shape_line(
                    SharedString::from(text),
                    metrics.font_size,
                    &[run],
                    None,
                ));
            }
        }
        Prepaint {
            metrics,
            frame,
            lines,
            cursor_text,
            marked: marked_line,
            link,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        let Some(frame) = &prepaint.frame else {
            return;
        };
        let cell = prepaint.metrics.cell;
        let line_height = cell.height;
        window.paint_quad(fill(bounds, to_hsla(frame.background)));
        for (row, line) in (0u16..).zip(&frame.lines) {
            let y = bounds.origin.y + cell.height * f32::from(row);
            for span in &line.backgrounds {
                let x = bounds.origin.x + cell.width * f32::from(span.start);
                let width = cell.width * f32::from(span.end - span.start);
                window.paint_quad(fill(
                    Bounds::new(point(x, y), size(width, line_height)),
                    to_hsla(span.color),
                ));
            }
        }
        for (origin, line) in &prepaint.lines {
            line.paint(*origin, line_height, TextAlign::Left, None, window, cx)
                .ok();
        }
        for span in &prepaint.link {
            let x = bounds.origin.x + cell.width * f32::from(span.start);
            let y = bounds.origin.y + cell.height * f32::from(span.row + 1) - px(1.);
            let width = cell.width * f32::from(span.end - span.start);
            window.paint_quad(fill(
                Bounds::new(point(x, y), size(width, px(1.))),
                to_hsla(frame.foreground),
            ));
        }

        let Some(cursor) = &frame.cursor else {
            return;
        };
        let origin = point(
            bounds.origin.x + cell.width * f32::from(cursor.col),
            bounds.origin.y + cell.height * f32::from(cursor.row),
        );
        if let Some(marked) = &prepaint.marked {
            marked
                .paint(origin, line_height, TextAlign::Left, None, window, cx)
                .ok();
            return;
        }
        let width = if cursor.wide {
            cell.width * 2.
        } else {
            cell.width
        };
        let color = to_hsla(cursor.color);
        let shape = if self.focused {
            cursor.shape
        } else {
            CursorShape::HollowBlock
        };
        match shape {
            CursorShape::Block => {
                window.paint_quad(fill(Bounds::new(origin, size(width, line_height)), color));
                if let Some(text) = &prepaint.cursor_text {
                    text.paint(origin, line_height, TextAlign::Left, None, window, cx)
                        .ok();
                }
            }
            CursorShape::HollowBlock => {
                window.paint_quad(outline(
                    Bounds::new(origin, size(width, line_height)),
                    color,
                    gpui_kit::BorderStyle::Solid,
                ));
            }
            CursorShape::Bar => {
                window.paint_quad(fill(Bounds::new(origin, size(px(2.), line_height)), color));
            }
            CursorShape::Underline => {
                let y = origin.y + line_height - px(2.);
                window.paint_quad(fill(
                    Bounds::new(point(origin.x, y), size(width, px(2.))),
                    color,
                ));
            }
        }
    }
}

fn shape_run(run: &Run, metrics: &Metrics, window: &mut Window) -> ShapedLine {
    let look = run.look;
    let mut color = to_hsla(look.color);
    if look.faint {
        color.a *= FAINT_ALPHA;
    }
    let mut font = metrics.font.clone();
    if look.bold {
        font.weight = FontWeight::BOLD;
    }
    if look.italic {
        font.style = FontStyle::Italic;
    }
    let text_run = TextRun {
        len: run.text.len(),
        font,
        color,
        background_color: None,
        underline: look.underline.then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: look.strikethrough.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(color),
        }),
    };
    // ASCII の並びは、字幅を列の幅に揃える（太字などで字幅がわずかに違っても、列がずれない）。
    let force_width = (run.text.len() > 1).then_some(metrics.cell.width);
    window.text_system().shape_line(
        SharedString::from(run.text.clone()),
        metrics.font_size,
        &[text_run],
        force_width,
    )
}

pub fn to_rgb(color: Hsla) -> Rgb {
    let rgba = color.to_rgb();
    Rgb {
        r: channel(rgba.r),
        g: channel(rgba.g),
        b: channel(rgba.b),
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "0〜1 の値を 0〜255 に丸める"
)]
fn channel(value: f32) -> u8 {
    (value.clamp(0., 1.) * 255.).round() as u8
}

fn to_hsla(color: Rgb) -> Hsla {
    Rgba {
        r: f32::from(color.r) / 255.,
        g: f32::from(color.g) / 255.,
        b: f32::from(color.b) / 255.,
        a: 1.,
    }
    .into()
}
