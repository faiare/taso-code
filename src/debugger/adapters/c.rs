//! C・C++（利用者のコマンドでビルドして、LLDB でデバッグする）。

use std::fs;
use std::path::Path;

use anyhow::Result;

use super::{Field, Input, Language, Setup, Suggestion, Text, lldb};
use crate::debugger::session::Plan;
use crate::languages::language_for;
use crate::localization::tr;
use crate::run_configurations::detection::{Candidate, Place};

pub struct C;

const FILE_TYPES: &[&str] = &["c", "cpp"];

/// 1 つのディレクトリで、ソースを探す数の上限。
const MAX_ENTRIES: usize = 1_000;

const BUILD: Field = Field {
    key: "build",
    label: || tr!("ビルドのコマンド", "Build command", "빌드 명령"),
    hint: Some(|| {
        tr!(
            "始める前に動かします。止めるには、-g などでデバッグ情報を付けてビルドします。",
            "Runs before debugging. Breakpoints need debug information, such as from -g.",
            "시작하기 전에 실행합니다. 중단하려면 -g 등으로 디버그 정보를 넣어 빌드해야 합니다."
        )
    }),
    placeholder: || "cc -g main.c -o app",
    input: Input::Line,
    when: None,
};

const PROGRAM: Field = Field {
    key: "program",
    label: || tr!("実行ファイル", "Executable", "실행 파일"),
    hint: Some(|| {
        tr!(
            "ビルドしてできるファイル。作業ディレクトリからのパス。",
            "The file the build produces, relative to the working directory.",
            "빌드로 만들어지는 파일. 작업 디렉터리 기준 경로."
        )
    }),
    placeholder: || "build/app",
    input: Input::Line,
    when: None,
};

static FIELDS: &[Field] = &[
    BUILD,
    PROGRAM,
    Field {
        key: "args",
        label: || tr!("プログラムの引数", "Program arguments", "프로그램 인수"),
        hint: None,
        placeholder: || "",
        input: Input::Line,
        when: None,
    },
];

impl Language for C {
    fn id(&self) -> &'static str {
        "cpp"
    }

    fn name(&self) -> Text {
        || "C / C++"
    }

    fn file_types(&self) -> &'static [&'static str] {
        FILE_TYPES
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    /// ビルドのコマンドだけを入れる。実行ファイルの場所は、中身を解釈しないと分からない。
    fn suggest(&self, place: &Place, _: &[Candidate]) -> Vec<Suggestion> {
        let (name, build) = if place.has("CMakeLists.txt") {
            // 上にもあれば、そこからまとめてビルドするもの。
            let parent = place.path.parent();
            if parent.is_some_and(|parent| parent.join("CMakeLists.txt").is_file()) {
                return Vec::new();
            }
            (
                "CMake",
                "cmake -S . -B build -DCMAKE_BUILD_TYPE=Debug && cmake --build build",
            )
        } else if ["GNUmakefile", "makefile", "Makefile"]
            .iter()
            .any(|name| place.has(name))
            && (has_source(place.path) || has_source(&place.path.join("src")))
        {
            ("make", "make")
        } else {
            return Vec::new();
        };
        vec![Suggestion::new(place.named(name), &[(BUILD.key, build)])]
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let adapter = lldb::adapter(setup)?;
        // 書き忘れは、長いビルドの前に知らせる。
        let program = setup.required_path(&PROGRAM)?;
        if let Some(build) = setup.value(BUILD.key) {
            let output = lldb::run(setup, Path::new("/bin/sh"), &["-c", build])?;
            if !output.status.success() {
                return Err(lldb::build_failure(&output));
            }
        }
        lldb::launch(setup, adapter, &program)
    }
}

/// `directory` の直下に、C か C++ のファイルがあるか。
fn has_source(directory: &Path) -> bool {
    fs::read_dir(directory)
        .into_iter()
        .flatten()
        .take(MAX_ENTRIES)
        .flatten()
        .any(|entry| FILE_TYPES.contains(&language_for(&entry.path())))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::C;
    use crate::debugger::adapters::Language as _;
    use crate::exclusions::ExcludedDirs;
    use crate::run_configurations::detection::detect;

    /// `files` のあるプロジェクトから見つけた、名前とビルドのコマンド。
    fn suggested(files: &[&str]) -> Vec<(String, String)> {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        debug_candidates(dir.path())
    }

    fn debug_candidates(root: &Path) -> Vec<(String, String)> {
        detect(root, &ExcludedDirs::default())
            .debug
            .into_iter()
            .filter(|found| found.target.language == C.id())
            .map(|found| (found.name, found.target.values["build"].clone()))
            .collect()
    }

    #[test]
    fn the_topmost_cmake_project_and_makefiles_with_sources_are_suggested() {
        let cmake = "cmake -S . -B build -DCMAKE_BUILD_TYPE=Debug && cmake --build build";
        let owned = |name: &str, build: &str| (name.to_owned(), build.to_owned());
        assert_eq!(
            suggested(&["CMakeLists.txt", "Makefile", "main.c", "lib/CMakeLists.txt"]),
            [owned("CMake", cmake)]
        );
        assert_eq!(
            suggested(&["native/Makefile", "native/src/main.cc"]),
            [owned("make (native)", "make")]
        );
        assert_eq!(suggested(&["Makefile", "main.go"]), []);
        assert_eq!(suggested(&["main.c"]), []);
    }
}
