//! 下パネルのターミナル。1 つの [`TerminalView`] が 1 つのシェルを動かす。
//!
//! シェルは PTY（`pty`）につないで起動し、その出力を libghostty-vt（`emulator`）で解釈して、
//! 格子（`element`）に描く。キーは、特殊キーと Ctrl を押したものだけをここでエンコードし
//! （`keys`）、文字は IME から受け取る（日本語の変換を通すため）。

mod colors;
mod element;
mod emulator;
mod keys;
mod link_actions;
mod links;
mod pty;
mod title;

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use futures::StreamExt as _;
use futures::channel::oneshot;
use gpui_kit::{
    App, AppContext as _, Bounds, ClipboardItem, Context, CursorStyle, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, InteractiveElement as _, IntoElement, KeyContext,
    KeyDownEvent, Modifiers, ModifiersChangedEvent, MouseButton as GpuiMouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, UTF16Selection,
    Window, actions, div,
};
use libghostty_vt::key::Mods;

use element::{Metrics, TerminalElement};
use emulator::{Emulator, MouseButton, MouseInput};
use link_actions::LinkState;
pub use pty::{Program, run_hidden};
use pty::{Pty, PtySize};

use crate::path_location::PathLocation;
use crate::shutdown;

actions!(
    terminal,
    [
        /// 選んだ文字列をコピーする。
        Copy,
        /// クリップボードの文字列を貼り付ける。
        Paste,
        /// 履歴も含めて、すべてを選ぶ。
        SelectAll,
        /// 履歴と画面を消す。
        Clear,
        /// 右クリックした URL を開くか、パスを見せる。
        OpenLink,
        /// 右クリックした URL かパスをコピーする。
        CopyLink
    ]
);

/// シェルに知らせるターミナルの種類（terminfo の名前）。
const TERM: &str = "xterm-256color";

/// ターミナルのキーの文脈。
pub const CONTEXT: &str = "Terminal";

/// 終わったプログラムのターミナルが、`Terminal` に加えて持つキーの文脈。
pub const EXITED_CONTEXT: &str = "exited";

/// プログラムが途中で終わっても出力を読み返せるよう、マウスの報告と代替画面をやめ、カーソルを隠す。
const RESET_MODES: &[u8] = b"\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1049l\x1b[?25l";

/// [`TerminalView::keep_transcript`] で残す出力の長さの上限。
const MAX_TRANSCRIPT: usize = 16 * 1024 * 1024;

/// 大きさが決まる（最初に描く）までの仮の大きさ。
const INITIAL_SIZE: (u16, u16) = (80, 24);

pub enum TerminalEvent {
    TitleChanged,
    /// 出力の中のパスを見せる。
    ShowPath(PathLocation),
    /// シェルが終わった。終了コードは [`TerminalView::exit`] で分かる。
    Exited,
}

/// ターミナルで動かすもの。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalKind {
    /// 利用者が打ち込むシェル。
    Shell,
    /// 実行の構成のコマンド。主に出力を読む。
    Command,
}

/// 何を、どこで起動したか。
struct Launch {
    kind: TerminalKind,
    /// プロジェクトのディレクトリ。
    root: PathBuf,
    directory: PathBuf,
}

/// 終わったプログラムの終了コード。分からなければ `None`。
#[derive(Clone, Copy, Debug)]
pub struct Exit(pub Option<ExitStatus>);

impl EventEmitter<TerminalEvent> for TerminalView {}

/// 描いた格子の位置と、セルの大きさ。マウスの位置をセルに変えるのに使う。
#[derive(Clone, Copy)]
struct GridLayout {
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
}

pub struct TerminalView {
    emulator: Emulator,
    pty: Pty,
    focus_handle: FocusHandle,
    /// シェルの名前。プログラムがタイトルを付けるまでの、タブの名前。
    shell_name: SharedString,
    title: Option<SharedString>,
    /// プログラムが終わっていれば、その終わり方。
    exit: Option<Exit>,
    /// IME で変換中の文字。
    marked_text: Option<String>,
    layout: Option<GridLayout>,
    /// まだ行に満たないスクロールの量（ピクセル）。トラックパッドの細かいスクロールを貯める。
    pending_scroll: Pixels,
    launch: Launch,
    links: LinkState,
    /// プログラムの出力そのもの。読み取る機能が頼んだときだけ残す。
    transcript: Option<Vec<u8>>,
    _output: Task<()>,
    _focus: [Subscription; 2],
}

impl TerminalView {
    /// `root` のプロジェクトの `cwd` で `program` を起動し、そのターミナルを作る。
    pub fn open(
        kind: TerminalKind,
        program: &Program,
        cwd: &Path,
        root: &Path,
        window: &mut Window,
        cx: &mut App,
    ) -> io::Result<Entity<Self>> {
        let shell_name = program.path.file_name().map_or_else(
            || SharedString::from("shell"),
            |name| SharedString::from(name.to_string_lossy().into_owned()),
        );
        let metrics = Metrics::measure(window, cx);
        let (cols, rows) = INITIAL_SIZE;
        let emulator = Emulator::new(cols, rows, metrics.cell_size()).map_err(io::Error::other)?;
        let (pty, output) = Pty::spawn(
            program,
            cwd,
            pty_size(cols, rows, &metrics),
            shutdown::of(cx),
        )?;
        let launch = Launch {
            kind,
            root: root.to_path_buf(),
            directory: cwd.to_path_buf(),
        };
        Ok(cx.new(|cx| Self::new(emulator, pty, output, shell_name, launch, window, cx)))
    }

    fn new(
        emulator: Emulator,
        mut pty: Pty,
        mut output: futures::channel::mpsc::Receiver<Vec<u8>>,
        shell_name: SharedString,
        launch: Launch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let exit = pty.wait();
        let output_task = cx.spawn(async move |this, cx| {
            while let Some(chunk) = output.next().await {
                // 溜まっている分はまとめて解釈し、描くのは 1 回にする。
                let mut chunks = vec![chunk];
                while let Ok(chunk) = output.try_recv() {
                    chunks.push(chunk);
                }
                let received = this.update(cx, |this, cx| this.receive(&chunks, cx));
                if received.is_err() {
                    return;
                }
            }
            let exit = Exit(exit.await);
            this.update(cx, |this, cx| {
                this.exit = Some(exit);
                this.marked_text = None;
                this.emulator.write(RESET_MODES);
                cx.emit(TerminalEvent::Exited);
                cx.notify();
            })
            .ok();
        });

        let focus_handle = cx.focus_handle();
        let focus_in = cx.on_focus_in(&focus_handle, window, |this, _, cx| {
            this.emulator.focus_changed(true).ok();
            this.flush(cx);
        });
        let focus_out = cx.on_focus_out(&focus_handle, window, |this, _, _, cx| {
            this.emulator.focus_changed(false).ok();
            this.flush(cx);
        });
        Self {
            emulator,
            pty,
            focus_handle,
            shell_name,
            title: None,
            exit: None,
            marked_text: None,
            layout: None,
            pending_scroll: Pixels::ZERO,
            launch,
            links: LinkState::default(),
            transcript: None,
            _output: output_task,
            _focus: [focus_in, focus_out],
        }
    }

    /// タブに出す、短くした題。
    pub fn short_title(&self) -> SharedString {
        let title = self.title();
        match title::short(&title) {
            short if short.len() == title.len() => title,
            short => SharedString::from(short.to_owned()),
        }
    }

    /// プログラムが付けた題。なければシェルの名前。
    pub fn title(&self) -> SharedString {
        self.title
            .clone()
            .unwrap_or_else(|| self.shell_name.clone())
    }

    /// プログラムが終わっていれば、その終わり方。
    pub fn exit(&self) -> Option<Exit> {
        self.exit
    }

    /// シェルが、前面でコマンドを動かしているか。
    pub fn has_foreground_job(&self) -> bool {
        self.exit.is_none() && self.pty.has_foreground_job()
    }

    /// プログラムを止める。止め終わると、返した受け手が終わる。出力は残る。
    pub fn stop(&self) -> oneshot::Receiver<()> {
        self.pty.stop()
    }

    /// これから届く出力を残す。起動してすぐ、イベントループに戻る前に呼ぶ。
    pub fn keep_transcript(&mut self) {
        self.transcript = Some(Vec::new());
    }

    /// 残してある出力。色などの指定を含み、画面の幅では折り返さない。
    pub fn transcript(&self) -> &[u8] {
        self.transcript.as_deref().unwrap_or_default()
    }

    fn receive(&mut self, chunks: &[Vec<u8>], cx: &mut Context<Self>) {
        for chunk in chunks {
            if let Some(transcript) = &mut self.transcript {
                let rest = MAX_TRANSCRIPT.saturating_sub(transcript.len());
                transcript.extend(chunk.iter().take(rest));
            }
            self.emulator.write(chunk);
        }
        if let Some(title) = self.emulator.take_title_change() {
            self.title = (!title.is_empty()).then(|| SharedString::from(title));
            cx.emit(TerminalEvent::TitleChanged);
        }
        self.refresh_hover(cx);
        self.flush(cx);
    }

    /// ターミナルがプログラムへ返すもの（問い合わせへの答え・入力）を送り、描き直す。
    fn flush(&mut self, cx: &mut Context<Self>) {
        let responses = self.emulator.take_responses();
        // 終わったプログラムの PTY には、読む相手がいない。
        if self.exit.is_none() {
            self.pty.write(&responses);
        }
        cx.notify();
    }

    /// 打ち込んだら、選択を消して最新の行へ戻る。
    fn typed(&mut self, cx: &mut Context<Self>) {
        self.emulator.clear_selection().ok();
        self.emulator.scroll_to_bottom().ok();
        self.refresh_hover(cx);
        self.flush(cx);
    }

    /// 描く前に、要素の位置と大きさを知らせる。大きさが変わっていれば、ターミナルとシェルに
    /// 知らせる。
    fn layout(&mut self, origin: Point<Pixels>, metrics: &Metrics, cols: u16, rows: u16) {
        self.layout = Some(GridLayout {
            origin,
            cell: metrics.cell,
        });
        if self.emulator.size().ok() == Some((cols, rows)) {
            return;
        }
        self.links.hover = None;
        if self
            .emulator
            .resize(cols, rows, metrics.cell_size())
            .is_ok()
        {
            self.pty.resize(pty_size(cols, rows, metrics)).ok();
        }
    }

    fn set_theme(&mut self, colors: &emulator::Colors, dark: bool) {
        self.emulator.set_theme(colors, dark).ok();
    }

    fn frame(&mut self) -> Option<emulator::Frame> {
        self.emulator.frame().ok()
    }

    /// 見えている画面の文字列。行末の空白は落とす。
    #[cfg(test)]
    pub fn screen_text(&mut self) -> String {
        let Some(frame) = self.frame() else {
            return String::new();
        };
        let mut text = String::new();
        for line in &frame.lines {
            let mut row = String::new();
            for run in &line.runs {
                let col = usize::from(run.col);
                let width = row.chars().count();
                if width < col {
                    row.extend(std::iter::repeat_n(' ', col - width));
                }
                row.push_str(&run.text);
            }
            text.push_str(row.trim_end());
            text.push('\n');
        }
        text
    }

    fn marked_text(&self) -> Option<&str> {
        self.marked_text.as_deref()
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked_text.is_some() || self.exit.is_some() {
            return;
        }
        let Some(press) = keys::key_press(&event.keystroke) else {
            return;
        };
        cx.stop_propagation();
        if self.emulator.key_press(&press).is_ok() {
            self.typed(cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Ok(Some(text)) = self.emulator.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if self.exit.is_some() {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        if self.emulator.paste(&text).is_ok() {
            self.typed(cx);
        }
    }

    /// 格子の左上からの位置。
    fn grid_position(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let layout = self.layout?;
        let offset = position - layout.origin;
        Some((f32::from(offset.x), f32::from(offset.y)))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        let Some(button) = mouse_button(event.button) else {
            return;
        };
        let Some(at) = self.grid_position(event.position) else {
            return;
        };
        if button == MouseButton::Left && self.follows_links(event.modifiers, cx) {
            self.links.pressed = self.hit_under(event.position);
            if self.links.pressed.is_some() {
                return;
            }
        }
        if self.reports_mouse(event.modifiers) {
            self.emulator
                .mouse_input(MouseInput::Press(button), at, mods(event.modifiers))
                .ok();
        } else if button == MouseButton::Left {
            self.emulator.select_press(at).ok();
        } else if button == MouseButton::Right {
            self.open_menu(event.position, window, cx);
        }
        self.flush(cx);
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.point_at(self.links.pointer, event.modifiers, cx);
    }

    fn hover_changed(&mut self, hovered: bool, cx: &mut Context<Self>) {
        if !hovered {
            self.links.pointer = None;
            self.stop_hover(cx);
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.grid_position(event.position) else {
            return;
        };
        self.point_at(Some(event.position), event.modifiers, cx);
        if self.links.pressed.is_some() {
            return;
        }
        if self.emulator.is_selecting() {
            if event.pressed_button == Some(GpuiMouseButton::Left) {
                // macOS では Option を押したまま、ほかでは Ctrl+Alt で矩形に選ぶ。
                let rectangle = if cfg!(target_os = "macos") {
                    event.modifiers.alt
                } else {
                    event.modifiers.alt && event.modifiers.control
                };
                self.emulator.select_drag(at, rectangle).ok();
                cx.notify();
            }
            return;
        }
        let mods = mods(event.modifiers);
        if self.emulator.reports_mouse(mods).unwrap_or(false) {
            let button = event.pressed_button.and_then(mouse_button);
            self.emulator
                .mouse_input(MouseInput::Move(button), at, mods)
                .ok();
            self.flush(cx);
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.grid_position(event.position) else {
            return;
        };
        if self.emulator.is_selecting() {
            self.emulator.select_release(at).ok();
            cx.notify();
            return;
        }
        let Some(button) = mouse_button(event.button) else {
            return;
        };
        if button == MouseButton::Left
            && let Some(pressed) = self.links.pressed.take()
        {
            self.release_link(pressed, event.position, cx);
            return;
        }
        // 押したことを送っていなければ（メニューを出したときなど）、離したことも送らない。
        if !self.emulator.is_mouse_pressed() {
            return;
        }
        let mods = mods(event.modifiers);
        if self.emulator.reports_mouse(mods).unwrap_or(false) {
            self.emulator
                .mouse_input(MouseInput::Release(button), at, mods)
                .ok();
            self.flush(cx);
        }
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else {
            return;
        };
        let line_height = layout.cell.height;
        self.pending_scroll += event.delta.pixel_delta(line_height).y;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "1 回のスクロールは画面に収まる行数"
        )]
        let lines = (self.pending_scroll / line_height).trunc() as isize;
        if lines == 0 {
            return;
        }
        #[expect(clippy::cast_precision_loss, reason = "行数は小さい")]
        let scrolled = line_height * lines as f32;
        self.pending_scroll -= scrolled;
        // 指を上へ動かす（delta が正）と、前の行を見る。
        self.emulator.scroll(-lines).ok();
        self.refresh_hover(cx);
        self.flush(cx);
    }
}

fn pty_size(cols: u16, rows: u16, metrics: &Metrics) -> PtySize {
    let pixels = |count: u16, size: Pixels| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "画面の大きさは u16 に収まる"
        )]
        let pixels = (f32::from(size) * f32::from(count)).round() as u16;
        pixels
    };
    PtySize {
        cols,
        rows,
        width_px: pixels(cols, metrics.cell.width),
        height_px: pixels(rows, metrics.cell.height),
    }
}

fn mouse_button(button: GpuiMouseButton) -> Option<MouseButton> {
    match button {
        GpuiMouseButton::Left => Some(MouseButton::Left),
        GpuiMouseButton::Middle => Some(MouseButton::Middle),
        GpuiMouseButton::Right => Some(MouseButton::Right),
        GpuiMouseButton::Navigate(_) => None,
    }
}

fn mods(modifiers: Modifiers) -> Mods {
    let mut mods = Mods::empty();
    if modifiers.shift {
        mods |= Mods::SHIFT;
    }
    if modifiers.control {
        mods |= Mods::CTRL;
    }
    if modifiers.alt {
        mods |= Mods::ALT;
    }
    if modifiers.platform {
        mods |= Mods::SUPER;
    }
    mods
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let mut context = KeyContext::default();
        context.add(CONTEXT);
        if self.exit.is_some() {
            context.add(EXITED_CONTEXT);
        }
        div()
            .id("terminal")
            .key_context(context)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::clear))
            .on_action(cx.listener(Self::open_link))
            .on_action(cx.listener(Self::copy_link))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_hover(cx.listener(|this, hovered, _, cx| this.hover_changed(*hovered, cx)))
            .on_mouse_down(GpuiMouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(GpuiMouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_down(GpuiMouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(GpuiMouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(GpuiMouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(GpuiMouseButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(GpuiMouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll_wheel))
            .cursor(if self.highlighted_link().is_empty() {
                CursorStyle::IBeam
            } else {
                CursorStyle::PointingHand
            })
            .size_full()
            .px_1()
            .child(TerminalElement::new(cx.entity(), focused))
    }
}

/// IME からの入力。変換中の文字は、確定するまでカーソルの位置に描く。
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.marked_text.as_deref()?;
        let utf16: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(utf16.len())..range.end.min(utf16.len());
        *adjusted_range = Some(range.clone());
        Some(String::from_utf16_lossy(&utf16[range]))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self
            .marked_text
            .as_deref()
            .map_or(0, |text| text.encode_utf16().count());
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_text
            .as_deref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_text = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = None;
        if self.exit.is_some() {
            return;
        }
        if self.emulator.type_text(text).is_ok() {
            self.typed(cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        new_text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.marked_text = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    /// 変換の候補を出す位置。カーソルのセル。
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout?;
        let cursor = self.emulator.frame().ok()?.cursor?;
        let origin = layout.origin
            + gpui_kit::point(
                layout.cell.width * f32::from(cursor.col),
                layout.cell.height * f32::from(cursor.row),
            );
        Some(Bounds::new(origin, layout.cell))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
