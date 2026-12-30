//! Swift（Swift Package Manager でビルドして、LLDB でデバッグする）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use super::{Field, Input, Language, Setup, Suggestion, Text, lldb};
use crate::debugger::session::Plan;
use crate::localization::{tr, tr_format};
use crate::lsp::developer_tools;
use crate::run_configurations::detection::{Candidate, Place};

pub struct Swift;

const MANIFEST: &str = "Package.swift";

/// これより大きい `Package.swift` は読まない。
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

const PRODUCT: Field = Field {
    key: "product",
    label: || tr!("動かすもの", "Run", "실행 대상"),
    hint: Some(|| {
        tr!(
            "Package.swift の実行できるものの名前。1 つだけなら、空でかまいません。",
            "The name of an executable in Package.swift. Can be empty if there is only one.",
            "Package.swift에 있는 실행 가능한 대상의 이름. 하나뿐이면 비워 둘 수 있습니다."
        )
    }),
    placeholder: || "app",
    input: Input::Line,
    when: None,
};

static FIELDS: &[Field] = &[
    PRODUCT,
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: None,
    },
];

impl Language for Swift {
    fn id(&self) -> &'static str {
        "swift"
    }

    fn name(&self) -> Text {
        || "Swift"
    }

    /// パッケージには、C と C++ のターゲットも入れられる。
    fn file_types(&self) -> &'static [&'static str] {
        &["swift", "c", "cpp"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        if !place.has(MANIFEST) {
            return Vec::new();
        }
        let manifest = read_manifest(&place.path.join(MANIFEST)).unwrap_or_default();
        declared_executables(&manifest)
            .iter()
            .map(|name| Suggestion::new(place.named(name), &[(PRODUCT.key, name)]))
            .collect()
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let adapter = lldb::adapter(setup)?;
        let swift = developer_tools::find("swift", &setup.search_path).context(tr!(
            "swift が見つかりません（Xcode かコマンドラインツールを入れてください）",
            "swift was not found (install Xcode or the Command Line Tools)",
            "swift를 찾을 수 없습니다(Xcode 또는 명령줄 도구를 설치하세요)"
        ))?;
        let run = |args: &[&str]| -> Result<Output> {
            let mut output = lldb::run(setup, &swift, args)?;
            if !output.status.success() {
                output.stderr = without_commands(&String::from_utf8_lossy(&output.stderr)).into();
                return Err(lldb::build_failure(&output));
            }
            Ok(output)
        };
        let described = run(&["package", "describe", "--type", "json"])?;
        let description = serde_json::from_slice(&described.stdout).context(tr!(
            "パッケージの内容を読めません",
            "Couldn't read the package description",
            "패키지 내용을 읽을 수 없습니다"
        ))?;
        let names = executables(&description);
        if names.is_empty() {
            // ソースの置き場所の間違いなどは、警告に出るだけで、失敗にはならない。
            let warnings = String::from_utf8_lossy(&described.stderr);
            let message = tr_format!(
                "Package.swift に、実行できるものがありません\n{warnings}",
                "Package.swift has no executables\n{warnings}",
                "Package.swift에 실행 가능한 대상이 없습니다\n{warnings}"
            );
            bail!(message.trim_end().to_owned());
        }
        let product = choose(names, setup.value(PRODUCT.key))?;
        run(&["build", "--product", &product])?;
        let directory = run(&["build", "--show-bin-path"])?.stdout;
        let directory = String::from_utf8(directory)?;
        let program = PathBuf::from(directory.trim()).join(product);
        lldb::launch(setup, adapter, &program)
    }
}

/// `swift package describe` の結果にある、実行できるものの名前。
fn executables(description: &Value) -> Vec<String> {
    let products = description["products"].as_array().into_iter().flatten();
    products
        .filter(|product| product["type"].get("executable").is_some())
        .filter_map(|product| product["name"].as_str().map(str::to_owned))
        .collect()
}

/// `names` のうち、動かすもの。`wanted` がなければ、1 つに決まるときだけ選ぶ。
///
/// ないものを `swift build` に渡すと、直し方の分からないエラーになる。
fn choose(mut names: Vec<String>, wanted: Option<&str>) -> Result<String> {
    let list = names.join(", ");
    match wanted {
        Some(wanted) if names.iter().any(|name| name == wanted) => Ok(wanted.to_owned()),
        Some(wanted) => bail!(tr_format!(
            "「{wanted}」は、実行できるものにありません（{list}）",
            "“{wanted}” is not one of the executables ({list})",
            "‘{wanted}’은(는) 실행 가능한 대상에 없습니다({list})"
        )),
        None if names.len() == 1 => Ok(names.remove(0)),
        None => bail!(tr_format!(
            "動かすものを 1 つに絞れません（{list}）。「動かすもの」で指定してください。",
            "There is more than one executable ({list}). Pick one in “Run”.",
            "실행 가능한 대상이 둘 이상입니다({list}). ‘실행 대상’에서 하나를 지정하세요."
        )),
    }
}

/// `swift build` のエラーから、失敗したコンパイラの長いコマンドラインを除く。
fn without_commands(errors: &str) -> String {
    let mut lines = errors.lines();
    let mut kept = Vec::new();
    while let Some(line) = lines.next() {
        if line == "Failed frontend command:" {
            lines.next();
        } else {
            kept.push(line);
        }
    }
    kept.join("\n")
}

/// 普通のファイルだけを読む（名前付きパイプなどは、読むと待たされる）。
fn read_manifest(path: &Path) -> Option<String> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// `Package.swift` に書いた、実行できるものの名前。プログラムとしては動かさず、`.executable` と
/// `.executableTarget` に直に書いた名前だけを読む。
fn declared_executables(manifest: &str) -> Vec<String> {
    let tokens = tokens(manifest);
    let mut names: Vec<String> = Vec::new();
    let mut targets = Vec::new();
    // `.executable` に入れたターゲット。ターゲットの名前では動かせない。
    let mut wrapped: Vec<&str> = Vec::new();
    for (ix, window) in tokens.windows(3).enumerate() {
        let [Token::Mark('.'), Token::Word(kind), Token::Mark('(')] = window else {
            continue;
        };
        let arguments = arguments(&tokens[ix + 3..]);
        let name = strings_after(arguments, "name").next();
        match kind.as_str() {
            "executable" => {
                names.extend(name.map(str::to_owned));
                wrapped.extend(strings_after(arguments, "targets"));
            }
            "executableTarget" => targets.extend(name),
            _ => {}
        }
    }
    for target in targets {
        if !wrapped.contains(&target) && !names.iter().any(|name| name == target) {
            names.push(target.to_owned());
        }
    }
    names
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    Text(String),
    Mark(char),
}

/// 開いた括弧の次から、対応する閉じ括弧の前まで。
fn arguments(tokens: &[Token]) -> &[Token] {
    let mut depth = 0_usize;
    for (ix, token) in tokens.iter().enumerate() {
        match token {
            Token::Mark('(' | '[' | '{') => depth += 1,
            Token::Mark(')' | ']' | '}') if depth == 0 => return &tokens[..ix],
            Token::Mark(')' | ']' | '}') => depth -= 1,
            _ => {}
        }
    }
    tokens
}

/// 最初の `label:` の値に直に書いた文字列。配列なら、その中のもの。
fn strings_after<'a>(tokens: &'a [Token], label: &str) -> impl Iterator<Item = &'a str> {
    let start = tokens.windows(2).position(
        |window| matches!(window, [Token::Word(word), Token::Mark(':')] if word == label),
    );
    let value = start.map_or(&[][..], |start| &tokens[start + 2..]);
    let value = match value {
        [Token::Mark('['), rest @ ..] => arguments(rest),
        [text @ Token::Text(_), ..] => std::slice::from_ref(text),
        _ => &[],
    };
    value.iter().filter_map(|token| match token {
        Token::Text(text) => Some(&**text),
        _ => None,
    })
}

/// コメントと空白を除いて、語・文字列・記号に分ける。
fn tokens(text: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(ch) = rest.chars().next() {
        if rest.starts_with("//") {
            rest = rest.find('\n').map_or("", |end| &rest[end..]);
        } else if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/").map_or("", |(_, rest)| rest);
        } else if ch == '"' {
            let mut value = String::new();
            let mut chars = rest[1..].char_indices();
            let mut end = rest.len();
            while let Some((ix, ch)) = chars.next() {
                match ch {
                    '"' => {
                        end = ix + 2;
                        break;
                    }
                    '\\' => value.extend(chars.next().map(|(_, ch)| ch)),
                    _ => value.push(ch),
                }
            }
            tokens.push(Token::Text(value));
            rest = &rest[end..];
        } else if ch.is_alphanumeric() || ch == '_' {
            let end = rest.find(|ch: char| !ch.is_alphanumeric() && ch != '_');
            let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
            tokens.push(Token::Word(word.to_owned()));
            rest = after;
        } else {
            if !ch.is_whitespace() {
                tokens.push(Token::Mark(ch));
            }
            rest = &rest[ch.len_utf8()..];
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::{choose, declared_executables, executables, without_commands};
    use crate::exclusions::ExcludedDirs;
    use crate::run_configurations::detection::detect;

    const MANIFEST: &str = r#"// swift-tools-version:5.9
import PackageDescription
let package = Package(
    name: "sample",
    products: [
        .library(name: "Core", targets: ["Core"]),
        .executable(name: "renamed", targets: ["tool"]), // .executable(name: "old")
    ],
    dependencies: [.package(url: "https://example.com/a.git", from: "1.0.0")],
    targets: [
        .target(name: "Core"),
        .executableTarget(
            name: "app",
            dependencies: ["Core", .product(name: "A", package: "a")]
        ),
        .executableTarget(name: "tool"),
        /* .executableTarget(name: "gone"), */
        .executableTarget(name: computed),
        .testTarget(name: "appTests", dependencies: ["app"]),
    ]
)
"#;

    #[test]
    fn executables_are_read_from_the_manifest_without_running_it() {
        assert_eq!(declared_executables(MANIFEST), ["renamed", "app"]);
        for broken in [
            "",
            ".executable(",
            ".executable(name: \"",
            ".executable(name: \"\\",
            "/*",
        ] {
            declared_executables(broken);
        }
    }

    #[test]
    fn executables_of_a_package_are_suggested() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("cli")).unwrap();
        fs::write(dir.path().join("cli/Package.swift"), MANIFEST).unwrap();
        let found = detect(dir.path(), &ExcludedDirs::default()).debug;
        let found: Vec<_> = found
            .iter()
            .map(|found| {
                let target = &found.target;
                let product = &*target.values["product"];
                (&*target.language, &*found.name, &*found.directory, product)
            })
            .collect();
        assert_eq!(
            found,
            [
                ("swift", "renamed (cli)", "cli", "renamed"),
                ("swift", "app (cli)", "cli", "app"),
            ]
        );
    }

    #[test]
    fn the_product_can_be_left_out_only_when_there_is_one() {
        let description = json!({"products": [
            {"name": "Core", "type": {"library": ["automatic"]}},
            {"name": "app", "type": {"executable": null}},
            {"name": "Snip", "type": {"snippet": null}},
        ]});
        let one = executables(&description);
        assert_eq!(one, ["app"]);
        assert_eq!(choose(one.clone(), None).unwrap(), "app");
        assert_eq!(choose(one.clone(), Some("app")).unwrap(), "app");
        let error = choose(one, Some("nope")).unwrap_err().to_string();
        assert!(error.contains("nope") && error.contains("app"), "{error}");
        let two = vec!["app".to_owned(), "tool".to_owned()];
        let error = choose(two, None).unwrap_err().to_string();
        assert!(error.contains("app, tool"), "{error}");
    }

    #[test]
    fn long_compiler_commands_are_left_out_of_errors() {
        let errors = "main.swift:1: error: x\nFailed frontend command:\n/swift-frontend -c\nerror: Build failed";
        assert_eq!(
            without_commands(errors),
            "main.swift:1: error: x\nerror: Build failed"
        );
    }
}
