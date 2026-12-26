//! libghostty-vt のターミナルを包み、画面の状態・入力のエンコード・選択を受け持つ。
//!
//! GPUI にもプロセスにも依存しない。プログラムの出力を [`Emulator::write`] で受け取り、
//! プログラムへ返すバイト列（問い合わせへの答え・キー・貼り付け）は [`Emulator::take_responses`]
//! で取り出す。描くものは [`Emulator::frame`] が行ごとにまとめて返す。

use std::ops::Range;
use std::time::{Duration, Instant};

use libghostty_vt::color::{Palette, Rgb};
use libghostty_vt::effect;
use libghostty_vt::fmt::{Format, Formatter};
use libghostty_vt::grid_ref::GridRef;
use libghostty_vt::key::{self, Key, Mods};
use libghostty_vt::mode::Mode;
use libghostty_vt::mouse;
use libghostty_vt::paste;
use libghostty_vt::point::{Coordinate, Point, Space};
use libghostty_vt::render::{CellIterator, RenderState, RowIterator};
use libghostty_vt::report::{ColorScheme, SizeReportSize};
use libghostty_vt::screen::{CellWide, Screen};
use libghostty_vt::selection::gesture::{DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent};
use libghostty_vt::style::Underline;
use libghostty_vt::terminal::{CursorStyle, ScrollViewport};
use libghostty_vt::{Error, Terminal};

pub type Result<T> = std::result::Result<T, Error>;

/// スクロールして戻れる行数。
const SCROLLBACK_LINES: usize = 10_000;
/// 2 回目のクリックをダブルクリックとみなす間隔。
const REPEAT_CLICK_INTERVAL: Duration = Duration::from_millis(500);
/// 折り返しをつないで読む行数の上限（前と後ろのそれぞれ）。1 行が巨大な出力で、固まらないようにする。
const MAX_WRAPPED_ROWS: u32 = 50;

/// 画面の 1 行に描くもの。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// 既定の背景と違う色で塗る範囲。
    pub backgrounds: Vec<Background>,
    pub runs: Vec<Run>,
}

/// `start` 列から `end` 列の手前までを塗る。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Background {
    pub start: u16,
    pub end: u16,
    pub color: Rgb,
}

/// 同じ見た目で続く文字。`col` 列から描く。
///
/// ASCII の 1 列の文字だけをまとめる。それ以外（全角・結合文字など）は 1 文字ずつにし、
/// フォントの字幅が列の幅と違っても、後ろの文字の位置がずれないようにする。
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub col: u16,
    pub text: String,
    pub look: Look,
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "SGR の属性で、それぞれ独立に付く"
)]
pub struct Look {
    pub color: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub faint: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    /// 全角の文字の上にあり、2 列を占める。
    pub wide: bool,
    pub color: Rgb,
    /// カーソルの下の文字。ブロックのカーソルの上に、背景の色で描き直す。
    pub text: String,
}

/// 画面の 1 回分の描画に要るもの。
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub cols: u16,
    pub rows: u16,
    pub background: Rgb,
    pub foreground: Rgb,
    pub lines: Vec<Line>,
    pub cursor: Option<Cursor>,
}

/// 見えている画面のセル。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPosition {
    pub col: u16,
    pub row: u16,
}

/// 見えている画面の `row` 行目の、`start` 列から `end` 列の手前まで。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub row: u16,
    pub start: u16,
    pub end: u16,
}

impl Span {
    pub fn contains(self, cell: CellPosition) -> bool {
        self.row == cell.row && (self.start..self.end).contains(&cell.col)
    }
}

/// 折り返しをつないだ 1 行の文字と、その中の 1 つのセル。
#[derive(Debug)]
pub struct WrappedLine {
    /// 何も書かれていないセルは、空白にする。
    pub text: String,
    /// 尋ねたセルの文字が、`text` のどこにあるか。
    pub at: usize,
    cells: Vec<LineCell>,
}

/// [`WrappedLine`] の 1 文字。
#[derive(Debug)]
struct LineCell {
    /// `text` の中の位置。
    start: usize,
    /// 履歴の先頭から数えた位置。
    point: Coordinate,
    /// 見えている画面の行。画面の外なら `None`。
    row: Option<u16>,
    width: u16,
}

impl WrappedLine {
    /// `text` の中の範囲を描くセル。画面の外は含めない。
    pub fn spans(&self, range: &Range<usize>) -> Vec<Span> {
        let mut spans: Vec<Span> = Vec::new();
        for cell in self.cells.iter().filter(|cell| range.contains(&cell.start)) {
            let Some(row) = cell.row else { continue };
            let (start, end) = (cell.point.x, cell.point.x + cell.width);
            match spans.last_mut() {
                Some(last) if last.row == row && last.end == start => last.end = end,
                _ => spans.push(Span { row, start, end }),
            }
        }
        spans
    }
}

/// 押したキー。GPUI のキー入力から [`super::keys`] が作る。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub key: Key,
    pub mods: Mods,
    /// キーが入力する文字（Ctrl などで変える前のもの）。特殊キーでは `None`。
    pub text: Option<String>,
    /// Shift なしでキーが入力する文字。特殊キーでは `'\0'`。
    pub unshifted: char,
}

/// マウスのボタン。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// マウスの出来事。位置は、格子の左上を原点にしたピクセル。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseInput {
    Press(MouseButton),
    Release(MouseButton),
    /// ボタンを押したままなら、そのボタン。
    Move(Option<MouseButton>),
    /// ホイール。上へ回したら `true`。
    Wheel {
        up: bool,
    },
}

/// 格子の大きさ（ピクセル）。列の幅は小数になりうるので、libghostty-vt には整数に丸めた
/// 「仮のピクセル」で渡し、位置はその比率で変換する。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellSize {
    pub width: f32,
    pub height: f32,
}

impl CellSize {
    fn whole_width(self) -> u32 {
        whole(self.width)
    }

    fn whole_height(self) -> u32 {
        whole(self.height)
    }

    /// 格子の上の位置を、仮のピクセルの位置に変える。
    fn to_surface(self, x: f32, y: f32) -> (f64, f64) {
        (
            f64::from(x / self.width) * f64::from(self.whole_width()),
            f64::from(y / self.height) * f64::from(self.whole_height()),
        )
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "セルの大きさは正で小さい"
)]
fn whole(value: f32) -> u32 {
    (value.round() as u32).max(1)
}

/// テーマで決まる色。
#[derive(Clone, PartialEq, Eq)]
pub struct Colors {
    pub foreground: Rgb,
    pub background: Rgb,
    /// プログラムが番号で選ぶ 16 色。
    pub ansi: [Rgb; 16],
}

/// プログラムの問い合わせに答え、知らせを受け取る。libghostty-vt がターミナルの中に持つ。
struct Effects {
    /// プログラムへ返すバイト列。
    responses: Vec<u8>,
    size: SizeReportSize,
    dark: bool,
    title_changed: bool,
}

impl effect::OnPtyWrite for Effects {
    fn on_pty_write(&mut self, _: &Terminal<'_>, data: &[u8]) {
        self.responses.extend_from_slice(data);
    }
}

impl effect::OnSize for Effects {
    fn on_size(&mut self, _: &Terminal<'_>) -> Option<SizeReportSize> {
        Some(self.size)
    }
}

impl effect::OnDeviceAttributes for Effects {
    fn on_device_attributes(&mut self, _: &Terminal<'_>) -> Option<effect::DeviceAttributes> {
        Some(effect::DeviceAttributes {
            primary: effect::PrimaryDeviceAttributes::new(
                effect::ConformanceLevel::VT220,
                &[
                    effect::DeviceAttributeFeature::COLUMNS_132,
                    effect::DeviceAttributeFeature::SELECTIVE_ERASE,
                    effect::DeviceAttributeFeature::ANSI_COLOR,
                ],
            ),
            secondary: effect::SecondaryDeviceAttributes {
                device_type: effect::DeviceType::VT220,
                firmware_version: 1,
                rom_cartridge: 0,
            },
            tertiary: effect::TertiaryDeviceAttributes::default(),
        })
    }
}

impl effect::OnXtversion for Effects {
    fn on_xtversion<'t>(&mut self, _: &'t Terminal<'_>) -> Option<&'t [u8]> {
        Some(env!("CARGO_PKG_NAME").as_bytes())
    }
}

impl effect::OnColorScheme for Effects {
    fn on_color_scheme(&mut self, _: &Terminal<'_>) -> Option<ColorScheme> {
        Some(if self.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        })
    }
}

impl effect::OnTitleChanged for Effects {
    fn on_title_changed(&mut self, _: &Terminal<'_>) {
        self.title_changed = true;
    }
}

/// マウスでの選択。押してから離すまでを 1 つの操作として扱う。
struct SelectionGesture {
    gesture: Gesture<'static>,
    press: PressEvent<'static>,
    drag: DragEvent<'static>,
    release: ReleaseEvent<'static>,
    /// クリックの間隔を測る起点。
    epoch: Instant,
    selecting: bool,
}

pub struct Emulator {
    terminal: Terminal<'static>,
    /// 渡してあるテーマの色。
    colors: Option<Colors>,
    render: RenderState<'static>,
    rows: RowIterator<'static>,
    cells: CellIterator<'static>,
    keys: key::Encoder<'static>,
    key_event: key::Event<'static>,
    mouse: mouse::Encoder<'static>,
    mouse_event: mouse::Event<'static>,
    selection: SelectionGesture,
    cell_size: CellSize,
    /// 押したままのマウスのボタン（プログラムへ送ったもの）。
    mouse_pressed: bool,
}

impl Emulator {
    pub fn new(cols: u16, rows: u16, cell_size: CellSize) -> Result<Self> {
        let mut terminal = Terminal::new(cols, rows)?;
        terminal
            .set_scrollback_max_lines(SCROLLBACK_LINES)?
            .set_terminfo_name(super::TERM.as_bytes())?;
        terminal
            .register_effects(Effects {
                responses: Vec::new(),
                size: size_report(cols, rows, cell_size),
                dark: true,
                title_changed: false,
            })?
            .with_on_pty_write()?
            .with_on_size()?
            .with_on_device_attributes()?
            .with_on_xtversion()?
            .with_on_color_scheme()?
            .with_on_title_changed()?;
        terminal.resize(
            cols,
            rows,
            cell_size.whole_width(),
            cell_size.whole_height(),
        )?;
        let mut press = PressEvent::new()?;
        press.set_repeat_interval(REPEAT_CLICK_INTERVAL)?;
        let mut mouse = mouse::Encoder::new()?;
        mouse.set_track_last_cell(true);
        Ok(Self {
            terminal,
            colors: None,
            render: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            keys: key::Encoder::new()?,
            key_event: key::Event::new()?,
            mouse,
            mouse_event: mouse::Event::new()?,
            selection: SelectionGesture {
                gesture: Gesture::new()?,
                press,
                drag: DragEvent::new()?,
                release: ReleaseEvent::new()?,
                epoch: Instant::now(),
                selecting: false,
            },
            cell_size,
            mouse_pressed: false,
        })
    }

    /// プログラムの出力を解釈する。
    pub fn write(&mut self, bytes: &[u8]) {
        self.terminal.vt_write(bytes);
    }

    /// プログラムへ返すバイト列を取り出す。
    pub fn take_responses(&mut self) -> Vec<u8> {
        self.effects_mut().map_or_else(
            |_| Vec::new(),
            |effects| std::mem::take(&mut effects.responses),
        )
    }

    /// タイトルが変わっていれば、新しいタイトルを返す。消されたら空の文字列。
    pub fn take_title_change(&mut self) -> Option<String> {
        let effects = self.effects_mut().ok()?;
        if !std::mem::take(&mut effects.title_changed) {
            return None;
        }
        let title = self.terminal.title().unwrap_or_default();
        Some(String::from_utf8_lossy(title).into_owned())
    }

    pub fn size(&self) -> Result<(u16, u16)> {
        Ok((self.terminal.cols()?, self.terminal.rows()?))
    }

    pub fn resize(&mut self, cols: u16, rows: u16, cell_size: CellSize) -> Result<()> {
        self.cell_size = cell_size;
        self.terminal.resize(
            cols,
            rows,
            cell_size.whole_width(),
            cell_size.whole_height(),
        )?;
        self.effects_mut()?.size = size_report(cols, rows, cell_size);
        Ok(())
    }

    /// 既定の色（テーマの色）を決める。プログラムが色を変えていれば、そちらが勝つ。
    pub fn set_theme(&mut self, colors: &Colors, dark: bool) -> Result<()> {
        // 描くたびに呼ばれるので、変わったときだけ渡す。
        if self.colors.as_ref() != Some(colors) {
            let mut palette = Palette::default();
            palette.0[..colors.ansi.len()].copy_from_slice(&colors.ansi);
            self.terminal
                .set_default_fg_color(Some(colors.foreground))?
                .set_default_bg_color(Some(colors.background))?
                .set_default_color_palette(Some(palette))?;
            self.colors = Some(colors.clone());
        }
        self.effects_mut()?.dark = dark;
        Ok(())
    }

    /// 画面を `lines` 行スクロールする（負なら上へ）。
    ///
    /// マウスの報告を求めるプログラムにはホイールを、代替画面（less・vim など）では
    /// 上下の矢印キーを送る。
    pub fn scroll(&mut self, lines: isize) -> Result<()> {
        if lines == 0 {
            return Ok(());
        }
        if self.terminal.is_mouse_tracking()? {
            for _ in 0..lines.unsigned_abs() {
                self.mouse_input(MouseInput::Wheel { up: lines < 0 }, (0., 0.), Mods::empty())?;
            }
        } else if self.terminal.active_screen()? == Screen::Alternate
            && self.terminal.mode(Mode::ALT_SCROLL)?
        {
            let key = if lines < 0 {
                Key::ArrowUp
            } else {
                Key::ArrowDown
            };
            for _ in 0..lines.unsigned_abs() {
                self.key_press(&KeyPress {
                    key,
                    mods: Mods::empty(),
                    text: None,
                    unshifted: '\0',
                })?;
            }
        } else {
            self.terminal
                .scroll_viewport(ScrollViewport::Delta(lines))?;
        }
        Ok(())
    }

    /// 履歴を見ていたら、最新の行へ戻る。
    pub fn scroll_to_bottom(&mut self) -> Result<()> {
        self.terminal.scroll_viewport(ScrollViewport::Bottom)
    }

    /// キーをエンコードして、プログラムへ返すバイト列に足す。
    pub fn key_press(&mut self, press: &KeyPress) -> Result<()> {
        let consumed = if press.text.is_some() && press.mods.contains(Mods::SHIFT) {
            Mods::SHIFT
        } else {
            Mods::empty()
        };
        self.key_event
            .set_action(key::Action::Press)
            .set_key(press.key)
            .set_mods(press.mods)
            .set_consumed_mods(consumed)
            .set_unshifted_codepoint(press.unshifted)
            .set_utf8(press.text.clone());
        let mut bytes = Vec::new();
        self.keys
            .set_options_from_terminal(&self.terminal)
            .encode_to_vec(&self.key_event, &mut bytes)?;
        self.respond(&bytes)
    }

    /// IME などで確定した文字を、そのままプログラムへ送る。
    pub fn type_text(&mut self, text: &str) -> Result<()> {
        self.respond(text.as_bytes())
    }

    /// 貼り付ける。プログラムが求めていれば、括弧付きの貼り付け（bracketed paste）で囲む。
    pub fn paste(&mut self, text: &str) -> Result<()> {
        let mime = effect::ClipboardMime::new(b"text/plain");
        self.terminal.paste(
            paste::Options::new().with_allow_unsafe(true),
            &[mime],
            |_, writer| writer.write_all(text.as_bytes()),
        )?;
        Ok(())
    }

    /// フォーカスの出入りを、求めるプログラムに知らせる。
    pub fn focus_changed(&mut self, focused: bool) -> Result<()> {
        if !self.terminal.mode(Mode::FOCUS_EVENT)? {
            return Ok(());
        }
        let event = if focused {
            libghostty_vt::focus::Event::Gained
        } else {
            libghostty_vt::focus::Event::Lost
        };
        let mut buf = [0; 8];
        let len = event.encode(&mut buf)?;
        self.respond(&buf[..len])
    }

    /// プログラムに押したことを送ったボタンが、まだ押されているか。
    pub fn is_mouse_pressed(&self) -> bool {
        self.mouse_pressed
    }

    /// マウスの操作をプログラムに送るか（マウスの報告を求めていて、Shift を押していない）。
    pub fn reports_mouse(&self, mods: Mods) -> Result<bool> {
        Ok(self.terminal.is_mouse_tracking()? && !mods.contains(Mods::SHIFT))
    }

    /// マウスの操作を、マウスの報告を求めるプログラムへ送る。
    pub fn mouse_input(&mut self, input: MouseInput, (x, y): (f32, f32), mods: Mods) -> Result<()> {
        let (action, button) = match input {
            MouseInput::Press(button) => (mouse::Action::Press, Some(button)),
            MouseInput::Release(button) => (mouse::Action::Release, Some(button)),
            MouseInput::Move(button) => (mouse::Action::Motion, button),
            MouseInput::Wheel { up } => {
                let button = if up {
                    mouse::Button::Four
                } else {
                    mouse::Button::Five
                };
                self.encode_mouse(mouse::Action::Press, Some(button), (x, y), mods)?;
                return self.encode_mouse(mouse::Action::Release, Some(button), (x, y), mods);
            }
        };
        match action {
            mouse::Action::Press => self.mouse_pressed = true,
            mouse::Action::Release => self.mouse_pressed = false,
            _ => {}
        }
        let button = button.map(|button| match button {
            MouseButton::Left => mouse::Button::Left,
            MouseButton::Middle => mouse::Button::Middle,
            MouseButton::Right => mouse::Button::Right,
        });
        self.encode_mouse(action, button, (x, y), mods)
    }

    fn encode_mouse(
        &mut self,
        action: mouse::Action,
        button: Option<mouse::Button>,
        (x, y): (f32, f32),
        mods: Mods,
    ) -> Result<()> {
        let (cols, rows) = self.size()?;
        let cell_width = self.cell_size.whole_width();
        let cell_height = self.cell_size.whole_height();
        let (x, y) = self.cell_size.to_surface(x, y);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "位置は格子の大きさ（u32 に収まる）の範囲"
        )]
        self.mouse_event
            .set_action(action)
            .set_button(button)
            .set_mods(mods)
            .set_position(mouse::Position {
                x: x as f32,
                y: y as f32,
            });
        self.mouse
            .set_options_from_terminal(&self.terminal)
            .set_size(mouse::EncoderSize {
                screen_width: u32::from(cols) * cell_width,
                screen_height: u32::from(rows) * cell_height,
                cell_width,
                cell_height,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            })?
            .set_any_button_pressed(self.mouse_pressed);
        let mut bytes = Vec::new();
        self.mouse.encode_to_vec(&self.mouse_event, &mut bytes)?;
        self.respond(&bytes)
    }

    /// 選択を始める。2 回目・3 回目のクリックなら、単語・行を選ぶ。
    pub fn select_press(&mut self, (x, y): (f32, f32)) -> Result<()> {
        let grid_ref = self.terminal.grid_ref(self.viewport_point(x, y)?)?;
        let (sx, sy) = self.cell_size.to_surface(x, y);
        let selection = &mut self.selection;
        let elapsed = selection.epoch.elapsed();
        let next = selection
            .press
            .set_repeat_distance(f64::from(self.cell_size.whole_width()))?
            .set_time(elapsed)?
            .set_position(sx, sy)?
            .apply(&mut selection.gesture, &self.terminal, grid_ref)?;
        self.terminal.set_selection(next)?;
        selection.selecting = true;
        Ok(())
    }

    /// 押したままドラッグして、選択を広げる。Option（macOS）では矩形で選ぶ。
    pub fn select_drag(&mut self, (x, y): (f32, f32), rectangle: bool) -> Result<()> {
        if !self.selection.selecting {
            return Ok(());
        }
        let grid_ref = self.terminal.grid_ref(self.viewport_point(x, y)?)?;
        let (sx, sy) = self.cell_size.to_surface(x, y);
        let geometry = Geometry {
            columns: self.terminal.cols()?.into(),
            cell_width: self.cell_size.whole_width(),
            padding_left: 0,
            screen_height: u32::from(self.terminal.rows()?) * self.cell_size.whole_height(),
        };
        let selection = &mut self.selection;
        let next = selection
            .drag
            .set_rectangle(rectangle)?
            .set_position(sx, sy)?
            .apply(&mut selection.gesture, &self.terminal, grid_ref, geometry)?;
        self.terminal.set_selection(next)?;
        Ok(())
    }

    pub fn select_release(&mut self, (x, y): (f32, f32)) -> Result<()> {
        if !std::mem::take(&mut self.selection.selecting) {
            return Ok(());
        }
        let grid_ref = self
            .viewport_point(x, y)
            .and_then(|point| self.terminal.grid_ref(point))
            .ok();
        let selection = &mut self.selection;
        selection
            .release
            .apply(&mut selection.gesture, &self.terminal, grid_ref)
    }

    pub fn is_selecting(&self) -> bool {
        self.selection.selecting
    }

    pub fn has_selection(&self) -> bool {
        matches!(self.terminal.selection(), Ok(Some(_)))
    }

    /// 履歴も含めて、すべてを選ぶ。
    pub fn select_all(&mut self) -> Result<()> {
        self.terminal.set_selection(self.terminal.select_all()?)?;
        Ok(())
    }

    /// 全画面のプログラム（less・vim など）が、代替画面を使っているか。
    pub fn is_full_screen(&self) -> bool {
        matches!(self.terminal.active_screen(), Ok(Screen::Alternate))
    }

    /// 履歴と画面を消し、カーソルのある行（プロンプト）だけを先頭に残す。
    ///
    /// シェルには知らせない。全画面のプログラムの画面は、そのプログラムが描いているので消さない。
    pub fn clear(&mut self) -> Result<()> {
        if self.is_full_screen() {
            return Ok(());
        }
        self.clear_selection()?;
        self.scroll_to_bottom()?;
        let mut top = u32::from(self.terminal.cursor_y()?);
        while top > 0
            && self
                .terminal
                .grid_ref(Point::Active(Coordinate { x: 0, y: top }))?
                .row()?
                .is_wrap_continuation()?
        {
            top -= 1;
        }
        if top > 0 {
            // 上へ送り（SU）、カーソルも同じだけ上げる（CUU）。
            self.write(format!("\x1b[{top}S\x1b[{top}A").as_bytes());
        }
        // 送った行も含めて、履歴を消す。
        self.write(b"\x1b[3J");
        Ok(())
    }

    /// 格子の上の位置（ピクセル）のセル。格子の外なら `None`。
    pub fn cell_at(&self, (x, y): (f32, f32)) -> Option<CellPosition> {
        let (cols, rows) = self.size().ok()?;
        let inside = x >= 0.
            && y >= 0.
            && x < self.cell_size.width * f32::from(cols)
            && y < self.cell_size.height * f32::from(rows);
        inside.then(|| CellPosition {
            col: cell_index(x, self.cell_size.width, cols),
            row: cell_index(y, self.cell_size.height, rows),
        })
    }

    /// `cell` を含む行を、折り返しをつないで読む。
    pub fn line_at(&self, cell: CellPosition) -> Result<Option<WrappedLine>> {
        let grid_ref = self.terminal.grid_ref(Point::Viewport(Coordinate {
            x: cell.col,
            y: cell.row.into(),
        }))?;
        let Some(at) = self.terminal.point_from_grid_ref(grid_ref, Space::Screen)? else {
            return Ok(None);
        };
        let row = |y| {
            self.terminal
                .grid_ref(Point::Screen(Coordinate { x: 0, y }))?
                .row()
        };
        let mut first = at.y;
        while first > at.y.saturating_sub(MAX_WRAPPED_ROWS) && row(first)?.is_wrap_continuation()? {
            first -= 1;
        }
        let mut last = at.y;
        while last < at.y + MAX_WRAPPED_ROWS && row(last)?.is_wrapped()? {
            last += 1;
        }
        self.read_rows(first..=last, at, cell.row)
    }

    /// `rows` 行をつないで読む。`at`（見えている画面の `at_row` 行目）の文字がなければ `None`。
    fn read_rows(
        &self,
        rows: std::ops::RangeInclusive<u32>,
        at: Coordinate,
        at_row: u16,
    ) -> Result<Option<WrappedLine>> {
        let (cols, screen_rows) = self.size()?;
        let mut text = String::new();
        let mut cells = Vec::new();
        let mut found = None;
        for y in rows {
            let row = (u32::from(at_row) + y)
                .checked_sub(at.y)
                .and_then(|row| u16::try_from(row).ok())
                .filter(|row| *row < screen_rows);
            for x in 0..cols {
                let point = Coordinate { x, y };
                let grid_ref = self.terminal.grid_ref(Point::Screen(point))?;
                let width = match grid_ref.cell()?.wide()? {
                    CellWide::SpacerTail | CellWide::SpacerHead => continue,
                    CellWide::Wide => 2,
                    CellWide::Narrow => 1,
                };
                let start = text.len();
                if y == at.y && (x..x + width).contains(&at.x) {
                    found = Some(start);
                }
                push_graphemes(grid_ref, &mut text)?;
                cells.push(LineCell {
                    start,
                    point,
                    row,
                    width,
                });
            }
        }
        Ok(found.map(|at| WrappedLine { text, at, cells }))
    }

    /// 尋ねたセルに付いたリンク（OSC 8）の URI と、同じリンクの続く範囲。
    pub fn hyperlink(&self, line: &WrappedLine) -> Result<Option<(String, Range<usize>)>> {
        let Some(ix) = line.cells.iter().position(|cell| cell.start == line.at) else {
            return Ok(None);
        };
        let Some(uri) = self.uri_at(line.cells[ix].point)? else {
            return Ok(None);
        };
        let same =
            |cell: &LineCell| matches!(self.uri_at(cell.point), Ok(Some(other)) if other == uri);
        let before = line.cells[..ix].iter().rev().take_while(|cell| same(cell));
        let start = before.last().map_or(line.at, |cell| cell.start);
        let end = line.cells[ix..]
            .iter()
            .find(|cell| !same(cell))
            .map_or(line.text.len(), |cell| cell.start);
        Ok(Some((
            String::from_utf8_lossy(&uri).into_owned(),
            start..end,
        )))
    }

    /// `point`（履歴の先頭から数えた位置）のセルに付いたリンクの URI。
    fn uri_at(&self, point: Coordinate) -> Result<Option<Vec<u8>>> {
        let grid_ref = self.terminal.grid_ref(Point::Screen(point))?;
        if !grid_ref.cell()?.has_hyperlink()? {
            return Ok(None);
        }
        let mut uri = vec![0; 256];
        let len = match grid_ref.hyperlink_uri(&mut uri) {
            Err(Error::OutOfSpace { required }) => {
                uri.resize(required, 0);
                grid_ref.hyperlink_uri(&mut uri)?
            }
            len => len?,
        };
        uri.truncate(len);
        Ok((len > 0).then_some(uri))
    }

    pub fn clear_selection(&mut self) -> Result<()> {
        self.terminal.set_selection(None)?;
        Ok(())
    }

    /// 選んだ文字列。折り返しはつなぎ、行末の空白は落とす（Ghostty がコピーするものと同じ）。
    pub fn selected_text(&self) -> Result<Option<String>> {
        let Some(selection) = self.terminal.selection()? else {
            return Ok(None);
        };
        let mut formatter = Formatter::new(&self.terminal)?;
        formatter
            .set_format(Format::Plain)?
            .set_unwrap(true)?
            .set_trim(true)?
            .set_selection(Some(selection))?;
        let bytes = formatter.format_alloc(None)?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// 格子の上の位置（ピクセル）を、見えている画面のセルに変える。外なら端のセルにする。
    fn viewport_point(&self, x: f32, y: f32) -> Result<Point> {
        let (cols, rows) = self.size()?;
        Ok(Point::Viewport(Coordinate {
            x: cell_index(x, self.cell_size.width, cols),
            y: u32::from(cell_index(y, self.cell_size.height, rows)),
        }))
    }

    /// いまの画面。
    pub fn frame(&mut self) -> Result<Frame> {
        let snapshot = self.render.update(&self.terminal)?;
        let colors = snapshot.colors()?;
        let cursor = snapshot.cursor()?;
        let cursor_at = cursor
            .viewport
            .filter(|_| cursor.visible)
            .map(|viewport| (viewport.x, viewport.y));
        let mut frame = Frame {
            cols: snapshot.cols()?,
            rows: snapshot.rows()?,
            background: colors.background,
            foreground: colors.foreground,
            lines: Vec::new(),
            cursor: None,
        };
        let mut rows = self.rows.update(&snapshot)?;
        let mut row_index = 0u16;
        let mut text = String::new();
        while let Some(row) = rows.next() {
            let mut line = LineBuilder::default();
            let mut cells = self.cells.update(row)?;
            let mut col = 0u16;
            while let Some(cell) = cells.next() {
                let wide = cell.raw_cell()?.wide()?;
                if matches!(wide, CellWide::SpacerTail | CellWide::SpacerHead) {
                    col += 1;
                    continue;
                }
                let width = if wide == CellWide::Wide { 2 } else { 1 };
                text.clear();
                if cell.graphemes_len()? > 0 {
                    cell.graphemes_utf8(&mut text)?;
                }
                let mut fg = cell.fg_color()?.unwrap_or(colors.foreground);
                let mut bg = cell.bg_color()?;
                let mut look = Look {
                    color: fg,
                    bold: false,
                    italic: false,
                    faint: false,
                    underline: false,
                    strikethrough: false,
                };
                let mut invisible = false;
                if cell.has_styling()? {
                    let style = cell.style()?;
                    if style.inverse {
                        let back = bg.unwrap_or(colors.background);
                        bg = Some(fg);
                        fg = back;
                    }
                    look.bold = style.bold;
                    look.italic = style.italic;
                    look.faint = style.faint;
                    look.underline = style.underline != Underline::None;
                    look.strikethrough = style.strikethrough;
                    invisible = style.invisible;
                }
                if cell.is_selected()? {
                    let back = bg.unwrap_or(colors.background);
                    bg = Some(fg);
                    fg = back;
                }
                look.color = fg;
                if let Some(bg) = bg {
                    line.background(col, col + width, bg);
                }
                if !invisible && !text.is_empty() {
                    line.text(col, width, &text, look);
                }
                if cursor_at == Some((col, row_index)) {
                    frame.cursor = Some(Cursor {
                        col,
                        row: row_index,
                        shape: cursor_shape(cursor.visual_style),
                        wide: width == 2,
                        color: colors.cursor.unwrap_or(colors.foreground),
                        text: if invisible {
                            String::new()
                        } else {
                            text.clone()
                        },
                    });
                }
                col += 1;
            }
            frame.lines.push(line.finish());
            row_index += 1;
        }
        // カーソルが行末の先（セルの外）にあることはないが、見つからなければ描かない。
        Ok(frame)
    }

    fn respond(&mut self, bytes: &[u8]) -> Result<()> {
        self.effects_mut()?.responses.extend_from_slice(bytes);
        Ok(())
    }

    fn effects_mut(&mut self) -> Result<&mut Effects> {
        self.terminal.effect_handler_mut::<Effects>()
    }
}

/// セルの文字を `text` に足す。何もなければ空白を足す。
fn push_graphemes(cell: GridRef<'_>, text: &mut String) -> Result<()> {
    let mut chars = ['\0'; 8];
    match cell.graphemes(&mut chars) {
        Ok(0) => text.push(' '),
        Ok(len) => text.extend(&chars[..len]),
        Err(Error::OutOfSpace { required }) => {
            let mut chars = vec!['\0'; required];
            let len = cell.graphemes(&mut chars)?;
            text.extend(&chars[..len]);
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

fn cursor_shape(style: CursorStyle) -> CursorShape {
    match style {
        CursorStyle::Bar => CursorShape::Bar,
        CursorStyle::Underline => CursorShape::Underline,
        CursorStyle::BlockHollow => CursorShape::HollowBlock,
        _ => CursorShape::Block,
    }
}

fn size_report(cols: u16, rows: u16, cell_size: CellSize) -> SizeReportSize {
    SizeReportSize {
        rows,
        columns: cols,
        cell_width: cell_size.whole_width(),
        cell_height: cell_size.whole_height(),
    }
}

/// `position` が何番目のセルか。範囲の外は端のセルにする。
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "0 以上 count 未満に丸めている"
)]
fn cell_index(position: f32, size: f32, count: u16) -> u16 {
    let index = (position / size).floor().max(0.) as u32;
    index.min(u32::from(count.saturating_sub(1))) as u16
}

/// 1 行分の [`Line`] を左から組み立てる。
#[derive(Default)]
struct LineBuilder {
    line: Line,
    /// 最後の [`Run`] の右端の列。そこに続く ASCII の文字は同じ [`Run`] に足せる。
    run_end: Option<u16>,
}

impl LineBuilder {
    fn background(&mut self, start: u16, end: u16, color: Rgb) {
        if let Some(last) = self.line.backgrounds.last_mut()
            && last.end == start
            && last.color == color
        {
            last.end = end;
            return;
        }
        self.line.backgrounds.push(Background { start, end, color });
    }

    fn text(&mut self, col: u16, width: u16, text: &str, look: Look) {
        let simple = width == 1 && text.len() == 1 && text.is_ascii();
        if simple
            && self.run_end == Some(col)
            && let Some(last) = self.line.runs.last_mut()
            && last.look == look
        {
            last.text.push_str(text);
            self.run_end = Some(col + 1);
            return;
        }
        self.line.runs.push(Run {
            col,
            text: text.to_owned(),
            look,
        });
        self.run_end = simple.then_some(col + 1);
    }

    fn finish(self) -> Line {
        self.line
    }
}

#[cfg(test)]
mod tests {
    use libghostty_vt::color::Rgb;
    use libghostty_vt::key::{Key, Mods};

    use super::{
        CellPosition, CellSize, Colors, CursorShape, Emulator, KeyPress, Line, MouseButton,
        MouseInput, Span,
    };

    const CELL: CellSize = CellSize {
        width: 8.,
        height: 16.,
    };
    const WHITE: Rgb = Rgb {
        r: 255,
        g: 255,
        b: 255,
    };
    const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
    const RED: Rgb = Rgb {
        r: 200,
        g: 10,
        b: 10,
    };

    fn emulator(cols: u16, rows: u16) -> Emulator {
        let mut emulator = Emulator::new(cols, rows, CELL).unwrap();
        let colors = Colors {
            foreground: WHITE,
            background: BLACK,
            ansi: [RED; 16],
        };
        emulator.set_theme(&colors, true).unwrap();
        emulator
    }

    fn texts(line: &Line) -> Vec<(u16, &str)> {
        line.runs
            .iter()
            .map(|run| (run.col, run.text.as_str()))
            .collect()
    }

    fn press(key: Key, mods: Mods, text: Option<&str>, unshifted: char) -> KeyPress {
        KeyPress {
            key,
            mods,
            text: text.map(ToOwned::to_owned),
            unshifted,
        }
    }

    #[test]
    fn groups_ascii_text_with_the_same_look_into_runs() {
        let mut emulator = emulator(20, 3);
        emulator.write(b"ab \x1b[1mcd\x1b[0m  e");
        let frame = emulator.frame().unwrap();
        let line = &frame.lines[0];
        assert_eq!(texts(line), [(0, "ab "), (3, "cd"), (5, "  e")]);
        assert!(line.runs[1].look.bold);
        assert_eq!(line.runs[0].look.color, WHITE);
        assert_eq!(frame.lines.len(), 3);
    }

    #[test]
    fn gives_wide_characters_their_own_runs() {
        let mut emulator = emulator(20, 2);
        emulator.write("a日本b".as_bytes());
        let frame = emulator.frame().unwrap();
        assert_eq!(
            texts(&frame.lines[0]),
            [(0, "a"), (1, "日"), (3, "本"), (5, "b")]
        );
    }

    #[test]
    fn collects_background_spans() {
        let mut emulator = emulator(10, 1);
        // 赤い背景の 2 文字と、反転した 1 文字。
        emulator.write(b"\x1b[41mab\x1b[0m\x1b[7mc\x1b[0m");
        let line = &emulator.frame().unwrap().lines[0];
        assert_eq!(line.backgrounds.len(), 2);
        assert_eq!((line.backgrounds[0].start, line.backgrounds[0].end), (0, 2));
        assert_eq!(line.backgrounds[0].color, RED);
        // 反転した文字は、文字の色で塗り、背景の色で書く。
        assert_eq!(line.backgrounds[1].color, WHITE);
        assert_eq!(line.runs[1].look.color, BLACK);
    }

    #[test]
    fn reports_the_cursor_and_the_character_under_it() {
        let mut emulator = emulator(10, 2);
        emulator.write(b"hello\x1b[3D");
        let cursor = emulator.frame().unwrap().cursor.unwrap();
        assert_eq!((cursor.col, cursor.row), (2, 0));
        assert_eq!(cursor.text, "l");
        assert_eq!(cursor.shape, CursorShape::Block);
        // DECSCUSR 6（縦棒）。
        emulator.write(b"\x1b[6 q");
        let cursor = emulator.frame().unwrap().cursor.unwrap();
        assert_eq!(cursor.shape, CursorShape::Bar);
        // カーソルを隠す。
        emulator.write(b"\x1b[?25l");
        assert_eq!(emulator.frame().unwrap().cursor, None);
    }

    #[test]
    fn answers_queries_from_programs() {
        let mut emulator = emulator(80, 24);
        // カーソルの位置を尋ねる（DSR）。
        emulator.write(b"\x1b[6n");
        assert_eq!(emulator.take_responses(), b"\x1b[1;1R");
        assert_eq!(emulator.take_responses(), b"");
    }

    #[test]
    fn reports_title_changes() {
        let mut emulator = emulator(80, 24);
        assert_eq!(emulator.take_title_change(), None);
        emulator.write(b"\x1b]2;build\x07");
        assert_eq!(emulator.take_title_change().as_deref(), Some("build"));
        assert_eq!(emulator.take_title_change(), None);
    }

    #[test]
    fn encodes_keys_following_the_terminal_modes() {
        let mut emulator = emulator(80, 24);
        emulator
            .key_press(&press(Key::C, Mods::CTRL, Some("c"), 'c'))
            .unwrap();
        assert_eq!(emulator.take_responses(), b"\x03");
        emulator
            .key_press(&press(Key::ArrowUp, Mods::empty(), None, '\0'))
            .unwrap();
        assert_eq!(emulator.take_responses(), b"\x1b[A");
        // カーソルキーのアプリケーションモード。
        emulator.write(b"\x1b[?1h");
        emulator
            .key_press(&press(Key::ArrowUp, Mods::empty(), None, '\0'))
            .unwrap();
        assert_eq!(emulator.take_responses(), b"\x1bOA");
        emulator
            .key_press(&press(Key::Enter, Mods::empty(), None, '\0'))
            .unwrap();
        assert_eq!(emulator.take_responses(), b"\r");
    }

    #[test]
    fn brackets_pastes_when_the_program_asks() {
        let mut emulator = emulator(80, 24);
        emulator.paste("a\nb").unwrap();
        assert_eq!(emulator.take_responses(), b"a\rb");
        emulator.write(b"\x1b[?2004h");
        emulator.paste("a\nb").unwrap();
        assert_eq!(emulator.take_responses(), b"\x1b[200~a\nb\x1b[201~");
    }

    #[test]
    fn selects_by_dragging_and_copies_the_text() {
        let mut emulator = emulator(20, 3);
        emulator.write(b"hello world\r\nsecond");
        emulator.select_press((CELL.width * 6.2, 1.)).unwrap();
        emulator
            .select_drag((CELL.width * 10.8, CELL.height * 0.5), false)
            .unwrap();
        emulator.select_release((CELL.width * 10.8, 1.)).unwrap();
        assert_eq!(emulator.selected_text().unwrap().as_deref(), Some("world"));
        let frame = emulator.frame().unwrap();
        assert_eq!(frame.lines[0].backgrounds.len(), 1);
        emulator.clear_selection().unwrap();
        assert_eq!(emulator.selected_text().unwrap(), None);
    }

    #[test]
    fn double_click_selects_a_word() {
        let mut emulator = emulator(20, 2);
        emulator.write(b"one two three");
        let at = (CELL.width * 5.5, 1.);
        emulator.select_press(at).unwrap();
        emulator.select_release(at).unwrap();
        emulator.select_press(at).unwrap();
        emulator.select_release(at).unwrap();
        assert_eq!(emulator.selected_text().unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn sends_mouse_events_only_when_the_program_asks() {
        let mut emulator = emulator(20, 5);
        assert!(!emulator.reports_mouse(Mods::empty()).unwrap());
        // ボタンの報告と SGR 形式。
        emulator.write(b"\x1b[?1000h\x1b[?1006h");
        assert!(emulator.reports_mouse(Mods::empty()).unwrap());
        assert!(!emulator.reports_mouse(Mods::SHIFT).unwrap());
        let at = (CELL.width * 2.5, CELL.height * 1.5);
        emulator
            .mouse_input(MouseInput::Press(MouseButton::Left), at, Mods::empty())
            .unwrap();
        emulator
            .mouse_input(MouseInput::Release(MouseButton::Left), at, Mods::empty())
            .unwrap();
        assert_eq!(emulator.take_responses(), b"\x1b[<0;3;2M\x1b[<0;3;2m");
    }

    #[test]
    fn scrolling_moves_through_history_or_sends_arrows_in_full_screen_programs() {
        let mut emulator = emulator(10, 2);
        emulator.write(b"1\r\n2\r\n3\r\n4");
        emulator.scroll(-1).unwrap();
        assert_eq!(texts(&emulator.frame().unwrap().lines[0]), [(0, "2")]);
        emulator.scroll_to_bottom().unwrap();
        assert_eq!(texts(&emulator.frame().unwrap().lines[0]), [(0, "3")]);
        // 代替画面（less など）では、上下の矢印キーを送る。
        emulator.write(b"\x1b[?1049h");
        emulator.scroll(-2).unwrap();
        assert_eq!(emulator.take_responses(), b"\x1b[A\x1b[A");
    }

    /// `row` 行 `col` 列を含む行の文字と、そのセルから始まる文字列。
    fn line_from(emulator: &Emulator, col: u16, row: u16) -> (String, String) {
        let line = emulator
            .line_at(CellPosition { col, row })
            .unwrap()
            .unwrap();
        let rest = line.text[line.at..].trim_end().to_owned();
        (line.text.trim_end().to_owned(), rest)
    }

    #[test]
    fn reads_wrapped_lines_as_one() {
        let mut emulator = emulator(8, 4);
        emulator.write("前\r\nab日本語cdef\r\nnext".as_bytes());
        // 「ab日本語」で 8 列。
        assert_eq!(
            line_from(&emulator, 1, 2),
            ("ab日本語cdef".into(), "def".into())
        );
        // 全角の文字の右半分。
        assert_eq!(line_from(&emulator, 5, 1).1, "本語cdef");
        assert_eq!(line_from(&emulator, 0, 3).0, "next");

        let line = emulator
            .line_at(CellPosition { col: 0, row: 1 })
            .unwrap()
            .unwrap();
        let start = line.text.find('本').unwrap();
        let end = line.text.find('e').unwrap();
        let span = |row, start, end| Span { row, start, end };
        assert_eq!(line.spans(&(start..end)), [span(1, 4, 8), span(2, 0, 2)]);
    }

    #[test]
    fn reads_wrapped_lines_that_start_above_the_screen() {
        let mut emulator = emulator(4, 2);
        emulator.write(b"abcdefghijkl");
        assert_eq!(
            line_from(&emulator, 1, 0),
            ("abcdefghijkl".into(), "fghijkl".into())
        );
        let line = emulator
            .line_at(CellPosition { col: 0, row: 0 })
            .unwrap()
            .unwrap();
        // 画面の外の「abcd」は描かない。
        let spans = line.spans(&(0..6));
        assert_eq!(
            spans,
            [Span {
                row: 0,
                start: 0,
                end: 2
            }]
        );
    }

    #[test]
    fn reads_the_hyperlink_of_a_cell() {
        let mut emulator = emulator(10, 2);
        let uri = format!("https://a.example/{}", "x".repeat(300));
        emulator.write(format!("a \x1b]8;;{uri}\x1b\\日本 link\x1b]8;;\x1b\\ b").as_bytes());
        for cell in [
            CellPosition { col: 4, row: 0 },
            CellPosition { col: 0, row: 1 },
        ] {
            let line = emulator.line_at(cell).unwrap().unwrap();
            let (found, range) = emulator.hyperlink(&line).unwrap().unwrap();
            assert_eq!(found, uri);
            assert_eq!(&line.text[range], "日本 link");
        }
        let plain = emulator
            .line_at(CellPosition { col: 0, row: 0 })
            .unwrap()
            .unwrap();
        assert_eq!(emulator.hyperlink(&plain).unwrap(), None);
    }

    #[test]
    fn finds_cells_only_inside_the_grid() {
        let emulator = emulator(10, 2);
        let at = |col: f32, row: f32| emulator.cell_at((CELL.width * col, CELL.height * row));
        assert_eq!(at(9.5, 1.5), Some(CellPosition { col: 9, row: 1 }));
        for (col, row) in [(-0.1, 0.), (0., -0.1), (10., 0.), (0., 2.)] {
            assert_eq!(at(col, row), None);
        }
    }

    #[test]
    fn selecting_all_includes_the_history() {
        let mut emulator = emulator(10, 2);
        emulator.write(b"1\r\n2\r\n3");
        assert!(!emulator.has_selection());
        emulator.select_all().unwrap();
        assert!(emulator.has_selection());
        assert_eq!(
            emulator.selected_text().unwrap().as_deref(),
            Some("1\n2\n3")
        );
    }

    #[test]
    fn clearing_keeps_only_the_line_of_the_cursor() {
        let mut emulator = emulator(6, 3);
        emulator.write(b"1\r\n2\r\n3\r\n4\r\n$ abcdefg");
        emulator.clear().unwrap();
        let frame = emulator.frame().unwrap();
        assert_eq!(texts(&frame.lines[0]), [(0, "$ abcd")]);
        assert_eq!(texts(&frame.lines[1]), [(0, "efg")]);
        assert_eq!(frame.cursor.unwrap().row, 1);
        emulator.scroll(-10).unwrap();
        assert_eq!(texts(&emulator.frame().unwrap().lines[0]), [(0, "$ abcd")]);
        // 続きは、残した行の後に書かれる。
        emulator.write(b"h");
        assert_eq!(texts(&emulator.frame().unwrap().lines[1]), [(0, "efgh")]);
    }

    #[test]
    fn clearing_leaves_full_screen_programs_alone() {
        let mut emulator = emulator(6, 3);
        emulator.write(b"\x1b[?1049hvim");
        emulator.clear().unwrap();
        assert_eq!(texts(&emulator.frame().unwrap().lines[0]), [(0, "vim")]);
    }

    #[test]
    fn resizing_reflows_the_text() {
        let mut emulator = emulator(10, 3);
        emulator.write(b"abcdefgh");
        emulator.resize(4, 3, CELL).unwrap();
        let frame = emulator.frame().unwrap();
        assert_eq!(frame.cols, 4);
        assert_eq!(texts(&frame.lines[0]), [(0, "abcd")]);
        assert_eq!(texts(&frame.lines[1]), [(0, "efgh")]);
    }
}
