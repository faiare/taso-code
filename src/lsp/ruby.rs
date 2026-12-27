//! Ruby の言語サーバー（ruby-lsp）の見つけ方。
//!
//! プロジェクトの Ruby に入っているものだけを使い、ダウンロードはしない。gem は Ruby の版ごとに分かれて
//! いて、ruby-lsp はプロジェクトの gem も読むので、ほかの Ruby のものでは代わりにならない。

use std::path::{Path, PathBuf};
use std::process::Command;

use super::servers::{Launch, Located, find_executable, plain};
use crate::child_process::ProcessGroup;
use crate::localization::tr;
use crate::notifications::Notice;

/// Bundler の設定と、その版を固定したファイル。
const BUNDLES: [(&str, &str); 2] = [("Gemfile", "Gemfile.lock"), ("gems.rb", "gems.locked")];

/// Ruby のプロジェクトでなくても置く、ほかのツールの設定。
const TOOL_SETTINGS: [&str; 6] = [
    "Podfile",
    "Fastfile",
    "Appfile",
    "Brewfile",
    "Vagrantfile",
    "Dangerfile",
];

/// macOS に付属の Ruby の場所。古くて ruby-lsp が動かない。
const SYSTEM_BIN: &str = "/usr/bin";

/// サーバーに見せる `path` か。
///
/// `Podfile` などを開いただけで、Ruby を使わないプロジェクトに ruby-lsp を求めない。
pub fn accepts(path: &Path) -> bool {
    !path
        .file_name()
        .is_some_and(|name| TOOL_SETTINGS.iter().any(|tool| name == *tool))
        && path
            .extension()
            .is_none_or(|extension| extension != "podspec")
}

/// `file` から `root` までさかのぼり、最初に `Gemfile` のあるディレクトリ。なければ `root`。
pub fn project_dir(file: &Path, root: &Path) -> PathBuf {
    file.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| {
            BUNDLES
                .iter()
                .any(|(gemfile, _)| dir.join(gemfile).is_file())
        })
        .unwrap_or(root)
        .to_path_buf()
}

/// Ruby を探すディレクトリ。サーバーの `PATH` にもする（サーバーは `bundle` を呼び直す）。
///
/// アプリを GUI から起動すると、`PATH` にバージョン管理ツールの取り次ぎが入らない。取り次ぎは、動かした
/// 場所の `.ruby-version` などに従って Ruby を選ぶ。macOS に付属のものは、最後に回す。
pub fn search_path(base: &[PathBuf], home: Option<&Path>) -> Vec<PathBuf> {
    let (system, mut dirs): (Vec<_>, Vec<_>) = base.iter().cloned().partition(|dir| is_system(dir));
    let shims = home.into_iter().flat_map(|home| {
        [".rbenv/shims", ".asdf/shims", ".local/share/mise/shims"].map(|dir| home.join(dir))
    });
    // Homebrew の Ruby は、`/opt/homebrew/bin` にリンクされない。
    let homebrew = ["/opt/homebrew/opt/ruby/bin", "/usr/local/opt/ruby/bin"].map(PathBuf::from);
    for dir in shims.chain(homebrew).chain(system) {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn is_system(dir: &Path) -> bool {
    cfg!(target_os = "macos") && dir == Path::new(SYSTEM_BIN)
}

/// `project`（[`project_dir`]）で使う ruby-lsp。`dirs` は [`search_path`]。
///
/// プロジェクトの gem に入っていれば、それを使う。入っていなければ、Ruby に入れてあるものを使う。この場合、
/// ruby-lsp が `.ruby-lsp` に、プロジェクトの gem に自分を足した設定を作り、足りない gem を入れる。
pub fn locate(project: &Path, dirs: &[PathBuf]) -> Located {
    let users: Vec<PathBuf> = dirs.iter().filter(|dir| !is_system(dir)).cloned().collect();
    let find = |name| find_executable(name, &users);
    if is_locked(project) {
        return find("bundle").map_or(Located::NotInstalled, |bundle| {
            Located::Ready(plain(bundle, &["exec", "ruby-lsp"]))
        });
    }
    match find("ruby") {
        Some(ruby) if !lacks_server(&ruby, project, dirs) => Located::Ready(launch(ruby)),
        _ => Located::NotInstalled,
    }
}

/// `project` の gem に ruby-lsp が入っているか。
fn is_locked(project: &Path) -> bool {
    BUNDLES
        .iter()
        .find(|(gemfile, _)| project.join(gemfile).is_file())
        .and_then(|(_, lock)| std::fs::read_to_string(project.join(lock)).ok())
        // 入る gem は 4 つの空白で、それぞれの依存は 6 つの空白で字下げする。
        .is_some_and(|lock| lock.lines().any(|line| line.starts_with("    ruby-lsp (")))
}

/// `ruby` に ruby-lsp が入っていないと分かったか。
///
/// 選ばれた版の Ruby がないときなど、答えを得られなければ `false`。起動してみて、失敗の理由を知らせる。
fn lacks_server(ruby: &Path, project: &Path, dirs: &[PathBuf]) -> bool {
    const ASK: &str = r#"print Gem::Specification.find_all_by_name("ruby-lsp").any?"#;
    let Ok(path) = std::env::join_paths(dirs) else {
        return false;
    };
    ProcessGroup::output(
        Command::new(ruby)
            .args(["-e", ASK])
            .env("PATH", path)
            .current_dir(project),
    )
    .is_ok_and(|output| output.stdout == b"false")
}

/// `ruby` に入っている ruby-lsp を起動する。
///
/// gem のコマンドの置き場所は、`ruby` の隣とは限らない（Homebrew など）ので、Ruby に探させる。
fn launch(ruby: PathBuf) -> Launch {
    plain(
        ruby,
        &[
            "-e",
            r#"load Gem.activate_bin_path("ruby-lsp", "ruby-lsp")"#,
        ],
    )
}

pub fn missing_notice() -> Notice {
    Notice::warning(tr!(
        "Ruby の診断や補完などを使うには、プロジェクトの Ruby に ruby-lsp を入れてください\
         （gem install ruby-lsp）。Ruby をほかの場所に入れてあれば、「設定…」の「ツールの場所」に、\
         ruby のあるディレクトリを足せます",
        "Install ruby-lsp in the project's Ruby to get problems, completion, and more for Ruby \
         (gem install ruby-lsp). If Ruby is installed elsewhere, add the directory that contains \
         ruby under “Tool locations” in Settings.",
        "Ruby의 문제 진단과 자동 완성 등을 사용하려면 프로젝트의 Ruby에 ruby-lsp를 설치하세요\
         (gem install ruby-lsp). Ruby를 다른 위치에 설치했다면 설정의 ‘도구 위치’에서 ruby가 있는 \
         디렉터리를 추가할 수 있습니다."
    ))
    .title(tr!(
        "ruby-lsp が見つかりません",
        "ruby-lsp was not found",
        "ruby-lsp를 찾을 수 없습니다"
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    use super::{Located, accepts, locate, project_dir, search_path};

    const LOCK: &str = "GEM\n  specs:\n    ruby-lsp (0.26.11)\n      prism (>= 1.2)\n";

    fn make_script(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn settings_of_other_tools_are_not_shown_to_the_server() {
        for (file, accepted) in [
            ("a.rb", true),
            ("Gemfile", true),
            ("Rakefile", true),
            ("config.ru", true),
            ("ios/Podfile", false),
            ("fastlane/Fastfile", false),
            ("a.podspec", false),
        ] {
            assert_eq!(accepts(Path::new(file)), accepted, "{file}");
        }
    }

    #[test]
    fn the_nearest_gemfile_inside_the_root_decides_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        let file = root.join("backend/app/a.rb");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // プロジェクトの外の設定は使わない。
        fs::write(dir.path().join("Gemfile"), "").unwrap();
        assert_eq!(project_dir(&file, &root), root);
        fs::write(root.join("backend/gems.rb"), "").unwrap();
        assert_eq!(project_dir(&file, &root), root.join("backend"));
        assert_eq!(project_dir(&root.join("a.rb"), &root), root);
    }

    #[test]
    fn version_managers_come_after_path_and_before_the_ruby_of_macos() {
        let base = ["/usr/bin", "/a"].map(PathBuf::from);
        let dirs = search_path(&base, Some(Path::new("/home/u")));
        let at = |dir: &str| dirs.iter().position(|it| it == Path::new(dir)).unwrap();
        assert!(at("/a") < at("/home/u/.rbenv/shims"));
        assert!(at("/home/u/.rbenv/shims") < at("/opt/homebrew/opt/ruby/bin"));
        if cfg!(target_os = "macos") {
            assert_eq!(at("/usr/bin"), dirs.len() - 1);
        } else {
            assert_eq!(at("/usr/bin"), 0);
        }
    }

    #[test]
    fn a_locked_server_is_run_by_bundler() {
        let dir = tempfile::tempdir().unwrap();
        let (project, bin) = (dir.path().join("project"), dir.path().join("bin"));
        fs::create_dir_all(&project).unwrap();
        let dirs = [bin.clone()];
        make_script(&bin.join("ruby"), "printf false");
        fs::write(project.join("Gemfile.lock"), LOCK).unwrap();
        // `Gemfile` のないロックファイルは使わない。
        assert_eq!(locate(&project, &dirs), Located::NotInstalled);
        fs::write(project.join("Gemfile"), "").unwrap();
        assert_eq!(locate(&project, &dirs), Located::NotInstalled);

        make_script(&bin.join("bundle"), "");
        let Located::Ready(launch) = locate(&project, &dirs) else {
            panic!("プロジェクトの ruby-lsp を使わない");
        };
        assert_eq!(launch.program, bin.join("bundle"));
        assert_eq!(launch.args, ["exec", "ruby-lsp"]);

        // ほかの gem の依存や、名前の似た gem ではない。
        let others = "GEM\n  specs:\n    ruby-lsp-rails (0.4.8)\n      ruby-lsp (>= 0.26)\n";
        fs::write(project.join("Gemfile.lock"), others).unwrap();
        assert_eq!(locate(&project, &dirs), Located::NotInstalled);
    }

    #[test]
    fn the_server_of_the_projects_ruby_is_used_unless_ruby_says_it_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().canonicalize().unwrap();
        let ruby = project.join("bin/ruby");
        let dirs = [project.join("bin")];
        assert_eq!(locate(&project, &dirs), Located::NotInstalled);
        make_script(&ruby, "printf false");
        assert_eq!(locate(&project, &dirs), Located::NotInstalled);
        // 版はプロジェクトのディレクトリで決まる。
        make_script(&ruby, "[ -e bin/ruby ] && printf true || printf false");
        assert!(matches!(locate(&project, &dirs), Located::Ready(_)));
        // 選ばれた版がないときは、起動してみて理由を知らせる。
        make_script(&ruby, "echo 'version 9 is not installed' >&2; exit 1");
        let Located::Ready(launch) = locate(&project, &dirs) else {
            panic!("失敗の理由が分からない");
        };
        assert_eq!(launch.program, ruby);
    }
}
