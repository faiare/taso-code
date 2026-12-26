//! 設定の `vimKeys` に書いた、モードの中のキーを、書いてあるキーに置き換える。

use std::time::{Duration, Instant};

use gpui_kit::component::input::EditorState;
use gpui_kit::{Context, Entity, Window};

use super::EditorTabs;
use crate::settings::Settings;
use crate::vim::mappings::{Mappings, Match, lookup};
use crate::vim::{Key, Mode, typing};

/// 挿入モードで、続けて打ったとみなす間隔。待つためのタイマーは使わない。
const TYPING_INTERVAL: Duration = Duration::from_secs(1);

/// 割り当ての途中のキー。
#[derive(Default)]
pub(super) struct PendingKeys {
    keys: Vec<Key>,
    /// 挿入モードで、最後に打った時刻。
    typed_at: Option<Instant>,
}

impl EditorTabs {
    /// `key` までが割り当てか、その途中なら使って `true`。
    pub(super) fn map_vim_key(
        &mut self,
        state: &Entity<EditorState>,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(value) = Settings::vim_keys(cx) else {
            return false;
        };
        let (mappings, _) = Mappings::read(Some(value));
        let Some(file) = self.file_of(state) else {
            return false;
        };
        let (vim, pending) = file.vim_parts();
        match vim.mode() {
            Mode::Insert => self.map_typed_key(state, key, &mappings, window, cx),
            // `f` の後などの文字は、置き換えない。
            _ if vim.awaits_char() => false,
            mode => {
                let list = if mode == Mode::Normal {
                    &mappings.normal
                } else {
                    &mappings.visual
                };
                let mut keys = std::mem::take(&mut pending.keys);
                keys.push(key);
                match lookup(list, &keys) {
                    Match::Full(mapped) => self.run_vim_keys(state, mapped, window, cx),
                    Match::Partial => pending.keys = keys,
                    // 割り当てにならなかったキーを、打ったとおりに行う。最後のキーは、呼ぶ側が行う。
                    Match::None => {
                        keys.pop();
                        self.run_vim_keys(state, &keys, window, cx);
                        return false;
                    }
                }
                true
            }
        }
    }

    /// 挿入モードでは、途中の文字も本文に入れておき、揃ったら消す。
    fn map_typed_key(
        &mut self,
        state: &Entity<EditorState>,
        key: Key,
        mappings: &Mappings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(file) = self.file_of(state) else {
            return false;
        };
        let (_, pending) = file.vim_parts();
        let now = Instant::now();
        let is_continued = pending
            .typed_at
            .is_some_and(|at| now.duration_since(at) <= TYPING_INTERVAL);
        if !is_continued {
            pending.keys.clear();
        }
        pending.typed_at = Some(now);
        pending.keys.push(key);
        while !pending.keys.is_empty() {
            let Match::Full(mapped) = lookup(&mappings.insert, &pending.keys) else {
                if lookup(&mappings.insert, &pending.keys) == Match::Partial {
                    return false;
                }
                pending.keys.remove(0);
                continue;
            };
            let mut typed = std::mem::take(&mut pending.keys);
            typed.pop();
            let typed: String = typed
                .iter()
                .filter_map(|key| match key {
                    Key::Char(char) => Some(*char),
                    _ => None,
                })
                .collect();
            let is_typed = self.with_vim(state, window, cx, |_, view, _| {
                typing::is_typed(view, &typed)
            });
            if is_typed != Some(true) {
                return false;
            }
            if !typed.is_empty() {
                self.run_vim(state, window, cx, |_, view, _| {
                    typing::type_text(view, typed.chars().count(), "", "")
                });
            }
            self.run_vim_keys(state, mapped, window, cx);
            return true;
        }
        false
    }

    /// `keys` を、割り当てを通さずに順に打ったことにする。
    fn run_vim_keys(
        &mut self,
        state: &Entity<EditorState>,
        keys: &[Key],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for key in keys {
            if self.vim.bar.is_some() {
                self.type_in_vim_bar(*key, window, cx);
                continue;
            }
            self.run_vim(state, window, cx, |vim, view, shared| {
                let typed = match key {
                    Key::Char(char) => *char,
                    Key::Enter => '\n',
                    _ => return vim.press(*key, view, shared),
                };
                if vim.mode() == Mode::Insert {
                    typing::type_text(view, 0, typed.encode_utf8(&mut [0; 4]), "")
                } else {
                    vim.press(*key, view, shared)
                }
            });
            self.see_selection(state, cx);
        }
    }
}
