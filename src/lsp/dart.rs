//! Dart の言語サーバー（SDK に入っている `dart language-server`）の見つけ方。
//!
//! 利用者の SDK だけを使い、ダウンロードはしない。SDK の入れ方はさまざまなので、プロジェクトが
//! fvm で選んだ SDK → 探すディレクトリの `dart` → `flutter` に付いてくるものの順に探す。

use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

use super::servers::{Launch, find_executable, is_executable, plain};
use crate::localization::tr;
use crate::notifications::Notice;

/// `file` を開くのに使う `dart`。
pub fn find(
    file: &Path,
    root: &Path,
    search_path: &[PathBuf],
    home: Option<&Path>,
) -> Option<PathBuf> {
    file.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .find_map(|dir| chosen_by_fvm(dir, home))
        .or_else(|| {
            search_path.iter().find_map(|dir| {
                let program = find_executable("dart", std::slice::from_ref(dir))?;
                match flutter_bin(&program) {
                    Some(bin) => bundled(&bin),
                    // asdf や mise の取り次ぎは、呼ばれた名前と場所で動きを決めるので、リンクを
                    // たどらずに起動する。
                    None => Some(program),
                }
            })
        })
        .or_else(|| {
            let flutter = find_executable("flutter", search_path)?;
            bundled(&flutter_bin(&flutter)?)
        })
}

/// `dir` のプロジェクトが fvm で選んだ Flutter の `dart`。
fn chosen_by_fvm(dir: &Path, home: Option<&Path>) -> Option<PathBuf> {
    bundled(&dir.join(".fvm/flutter_sdk/bin")).or_else(|| {
        // `.fvm` は Git に入れないので、クローンしただけのプロジェクトには `.fvmrc` しかない。
        let text = std::fs::read_to_string(dir.join(".fvmrc")).ok()?;
        let config: Value = serde_json::from_str(&text).ok()?;
        let version = Path::new(config.get("flutter")?.as_str()?);
        version
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
            .then(|| home.map(|home| home.join("fvm/versions").join(version).join("bin")))
            .flatten()
            .and_then(|bin| bundled(&bin))
    })
}

/// `program` が Flutter の `bin` にあるスクリプト（かそこへのリンク）なら、その `bin`。
fn flutter_bin(program: &Path) -> Option<PathBuf> {
    let bin = program.canonicalize().ok()?.parent()?.to_path_buf();
    bin.join("internal/shared.sh").is_file().then_some(bin)
}

/// Flutter の `bin` に入っている `dart` の本体。`bin/dart` は、SDK の更新を始めることのある
/// スクリプトなので使わない。
fn bundled(bin: &Path) -> Option<PathBuf> {
    let program = bin.join("cache/dart-sdk/bin/dart");
    is_executable(&program).then_some(program)
}

pub fn launch(program: PathBuf) -> Launch {
    Launch {
        settings: json!({"dart": {
            // 渡さないと、関数に `()` を付けない。
            "completeFunctionCalls": true,
            // `stless` などの、文やクラスのひな形。エディタは入力する場所を巡れない。
            "enableSnippets": false,
        }}),
        ..plain(
            program,
            &[
                "--suppress-analytics",
                "language-server",
                "--client-id=taso-code",
                "--protocol=lsp",
            ],
        )
    }
}

pub fn missing_notice() -> Notice {
    Notice::warning(tr!(
        "Dart の診断や補完などを使うには、Flutter か Dart の SDK を入れてください。ほかの場所に\
         入れてあれば、「設定…」の「ツールの場所」に、dart のあるディレクトリを足せます",
        "Install the Flutter or Dart SDK to get problems, completion, and more for Dart. If it is \
         installed elsewhere, add the directory that contains dart under “Tool locations” in Settings.",
        "Dart의 문제 진단과 자동 완성 등을 사용하려면 Flutter 또는 Dart SDK를 설치하세요. 다른 \
         위치에 설치했다면 설정의 ‘도구 위치’에서 dart가 있는 디렉터리를 추가할 수 있습니다."
    ))
    .title(tr!(
        "Dart の SDK が見つかりません",
        "The Dart SDK was not found",
        "Dart SDK를 찾을 수 없습니다"
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    use std::path::{Path, PathBuf};

    use super::find;

    fn make_executable(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "#!/bin/sh\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Flutter の `bin` に入っている `dart` の本体を置く。
    fn install_bundled(bin: &Path) -> PathBuf {
        let program = bin.join("cache/dart-sdk/bin/dart");
        make_executable(&program);
        program
    }

    /// `sdk` に Flutter の `bin` のスクリプトを置き、その `bin` を返す。`dart` の本体は置かない。
    fn install_flutter(sdk: &Path) -> PathBuf {
        let bin = sdk.join("bin");
        make_executable(&bin.join("dart"));
        make_executable(&bin.join("flutter"));
        fs::create_dir_all(bin.join("internal")).unwrap();
        fs::write(bin.join("internal/shared.sh"), "").unwrap();
        bin
    }

    fn choose_version(dir: &Path, version: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(".fvmrc"), format!(r#"{{"flutter": "{version}"}}"#)).unwrap();
    }

    #[test]
    fn the_nearest_fvm_choice_inside_the_project_is_used_before_the_search_path() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (root, home, path) = (base.join("project"), base.join("home"), base.join("path"));
        let app = root.join("packages/app");
        fs::create_dir_all(&app).unwrap();
        make_executable(&path.join("dart"));
        let search_path = [path.clone()];
        let used = || find(&app.join("lib/main.dart"), &root, &search_path, Some(&home));

        // プロジェクトの外の設定は使わない。
        choose_version(&base, "3.0.0");
        install_bundled(&home.join("fvm/versions/3.0.0/bin"));
        install_bundled(&base.join(".fvm/flutter_sdk/bin"));
        assert_eq!(used(), Some(path.join("dart")));

        let of_root = install_bundled(&root.join(".fvm/flutter_sdk/bin"));
        assert_eq!(used(), Some(of_root));

        // 近いディレクトリの `.fvmrc` は、遠いディレクトリの `.fvm` より優先する。
        choose_version(&app, "3.44.8");
        let by_version = install_bundled(&home.join("fvm/versions/3.44.8/bin"));
        assert_eq!(used(), Some(by_version));

        // 同じディレクトリでは、`.fvm` が先。
        let linked = install_bundled(&app.join(".fvm/flutter_sdk/bin"));
        assert_eq!(used(), Some(linked));
    }

    #[test]
    fn an_unusable_fvmrc_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (root, home, path) = (base.join("project"), base.join("home"), base.join("path"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(home.join("fvm/versions")).unwrap();
        make_executable(&path.join("dart"));
        // 版を確かめなければ使ってしまう場所。
        install_bundled(&home.join("fvm/elsewhere/bin"));
        install_bundled(&base.join("absolute/bin"));
        let absolute = base.join("absolute").display().to_string();
        let search_path = [path.clone()];

        for text in [
            "not json".to_owned(),
            "{}".to_owned(),
            r#"{"flutter": 3}"#.to_owned(),
            r#"{"flutter": "9.9.9"}"#.to_owned(),
            r#"{"flutter": "../elsewhere"}"#.to_owned(),
            format!(r#"{{"flutter": "{absolute}"}}"#),
        ] {
            fs::write(root.join(".fvmrc"), &text).unwrap();
            assert_eq!(
                find(&root.join("main.dart"), &root, &search_path, Some(&home)),
                Some(path.join("dart")),
                "{text}"
            );
        }
    }

    #[test]
    fn a_dart_that_is_not_flutters_script_is_used_as_found() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        // asdf や Homebrew のような、取り次ぎへのリンク。
        let shim = root.join("tools/shim");
        make_executable(&shim);
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        symlink(&shim, bin.join("dart")).unwrap();
        assert_eq!(
            find(
                &root.join("main.dart"),
                &root,
                std::slice::from_ref(&bin),
                None
            ),
            Some(bin.join("dart"))
        );
    }

    #[test]
    fn flutters_dart_script_is_replaced_by_the_dart_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let flutter = install_flutter(&root.join("flutter"));
        let links = root.join("links");
        fs::create_dir_all(&links).unwrap();
        symlink(flutter.join("dart"), links.join("dart")).unwrap();
        let other = root.join("other");
        make_executable(&other.join("dart"));
        let used = |first: &Path| {
            find(
                &root.join("main.dart"),
                &root,
                &[first.to_path_buf(), other.clone()],
                None,
            )
        };

        // まだ中身を取っていない Flutter は飛ばす。
        assert_eq!(used(&flutter), Some(other.join("dart")));
        assert_eq!(used(&links), Some(other.join("dart")));

        let program = install_bundled(&flutter);
        assert_eq!(used(&flutter), Some(program.clone()));
        assert_eq!(used(&links), Some(program));
    }

    #[test]
    fn without_dart_the_one_coming_with_flutter_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let flutter = install_flutter(&root.join("flutter"));
        fs::remove_file(flutter.join("dart")).unwrap();
        let links = root.join("links");
        fs::create_dir_all(&links).unwrap();
        symlink(flutter.join("flutter"), links.join("flutter")).unwrap();
        let file = root.join("main.dart");
        let search_path = [links.clone(), root.join("other")];
        assert_eq!(find(&file, &root, &search_path, None), None);

        let program = install_bundled(&flutter);
        assert_eq!(find(&file, &root, &search_path, None), Some(program));

        // 後ろのディレクトリでも、`dart` があればそちらが先。
        let dart = root.join("other/dart");
        make_executable(&dart);
        assert_eq!(find(&file, &root, &search_path, None), Some(dart));
    }
}
