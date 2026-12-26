//! vim の命令のうち、アプリの操作につなぐもの（保存・閉じる・整形・スクロール・ファイルをまたぐ移動）。

use std::path::{Component, Path, PathBuf};

use gpui_kit::component::input::{EditorState, GoToDefinition, Position, RopeExt as _};
use gpui_kit::{Context, Entity, Window};

use super::vim_bar::Asking;
use super::vim_input::SharedVim;
use super::{EditorTabs, EditorTabsEvent, SaveMode, Tenure};
use crate::app_data::home_dir;
use crate::editor_scroll::scroll_rows;
use crate::localization::tr;
use crate::notifications::Notice;
use crate::vim::{Action, Command, Outcome};

impl EditorTabs {
    pub(super) fn do_vim_outcome(
        &mut self,
        state: &Entity<EditorState>,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Outcome::AskSearch { forward } => {
                self.open_vim_bar(state.clone(), Asking::Search { forward }, "", window, cx);
            }
            Outcome::AskCommand { input } => {
                self.open_vim_bar(state.clone(), Asking::Command, &input, window, cx);
            }
            Outcome::Run(command) => self.run_vim_command(state, command, window, cx),
            Outcome::Reformat(range) => {
                if self.root.is_none() {
                    cx.emit(Notice::warning(tr!(
                        "整形は、プロジェクトのウィンドウで使えます。",
                        "Code can be reformatted in a project window.",
                        "서식 지정은 프로젝트 창에서 사용할 수 있습니다."
                    )));
                    return;
                }
                state.update(cx, |state, cx| {
                    state.set_selections(vec![(range.start..range.start, false)], cx);
                });
                cx.emit(EditorTabsEvent::Reformat {
                    editor: state.clone(),
                    range,
                });
            }
            Outcome::Repeat { count } => self.repeat_vim(state, count, window, cx),
            Outcome::Scroll(rows) => {
                state.update(cx, |state, cx| scroll_rows(state, rows, cx));
                self.run_vim(state, window, cx, |vim, view, _| vim.stay_on_screen(view));
            }
            Outcome::OpenMark { name, line } => self.open_vim_mark(name, line, window, cx),
            Outcome::Act { action, times } => {
                for _ in 0..times {
                    match action {
                        Action::Back if self.can_go_back() => self.go_back(window, cx),
                        Action::Forward if self.can_go_forward() => self.go_forward(window, cx),
                        Action::GoToDefinition => {
                            window.dispatch_action(Box::new(GoToDefinition), cx);
                        }
                        Action::Back | Action::Forward => break,
                    }
                }
            }
            Outcome::Pass
            | Outcome::Nothing
            | Outcome::Select(_)
            | Outcome::Change(_)
            | Outcome::Undo(_)
            | Outcome::Redo(_) => {}
        }
    }

    /// `.`。1 度で取り消せるようにまとめる。
    fn repeat_vim(
        &mut self,
        state: &Entity<EditorState>,
        count: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shared = SharedVim::get(cx);
        let Some(file) = self.file_of(state) else {
            return;
        };
        let steps = file.vim_mut().begin_repeat(count, &mut shared.borrow_mut());
        state.update(cx, |state, _| state.begin_undo_group());
        for step in &steps {
            self.run_vim(state, window, cx, |vim, view, shared| {
                vim.replay(step, view, shared)
            });
        }
        state.update(cx, |state, _| state.end_undo_group());
        if let Some(file) = self.file_of(state) {
            file.vim_mut().end_repeat();
        }
    }

    fn run_vim_command(
        &mut self,
        state: &Entity<EditorState>,
        command: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.position_of(state) else {
            return;
        };
        match command {
            Command::Write => self.save_at(ix, SaveMode::Explicit, window, cx).detach(),
            Command::Quit { force: false } => self.request_close(ix, window, cx),
            Command::Quit { force: true } => self.close_editor(state, window, cx),
            Command::WriteQuit => {
                let save = self.save_at(ix, SaveMode::Explicit, window, cx);
                let state = state.clone();
                cx.spawn_in(window, async move |this, cx| {
                    if save.await {
                        this.update_in(cx, |this, window, cx| {
                            this.close_editor(&state, window, cx);
                        })
                        .ok();
                    }
                })
                .detach();
            }
            Command::Edit { path } => {
                let base = self
                    .root
                    .clone()
                    .or_else(|| Some(self.file_of(state)?.path.parent()?.to_path_buf()));
                let path = resolve(&path, base.as_deref(), home_dir().as_deref());
                self.open(path, window, cx);
            }
        }
    }

    /// 大文字のマークのあるファイルを前面に出し、マークへ移る。
    fn open_vim_mark(
        &mut self,
        name: char,
        line: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shared = SharedVim::get(cx);
        let Some(mark) = shared.borrow().file_marks.get(&name).cloned() else {
            return;
        };
        // 開いていれば、編集に合わせてずらした位置がある。
        let open = self.tabs.iter().filter_map(|tab| tab.file());
        let moved = open.filter(|file| file.path == mark.path).find_map(|file| {
            let text = file.state.read(cx).text();
            let at = file.vim().mark(name, &text.to_string())?;
            Some(text.offset_to_position(at))
        });
        self.keep_active(cx);
        self.jump_to(
            mark.path,
            Box::new(move |text| {
                let position = moved.unwrap_or_else(|| {
                    let number = |number| u32::try_from(number).unwrap_or(u32::MAX);
                    Position::new(number(mark.line), number(mark.column))
                });
                if !line {
                    return position;
                }
                let start = text.position_to_offset(&Position::new(position.line, 0));
                let content = text.slice(start..text.len());
                let blanks = content
                    .chars()
                    .take_while(|char| matches!(char, ' ' | '\t'))
                    .count();
                Position::new(position.line, u32::try_from(blanks).unwrap_or(0))
            }),
            Tenure::Tentative,
            window,
            cx,
        );
    }
}

/// `:e` に打ったパス。`~` はホームディレクトリ、相対パスは `base` から。
fn resolve(typed: &str, base: Option<&Path>, home: Option<&Path>) -> PathBuf {
    let path = match (typed.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => base.unwrap_or(Path::new("")).join(typed),
    };
    // 同じファイルを、別の書き方で 2 つ開かない。
    let mut resolved = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            component => resolved.push(component),
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::resolve;

    #[test]
    fn typed_paths_are_resolved() {
        let resolve = |typed| resolve(typed, Some(Path::new("/p/q")), Some(Path::new("/home")));
        assert_eq!(resolve("a b.rs"), Path::new("/p/q/a b.rs"));
        assert_eq!(resolve("../x/./a"), Path::new("/p/x/a"));
        assert_eq!(resolve("/a"), Path::new("/a"));
        assert_eq!(resolve("~/a"), Path::new("/home/a"));
    }
}
