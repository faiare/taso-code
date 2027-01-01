//! アプリ全体の設定。変えるとすぐに効き、保存する。
//!
//! アプリのデータディレクトリの `settings.json` に、既定と違うものだけを書く。ファイルは手で
//! 編集されることがあるので、知らない項目は残し、読めないファイルは別の名前で残してから書き直す。
//!
//! 使う側は、必要になるたびに [`Settings`] から読む。変わったことは `observe_global` で知る。

pub mod colors;
pub mod fonts;
pub mod formatting;
mod keymap_view;
pub mod view;

use std::io;
use std::path::{Path, PathBuf};

use gpui_kit::{App, BorrowAppContext as _, Global, SharedString};
use serde_json::{Map, Value};

use crate::app_data::{self, SerialWriter};
use crate::localization::{Language, tr_format};

const WHAT: &str = "設定";

/// フォントの大きさの既定（部品の既定と同じ）。
pub const DEFAULT_FONT_SIZE: f32 = 13.;
pub const MIN_FONT_SIZE: f32 = 6.;
pub const MAX_FONT_SIZE: f32 = 72.;

/// 設定の項目。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Language,
    /// 起動したときに、アプリの新しい版を確かめるか。
    UpdateCheck,
    /// 依存の版を出すか。
    DependencyVersions,
    /// 眺めるだけのファイルを、1 つの仮のタブで開くか。
    PreviewTabs,
    /// 推論した型や引数の名前を、本文の間に出すか。
    InlayHints,
    Theme,
    LightColors,
    DarkColors,
    /// 配色に重ねる色。
    Colors,
    FontFamily,
    FontSize,
    ToolDirectories,
    /// すべての言語の、整形の手段の順番。
    FormattingOrder,
    /// 言語ごとの整形の上書き。
    LanguageFormatting,
    Keymap,
    Keys,
    /// vim で写した文字を、クリップボードにも入れるか。
    VimClipboard,
    /// vim のモードの中のキー。
    VimKeys,
}

impl Item {
    const ALL: [Self; 18] = [
        Self::Language,
        Self::UpdateCheck,
        Self::DependencyVersions,
        Self::PreviewTabs,
        Self::InlayHints,
        Self::Theme,
        Self::LightColors,
        Self::DarkColors,
        Self::Colors,
        Self::FontFamily,
        Self::FontSize,
        Self::ToolDirectories,
        Self::FormattingOrder,
        Self::LanguageFormatting,
        Self::Keymap,
        Self::Keys,
        Self::VimClipboard,
        Self::VimKeys,
    ];

    /// ファイルでの名前。保存に使うので変えない。
    fn key(self) -> &'static str {
        match self {
            Self::Language => "language",
            Self::UpdateCheck => "checkForUpdates",
            Self::DependencyVersions => "dependencyVersions",
            Self::PreviewTabs => "previewTabs",
            Self::InlayHints => "inlayHints",
            Self::Theme => "theme",
            Self::LightColors => "lightColors",
            Self::DarkColors => "darkColors",
            Self::Colors => "colors",
            Self::FontFamily => "fontFamily",
            Self::FontSize => "fontSize",
            Self::ToolDirectories => "toolDirectories",
            Self::FormattingOrder => "formattingOrder",
            Self::LanguageFormatting => "languageFormatting",
            Self::Keymap => "keymap",
            Self::Keys => "keys",
            Self::VimClipboard => "vimClipboard",
            Self::VimKeys => "vimKeys",
        }
    }
}

/// 画面のテーマ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    /// OS の外観に合わせる。
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    /// ファイルでの値。
    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

/// キーの割り当ての組。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeymapScheme {
    #[default]
    JetBrains,
    VsCode,
    /// エディタの中は vim のモードで動かし、ほかのキーは `JetBrains` と同じにする。
    Vim,
}

impl KeymapScheme {
    pub const ALL: [Self; 3] = [Self::JetBrains, Self::VsCode, Self::Vim];

    /// ファイルでの値。
    fn key(self) -> &'static str {
        match self {
            Self::JetBrains => "jetbrains",
            Self::VsCode => "vscode",
            Self::Vim => "vim",
        }
    }
}

pub struct Settings {
    file: Option<PathBuf>,
    /// 既定と違う項目。知らない項目や、値のおかしい項目も、読んだまま持つ。
    values: Map<String, Value>,
    /// 最後に読んだか、書いた中身。ほかで編集されたかを見分ける。
    known: Option<String>,
    /// ファイルの中身を読めない。上書きする前に、別の名前で残す。
    broken: bool,
    /// ファイルについて利用者に知らせること。設定の画面に出す。
    problem: Option<SharedString>,
    /// `problem` を、設定の画面の外でまだ知らせていない。
    untold: bool,
    writer: SerialWriter,
}

impl Global for Settings {}

/// ファイルを読んだ結果。
enum Loaded {
    Missing,
    Read {
        text: String,
        values: Map<String, Value>,
    },
    Broken(String),
}

fn load(file: &Path) -> Loaded {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Loaded::Missing,
        Err(error) => return Loaded::Broken(error.to_string()),
    };
    if text.trim().is_empty() {
        return Loaded::Read {
            text,
            values: Map::new(),
        };
    }
    match serde_json::from_str(&text) {
        Ok(values) => Loaded::Read { text, values },
        Err(error) => Loaded::Broken(error.to_string()),
    }
}

/// `file` を、まだない名前（`settings.broken.json` など）に変えて残す。
fn set_aside(file: &Path) -> io::Result<PathBuf> {
    let mut backup = file.with_extension("broken.json");
    let mut number = 1;
    while backup.symlink_metadata().is_ok() {
        number += 1;
        backup = file.with_extension(format!("broken-{number}.json"));
    }
    std::fs::rename(file, &backup)?;
    Ok(backup)
}

impl Settings {
    /// データディレクトリから読み、グローバルに置く。終了時には実行中の保存を待つ。
    pub fn init(cx: &mut App) {
        Self::init_with_file(app_data::file("settings.json", cx), cx);
    }

    /// [`init`](Self::init) の保存先を `file` にしたもの。`None` なら保存しない。
    pub fn init_with_file(file: Option<PathBuf>, cx: &mut App) {
        let mut this = Self {
            writer: SerialWriter::new(file.clone(), WHAT),
            file,
            values: Map::new(),
            known: None,
            broken: false,
            problem: None,
            untold: false,
        };
        this.read_edits();
        if this.broken {
            this.untold = true;
        }
        cx.set_global(this);
        cx.on_app_quit(|cx| {
            let saving = cx.global::<Self>().writer.pending();
            async move {
                if let Some(saving) = saving {
                    saving.await;
                }
            }
        })
        .detach();
    }

    /// 画面の言語。`None` なら OS に合わせる。
    pub fn language(cx: &App) -> Option<Language> {
        Self::value(Item::Language, cx)
            .and_then(Value::as_str)
            .and_then(Language::parse)
    }

    /// 起動したときに、アプリの新しい版があるかを GitHub に尋ねるか。
    pub fn checks_for_updates(cx: &App) -> bool {
        Self::value(Item::UpdateCheck, cx)
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    /// `package.json` と `composer.json` に、依存の版を出すか（レジストリに尋ねるか）。
    pub fn shows_dependency_versions(cx: &App) -> bool {
        Self::value(Item::DependencyVersions, cx)
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    /// 推論した型や引数の名前（インレイヒント）を、本文の間に出すか。
    pub fn shows_inlay_hints(cx: &App) -> bool {
        Self::value(Item::InlayHints, cx)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// ツリーのクリックなどで開いたファイルを、次に開いたもので置き換える仮のタブに出すか。
    pub fn opens_preview_tabs(cx: &App) -> bool {
        Self::value(Item::PreviewTabs, cx)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn theme(cx: &App) -> ThemeChoice {
        Self::value(Item::Theme, cx)
            .and_then(Value::as_str)
            .and_then(|key| {
                ThemeChoice::ALL
                    .into_iter()
                    .find(|theme| theme.key() == key)
            })
            .unwrap_or(ThemeChoice::System)
    }

    /// エディタとターミナルのフォント。`None` なら既定。入っているとは限らない。
    pub fn font_family(cx: &App) -> Option<SharedString> {
        Self::value(Item::FontFamily, cx)
            .and_then(Value::as_str)
            .filter(|family| !family.trim().is_empty())
            .map(|family| family.to_owned().into())
    }

    /// エディタとターミナルのフォントの大きさ。
    pub fn font_size(cx: &App) -> f32 {
        #[expect(clippy::cast_possible_truncation, reason = "大きさの範囲は確かめる")]
        Self::value(Item::FontSize, cx)
            .and_then(Value::as_f64)
            .map(|size| size as f32)
            .filter(|size| (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(size))
            .unwrap_or(DEFAULT_FONT_SIZE)
    }

    /// 言語サーバーやフォーマッタを、`PATH` より先に探すディレクトリ。
    pub fn tool_directories(cx: &App) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for dir in Self::value(Item::ToolDirectories, cx)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
        {
            if is_searchable(&dir) && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs
    }

    /// キーの割り当ての組。
    pub fn keymap(cx: &App) -> KeymapScheme {
        Self::value(Item::Keymap, cx)
            .and_then(scheme)
            .unwrap_or_default()
    }

    /// ファイルに書いてある、知らないキーの組。
    pub fn unknown_keymap(cx: &App) -> Option<&Value> {
        Self::value(Item::Keymap, cx).filter(|value| scheme(value).is_none())
    }

    /// 操作ごとに変えたキー。書いてあるままで、読むのは `keymap`。
    pub fn keys(cx: &App) -> Option<&Value> {
        Self::value(Item::Keys, cx)
    }

    /// vim の `y`・`d`・`p` などで、名前を付けないレジスタの代わりにクリップボードを使うか。
    pub fn vim_clipboard(cx: &App) -> bool {
        Self::value(Item::VimClipboard, cx)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    pub fn set_vim_clipboard(synced: bool, cx: &mut App) {
        Self::set(Item::VimClipboard, synced.then(|| true.into()), cx);
    }

    /// vim のモードの中のキー。書いてあるままで、読むのは `vim::mappings`。
    pub fn vim_keys(cx: &App) -> Option<&Value> {
        Self::value(Item::VimKeys, cx)
    }

    /// 既定から変えているか。
    pub fn is_changed(item: Item, cx: &App) -> bool {
        Self::value(item, cx).is_some()
    }

    /// 設定のファイルを、まだ一度も書いていないか。保存先がなければ、いつも `false`。
    pub fn is_unwritten(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|this| this.file.is_some() && this.known.is_none() && !this.broken)
    }

    /// 設定のファイルがなければ、既定のまま書く。
    pub fn write_if_missing(cx: &mut App) {
        if Self::is_unwritten(cx) {
            cx.update_global::<Self, _>(|this, cx| this.save(cx));
        }
    }

    /// 設定のファイルについて、利用者に知らせること。
    pub fn problem(cx: &App) -> Option<SharedString> {
        cx.try_global::<Self>()?.problem.clone()
    }

    /// 起動時にファイルを読めなかったことを、まだ知らせていなければ返す。
    pub fn take_untold_problem(cx: &mut App) -> Option<SharedString> {
        if !cx.try_global::<Self>()?.untold {
            return None;
        }
        let this = cx.global_mut::<Self>();
        this.untold = false;
        this.problem.clone()
    }

    /// `None` なら OS に合わせる。
    pub fn set_language(language: Option<Language>, cx: &mut App) {
        let value = language.map(|language| language.code().into());
        Self::set(Item::Language, value, cx);
    }

    pub fn set_checks_for_updates(checks: bool, cx: &mut App) {
        let value = (!checks).then_some(Value::Bool(false));
        Self::set(Item::UpdateCheck, value, cx);
    }

    pub fn set_shows_dependency_versions(shows: bool, cx: &mut App) {
        let value = (!shows).then_some(Value::Bool(false));
        Self::set(Item::DependencyVersions, value, cx);
    }

    pub fn set_shows_inlay_hints(shows: bool, cx: &mut App) {
        Self::set(Item::InlayHints, shows.then(|| true.into()), cx);
    }

    pub fn set_opens_preview_tabs(opens: bool, cx: &mut App) {
        Self::set(Item::PreviewTabs, opens.then(|| true.into()), cx);
    }

    pub fn set_theme(theme: ThemeChoice, cx: &mut App) {
        let value = (theme != ThemeChoice::System).then(|| theme.key().into());
        Self::set(Item::Theme, value, cx);
    }

    /// `None` なら既定に戻す。
    pub fn set_font_family(family: Option<SharedString>, cx: &mut App) {
        let value = family.map(|family| family.to_string().into());
        Self::set(Item::FontFamily, value, cx);
    }

    /// 範囲の外の大きさは、範囲に詰める。
    pub fn set_font_size(size: f32, cx: &mut App) {
        let size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        // `f32` のまま広げると `13.1` が `13.100000381…` になるので、表示の桁で書く。
        let value = (size.to_bits() != DEFAULT_FONT_SIZE.to_bits())
            .then(|| serde_json::from_str(&size.to_string()).ok())
            .flatten();
        Self::set(Item::FontSize, value, cx);
    }

    /// 探すディレクトリを後ろに足す。`PATH` に入れられない名前なら、足さずに `false` を返す。
    pub fn add_tool_directory(dir: &Path, cx: &mut App) -> bool {
        if dir.to_str().is_none() || !is_searchable(dir) {
            return false;
        }
        let mut dirs = Self::tool_directories(cx);
        if !dirs.iter().any(|added| added == dir) {
            dirs.push(dir.to_path_buf());
            Self::set_tool_directories(&dirs, cx);
        }
        true
    }

    pub fn remove_tool_directory(dir: &Path, cx: &mut App) {
        let mut dirs = Self::tool_directories(cx);
        dirs.retain(|added| added != dir);
        Self::set_tool_directories(&dirs, cx);
    }

    fn set_tool_directories(dirs: &[PathBuf], cx: &mut App) {
        let value =
            (!dirs.is_empty()).then(|| dirs.iter().filter_map(|dir| dir.to_str()).collect());
        Self::set(Item::ToolDirectories, value, cx);
    }

    pub fn set_keymap(scheme: KeymapScheme, cx: &mut App) {
        let value = (scheme != KeymapScheme::default()).then(|| scheme.key().into());
        Self::set(Item::Keymap, value, cx);
    }

    /// 操作ごとのキーを変える。`None` なら組の既定に戻す。1 つだけのキーは、配列にせずに書く。
    pub fn set_keys(
        changes: impl IntoIterator<Item = (&'static str, Option<Vec<String>>)>,
        cx: &mut App,
    ) {
        Self::update(
            Item::Keys,
            |saved| {
                let mut saved = match saved {
                    Some(Value::Object(saved)) => saved,
                    _ => Map::new(),
                };
                for (operation, keys) in changes {
                    match keys {
                        Some(keys) => {
                            let value = match <[String; 1]>::try_from(keys) {
                                Ok([key]) => key.into(),
                                Err(keys) => keys.into(),
                            };
                            saved.insert(operation.to_owned(), value);
                        }
                        None => {
                            saved.remove(operation);
                        }
                    }
                }
                (!saved.is_empty()).then_some(Value::Object(saved))
            },
            cx,
        );
    }

    /// 既定に戻す。
    pub fn reset(item: Item, cx: &mut App) {
        Self::set(item, None, cx);
    }

    /// [`init`](Self::init) を呼んでいなければ（ほかの部品のテスト）、どれも既定になる。
    fn value(item: Item, cx: &App) -> Option<&Value> {
        cx.try_global::<Self>()?.values.get(item.key())
    }

    /// `item` を `value`（既定なら `None`）にして保存する。
    fn set(item: Item, value: Option<Value>, cx: &mut App) {
        Self::update(item, |_| value, cx);
    }

    /// `item` を、いまの値（読み直したもの）から `change` が決めた値にして保存する。
    fn update(item: Item, change: impl FnOnce(Option<Value>) -> Option<Value>, cx: &mut App) {
        cx.update_global::<Self, _>(|this, cx| {
            this.read_edits();
            let value = change(this.values.get(item.key()).cloned());
            if this.values.get(item.key()) == value.as_ref() {
                return;
            }
            match value {
                Some(value) => this.values.insert(item.key().to_owned(), value),
                None => this.values.remove(item.key()),
            };
            this.save(cx);
        });
    }

    /// 前に読み書きした後にファイルが編集されていれば読み直す。読めなくなっていれば、いまの
    /// 設定のまま使う。
    fn read_edits(&mut self) {
        // 書いている途中のファイルは、いまの設定より古い。
        let Some(file) = self.file.as_deref().filter(|_| !self.writer.is_saving()) else {
            return;
        };
        match load(file) {
            Loaded::Missing => self.readable(),
            Loaded::Read { text, values } => {
                if self.known.as_ref() != Some(&text) {
                    self.values = values;
                    self.known = Some(text);
                }
                self.readable();
            }
            Loaded::Broken(reason) => {
                self.broken = true;
                let file = file.display();
                self.problem = Some(
                    tr_format!(
                        "設定のファイル {file} を読めないため、使っていません（{reason}）。\
                         設定を変えると、いまのファイルを別の名前で残してから書き直します。",
                        "The settings file {file} couldn't be read and is not used ({reason}). \
                         When you change a setting, the current file is kept under another name \
                         and a new one is written.",
                        "설정 파일 {file}을(를) 읽을 수 없어 사용하지 않습니다({reason}). \
                         설정을 변경하면 현재 파일을 다른 이름으로 보관한 뒤 새로 씁니다."
                    )
                    .into(),
                );
            }
        }
    }

    /// 読めなかったファイルが、直されたか、なくなった。
    fn readable(&mut self) {
        if self.broken {
            self.broken = false;
            self.problem = None;
        }
    }

    fn save(&mut self, cx: &App) {
        if self.broken
            && let Some(file) = &self.file
        {
            match set_aside(file) {
                Ok(backup) => {
                    self.broken = false;
                    let backup = backup.display();
                    self.problem = Some(
                        tr_format!(
                            "読めなかった設定のファイルを {backup} に残し、新しく書き直しました。",
                            "The unreadable settings file was kept as {backup}, and a new one was \
                             written.",
                            "읽을 수 없던 설정 파일을 {backup}(으)로 보관하고 새로 썼습니다."
                        )
                        .into(),
                    );
                }
                Err(error) => {
                    let file = file.display();
                    self.problem = Some(
                        tr_format!(
                            "読めない設定のファイル {file} を別の名前で残せないため（{error}）、\
                             変更を保存していません。アプリを終えると元に戻ります。",
                            "Your changes are not saved, because the unreadable settings file \
                             {file} couldn't be kept under another name ({error}). They will be \
                             lost when you quit.",
                            "읽을 수 없는 설정 파일 {file}을(를) 다른 이름으로 보관할 수 없어({error}) \
                             변경 사항을 저장하지 않았습니다. 앱을 종료하면 원래대로 돌아갑니다."
                        )
                        .into(),
                    );
                    return;
                }
            }
        }
        let text = format!("{:#}\n", Value::Object(self.values.clone()));
        self.known = Some(text.clone());
        self.writer.write(text, cx);
    }
}

fn scheme(value: &Value) -> Option<KeymapScheme> {
    let key = value.as_str()?;
    KeymapScheme::ALL
        .into_iter()
        .find(|scheme| scheme.key() == key)
}

/// 検索パスに入れられるか。相対パスと、`PATH` の区切りの文字を含むものは入れられない。
fn is_searchable(dir: &Path) -> bool {
    dir.is_absolute() && std::env::join_paths([dir]).is_ok()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use gpui_kit::TestAppContext;
    use serde_json::{Value, json};

    use super::{DEFAULT_FONT_SIZE, Item, Settings, ThemeChoice};

    struct Store {
        _dir: tempfile::TempDir,
        file: PathBuf,
    }

    impl Store {
        /// `contents` の設定ファイルがある状態で始める。
        fn new(contents: Option<&str>, cx: &mut TestAppContext) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("settings.json");
            if let Some(contents) = contents {
                fs::write(&file, contents).unwrap();
            }
            let store = Self { _dir: dir, file };
            store.load(cx);
            store
        }

        fn load(&self, cx: &mut TestAppContext) {
            cx.update(|cx| Settings::init_with_file(Some(self.file.clone()), cx));
        }

        fn json(&self) -> Value {
            serde_json::from_str(&fs::read_to_string(&self.file).unwrap()).unwrap()
        }

        fn beside(&self, name: &str) -> PathBuf {
            self.file.with_file_name(name)
        }
    }

    #[gpui_kit::test]
    fn only_what_differs_from_the_default_is_saved(cx: &mut TestAppContext) {
        let store = Store::new(None, cx);
        cx.update(|cx| {
            Settings::set_theme(ThemeChoice::Dark, cx);
            Settings::set_font_family(Some("Monaco".into()), cx);
            Settings::set_font_size(13.1, cx);
            assert!(Settings::add_tool_directory(Path::new("/opt/php/bin"), cx));
        });
        cx.run_until_parked();
        assert_eq!(
            store.json(),
            json!({
                "theme": "dark",
                "fontFamily": "Monaco",
                "fontSize": 13.1,
                "toolDirectories": ["/opt/php/bin"],
            })
        );

        store.load(cx);
        cx.update(|cx| {
            assert_eq!(Settings::theme(cx), ThemeChoice::Dark);
            assert_eq!(Settings::font_family(cx).as_deref(), Some("Monaco"));
            assert!((Settings::font_size(cx) - 13.1).abs() < f32::EPSILON);
            assert_eq!(
                Settings::tool_directories(cx),
                [PathBuf::from("/opt/php/bin")]
            );
            // 既定と同じ値を選んでも、既定に戻しても、ファイルから消える。
            Settings::set_theme(ThemeChoice::System, cx);
            Settings::set_font_size(DEFAULT_FONT_SIZE, cx);
            Settings::reset(Item::FontFamily, cx);
            Settings::remove_tool_directory(Path::new("/opt/php/bin"), cx);
            assert!(!Settings::is_changed(Item::Theme, cx));
        });
        cx.run_until_parked();
        assert_eq!(store.json(), json!({}));
    }

    #[gpui_kit::test]
    fn unknown_items_are_kept_and_bad_values_fall_back(cx: &mut TestAppContext) {
        let store = Store::new(
            Some(
                r#"{"future": {"a": 1}, "theme": 3, "fontSize": 9999, "toolDirectories": ["relative", "/a:/b", "/ok", "/ok", 1]}"#,
            ),
            cx,
        );
        cx.update(|cx| {
            assert_eq!(Settings::problem(cx), None);
            assert_eq!(Settings::theme(cx), ThemeChoice::System);
            assert_eq!(
                Settings::font_size(cx).to_bits(),
                DEFAULT_FONT_SIZE.to_bits()
            );
            assert_eq!(Settings::tool_directories(cx), [PathBuf::from("/ok")]);
            Settings::set_theme(ThemeChoice::Light, cx);
        });
        cx.run_until_parked();
        let saved = store.json();
        assert_eq!(saved["future"], json!({"a": 1}));
        assert_eq!(saved["theme"], "light");
        assert_eq!(saved["fontSize"], 9999);
    }

    #[gpui_kit::test]
    fn a_broken_file_is_told_and_kept_before_writing(cx: &mut TestAppContext) {
        const BROKEN: &str = "{\"theme\": \"dark\",";
        let store = Store::new(Some(BROKEN), cx);
        // 前に残したものは上書きしない。
        fs::write(store.beside("settings.broken.json"), "older").unwrap();
        cx.update(|cx| {
            assert_eq!(Settings::theme(cx), ThemeChoice::System);
            assert!(Settings::take_untold_problem(cx).is_some());
            assert_eq!(Settings::take_untold_problem(cx), None);
        });
        cx.run_until_parked();
        // 読んだだけでは触らない。
        assert_eq!(fs::read_to_string(&store.file).unwrap(), BROKEN);

        cx.update(|cx| Settings::set_theme(ThemeChoice::Light, cx));
        cx.run_until_parked();
        assert_eq!(store.json(), json!({"theme": "light"}));
        let read = |name: &str| fs::read_to_string(store.beside(name)).unwrap();
        assert_eq!(read("settings.broken.json"), "older");
        assert_eq!(read("settings.broken-2.json"), BROKEN);
        let problem = cx.update(|cx| Settings::problem(cx)).unwrap();
        assert!(problem.contains("settings.broken-2.json"), "{problem}");
    }

    #[gpui_kit::test]
    fn edits_made_while_running_are_not_lost(cx: &mut TestAppContext) {
        let store = Store::new(None, cx);
        cx.update(|cx| Settings::set_theme(ThemeChoice::Dark, cx));
        cx.run_until_parked();

        fs::write(&store.file, r#"{"theme": "dark", "future": 1}"#).unwrap();
        cx.update(|cx| Settings::set_font_size(20., cx));
        cx.run_until_parked();
        assert_eq!(
            store.json(),
            json!({"theme": "dark", "future": 1, "fontSize": 20})
        );

        // 壊されたら、いまの設定を保ったまま、壊れたものを残して書き直す。
        fs::write(&store.file, "oops").unwrap();
        cx.update(|cx| Settings::set_font_size(21., cx));
        cx.run_until_parked();
        assert_eq!(
            store.json(),
            json!({"theme": "dark", "future": 1, "fontSize": 21})
        );
        assert_eq!(
            fs::read_to_string(store.beside("settings.broken.json")).unwrap(),
            "oops"
        );
    }

    #[gpui_kit::test]
    fn directories_that_cannot_be_on_the_path_are_refused(cx: &mut TestAppContext) {
        Store::new(None, cx);
        cx.update(|cx| {
            assert!(!Settings::add_tool_directory(Path::new("/with:colon"), cx));
            assert!(!Settings::add_tool_directory(Path::new("relative"), cx));
            assert_eq!(Settings::tool_directories(cx), [] as [PathBuf; 0]);
        });
    }
}
