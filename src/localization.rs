//! 画面の文の言語。文は、使う場所に 3 つの言語を並べて書く（[`tr!`]・[`tr_format!`]）。
//!
//! 言語は `cx` のないところ（`git` や言語サーバーの処理）からも読むので、アプリに 1 つだけ持つ。

use gpui_kit::base::input::{InputBaseState, InputModeKind};
use gpui_kit::{App, Context, Global, Window};

use crate::settings::Settings;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Japanese,
    English,
    Korean,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::Japanese, Self::English, Self::Korean];

    /// 言語のコード。設定のファイルに書き、部品にも渡す。
    pub fn code(self) -> &'static str {
        match self {
            Self::Japanese => "ja",
            Self::English => "en",
            Self::Korean => "ko",
        }
    }

    /// その言語での名前。画面の言語が読めなくても選べるよう、訳さない。
    pub fn name(self) -> &'static str {
        match self {
            Self::Japanese => "日本語",
            Self::English => "English",
            Self::Korean => "한국어",
        }
    }

    /// `ja`・`en-US`・`ko_KR` のような書き方から読む。
    pub fn parse(tag: &str) -> Option<Self> {
        let code = tag.split(['-', '_', '.']).next()?;
        Self::ALL
            .into_iter()
            .find(|language| language.code().eq_ignore_ascii_case(code))
    }

    /// `tags`（使いたい順）の中で、最初に使えるもの。
    fn preferred(tags: impl IntoIterator<Item = String>) -> Self {
        tags.into_iter()
            .find_map(|tag| Self::parse(&tag))
            .unwrap_or(Self::English)
    }
}

/// 画面の文。`tr!("保存", "Save", "저장")` のように、日本語・英語・韓国語の順に書く。
macro_rules! tr {
    ($ja:literal, $en:literal, $ko:literal $(,)?) => {{
        const {
            assert!(
                !$crate::localization::has_brace($ja)
                    && !$crate::localization::has_brace($en)
                    && !$crate::localization::has_brace($ko),
                "use tr_format! to put values in the text"
            );
        }
        match $crate::localization::current() {
            $crate::localization::Language::Japanese => $ja,
            $crate::localization::Language::English => $en,
            $crate::localization::Language::Korean => $ko,
        }
    }};
}

/// 値を差し込む画面の文。差し込むのは、変数の名前（`{name}`）で書く。
macro_rules! tr_format {
    ($ja:literal, $en:literal, $ko:literal $(,)?) => {
        match $crate::localization::current() {
            $crate::localization::Language::Japanese => format!($ja),
            $crate::localization::Language::English => format!($en),
            $crate::localization::Language::Korean => format!($ko),
        }
    };
}

pub(crate) use {tr, tr_format};

/// `tr!` に、差し込みの書き方が紛れていないかを確かめるのに使う。
pub const fn has_brace(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut ix = 0;
    while ix < bytes.len() {
        if bytes[ix] == b'{' {
            return true;
        }
        ix += 1;
    }
    false
}

/// 英語の、数に合わせた名詞。
pub fn plural<'a>(count: usize, one: &'a str, many: &'a str) -> &'a str {
    if count == 1 { one } else { many }
}

/// 画面に出している言語。変わったことを、`observe_global` で知るために置く。
pub struct Shown(Language);

impl Global for Shown {}

/// OS の言語にする。設定を読む前に起きた失敗も、訳して知らせるため、最初に呼ぶ。
pub fn init() {
    set_current(system());
}

/// 設定の言語にし、以後の変更にも合わせる。`Settings::init` の後に呼ぶ。
pub fn follow_settings(cx: &mut App) {
    apply(cx);
    cx.observe_global::<Settings>(|cx| {
        if cx.global::<Shown>().0 != wanted(cx) {
            apply(cx);
            cx.refresh_windows();
        }
    })
    .detach();
}

fn wanted(cx: &App) -> Language {
    Settings::language(cx).unwrap_or_else(system)
}

fn apply(cx: &mut App) {
    let language = wanted(cx);
    set_current(language);
    cx.set_global(Shown(language));
}

/// 入力欄に、薄く出す文を付ける。欄が覚えるので、言語が変わるたびに付け直す。
pub fn set_placeholder<M: InputModeKind>(
    input: &mut InputBaseState<M>,
    text: fn() -> &'static str,
    window: &mut Window,
    cx: &mut Context<InputBaseState<M>>,
) {
    input.set_placeholder(text(), window, cx);
    cx.observe_global_in::<Shown>(window, move |input, window, cx| {
        input.set_placeholder(text(), window, cx);
    })
    .detach();
}

#[cfg(not(test))]
mod state {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::Language;

    static CURRENT: AtomicU8 = AtomicU8::new(0);

    pub fn current() -> Language {
        Language::ALL[usize::from(CURRENT.load(Ordering::Relaxed))]
    }

    pub fn set_current(language: Language) {
        CURRENT.store(language as u8, Ordering::Relaxed);
        // 部品の文言（入力欄のメニューなど）。
        gpui_kit::component::set_locale(language.code());
    }

    pub fn system() -> Language {
        Language::preferred(sys_locale::get_locales())
    }
}

/// テストは同じプロセスで並行に動くので、言語はスレッドごとに持つ。OS の言語によらず日本語で始める。
#[cfg(test)]
mod state {
    use std::cell::Cell;

    use super::Language;

    thread_local! {
        static CURRENT: Cell<Language> = const { Cell::new(Language::Japanese) };
    }

    pub fn current() -> Language {
        CURRENT.get()
    }

    pub fn set_current(language: Language) {
        CURRENT.set(language);
        // 部品の言語はプロセスに 1 つなので、テストでは変えない。
        gpui_kit::component::set_locale(Language::Japanese.code());
    }

    pub fn system() -> Language {
        Language::Japanese
    }
}

pub use state::current;
use state::{set_current, system};

#[cfg(test)]
mod tests;
