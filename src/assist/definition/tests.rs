//! 移動する先の選び方のテスト。`Outline` は、手で組み立てて渡す。

use std::path::Path;

use gpui_kit::component::input::Rope;
use lsp_types::Position;

use super::{TypeFile, choose, is_named_after, may_be_elsewhere, nearest, word_at};
use crate::assist::AssistLanguage::{self, CSharp, Java, Kotlin};
use crate::assist::outline::{Declaration, DeclarationKind, Import, Outline, Place};

const OWN: &str = "/p/src/app/Main.java";

fn outline(package: &str, imports: &[&str]) -> Outline {
    Outline {
        package: (!package.is_empty()).then(|| package.into()),
        imports: imports
            .iter()
            .map(|path| Import {
                path: (*path).into(),
                range: 0..0,
            })
            .collect(),
        ..Outline::default()
    }
}

/// `files`（パスとパッケージ）のうち、選ばれたもののパス。
fn chosen(
    files: &[(&str, &str)],
    in_library: bool,
    outline: &Outline,
    language: AssistLanguage,
) -> Vec<String> {
    let found = files
        .iter()
        .map(|(path, package)| TypeFile {
            path: path.into(),
            package: (!package.is_empty()).then(|| (*package).into()),
            position: Position::default(),
        })
        .collect();
    choose(found, "User", in_library, Path::new(OWN), outline, language)
        .into_iter()
        .map(|it| it.path.display().to_string())
        .collect()
}

const FILES: [(&str, &str); 3] = [
    ("/p/src/model/User.java", "model"),
    ("/p/src/app/User.java", "app"),
    ("/p/src/other/User.java", "other"),
];

#[test]
fn an_import_decides_which_file_is_meant() {
    let chosen = |imports: &[&str]| chosen(&FILES, false, &outline("app", imports), Java);
    assert_eq!(chosen(&["model.User"]), ["/p/src/model/User.java"]);
    // 同じパッケージのものが、`*` の `import` より先。
    assert_eq!(chosen(&["model.*"]), ["/p/src/app/User.java"]);
    // プロジェクトにないものを指している。
    assert_eq!(chosen(&["com.lib.User"]), [""; 0]);
}

#[test]
fn without_a_matching_package_every_file_remains() {
    let files = [FILES[0], FILES[2]];
    let chosen =
        |imports: &[&str], library| chosen(&files, library, &outline("app", imports), Java);
    assert_eq!(chosen(&[], false).len(), 2);
    assert_eq!(chosen(&["other.*"], false), ["/p/src/other/User.java"]);
    // 標準ライブラリの型と同じ名前なら、そちらを指す。
    assert_eq!(chosen(&[], true), [""; 0]);
    assert_eq!(chosen(&["other.*"], true), ["/p/src/other/User.java"]);
}

#[test]
fn files_of_the_same_package_are_narrowed_to_the_same_directory() {
    let files = [("/p/test/app/User.java", "app"), FILES[1]];
    assert_eq!(
        chosen(&files, false, &outline("app", &[]), Java),
        ["/p/src/app/User.java"]
    );
    let elsewhere = [("/p/a/User.kt", "app"), ("/p/b/User.kt", "app")];
    assert_eq!(
        chosen(&elsewhere, false, &outline("app", &[]), Kotlin).len(),
        2
    );
}

#[test]
fn csharp_sees_outer_namespaces_before_the_ones_it_uses() {
    let files = [("/p/a/User.cs", "Shop.Models"), ("/p/b/User.cs", "Shop")];
    let chosen =
        |package, imports: &[&str]| chosen(&files, false, &outline(package, imports), CSharp);
    assert_eq!(chosen("Shop.Web", &["Shop.Models"]), ["/p/b/User.cs"]);
    assert_eq!(chosen("Site", &["Shop.Models"]), ["/p/a/User.cs"]);
}

#[test]
fn the_word_touching_the_cursor_is_taken() {
    let text = Rope::from("a.名前_1 + b");
    let end = "a.名前_1".len();
    for offset in [2, 5, end] {
        assert_eq!(word_at(&text, offset), Some(2..end), "{offset}");
    }
    assert_eq!(word_at(&text, end + 1), None);
}

#[test]
fn only_bare_type_names_are_looked_for_in_other_files() {
    assert!(may_be_elsewhere("User", || Place::Name));
    assert!(may_be_elsewhere("顧客", || Place::Import));
    assert!(!may_be_elsewhere("user", || Place::Name));
    assert!(!may_be_elsewhere("_User", || Place::Name));
    assert!(!may_be_elsewhere("User", || Place::Nothing));
    let member = || Place::Member {
        qualifier: Some("foo".into()),
    };
    assert!(!may_be_elsewhere("User", member));
}

#[test]
fn the_closest_overload_is_chosen() {
    let at = |start: usize| Declaration {
        name: "add".into(),
        range: start..start + 3,
        kind: DeclarationKind::Function,
        scope: 0..500,
        end: start + 3,
        takes_arguments: false,
    };
    let (first, second) = (at(10), at(200));
    assert_eq!(nearest(&[&first, &second], 150), Some(200..203));
    assert_eq!(nearest(&[&first, &second], 11), Some(10..13));
    assert_eq!(nearest(&[], 11), None);
}

#[test]
fn a_file_must_have_the_exact_name_and_the_same_language() {
    let is_named = |path: &str, language| is_named_after(Path::new(path), "User", language);
    assert!(is_named("/p/User.java", Java));
    assert!(is_named("/p/User.kt", Kotlin));
    assert!(is_named("/p/User.cs", CSharp));
    assert!(!is_named("/p/User.kt", Java));
    assert!(!is_named("/p/user.java", Java));
    assert!(!is_named("/p/UserTest.java", Java));
    assert!(!is_named("/p/User.Designer.cs", CSharp));
}
