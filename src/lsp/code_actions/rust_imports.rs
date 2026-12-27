//! Rust の、使っていない `use` を消す。
//!
//! rust-analyzer は `source.organizeImports` を持たない。代わりになる 2 つは、どちらも使っている
//! `use` を消すことがあるので、両方が同じように直すものだけを消す。
//!
//! - rustc の警告を直すもの: テストだけで使う `use` も消す。位置は、最後の `cargo check` のときのまま。
//! - rust-analyzer の `remove_unused_imports`: `write!` などのマクロの中で使うものと、`pub use` も消す。

use std::ops::Range as ByteRange;
use std::rc::Rc;

use anyhow::Result;
use futures::future::join_all;
use gpui_kit::component::input::{EditorState, Rope};
use gpui_kit::{AsyncApp, Context, Entity, Task, WeakEntity};
use lsp_types::request::CodeActionResolveRequest;
use lsp_types::{CodeAction, CodeActionKind, Diagnostic, NumberOrString, TextEdit, WorkspaceEdit};

use super::{
    ActionSupport, Candidate, Gathered, OfferedAction, cannot_organize, edited_while_organizing,
    file_edit, gathered, nothing_to_organize,
};
use crate::localization::tr;
use crate::lsp::LanguageServers;
use crate::lsp::position::{self, Encoding};
use crate::lsp::problems::EDITOR_ENCODING;
use crate::lsp::refactoring::ask;
use crate::lsp::uri;
use crate::lsp::workspace_edit::{apply_edits, edits_of};
use crate::notifications::Notice;

/// 使っていない `use` をまとめて消す、rust-analyzer の操作の `id` の始まり。
const REMOVE_UNUSED: &str = "remove_unused_imports";

impl LanguageServers {
    /// `editor` の Rust のファイルから、使っていない `use` を消す操作を作る。なければ、理由を
    /// 知らせて `None`。
    pub(super) fn organize_rust_imports(
        &mut self,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) -> Task<Option<Rc<OfferedAction>>> {
        let text = editor.read(cx).text().clone();
        let quick_fix = CodeActionKind::QUICKFIX;
        let answers: fn(&ActionSupport) -> bool = |support| support.answers;
        let asking = self.ask_actions(editor, &(0..text.len()), Some(&quick_fix), answers, cx);
        if asking.answers.is_empty() {
            cx.emit(cannot_organize(asking.preparing));
            return Task::ready(None);
        }
        let editor = editor.clone();
        cx.spawn(async move |this, cx| {
            let found = match gathered(join_all(asking.answers).await) {
                Gathered {
                    failure: Some(error),
                    ..
                } => Err(error),
                Gathered { offered, .. } => remove_unused(&this, &editor, &text, offered, cx).await,
            };
            this.update(cx, |_, cx| {
                if *editor.read(cx).text() != text {
                    cx.emit(edited_while_organizing());
                    return None;
                }
                match found {
                    Ok(Some(action)) => return Some(Rc::new(action)),
                    Ok(None) => cx.emit(nothing_unused()),
                    Err(error) => cx.emit(nothing_to_organize(Some(error))),
                }
                None
            })
            .ok()
            .flatten()
        })
    }

    /// `editor` に出ている、使っていない `use` の警告の位置（バイト）。
    fn unused_imports(&self, editor: &Entity<EditorState>, text: &Rope) -> Vec<ByteRange<usize>> {
        self.documents
            .iter()
            .filter(|document| document.editor == *editor)
            .flat_map(|document| &document.views)
            .flat_map(|view| view.published.iter().chain(&view.pulled))
            .filter_map(|diagnostic| warned(text, diagnostic))
            .collect()
    }
}

/// rustc の警告を直す `fixes` のうち、rust-analyzer も同じように直すものを 1 つにまとめる。
async fn remove_unused(
    this: &WeakEntity<LanguageServers>,
    editor: &Entity<EditorState>,
    text: &Rope,
    fixes: Vec<OfferedAction>,
    cx: &mut AsyncApp,
) -> Result<Option<OfferedAction>> {
    let warnings = this.read_with(cx, |this, _| this.unused_imports(editor, text))?;
    let mut chosen: Vec<TextEdit> = Vec::new();
    let mut removed: Vec<ByteRange<usize>> = Vec::new();
    let mut base = None;
    // 比べる相手そのものは、rustc の警告を直すものではない。
    for fix in fixes.into_iter().filter(|fix| !removes_unused(fix)) {
        let Some(edits) = own_edits(&fix, fix.candidate.action.edit.as_ref()) else {
            continue;
        };
        let ranges = byte_ranges(text, &edits, fix.encoding);
        let Some(at) = warnings
            .iter()
            .find(|warning| ranges.iter().any(|range| contains(range, warning)))
        else {
            continue;
        };
        // ビルドとテストの両方の警告に、同じ `use` を直すものがある。
        if ranges.iter().any(|range| {
            removed
                .iter()
                .any(|other| range.start < other.end && other.start < range.end)
        }) {
            continue;
        }
        let Some(theirs) = removed_by_analyzer(this, editor, at.start, cx).await? else {
            continue;
        };
        let ours = apply_edits(text, edits.clone(), fix.encoding)?;
        let theirs = apply_edits(text, theirs, fix.encoding)?;
        if same_code(&ours, &theirs) {
            chosen.extend(edits);
            removed.extend(ranges);
            base.get_or_insert(fix);
        }
    }
    let Some(base) = base else {
        return Ok(None);
    };
    let action = CodeAction {
        title: tr!(
            "未使用の use を削除",
            "Remove unused imports",
            "사용하지 않는 import 제거"
        )
        .to_owned(),
        edit: uri::from_path(&base.path).and_then(|uri| file_edit(&uri, &chosen)),
        ..CodeAction::default()
    };
    Ok(Some(OfferedAction {
        candidate: Candidate {
            action,
            unresolved: false,
        },
        ..base
    }))
}

/// rust-analyzer が、`at` にある `use` から使っていないものを消す編集。なければ `None`。
async fn removed_by_analyzer(
    this: &WeakEntity<LanguageServers>,
    editor: &Entity<EditorState>,
    at: usize,
    cx: &mut AsyncApp,
) -> Result<Option<Vec<TextEdit>>> {
    let asking = this.update(cx, |this, cx| {
        let quick_fix = CodeActionKind::QUICKFIX;
        let answers: fn(&ActionSupport) -> bool = |support| support.answers;
        this.ask_actions(editor, &(at..at), Some(&quick_fix), answers, cx)
    })?;
    let Gathered {
        offered, failure, ..
    } = gathered(join_all(asking.answers).await);
    if let Some(error) = failure {
        return Err(error);
    }
    let Some(offer) = offered.into_iter().find(removes_unused) else {
        return Ok(None);
    };
    let action = &offer.candidate.action;
    let edit = if offer.candidate.unresolved {
        ask::<CodeActionResolveRequest>(&offer.server, action, cx)
            .await?
            .edit
    } else {
        action.edit.clone()
    };
    Ok(own_edits(&offer, edit.as_ref()))
}

/// rust-analyzer の `remove_unused_imports` か。
fn removes_unused(action: &OfferedAction) -> bool {
    let data = action.candidate.action.data.as_ref();
    data.and_then(|data| data["id"].as_str())
        .is_some_and(|id| id.starts_with(REMOVE_UNUSED))
}

/// `edit` が、尋ねたファイルの本文だけを変えるなら、その中身。
fn own_edits(action: &OfferedAction, edit: Option<&WorkspaceEdit>) -> Option<Vec<TextEdit>> {
    edits_of(edit?.clone(), &action.path)
}

fn byte_ranges(text: &Rope, edits: &[TextEdit], encoding: Encoding) -> Vec<ByteRange<usize>> {
    edits
        .iter()
        .map(|edit| {
            position::from_lsp(text, edit.range.start, encoding)
                ..position::from_lsp(text, edit.range.end, encoding)
        })
        .collect()
}

fn contains(outer: &ByteRange<usize>, inner: &ByteRange<usize>) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// `diagnostic` が、使っていない `use` への rustc の警告なら、その位置。
///
/// 警告の後に編集されると、位置は別の所を指す。文にある名前が、いまの本文のそこになければ除く。
fn warned(text: &Rope, diagnostic: &Diagnostic) -> Option<ByteRange<usize>> {
    let code = NumberOrString::String("unused_imports".into());
    if diagnostic.code.as_ref() != Some(&code) {
        return None;
    }
    let start = position::from_lsp(text, diagnostic.range.start, EDITOR_ENCODING);
    let end = position::from_lsp(text, diagnostic.range.end, EDITOR_ENCODING);
    if start >= end {
        return None;
    }
    let name = text.slice(start..end).to_string();
    // 「unused imports: `A` and `B`」。名前は 1 つおきに現れる。
    let line = diagnostic.message.lines().next()?;
    let mut names = line.split('`').skip(1).step_by(2);
    names.any(|it| it == name).then_some(start..end)
}

/// 空白と、閉じ括弧の前の `,` のほかは同じか。残りの並べ方は、直す側によって違う。
fn same_code(one: &str, other: &str) -> bool {
    let plain = |text: &str| {
        let text: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        text.replace(",}", "}")
    };
    plain(one) == plain(other)
}

/// 消してよい `use` がなかったことの知らせ。
fn nothing_unused() -> Notice {
    Notice::info(tr!(
        "未使用と確かめられた use はありません。保存した後の cargo check が終わっていなければ、\
         終わってから、もう一度行ってください。",
        "No imports are confirmed to be unused. If cargo check is still running after the last \
         save, try again when it's done.",
        "사용하지 않는 것으로 확인된 use가 없습니다. 저장 후 cargo check가 아직 실행 중이면 \
         완료된 후 다시 시도하세요."
    ))
}
