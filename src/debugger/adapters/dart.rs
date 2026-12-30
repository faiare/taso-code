//! Dart・Flutter（SDK に入っている `dart debug_adapter`・`flutter debug_adapter` を使う）。

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::json;

use super::{Field, Input, Language, Setup, Suggestion, Text};
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};
use crate::localization::{tr, tr_format};
use crate::lsp::servers::{Located, ServerKind, find_executable, locate};
use crate::run_configurations::detection::{Candidate, Place};

pub struct Dart;

const PUBSPEC: &str = "pubspec.yaml";
const FLUTTER_MAIN: &str = "lib/main.dart";

const PROGRAM: Field = Field {
    key: "program",
    label: || tr!("ファイル", "File", "파일"),
    hint: None,
    placeholder: || "bin/main.dart",
    input: Input::Line,
    when: Some(("mode", &["program"])),
};

static FIELDS: &[Field] = &[
    Field {
        key: "mode",
        label: || tr!("動かすもの", "Run", "실행 대상"),
        hint: None,
        placeholder: || "",
        input: Input::Choice(&[
            ("program", || {
                tr!("Dart のプログラム", "Dart program", "Dart 프로그램")
            }),
            ("test", || tr!("テスト", "Tests", "테스트")),
            ("flutter", || {
                tr!("Flutter のアプリ", "Flutter app", "Flutter 앱")
            }),
        ]),
        when: None,
    },
    PROGRAM,
    Field {
        key: "tests",
        label: || tr!("テストの場所", "Test location", "테스트 위치"),
        hint: Some(|| {
            tr!(
                "ファイルかディレクトリ。Flutter のパッケージでは、ファイルを 1 つ選びます。",
                "A file or directory. In a Flutter package, choose a single file.",
                "파일 또는 디렉터리. Flutter 패키지에서는 파일을 하나만 선택합니다."
            )
        }),
        placeholder: || "test",
        input: Input::Line,
        when: Some(("mode", &["test"])),
    },
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: Some(|| {
            tr!(
                "テストを絞るときは --name 名前。",
                "To pick tests, use --name NAME.",
                "테스트를 고르려면 --name 이름."
            )
        }),
        placeholder: || "",
        input: Input::Line,
        when: Some(("mode", &["program", "test"])),
    },
    Field {
        key: "device",
        label: || tr!("端末", "Device", "기기"),
        hint: Some(|| {
            tr!(
                "flutter devices に出る ID か名前。空なら、Flutter が選びます。",
                "An ID or name listed by flutter devices. If empty, Flutter picks one.",
                "flutter devices에 표시되는 ID 또는 이름. 비워 두면 Flutter가 선택합니다."
            )
        }),
        placeholder: || "macos",
        input: Input::Line,
        when: Some(("mode", &["flutter"])),
    },
    Field {
        key: "target",
        label: || tr!("始めるファイル", "Entry point", "시작 파일"),
        hint: None,
        placeholder: || FLUTTER_MAIN,
        input: Input::Line,
        when: Some(("mode", &["flutter"])),
    },
    Field {
        key: "flutter-args",
        label: || {
            tr!(
                "flutter run の引数",
                "flutter run arguments",
                "flutter run 인수"
            )
        },
        hint: None,
        placeholder: || "--flavor dev",
        input: Input::Line,
        when: Some(("mode", &["flutter"])),
    },
];

impl Language for Dart {
    fn id(&self) -> &'static str {
        "dart"
    }

    fn name(&self) -> Text {
        || tr!("Dart・Flutter", "Dart and Flutter", "Dart·Flutter")
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["dart"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        if !place.has(PUBSPEC) {
            return Vec::new();
        }
        let mut found = Vec::new();
        if place.path.join(FLUTTER_MAIN).is_file() && uses_flutter(place.path) {
            let values = [("mode", "flutter")];
            found.push(Suggestion::new(place.named("flutter run"), &values));
        }
        if place.has("bin") {
            for name in programs(&place.path.join("bin")) {
                let program = format!("bin/{name}.dart");
                let values = [("program", &*program)];
                found.push(Suggestion::new(place.named(&name), &values));
            }
        }
        found
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        // 依存パッケージと SDK の中には、ステップで入らない。
        let mut arguments = json!({
            "cwd": setup.directory,
            "env": setup.environment(),
            "debugSdkLibraries": false,
            "debugExternalPackageLibraries": false,
        });
        let mode = setup.choice("mode", "program");
        let (tool, is_test) = match mode {
            "flutter" => {
                check_package(setup)?;
                arguments["program"] = existing(setup, "target", FLUTTER_MAIN)?.into();
                let device = setup.value("device");
                let mut options: Vec<String> = device
                    .into_iter()
                    .flat_map(|device| ["-d".to_owned(), device.to_owned()])
                    .collect();
                options.extend(setup.words("flutter-args")?);
                arguments["toolArgs"] = options.into();
                (flutter(setup)?, false)
            }
            "test" => {
                check_package(setup)?;
                let tests = existing(setup, "tests", "test")?;
                let is_flutter = uses_flutter(&setup.directory);
                if is_flutter && setup.directory.join(&tests).is_dir() {
                    bail!(tr!(
                        "Flutter のテストは、1 度に 1 つのファイルだけをデバッグできます。「テストの場所」でファイルを指定してください。",
                        "Flutter tests can only be debugged one file at a time. Set “Test location” to a file.",
                        "Flutter 테스트는 한 번에 파일 하나만 디버깅할 수 있습니다. ‘테스트 위치’에 파일을 지정하세요."
                    ));
                }
                arguments["program"] = tests.into();
                arguments["args"] = setup.words("args")?.into();
                let tool = if is_flutter {
                    flutter(setup)?
                } else {
                    dart(setup)?
                };
                (tool, true)
            }
            _ => {
                setup.required_path(&PROGRAM)?;
                arguments["program"] = existing(setup, PROGRAM.key, "")?.into();
                arguments["args"] = setup.words("args")?.into();
                (dart(setup)?, false)
            }
        };
        let mut args = vec!["--suppress-analytics".into(), "debug_adapter".into()];
        if is_test {
            args.push("--test".into());
        }
        Ok(Plan {
            adapter: setup.adapter(tool, args, Transport::Stdio),
            adapter_id: "dart".into(),
            request: StartRequest::Launch,
            arguments,
            // isolate の始まりと終わりで、頼まなくても止まり、自分で再開する。
            passing_stops: &["entry", "exit"],
        })
    }
}

/// `key` の欄に書いたパス（空なら `default`）。作業ディレクトリから見て、あることを確かめる。
fn existing(setup: &Setup, key: &str, default: &str) -> Result<String> {
    let value = setup.value(key).unwrap_or(default);
    let path = setup.directory.join(value);
    if !path.exists() {
        let path = path.display();
        bail!(tr_format!(
            "{path} がありません",
            "{path} does not exist",
            "{path}이(가) 없습니다"
        ));
    }
    Ok(value.to_owned())
}

/// 作業ディレクトリが、パッケージのディレクトリか。
fn check_package(setup: &Setup) -> Result<()> {
    if !setup.directory.join(PUBSPEC).is_file() {
        let directory = setup.directory.display();
        bail!(tr_format!(
            "{directory} に pubspec.yaml がありません。作業ディレクトリを、パッケージのディレクトリにしてください。",
            "There is no pubspec.yaml in {directory}. Set the working directory to the package directory.",
            "{directory}에 pubspec.yaml이 없습니다. 작업 디렉터리를 패키지 디렉터리로 설정하세요."
        ));
    }
    Ok(())
}

/// 言語サーバーと同じ探し方で見つけた `dart`。fvm の指定は、リポジトリのルートまで探す。
fn find_dart(setup: &Setup) -> Option<PathBuf> {
    let directory = &setup.directory;
    let root = directory
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(directory);
    let file = directory.join(PUBSPEC);
    match locate(ServerKind::Dart, &file, root, &setup.search_path, None) {
        Located::Ready(launch) => Some(launch.program),
        _ => None,
    }
}

fn dart(setup: &Setup) -> Result<PathBuf> {
    find_dart(setup).context(tr!(
        "Flutter か Dart の SDK が見つかりません。設定の「ツールを探すディレクトリ」で、dart のある場所を足せます。",
        "The Flutter or Dart SDK was not found. You can add the location of dart under tool directories in Settings.",
        "Flutter 또는 Dart SDK를 찾을 수 없습니다. 설정의 도구 검색 디렉터리에 dart의 위치를 추가할 수 있습니다."
    ))
}

/// `dart` の入っている Flutter。`dart` だけの SDK を使っているなら、`PATH` のもの。
fn flutter(setup: &Setup) -> Result<PathBuf> {
    find_dart(setup)
        .and_then(|dart| {
            let bin = dart.ancestors().nth(4)?;
            dart.ends_with("cache/dart-sdk/bin/dart")
                .then(|| find_executable("flutter", &[bin.to_path_buf()]))
                .flatten()
        })
        .map_or_else(|| setup.program("flutter"), Ok)
}

/// `package` が、Flutter の SDK に依存しているか。
fn uses_flutter(package: &Path) -> bool {
    let pubspec = package.join(PUBSPEC);
    // 名前付きパイプなどは、読むと待たされる。
    pubspec.is_file()
        && fs::read_to_string(pubspec).is_ok_and(|text| {
            text.lines()
                .map(|line| line.split('#').next().unwrap_or_default())
                .any(|line| line.contains("sdk: flutter"))
        })
}

/// `bin` の直下のプログラムの、拡張子を除いた名前。
fn programs(bin: &Path) -> Vec<String> {
    let entries = fs::read_dir(bin).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            Some(name.strip_suffix(".dart")?.to_owned())
        })
        .collect();
    names.sort_unstable();
    names
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::{Path, PathBuf};

    use super::Dart;
    use crate::debugger::adapters::{Language as _, Setup};
    use crate::debugger::process::AdapterSource;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// `bin` に、Flutter とその `dart` を置く。
    fn install_flutter(bin: &Path) {
        write(&bin.join("flutter"), "");
        write(&bin.join("cache/dart-sdk/bin/dart"), "");
    }

    fn setup(directory: &Path, search_path: &Path, values: &[(&str, &str)]) -> Setup {
        Setup {
            directory: directory.into(),
            environment: Vec::new(),
            values: values
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            search_path: vec![search_path.into()],
            installed: None,
        }
    }

    fn adapter(setup: &Setup) -> (PathBuf, Vec<String>) {
        match Dart.prepare(setup).unwrap().adapter {
            AdapterSource::Start(command) => (command.program, command.args),
            AdapterSource::Running { .. } => panic!("起動するはず"),
        }
    }

    #[test]
    fn tools_come_from_the_sdk_chosen_in_the_repository() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repository");
        let app = root.join("packages/app");
        fs::create_dir_all(root.join(".git")).unwrap();
        write(&app.join("pubspec.yaml"), "flutter: {sdk: flutter}\n");
        for file in ["lib/main.dart", "bin/tool.dart", "test/a_test.dart"] {
            write(&app.join(file), "");
        }
        let path = temp.path().join("path");
        write(&path.join("dart"), "");
        write(&path.join("flutter"), "");
        let program = setup(&app, &path, &[("program", "bin/tool.dart")]);
        let flutter = setup(&app, &path, &[("mode", "flutter")]);
        let test = [("mode", "test"), ("tests", "test/a_test.dart")];
        let test = setup(&app, &path, &test);

        // リポジトリの外の指定は使わない。
        install_flutter(&temp.path().join(".fvm/flutter_sdk/bin"));
        assert_eq!(adapter(&program).0, path.join("dart"));
        assert_eq!(adapter(&flutter).0, path.join("flutter"));

        let chosen = root.join(".fvm/flutter_sdk/bin");
        install_flutter(&chosen);
        let (dart, args) = adapter(&program);
        assert_eq!(dart, chosen.join("cache/dart-sdk/bin/dart"));
        assert_eq!(args, ["--suppress-analytics", "debug_adapter"]);
        assert_eq!(adapter(&flutter).0, chosen.join("flutter"));
        let (tool, args) = adapter(&test);
        assert_eq!(tool, chosen.join("flutter"));
        assert_eq!(args.last().unwrap(), "--test");

        // Flutter に依存しなければ、テストも `dart` で動かす。
        write(&app.join("pubspec.yaml"), "name: app # sdk: flutter\n");
        assert_eq!(adapter(&test).0, chosen.join("cache/dart-sdk/bin/dart"));
    }

    #[test]
    fn the_device_and_the_arguments_are_passed_to_flutter() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write(&root.join("pubspec.yaml"), "flutter: {sdk: flutter}\n");
        write(&root.join("lib/main_dev.dart"), "");
        write(&root.join("path/flutter"), "");
        let values = [
            ("mode", "flutter"),
            ("target", "lib/main_dev.dart"),
            ("device", "My Phone"),
            ("flutter-args", "--flavor dev"),
        ];
        let plan = Dart.prepare(&setup(root, &root.join("path"), &values));
        let arguments = plan.unwrap().arguments;
        assert_eq!(arguments["program"], "lib/main_dev.dart");
        let expected = serde_json::json!(["-d", "My Phone", "--flavor", "dev"]);
        assert_eq!(arguments["toolArgs"], expected);
    }

    #[test]
    fn problems_are_explained_before_starting() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let app = root.join("app");
        write(&app.join("pubspec.yaml"), "flutter: {sdk: flutter}\n");
        write(&app.join("bin/tool.dart"), "");
        fs::create_dir(app.join("test")).unwrap();
        for (directory, values, reason) in [
            (&app, &[][..], "「ファイル」"),
            (&app, &[("program", "bin/none.dart")], "bin/none.dart"),
            (&app, &[("program", "bin/tool.dart")], "SDK"),
            (&app, &[("mode", "flutter")], "lib/main.dart"),
            (&app, &[("mode", "test")], "1 つのファイル"),
            (&root.to_path_buf(), &[("mode", "test")], "pubspec.yaml"),
            (&root.to_path_buf(), &[("mode", "flutter")], "pubspec.yaml"),
        ] {
            let setup = setup(directory, &root.join("path"), values);
            let error = Dart.prepare(&setup).unwrap_err().to_string();
            assert!(error.contains(reason), "{values:?}: {error}");
        }
    }
}
