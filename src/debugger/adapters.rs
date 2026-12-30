//! デバッグできる言語の定義。
//!
//! 言語を足すときは、`adapters/<言語>.rs` に [`Language`] を実装し、[`LANGUAGES`] に 1 行足す。
//! 画面・保存・セッションの側は、言語を名前で見分けない。言語の違いで分けたくなったら、
//! [`Language`] に尋ねることを足す。

mod c;
mod chrome;
mod csharp;
mod dart;
#[cfg(test)]
mod fake;
mod go;
mod lldb;
mod node;
mod php;
mod python;
mod ruby;
mod rust;
mod swift;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, anyhow};
use serde_json::{Map, Value};

use super::process::{AdapterCommand, AdapterSource, Transport};
use super::session::Plan;
use crate::localization::{tr, tr_format};
use crate::lsp::download::{Artifact, Text};
use crate::lsp::servers::find_executable;
use crate::run_configurations::detection::{Candidate, Place};

/// デバッグできる言語。画面に並べる順。
pub static LANGUAGES: &[&dyn Language] = &[
    &php::Php,
    &node::Node,
    &chrome::Chrome,
    &python::Python,
    &ruby::Ruby,
    &rust::Rust,
    &go::Go,
    &c::C,
    &swift::Swift,
    &csharp::CSharp,
    &dart::Dart,
    #[cfg(test)]
    &fake::Fake,
];

pub fn language(id: &str) -> Option<&'static dyn Language> {
    LANGUAGES.iter().copied().find(|item| item.id() == id)
}

/// `file_type` のファイルを、どれかの言語でデバッグできるか。
pub fn is_debuggable(file_type: &str) -> bool {
    LANGUAGES
        .iter()
        .any(|language| language.file_types().contains(&file_type))
}

/// 構成の欄の値。鍵は [`Field::key`]。空の欄は持たない。
pub type Values = BTreeMap<String, String>;

/// 構成のダイアログに出す欄。
pub struct Field {
    /// 保存に使うので、変えない。
    pub key: &'static str,
    pub label: Text,
    pub hint: Option<Text>,
    /// 空のときに使う値の説明。
    pub placeholder: Text,
    pub input: Input,
    /// ほかの欄が、このどれかの値のときだけ出す。
    pub when: Option<(&'static str, &'static [&'static str])>,
}

pub enum Input {
    Line,
    /// 1 行に 1 つずつ書く。
    Lines,
    /// 値と、画面での名前。先頭が既定。
    Choice(&'static [(&'static str, Text)]),
}

pub trait Language: Sync {
    /// 保存に使うので、変えない。
    fn id(&self) -> &'static str;

    fn name(&self) -> Text;

    /// ブレークポイントを置けるファイルの種類（[`crate::languages`] の名前）。
    fn file_types(&self) -> &'static [&'static str];

    fn fields(&self) -> &'static [Field];

    /// `setup` で始めるのに要るもののうち、アプリがダウンロードするもの。利用者の入れたものを使える
    /// なら `None`。すぐに答えられることだけを調べる。
    fn artifact(&self, _setup: &Setup) -> Option<&'static Artifact> {
        None
    }

    /// `place` のディレクトリから見つけた、構成の案。ファイルを読むだけで決める。
    ///
    /// `commands` は、同じディレクトリで見つけた、コマンドの構成の案。
    fn suggest(&self, _place: &Place, _commands: &[Candidate]) -> Vec<Suggestion> {
        Vec::new()
    }

    /// 始め方を決める。要ればビルドもするので、バックグラウンドで呼ぶ。
    fn prepare(&self, setup: &Setup) -> Result<Plan>;
}

/// プロジェクトから見つけた、構成の案。作業ディレクトリは、見つけたディレクトリになる。
#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    /// ルートのものでなければ、ディレクトリも入れた名前（[`Place::named`]）。
    pub name: String,
    pub values: Values,
}

impl Suggestion {
    fn new(name: impl Into<String>, values: &[(&str, &str)]) -> Self {
        Self {
            name: name.into(),
            values: values
                .iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        }
    }
}

/// 始めるときに、言語の定義に渡すもの。
pub struct Setup {
    /// 作業ディレクトリ。
    pub directory: PathBuf,
    /// 環境変数。値は秘密かもしれないので、エラーの文に入れない。
    pub environment: Vec<(String, String)>,
    pub values: Values,
    pub search_path: Vec<PathBuf>,
    /// [`Language::artifact`] を入れたディレクトリ。
    pub installed: Option<PathBuf>,
}

impl Setup {
    /// 欄の値。空なら `None`。
    fn value(&self, key: &str) -> Option<&str> {
        let value = self.values.get(key)?.trim();
        (!value.is_empty()).then_some(value)
    }

    /// [`Input::Choice`] の欄で選んでいるもの。
    fn choice(&self, key: &str, default: &'static str) -> &str {
        self.value(key).unwrap_or(default)
    }

    /// 必ず書く欄の、作業ディレクトリから見たパス。
    fn required_path(&self, field: &Field) -> Result<PathBuf> {
        let value = self.value(field.key).with_context(|| {
            let label = (field.label)();
            tr_format!(
                "「{label}」を入れてください",
                "Fill in “{label}”",
                "‘{label}’을(를) 입력하세요"
            )
        })?;
        Ok(self.directory.join(value))
    }

    /// 空白で区切って書いた引数。
    fn words(&self, key: &str) -> Result<Vec<String>> {
        split_words(self.value(key).unwrap_or_default())
    }

    /// `port` の欄のポート。空なら `default`。
    fn port(&self, default: u16) -> Result<u16> {
        let Some(value) = self.value("port") else {
            return Ok(default);
        };
        let port = value.parse().ok().filter(|port| *port != 0);
        port.context(tr!(
            "ポートは 1〜65535 の数で書いてください",
            "The port must be a number from 1 to 65535",
            "포트는 1~65535 사이의 숫자여야 합니다"
        ))
    }

    /// `mappings` の欄に 1 行に 1 つずつ書いた、プログラムから見たパスと、手元のパス。
    fn mappings(&self) -> Result<Vec<(String, String)>> {
        let lines = self.value("mappings").unwrap_or_default().lines();
        lines
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                let (remote, local) = line
                    .split_once('=')
                    .map(|(remote, local)| (remote.trim(), local.trim()))
                    .filter(|(remote, local)| !remote.is_empty() && !local.is_empty())
                    .with_context(|| {
                        tr_format!(
                            "パスの対応を読めません: {line}",
                            "Couldn't read the path mapping: {line}",
                            "경로 매핑을 읽을 수 없습니다: {line}"
                        )
                    })?;
                let local = if local == "." {
                    self.directory.clone()
                } else {
                    self.directory.join(local)
                };
                Ok((remote.to_owned(), argument(&local)?))
            })
            .collect()
    }

    fn environment(&self) -> Value {
        let items = self.environment.iter();
        Value::Object(
            items
                .map(|(name, value)| (name.clone(), Value::from(value.clone())))
                .collect::<Map<_, _>>(),
        )
    }

    fn program(&self, name: &str) -> Result<PathBuf> {
        find_executable(name, &self.search_path).with_context(|| {
            tr_format!(
                "{name} が見つかりません。設定の「ツールを探すディレクトリ」で場所を足せます。",
                "{name} was not found. You can add its location under tool directories in Settings.",
                "{name}을(를) 찾을 수 없습니다. 설정의 도구 검색 디렉터리에 위치를 추가할 수 있습니다."
            )
        })
    }

    /// ダウンロードしたものの中の `file`。
    fn installed(&self, file: &str) -> Result<PathBuf> {
        let dir = self.installed.as_ref().context(tr!(
            "デバッグアダプタが入っていません",
            "The debug adapter is not installed",
            "디버그 어댑터가 설치되어 있지 않습니다"
        ))?;
        Ok(dir.join(file))
    }

    fn adapter(&self, program: PathBuf, args: Vec<String>, transport: Transport) -> AdapterSource {
        AdapterSource::Start(AdapterCommand {
            program,
            args,
            directory: self.directory.clone(),
            search_path: self.search_path.clone(),
            transport,
        })
    }
}

/// コマンドの引数にするパス。
fn argument(path: &Path) -> Result<String> {
    path.to_str().map(str::to_owned).with_context(|| {
        let path = path.display();
        tr_format!(
            "パスを引数にできません: {path}",
            "The path can't be used as an argument: {path}",
            "경로를 인수로 사용할 수 없습니다: {path}"
        )
    })
}

/// シェルと同じように、引用符と `\` を読んで語に分ける。変数などは展開しない。
fn split_words(text: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    let incomplete = || {
        anyhow!(tr!(
            "引数の引用符か「\\」が閉じていません",
            "The arguments end with an open quote or “\\”",
            "인수의 따옴표 또는 ‘\\’가 닫히지 않았습니다"
        ))
    };
    while let Some(ch) = chars.next() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (None, '\'' | '"') => {
                quote = Some(ch);
                // 空の引用符も、1 つの語になる。
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => {
                let next = chars.next().ok_or_else(incomplete)?;
                let word = word.get_or_insert_default();
                if quote.is_some() && !matches!(next, '"' | '\\' | '$' | '`') {
                    word.push('\\');
                }
                word.push(next);
            }
            (None, _) if ch.is_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(ch),
        }
    }
    if quote.is_some() {
        return Err(incomplete());
    }
    words.extend(word);
    Ok(words)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::{Input, LANGUAGES, Setup, split_words};

    #[test]
    fn arguments_are_split_like_a_shell_without_expansion() {
        for (text, words) in [
            ("", &[][..]),
            ("  a  b\tc ", &["a", "b", "c"]),
            (
                r#"--name "a b" 'c "d"' x\ y"#,
                &["--name", "a b", "c \"d\"", "x y"],
            ),
            (r#"'' "\n\"" $HOME"#, &["", "\\n\"", "$HOME"]),
            ("名前=\"値 1\"", &["名前=値 1"]),
        ] {
            assert_eq!(split_words(text).unwrap(), words, "{text}");
        }
        for text in ["\"a", "'a", "a\\"] {
            assert!(split_words(text).is_err(), "{text}");
        }
    }

    #[test]
    fn mappings_are_relative_to_the_working_directory() {
        let setup = |text: &str| Setup {
            directory: "/p".into(),
            environment: Vec::new(),
            values: [("mappings".to_owned(), text.to_owned())].into(),
            search_path: Vec::new(),
            installed: None,
        };
        let read = setup("/var/www/html = .\n\n/lib=vendor/lib\n/x=/y").mappings();
        let expected = [
            ("/var/www/html", "/p"),
            ("/lib", "/p/vendor/lib"),
            ("/x", "/y"),
        ];
        assert_eq!(
            read.unwrap(),
            expected.map(|(remote, local)| (remote.to_owned(), local.to_owned()))
        );
        for broken in ["/var/www", "=.", "/a="] {
            assert!(setup(broken).mappings().is_err(), "{broken}");
        }
    }

    #[test]
    fn definitions_have_unique_keys_and_valid_conditions() {
        let ids: BTreeSet<_> = LANGUAGES.iter().map(|language| language.id()).collect();
        assert_eq!(ids.len(), LANGUAGES.len());
        for language in LANGUAGES {
            let fields = language.fields();
            let keys: BTreeSet<_> = fields.iter().map(|field| field.key).collect();
            assert_eq!(keys.len(), fields.len(), "{}", language.id());
            for (key, values) in fields.iter().filter_map(|field| field.when) {
                let on = fields.iter().find(|field| field.key == key).unwrap();
                let Input::Choice(choices) = on.input else {
                    panic!("{}: {key} は選ぶ欄ではありません", language.id());
                };
                for value in values {
                    assert!(choices.iter().any(|(choice, _)| choice == value));
                }
            }
        }
    }
}
