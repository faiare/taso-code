//! 実行の構成（名前を付けて登録した、プロジェクトで動かすコマンド）と、その保存。
//!
//! 環境変数には秘密が入りうる。値をログ・知らせ・`Debug` の出力に出さない。

pub mod detection;
pub mod dialog;
mod language_fields;

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::debugger::adapters::Values;
use crate::localization::tr_format;
use crate::project_states::{ProjectState, ProjectStateStore};
use detection::Candidate;

/// アプリ全体で 1 つの、プロジェクトごとの実行の構成。
pub type RunConfigurationStore = ProjectStateStore<RunConfigurations>;

/// プロジェクトの中で構成を見分ける番号。名前を変えても並べ替えても変わらない。
pub type RunConfigurationId = u64;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RunConfiguration {
    pub id: RunConfigurationId,
    pub name: String,
    /// 利用者のシェルで動かす 1 行。
    pub command: String,
    /// 作業ディレクトリ。プロジェクトのルートからのパスか、絶対パス。空ならルート。
    #[serde(default)]
    pub directory: String,
    /// 環境変数の名前と値。
    #[serde(default)]
    pub environment: Vec<(String, String)>,
    /// デバッグできる言語の構成なら、その内容。`command` は使わない。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub debug: Option<DebugTarget>,
}

/// 言語の定義（[`crate::debugger::adapters::Language`]）に渡す内容。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DebugTarget {
    /// 言語の定義の `id`。
    pub language: String,
    #[serde(default)]
    pub values: Values,
}

impl RunConfiguration {
    /// `root` のプロジェクトで動かすときの作業ディレクトリ。
    pub fn working_directory(&self, root: &Path) -> PathBuf {
        if self.directory.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&self.directory)
        }
    }
}

/// 環境変数は、値を伏せて名前だけを出す。
impl fmt::Debug for RunConfiguration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.environment.iter().map(|(name, _)| &**name).collect();
        f.debug_struct("RunConfiguration")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("command", &self.command)
            .field("directory", &self.directory)
            .field("environment", &names)
            .field("debug", &self.debug)
            .finish()
    }
}

/// 1 つのプロジェクトの構成の並びと、最後に選んだもの。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RunConfigurations {
    items: Vec<RunConfiguration>,
    selected: Option<RunConfigurationId>,
    /// 次に足す構成の番号。消した構成の番号を使い回さない（動いているタブと取り違えるため）。
    next_id: RunConfigurationId,
}

impl RunConfigurations {
    pub fn iter(&self) -> impl Iterator<Item = &RunConfiguration> {
        self.items.iter()
    }

    pub fn get(&self, id: RunConfigurationId) -> Option<&RunConfiguration> {
        self.items.iter().find(|item| item.id == id)
    }

    /// 選んでいる構成。覚えていなければ先頭。
    pub fn selected(&self) -> Option<&RunConfiguration> {
        self.selected
            .and_then(|id| self.get(id))
            .or(self.items.first())
    }

    pub fn select(&mut self, id: RunConfigurationId) {
        self.selected = Some(id);
    }

    /// 見つけた `candidate` を最後に足して選ぶ。
    pub fn add(&mut self, candidate: &Candidate) {
        let id = self.next_id;
        self.next_id += 1;
        let name = unused_name(&candidate.name, self.items.iter().map(|item| &*item.name));
        self.items.push(RunConfiguration {
            id,
            name,
            command: candidate.command.clone(),
            directory: candidate.directory.clone(),
            environment: Vec::new(),
            debug: None,
        });
        self.selected = Some(id);
    }

    /// `candidate` と同じコマンドを、同じ作業ディレクトリで動かす構成があるか。
    pub fn contains(&self, candidate: &Candidate) -> bool {
        self.items
            .iter()
            .any(|item| item.command == candidate.command && item.directory == candidate.directory)
    }
}

/// `base` か、`names` にあれば番号を付けた、使っていない名前。
fn unused_name<'a>(base: &str, names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    std::iter::once(base.to_owned())
        .chain((2..=names.len() + 1).map(|n| format!("{base} {n}")))
        .find(|name| !names.contains(&&**name))
        .unwrap_or_else(|| base.to_owned())
}

/// 欄は 1 つで、JSON で書く（JSON はタブ・改行をエスケープする）。
impl ProjectState for RunConfigurations {
    const FILE_NAME: &'static str = "run-configurations";
    const WHAT: &'static str = "実行の構成";
    const FIELDS: usize = 1;

    fn serialize(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    fn parse(fields: &[&str]) -> Option<Self> {
        serde_json::from_str(fields.first()?).ok()
    }
}

/// 1 行に 1 つの `名前=値` を読む。空行は飛ばす。値は、引用符も空白もそのまま使う。
fn parse_environment(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut environment: Vec<(String, String)> = Vec::new();
    for (ix, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        // 値は秘密かもしれないので、理由には行の番号だけを出す。
        let row = ix + 1;
        let Some((name, value)) = line.split_once('=') else {
            return Err(tr_format!(
                "環境変数の {row} 行目を「名前=値」の形で書いてください",
                "Environment variables, line {row}: use the form NAME=value",
                "환경 변수 {row}번째 줄을 ‘이름=값’ 형식으로 입력하세요"
            ));
        };
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) || line.contains('\0') {
            return Err(tr_format!(
                "環境変数の {row} 行目の名前が正しくありません",
                "Environment variables, line {row}: the name is not valid",
                "환경 변수 {row}번째 줄의 이름이 올바르지 않습니다"
            ));
        }
        if environment.iter().any(|(other, _)| other == name) {
            return Err(tr_format!(
                "環境変数の {row} 行目の名前は、前の行にもあります",
                "Environment variables, line {row}: the name is already used on an earlier line",
                "환경 변수 {row}번째 줄의 이름이 앞줄에도 있습니다"
            ));
        }
        environment.push((name.to_owned(), value.to_owned()));
    }
    Ok(environment)
}

fn format_environment(environment: &[(String, String)]) -> String {
    environment
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
pub mod tests {
    use std::path::Path;

    use super::detection::{Candidate, Source};
    use super::{RunConfiguration, RunConfigurations, format_environment, parse_environment};
    use crate::project_states::ProjectState as _;

    /// 名前とコマンドだけの構成の並び。番号は 0 から振り、先頭を選ぶ。
    pub fn configurations(items: &[(&str, &str)]) -> RunConfigurations {
        let items: Vec<_> = (0..)
            .zip(items)
            .map(|(id, (name, command))| RunConfiguration {
                id,
                name: (*name).to_owned(),
                command: (*command).to_owned(),
                directory: String::new(),
                environment: Vec::new(),
                debug: None,
            })
            .collect();
        RunConfigurations {
            selected: items.first().map(|item| item.id),
            next_id: items.len() as u64,
            items,
        }
    }

    #[test]
    fn configurations_round_trip_through_one_line() {
        let mut saved = configurations(&[("dev", "echo \"a\tb\"")]);
        saved.items[0].environment = vec![("KEY".into(), "a\tb=\"c\"".into())];
        let line = saved.serialize();
        assert!(!line.contains(['\t', '\n']), "{line}");
        assert_eq!(RunConfigurations::parse(&[&line]), Some(saved));
        assert_eq!(RunConfigurations::parse(&["{"]), None);
    }

    #[test]
    fn configurations_saved_before_debugging_are_commands() {
        let saved = r#"{"items":[{"id":1,"name":"a","command":"make"}],"selected":1,"next_id":2}"#;
        let read = RunConfigurations::parse(&[saved]).unwrap();
        assert_eq!(read.selected().unwrap().debug, None);
        // コマンドの構成は、前と同じ形で書く。
        assert!(!read.serialize().contains("debug"));
    }

    #[test]
    fn the_first_configuration_is_selected_when_the_remembered_one_is_gone() {
        let mut saved = configurations(&[("a", "a"), ("b", "b")]);
        saved.select(1);
        assert_eq!(saved.selected().unwrap().name, "b");
        saved.items.pop();
        assert_eq!(saved.selected().unwrap().name, "a");
        assert!(RunConfigurations::default().selected().is_none());
    }

    #[test]
    fn a_found_command_is_added_under_an_unused_name_and_selected() {
        let candidate = Candidate {
            name: "dev".into(),
            command: "npm run dev".into(),
            directory: "web".into(),
            source: Source::Path("web/package.json".into()),
        };
        let mut saved = configurations(&[("dev", "npm run dev"), ("b", "b")]);
        assert!(!saved.contains(&candidate));
        saved.add(&candidate);
        assert!(saved.contains(&candidate));
        let added = saved.selected().unwrap();
        assert_eq!((added.id, &*added.name), (2, "dev 2"));
        assert_eq!((&*added.command, &*added.directory), ("npm run dev", "web"));
    }

    #[test]
    fn debug_output_hides_the_values_of_the_environment() {
        let mut saved = configurations(&[("dev", "run")]);
        saved.items[0].environment = vec![("TOKEN".into(), "hunter2".into())];
        let text = format!("{saved:?}");
        assert!(text.contains("TOKEN"));
        assert!(!text.contains("hunter2"));
    }

    #[test]
    fn the_working_directory_is_relative_to_the_project() {
        let mut item = configurations(&[("a", "a")]).items.remove(0);
        for (directory, expected) in [("", "/p"), ("web/app", "/p/web/app"), ("/tmp", "/tmp")] {
            directory.clone_into(&mut item.directory);
            assert_eq!(item.working_directory(Path::new("/p")), Path::new(expected));
        }
    }

    #[test]
    fn environment_lines_keep_the_value_as_it_is() {
        let text = "A=1\n\nURL=http://x/?a=b \nQ=\"q\"\nEMPTY=";
        let environment = parse_environment(text).unwrap();
        assert_eq!(
            environment,
            [
                ("A", "1"),
                ("URL", "http://x/?a=b "),
                ("Q", "\"q\""),
                ("EMPTY", "")
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
        );
        assert_eq!(format_environment(&environment), text.replace("\n\n", "\n"));
    }

    #[test]
    fn broken_environment_lines_are_reported_without_their_value() {
        for text in [
            "A=1\nhunter2",
            "A=1\n=hunter2",
            "A=1\nA=hunter2",
            "\nA B=hunter2",
        ] {
            let error = parse_environment(text).unwrap_err();
            assert!(error.contains("2 行目"), "{error}");
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}
