//! Xcode だけのプロジェクトで sourcekit-lsp を使えるようにする案内。
//!
//! sourcekit-lsp は `.xcodeproj` のビルドの設定を読めず、間を取り持つ `buildServer.json` が要る。
//! それを作る xcode-build-server は利用者のものだけを使い、作るのも利用者がボタンで選んだときだけに
//! する（プロジェクトにファイルを足し、`xcodebuild` も動くため）。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};
use gpui_kit::component::input::EditorState;
use gpui_kit::{AppContext as _, Context, Entity, WeakEntity};
use serde::Deserialize;

use super::servers::find_executable;
use super::{LanguageServers, ServerKind, developer_tools, swift};
use crate::child_process::ProcessGroup;
use crate::file_types;
use crate::languages;
use crate::localization::tr;
use crate::notifications::{Notice, NoticeAction};

const TOOL: &str = "xcode-build-server";
const TOOL_PAGE: &str = "https://github.com/SolaWing/xcode-build-server";
const OUTPUT: &str = "buildServer.json";

/// `buildServer.json` を作る対象。
#[derive(Clone, Debug, PartialEq)]
struct Project {
    /// `buildServer.json` を置くディレクトリ。
    dir: PathBuf,
    /// `.xcworkspace` か `.xcodeproj`。
    container: PathBuf,
    /// 作り直すなら、いまのもの。
    replaces: Option<BuildServer>,
}

/// xcode-build-server の作った `buildServer.json` の中身のうち、使うもの。
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct BuildServer {
    name: String,
    kind: String,
    argv: Vec<PathBuf>,
    workspace: PathBuf,
    scheme: Option<String>,
    skip_validate_bin: Option<bool>,
}

impl BuildServer {
    /// `dir` にあるもの。ほかの道具の作ったものは `None`（作り直すと壊してしまう）。
    fn read(dir: &Path) -> Option<Self> {
        let text = fs::read_to_string(dir.join(OUTPUT)).ok()?;
        serde_json::from_str::<Self>(&text)
            .ok()
            .filter(|it| it.name == "xcode build server" && it.kind == "xcode")
    }

    /// 書かれた絶対パスが、プロジェクトの移動や道具の入れ直しで、なくなっている。
    fn is_stale(&self) -> bool {
        self.container().is_none() || !self.argv.first().is_some_and(|tool| tool.is_file())
    }

    /// 書かれているプロジェクト。なくなっていれば `None`。
    fn container(&self) -> Option<PathBuf> {
        // `.xcodeproj` から作ると、中の `project.xcworkspace` を書く。それがなくても書くので、
        // 外側で確かめる。
        let container = if self.workspace.ends_with("project.xcworkspace") {
            self.workspace.parent()?
        } else {
            &self.workspace
        };
        container.is_dir().then(|| container.to_path_buf())
    }
}

/// `dir` にある `.xcworkspace`。なければ `.xcodeproj`。
fn containers_in(dir: &Path) -> Vec<PathBuf> {
    let entries: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    // CocoaPods などを使うプロジェクトは、両方があり、ワークスペースの方を開く。
    ["xcworkspace", "xcodeproj"]
        .into_iter()
        .map(|extension| {
            entries
                .iter()
                .filter(|path| path.extension().is_some_and(|it| it == extension) && path.is_dir())
                .cloned()
                .collect::<Vec<_>>()
        })
        .find(|found| !found.is_empty())
        .unwrap_or_default()
}

/// ただ 1 つのもの。並んでいれば、どれのことか決められないので `None`。
fn only(containers: Vec<PathBuf>) -> Option<PathBuf> {
    let [container] = <[PathBuf; 1]>::try_from(containers).ok()?;
    Some(container)
}

impl Project {
    /// `file` から `root` までの、最も近い Xcode のプロジェクト。
    fn find(file: &Path, root: &Path) -> Option<Self> {
        let (dir, containers) = file
            .ancestors()
            .skip(1)
            .take_while(|dir| dir.starts_with(root))
            .map(|dir| (dir, containers_in(dir)))
            .find(|(_, containers)| !containers.is_empty())?;
        Some(Self {
            dir: dir.to_path_buf(),
            container: only(containers)?,
            replaces: None,
        })
    }

    /// `file` に効く `buildServer.json` が古くなっていれば、作り直す対象。
    fn find_stale(file: &Path, root: &Path) -> Option<Self> {
        let dir = swift::only_build_server(file, root)?;
        let old = BuildServer::read(dir).filter(BuildServer::is_stale)?;
        let container = old.container().or_else(|| only(containers_in(dir)))?;
        Some(Self {
            dir: dir.to_path_buf(),
            container,
            replaces: Some(old),
        })
    }

    /// `tool` で `buildServer.json` を作る。終わるまで待つ。
    fn generate(&self, tool: &Path, search_path: &[PathBuf]) -> Result<()> {
        let is_workspace = self
            .container
            .extension()
            .is_some_and(|it| it == "xcworkspace");
        // スキームは、利用者が決めていたものだけを渡す。なければ、Xcode で最後にビルドしたものに
        // 従うようになる。渡さない項目は消えるので、作り直すときは引き継ぐ。
        let mut kept: Vec<&str> = Vec::new();
        if let Some(old) = &self.replaces {
            if let Some(scheme) = &old.scheme {
                kept.extend(["-scheme", scheme]);
            }
            if old.skip_validate_bin == Some(true) {
                kept.push("--skip-validate-bin");
            }
        }
        let output = ProcessGroup::output(
            Command::new(tool)
                .arg("config")
                .arg(if is_workspace {
                    "-workspace"
                } else {
                    "-project"
                })
                .arg(&self.container)
                .args(kept)
                .current_dir(&self.dir)
                .env("PATH", std::env::join_paths(search_path)?),
        )?;
        if !output.status.success() {
            bail!(failure(&String::from_utf8_lossy(&output.stderr)));
        }
        if !self.dir.join(OUTPUT).is_file()
            || BuildServer::read(&self.dir).is_some_and(|it| it.is_stale())
        {
            bail!(tr!(
                "buildServer.json が作られませんでした",
                "buildServer.json wasn't created",
                "buildServer.json이 만들어지지 않았습니다"
            ));
        }
        Ok(())
    }
}

/// 失敗の理由。Python の例外の跡より、`xcodebuild` の言うことを優先する。
fn failure(stderr: &str) -> String {
    let lines = || {
        stderr
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
    };
    lines()
        .find(|line| line.starts_with("xcodebuild: error:") || line.starts_with("xcode-select:"))
        .or_else(|| lines().next_back())
        .unwrap_or(tr!(
            "理由は分かりません",
            "Unknown reason",
            "이유를 알 수 없습니다"
        ))
        .to_owned()
}

/// 1 つのプロジェクトの案内がどこまで進んだか。
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Searching {
        /// 道具がないことを、もう知らせた。
        reported: bool,
    },
    /// 道具がないと知らせた。次に Swift のファイルを開いたら、探し直す。
    Missing,
    /// 作るかを尋ねている。
    Offered(PathBuf),
    Generating,
}

enum Tools {
    NoServer,
    NoGenerator,
    Found(PathBuf),
}

/// Xcode のプロジェクトごとの案内と、`buildServer.json` を待っているファイル。
#[derive(Default)]
pub(super) struct XcodeSetup {
    steps: HashMap<PathBuf, Step>,
    waiting: Vec<(PathBuf, WeakEntity<EditorState>)>,
}

impl XcodeSetup {
    pub(super) fn forget(&mut self, editor: &Entity<EditorState>) {
        self.waiting
            .retain(|(_, waiting)| waiting.upgrade().is_some_and(|it| it != *editor));
    }
}

impl LanguageServers {
    /// `path` が Xcode のプロジェクトの Swift で、ビルドの設定がないか古くなっていれば、作り方を
    /// 案内する。
    pub(super) fn offer_xcode_setup(
        &mut self,
        path: &Path,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let language = file_types::language_of(Some(&self.root), path, cx);
        if ServerKind::for_language(language) != Some(ServerKind::SourceKit)
            || languages::is_swift_interface(path)
        {
            return;
        }
        let is_shown = swift::has_build_settings(path, &self.root);
        let project = if is_shown {
            Project::find_stale(path, &self.root)
        } else {
            Project::find(path, &self.root)
        };
        let Some(project) = project else {
            return;
        };
        if !is_shown {
            self.xcode
                .waiting
                .push((path.to_path_buf(), editor.downgrade()));
        }
        let reported = match self.xcode.steps.get(&project.dir) {
            None => false,
            Some(Step::Missing) => true,
            Some(_) => return,
        };
        self.xcode
            .steps
            .insert(project.dir.clone(), Step::Searching { reported });
        let search_path = self.search_path(cx);
        cx.spawn(async move |this, cx| {
            let tools = cx
                .background_spawn(async move {
                    if developer_tools::find("sourcekit-lsp", &search_path).is_none() {
                        return Tools::NoServer;
                    }
                    find_executable(TOOL, &search_path).map_or(Tools::NoGenerator, Tools::Found)
                })
                .await;
            this.update(cx, |this, cx| this.show_xcode_setup(project, tools, cx))
                .ok();
        })
        .detach();
    }

    fn show_xcode_setup(&mut self, project: Project, tools: Tools, cx: &mut Context<Self>) {
        // 探している間に信頼を取り消されていれば、案内しない。
        let Some(Step::Searching { reported }) = self.xcode.steps.get(&project.dir) else {
            return;
        };
        let reported = *reported;
        let (step, notice) = match tools {
            Tools::NoServer => (Step::Missing, swift::missing_notice()),
            Tools::NoGenerator => (Step::Missing, no_generator_notice()),
            Tools::Found(tool) => {
                self.xcode
                    .steps
                    .insert(project.dir.clone(), Step::Offered(tool));
                let notice = if project.replaces.is_some() {
                    stale_notice()
                } else {
                    offer_notice()
                };
                let action = generate_action(project, cx);
                cx.emit(notice.action(action));
                return;
            }
        };
        self.xcode.steps.insert(project.dir, step);
        if !reported {
            cx.emit(notice);
        }
    }

    /// 尋ねた `project` の `buildServer.json` を作り、待っていたファイルをサーバーに見せる。
    fn generate_build_server(&mut self, project: Project, cx: &mut Context<Self>) {
        // トーストと一覧の両方から押せる。2 度目や、信頼を取り消した後は何もしない。
        let Some(Step::Offered(tool)) = self.xcode.steps.get(&project.dir).cloned() else {
            return;
        };
        self.xcode
            .steps
            .insert(project.dir.clone(), Step::Generating);
        cx.emit(Notice::info(tr!(
            "buildServer.json を生成しています…",
            "Generating buildServer.json…",
            "buildServer.json 생성 중…"
        )));
        let search_path = self.search_path(cx);
        cx.spawn(async move |this, cx| {
            let generated = cx
                .background_spawn({
                    let (project, tool) = (project.clone(), tool.clone());
                    async move { project.generate(&tool, &search_path) }
                })
                .await;
            this.update(cx, |this, cx| {
                if this.xcode.steps.get(&project.dir) != Some(&Step::Generating) {
                    return;
                }
                match generated {
                    Ok(()) => {
                        this.xcode.steps.remove(&project.dir);
                        cx.emit(generated_notice());
                        if project.replaces.is_some() {
                            this.restart(ServerKind::SourceKit, cx);
                        }
                        this.show_waiting(cx);
                    }
                    Err(error) => {
                        this.xcode
                            .steps
                            .insert(project.dir.clone(), Step::Offered(tool));
                        let action = generate_action(project, cx);
                        cx.emit(failed_notice(&error).action(action));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// 待っていたファイルのうち、ビルドの設定が揃ったものをサーバーに見せる。
    fn show_waiting(&mut self, cx: &mut Context<Self>) {
        let (ready, waiting) = std::mem::take(&mut self.xcode.waiting)
            .into_iter()
            .partition(|(path, _)| swift::has_build_settings(path, &self.root));
        self.xcode.waiting = waiting;
        for (path, editor) in ready {
            if let Some(editor) = editor.upgrade() {
                self.open_document(path, editor, cx);
            }
        }
    }
}

fn generate_action(project: Project, cx: &Context<LanguageServers>) -> NoticeAction {
    let servers = cx.weak_entity();
    let label = if project.replaces.is_some() {
        tr!("作り直す", "Regenerate", "다시 생성")
    } else {
        tr!("生成する", "Generate", "생성")
    };
    NoticeAction::new(label, move |cx| {
        servers
            .update(cx, |servers, cx| {
                servers.generate_build_server(project.clone(), cx);
            })
            .ok();
    })
}

fn no_generator_notice() -> Notice {
    Notice::info(tr!(
        "Xcode のプロジェクトで Swift の診断や補完などを使うには、xcode-build-server を入れてください\
         （brew install xcode-build-server）。入れた後に Swift のファイルを開くと、設定を生成できます",
        "To get problems, completion, and more for Swift in an Xcode project, install \
         xcode-build-server (brew install xcode-build-server). Then open a Swift file to generate \
         the settings.",
        "Xcode 프로젝트에서 Swift의 문제 진단과 자동 완성 등을 사용하려면 xcode-build-server를 \
         설치하세요(brew install xcode-build-server). 설치한 뒤 Swift 파일을 열면 설정을 생성할 수 \
         있습니다."
    ))
    .title(tr!(
        "xcode-build-server が見つかりません",
        "xcode-build-server was not found",
        "xcode-build-server를 찾을 수 없습니다"
    ))
    .action(NoticeAction::new(
        tr!("GitHub を開く", "Open GitHub", "GitHub 열기"),
        |cx| cx.open_url(TOOL_PAGE),
    ))
}

fn offer_notice() -> Notice {
    Notice::info(tr!(
        "Swift の診断や補完などを使うには、buildServer.json が要ります。xcode-build-server で、\
         Xcode のプロジェクトと同じディレクトリに生成します。この Mac のパスが入るので、\
         コミットしないでください",
        "Problems, completion, and more for Swift need buildServer.json. xcode-build-server will \
         generate it next to the Xcode project. It contains paths on this Mac, so don't commit it.",
        "Swift의 문제 진단과 자동 완성 등을 사용하려면 buildServer.json이 필요합니다. \
         xcode-build-server로 Xcode 프로젝트와 같은 디렉터리에 생성합니다. 이 Mac의 경로가 \
         포함되므로 커밋하지 마세요."
    ))
    .title(tr!(
        "buildServer.json を生成しますか？",
        "Generate buildServer.json?",
        "buildServer.json을 생성하시겠습니까?"
    ))
}

fn stale_notice() -> Notice {
    Notice::warning(tr!(
        "書かれているプロジェクトか xcode-build-server のパスが見つからないので、Swift の診断や補完などが\
         正しく働きません。いまのプロジェクトに合わせて、作り直します",
        "The path to the project or to xcode-build-server in it no longer exists, so problems, \
         completion, and more for Swift won't work correctly. Regenerate it for the current project.",
        "파일에 적힌 프로젝트 또는 xcode-build-server의 경로를 찾을 수 없어 Swift의 문제 진단과 \
         자동 완성 등이 올바르게 작동하지 않습니다. 현재 프로젝트에 맞게 다시 생성합니다."
    ))
    .title(tr!(
        "buildServer.json を作り直しますか？",
        "Regenerate buildServer.json?",
        "buildServer.json을 다시 생성하시겠습니까?"
    ))
}

fn generated_notice() -> Notice {
    Notice::success(tr!(
        "正しい名前まで誤りになるときは、Xcode で一度ビルドしてください",
        "If valid names are reported as errors, build the project once in Xcode.",
        "올바른 이름까지 오류로 표시되면 Xcode에서 한 번 빌드하세요."
    ))
    .title(tr!(
        "buildServer.json を生成しました",
        "Generated buildServer.json",
        "buildServer.json을 생성했습니다"
    ))
}

fn failed_notice(error: &anyhow::Error) -> Notice {
    Notice::error(format!("{error:#}")).title(tr!(
        "buildServer.json を生成できません",
        "Couldn't generate buildServer.json",
        "buildServer.json을 생성할 수 없습니다"
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Project, failure};

    #[test]
    fn the_reason_of_a_failure_prefers_what_the_developer_tools_say() {
        let cases = [
            (
                "Traceback:\n  xcodebuild: error: no scheme\nxcode-select: later\nRuntimeError\n",
                "xcodebuild: error: no scheme",
            ),
            (
                "Traceback:\nxcode-select: error: tool requires Xcode\nRuntimeError\n",
                "xcode-select: error: tool requires Xcode",
            ),
            (
                "Traceback:\n  ValueError: bad  \n\n   \n",
                "ValueError: bad",
            ),
            ("", "理由は分かりません"),
            (" \n\n", "理由は分かりません"),
        ];
        for (stderr, reason) in cases {
            assert_eq!(failure(stderr), reason, "{stderr:?}");
        }
    }

    #[test]
    fn the_nearest_project_inside_the_root_is_found_and_a_workspace_wins() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        for dir in [
            "Outside.xcodeproj",
            "root/App.xcodeproj",
            "root/both/Pods.xcodeproj",
            "root/both/Other.xcodeproj",
            "root/both/Pods.xcworkspace",
            "root/projects/A.xcodeproj",
            "root/projects/B.xcodeproj",
            "root/workspaces/A.xcworkspace",
            "root/workspaces/B.xcworkspace",
            "root/workspaces/C.xcodeproj",
            "root/Sources/deep",
        ] {
            fs::create_dir_all(temp.path().join(dir)).unwrap();
        }
        let found = |file: &str, root: &std::path::Path| {
            Project::find(&root.join(file), root).map(|it| (it.dir, it.container))
        };
        let in_root =
            |dir: &str, container: &str| Some((root.join(dir), root.join(dir).join(container)));

        assert_eq!(found("a.swift", &root), in_root("", "App.xcodeproj"));
        assert_eq!(
            found("Sources/deep/a.swift", &root),
            in_root("", "App.xcodeproj")
        );
        assert_eq!(
            found("both/a.swift", &root),
            in_root("both", "Pods.xcworkspace")
        );
        // 同じ種類が並んでいれば決められない。上のディレクトリのものにも代えない。
        assert_eq!(found("projects/a.swift", &root), None);
        assert_eq!(found("workspaces/a.swift", &root), None);
        // ルートより上は探さない。
        assert_eq!(found("a.swift", &root.join("Sources")), None);
    }

    #[test]
    fn a_file_named_like_a_project_is_not_a_project() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("notes.xcodeproj"), "").unwrap();
        fs::write(temp.path().join("notes.xcworkspace"), "").unwrap();

        assert_eq!(
            Project::find(&temp.path().join("a.swift"), temp.path()),
            None
        );
    }

    #[test]
    fn only_a_build_server_file_of_the_tool_with_a_missing_path_is_stale() {
        let temp = tempfile::tempdir().unwrap();
        let tool = temp.path().join("xcode-build-server");
        fs::write(&tool, "").unwrap();
        let (tool, gone) = (tool.display().to_string(), "/no/such/place");
        let json = |name: &str, kind: &str, argv: &str, workspace: &str| {
            format!(
                r#"{{"name":"{name}","kind":"{kind}","argv":["{argv}"],"workspace":"{workspace}"}}"#
            )
        };
        let ours =
            |argv: &str, workspace: &str| json("xcode build server", "xcode", argv, workspace);
        let moved = "/no/such/place/App.xcworkspace";
        // 中の `project.xcworkspace` はなくてもよい。`{dir}` はプロジェクトのディレクトリ。
        let inner = "{dir}/App.xcodeproj/project.xcworkspace";
        let app: &[&str] = &["App.xcodeproj"];
        let two: &[&str] = &["App.xcodeproj", "Other.xcodeproj"];

        // (中身, ディレクトリにあるもの, 古ければ作り直しに渡すもの)
        let cases = [
            (ours(&tool, inner), app, None),
            (ours(gone, inner), app, Some("App.xcodeproj")),
            // 元のプロジェクトがあれば、ほかに並んでいてもそれを使う。
            (ours(gone, inner), two, Some("App.xcodeproj")),
            (ours(&tool, moved), app, Some("App.xcodeproj")),
            (
                ours(&tool, "{dir}/Old.xcodeproj/project.xcworkspace"),
                app,
                Some("App.xcodeproj"),
            ),
            // 代わりを決められない。
            (ours(&tool, moved), two, None),
            (ours(&tool, moved), &[], None),
            // ほかの道具のものと、壊れたもの。
            (json("another server", "xcode", gone, moved), app, None),
            (json("xcode build server", "manual", gone, moved), app, None),
            ("{".to_owned(), app, None),
            // ほかのビルドの設定があれば、そちらが使える。
            (ours(gone, moved), &["App.xcodeproj", "Package.swift"], None),
            (
                ours(gone, moved),
                &["App.xcodeproj", "compile_commands.json"],
                None,
            ),
        ];
        for (number, (text, entries, expected)) in cases.into_iter().enumerate() {
            let dir = temp.path().join(number.to_string());
            fs::create_dir_all(&dir).unwrap();
            for entry in entries {
                if entry.starts_with("App.") || entry.starts_with("Other.") {
                    fs::create_dir(dir.join(entry)).unwrap();
                } else {
                    fs::write(dir.join(entry), "").unwrap();
                }
            }
            let text = text.replace("{dir}", &dir.display().to_string());
            fs::write(dir.join("buildServer.json"), &text).unwrap();

            let found = Project::find_stale(&dir.join("Sources/a.swift"), &dir)
                .map(|it| (it.dir, it.container));
            let expected = expected.map(|name| (dir.clone(), dir.join(name)));
            assert_eq!(found, expected, "{number}: {text}");
        }
    }
}
