//! `Formatter::find` の選び方。

use std::ffi::OsString;
use std::path::PathBuf;

use tempfile::TempDir;

use super::write;
use crate::formatter::{Formatter, Input, PartOption, Tool};

/// プロジェクト（`project`）と、rustfmt・gofmt・ruff・black のある `bin` を持つ一時ディレクトリ。
struct Project {
    temp: TempDir,
}

impl Project {
    fn new(files: &[&str]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        for program in ["rustfmt", "gofmt", "ruff", "black"] {
            write(temp.path(), &format!("bin/{program}"), "");
        }
        let project = Self { temp };
        std::fs::create_dir_all(project.root()).unwrap();
        for file in files {
            write(&project.root(), file, "");
        }
        project
    }

    fn root(&self) -> PathBuf {
        self.temp.path().join("project")
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root().join(relative)
    }

    fn find(&self, relative: &str, language: &str) -> Option<Formatter> {
        self.find_chosen(relative, language, None)
    }

    fn find_chosen(
        &self,
        relative: &str,
        language: &str,
        chosen: Option<Tool>,
    ) -> Option<Formatter> {
        Formatter::find(
            &self.path(relative),
            &self.root(),
            language,
            &[self.temp.path().join("bin")],
            chosen,
        )
    }
}

fn edition_of(formatter: &Formatter) -> Option<&OsString> {
    let ix = formatter.args.iter().position(|arg| arg == "--edition")?;
    formatter.args.get(ix + 1)
}

#[test]
fn rust_without_a_cargo_manifest_has_no_formatter() {
    assert_eq!(Project::new(&[]).find("src/a.rs", "rust"), None);
}

#[test]
fn rust_in_a_cargo_project_uses_rustfmt_with_its_edition() {
    let project = Project::new(&[]);
    write(
        &project.root(),
        "Cargo.toml",
        "[package]\nedition = \"2021\"\n",
    );
    let formatter = project.find("src/a.rs", "rust").unwrap();
    assert_eq!(formatter.name, "rustfmt");
    assert_eq!(formatter.program, project.temp.path().join("bin/rustfmt"));
    assert_eq!(edition_of(&formatter).unwrap(), "2021");
    assert_eq!(formatter.input, Input::Stdin);
}

#[test]
fn the_workspace_edition_is_used_when_the_nearest_manifest_has_none() {
    let project = Project::new(&[]);
    write(
        &project.root(),
        "Cargo.toml",
        "[workspace.package]\nedition = \"2024\"\n",
    );
    write(
        &project.root(),
        "member/Cargo.toml",
        "[package]\nedition.workspace = true\n",
    );
    let formatter = project.find("member/src/a.rs", "rust").unwrap();
    assert_eq!(edition_of(&formatter).unwrap(), "2024");
}

#[test]
fn rust_without_rustfmt_on_the_search_path_has_no_formatter() {
    let project = Project::new(&["Cargo.toml"]);
    assert_eq!(
        Formatter::find(&project.path("a.rs"), &project.root(), "rust", &[], None),
        None
    );
}

#[test]
fn nothing_outside_the_project_root_is_used() {
    let project = Project::new(&[]);
    for file in [
        "Cargo.toml",
        "node_modules/.bin/prettier",
        "vendor/bin/pint",
        "ruff.toml",
    ] {
        write(project.temp.path(), file, "");
    }
    for (file, language) in [
        ("a.rs", "rust"),
        ("a.ts", "typescript"),
        ("a.php", "php"),
        ("a.py", "python"),
    ] {
        assert_eq!(project.find(file, language), None, "{language}");
    }
}

#[test]
fn the_nearest_node_modules_wins() {
    let project = Project::new(&[
        "node_modules/.bin/prettier",
        "packages/a/node_modules/.bin/prettier",
    ]);
    let near = project.find("packages/a/src/x.ts", "typescript").unwrap();
    assert_eq!(
        near.program,
        project.path("packages/a/node_modules/.bin/prettier")
    );
    let far = project.find("packages/b/x.ts", "typescript").unwrap();
    assert_eq!(far.program, project.path("node_modules/.bin/prettier"));
}

#[test]
fn biome_wins_over_prettier_only_when_configured() {
    let files = ["node_modules/.bin/biome", "node_modules/.bin/prettier"];
    let project = Project::new(&files);
    assert_eq!(project.find("a.ts", "typescript").unwrap().name, "Prettier");
    for config in ["biome.json", "biome.jsonc"] {
        let project = Project::new(&files);
        write(&project.root(), config, "{}");
        assert_eq!(
            project.find("src/a.ts", "typescript").unwrap().name,
            "Biome",
            "{config}"
        );
    }
}

#[test]
fn biome_is_found_when_its_configuration_is_in_another_directory() {
    // パッケージごとに入れて、設定をルートにまとめたモノレポと、その逆。
    for (program, config) in [
        ("packages/a/node_modules/.bin/biome", "biome.json"),
        ("node_modules/.bin/biome", "packages/a/biome.json"),
    ] {
        let project = Project::new(&[program]);
        write(&project.root(), config, "{}");
        assert_eq!(
            project
                .find("packages/a/x.ts", "typescript")
                .map(|formatter| formatter.name),
            Some("Biome"),
            "{program}"
        );
    }
}

#[test]
fn oxfmt_wins_only_when_configured() {
    let files = [
        "node_modules/.bin/oxfmt",
        "node_modules/.bin/biome",
        "node_modules/.bin/prettier",
        "biome.json",
        // リンターの設定だけでは、整形に使うとはみなさない。
        ".oxlintrc.json",
    ];
    let project = Project::new(&files);
    assert_eq!(project.find("a.ts", "typescript").unwrap().name, "Biome");
    assert_eq!(project.find("a.toml", "toml"), None);
    for config in [
        ".oxfmtrc.json",
        ".oxfmtrc.jsonc",
        "oxfmt.config.ts",
        "oxfmt.config.mts",
    ] {
        let project = Project::new(&files);
        write(&project.root(), config, "");
        for (file, language) in [
            ("src/a.ts", "typescript"),
            ("a.vue", "vue"),
            ("a.toml", "toml"),
        ] {
            assert_eq!(
                project.find(file, language).unwrap().name,
                "oxfmt",
                "{config}: {file}"
            );
        }
    }
}

#[test]
fn oxfmt_reads_standard_input_next_to_its_node_modules() {
    // 設定が `node_modules` より上にあっても下にあっても、`node_modules` のある所で動かす。
    for (bin_dir, config) in [
        ("packages/a", ".oxfmtrc.json"),
        ("", "packages/a/.oxfmtrc.json"),
    ] {
        let bin_dir = std::path::Path::new(bin_dir);
        let program = bin_dir.join("node_modules/.bin/oxfmt");
        let project = Project::new(&[program.to_str().unwrap(), config]);
        let formatter = project.find("packages/a/x.ts", "typescript").unwrap();
        assert_eq!(formatter.program, project.root().join(&program));
        // `join("")` は末尾に `/` を足すが、パスとしては等しい。
        assert_eq!(formatter.dir, project.root().join(bin_dir));
        let mut file = OsString::from("--stdin-filepath=");
        file.push(project.path("packages/a/x.ts"));
        assert_eq!(formatter.args, [file]);
        assert_eq!(formatter.input, Input::Stdin);
        assert_eq!(formatter.part, PartOption::None);
    }
}

#[test]
fn a_language_no_node_formatter_handles_has_none() {
    let project = Project::new(&["node_modules/.bin/prettier"]);
    assert_eq!(project.find("a.py", "python"), None);
}

#[test]
fn php_prefers_pint_over_php_cs_fixer() {
    let project = Project::new(&[
        "vendor/bin/pint",
        "vendor/bin/php-cs-fixer",
        ".php-cs-fixer.php",
    ]);
    let formatter = project.find("app/a.php", "php").unwrap();
    assert_eq!(formatter.name, "Pint");
    assert_eq!(formatter.program, project.path("vendor/bin/pint"));
    assert_eq!(formatter.input, Input::File);
}

#[test]
fn php_cs_fixer_is_used_only_with_a_config() {
    let project = Project::new(&["vendor/bin/php-cs-fixer"]);
    assert_eq!(project.find("a.php", "php"), None);
    for config in [".php-cs-fixer.php", ".php-cs-fixer.dist.php"] {
        let project = Project::new(&["vendor/bin/php-cs-fixer", config]);
        let formatter = project.find("app/a.php", "php").unwrap();
        assert_eq!(formatter.name, "PHP CS Fixer", "{config}");
        assert_eq!(formatter.input, Input::File);
    }
}

#[test]
fn go_uses_gofmt_without_any_configuration() {
    let project = Project::new(&[]);
    let formatter = project.find("cmd/main.go", "go").unwrap();
    assert_eq!(formatter.name, "gofmt");
    assert_eq!(formatter.program, project.temp.path().join("bin/gofmt"));
    assert_eq!(formatter.args, Vec::<OsString>::new());
    assert_eq!(formatter.dir, project.path("cmd"));
    assert_eq!(formatter.input, Input::Stdin);
}

#[test]
fn go_without_gofmt_on_the_search_path_has_no_formatter() {
    let project = Project::new(&["go.mod"]);
    assert_eq!(
        Formatter::find(&project.path("a.go"), &project.root(), "go", &[], None),
        None
    );
}

/// 設定のファイル `configs`（名前と中身）を置いたプロジェクトで、`relative` に使うものの名前。
fn python_formatter(configs: &[(&str, &str)], relative: &str) -> Option<&'static str> {
    let project = Project::new(&[]);
    for (name, contents) in configs {
        write(&project.root(), name, contents);
    }
    project
        .find(relative, "python")
        .map(|formatter| formatter.name)
}

#[test]
fn python_uses_the_configured_formatter() {
    for (name, contents, expected) in [
        ("ruff.toml", "", Some("Ruff")),
        (".ruff.toml", "line-length = 100\n", Some("Ruff")),
        ("pyproject.toml", "[tool.ruff]\n", Some("Ruff")),
        ("pyproject.toml", "[tool.ruff.format]\n", Some("Ruff")),
        ("pyproject.toml", "[tool.ruff.lint]\n", Some("Ruff")),
        (
            "pyproject.toml",
            "[ tool . \"ruff\" ] # 設定\r\n",
            Some("Ruff"),
        ),
        (
            "pyproject.toml",
            "[tool]\nruff.line-length = 88\n",
            Some("Ruff"),
        ),
        ("pyproject.toml", "[tool.black]\n", Some("Black")),
        (
            "pyproject.toml",
            "[tool]\nblack = { line-length = 88 }\n",
            Some("Black"),
        ),
        ("pyproject.toml", "", None),
        (
            "pyproject.toml",
            "[project]\ndependencies = [\"ruff\", \"black\"]\n",
            None,
        ),
        (
            "pyproject.toml",
            "# [tool.ruff]\n[tool.ruff-extra]\n[tool.poetry]\nblack = \"*\"\n",
            None,
        ),
    ] {
        assert_eq!(
            python_formatter(&[(name, contents)], "src/a.py"),
            expected,
            "{name}: {contents}"
        );
    }
}

#[test]
fn python_without_a_configuration_has_no_formatter() {
    let project = Project::new(&[".venv/bin/ruff", ".venv/bin/black"]);
    assert_eq!(project.find("a.py", "python"), None);
}

#[test]
fn black_wins_over_ruff_unless_ruff_is_configured_to_format() {
    for (configs, expected) in [
        // lint は Ruff、整形は Black。
        (
            vec![("pyproject.toml", "[tool.ruff.lint]\n[tool.black]\n")],
            "Black",
        ),
        (
            vec![
                ("ruff.toml", "[lint]\n"),
                ("pyproject.toml", "[tool.black]"),
            ],
            "Black",
        ),
        (
            vec![("pyproject.toml", "[tool.black]\n[tool.ruff.format]\n")],
            "Ruff",
        ),
        (
            vec![
                ("ruff.toml", "[format]\n"),
                ("pyproject.toml", "[tool.black]"),
            ],
            "Ruff",
        ),
        // `ruff.toml` があれば、Ruff は `pyproject.toml` を読まない。
        (
            vec![
                ("ruff.toml", ""),
                ("pyproject.toml", "[tool.black]\n[tool.ruff.format]\n"),
            ],
            "Black",
        ),
    ] {
        assert_eq!(
            python_formatter(&configs, "a.py"),
            Some(expected),
            "{configs:?}"
        );
    }
}

#[test]
fn the_nearest_configuration_that_formats_python_wins() {
    let formats = ("pyproject.toml", "[tool.ruff.format]\n");
    let black = ("pyproject.toml", "[tool.black]\n");
    for (configs, expected) in [
        ([formats, ("a/pyproject.toml", "[tool.black]\n")], "Black"),
        ([black, ("a/ruff.toml", "[format]\n")], "Ruff"),
        // 下のディレクトリで lint の決まりだけを変えても、整形するものは変わらない。
        ([black, ("a/ruff.toml", "[lint]\n")], "Black"),
    ] {
        assert_eq!(
            python_formatter(&configs, "a/b/x.py"),
            Some(expected),
            "{configs:?}"
        );
    }
}

#[test]
fn python_formatters_read_standard_input_and_are_told_the_file_name() {
    for (config, program, options) in [
        (
            "[tool.ruff]",
            "ruff",
            &["format", "--quiet", "--force-exclude"][..],
        ),
        ("[tool.black]", "black", &["--quiet"][..]),
    ] {
        let project = Project::new(&[]);
        write(&project.root(), "pyproject.toml", config);
        let formatter = project.find("src/a.pyi", "python").unwrap();
        let mut args: Vec<OsString> = options.iter().map(OsString::from).collect();
        args.extend([
            "--stdin-filename".into(),
            project.path("src/a.pyi").into(),
            "-".into(),
        ]);
        assert_eq!(formatter.args, args);
        assert_eq!(
            formatter.program,
            project.temp.path().join("bin").join(program)
        );
        assert_eq!(formatter.dir, project.root());
        assert_eq!(formatter.input, Input::Stdin);
    }
}

#[test]
fn the_nearest_virtual_environment_wins_over_the_search_path() {
    for (programs, expected) in [
        (&["venv/bin/ruff"][..], "venv/bin/ruff"),
        (&["venv/bin/ruff", ".venv/bin/ruff"], ".venv/bin/ruff"),
        (&[".venv/bin/ruff", "a/venv/bin/ruff"], "a/venv/bin/ruff"),
    ] {
        let project = Project::new(programs);
        write(&project.root(), "ruff.toml", "");
        assert_eq!(
            project.find("a/x.py", "python").unwrap().program,
            project.path(expected)
        );
    }
}

#[test]
fn python_does_not_fall_back_to_the_formatter_that_is_not_chosen() {
    let project = Project::new(&[".venv/bin/black"]);
    write(&project.root(), "pyproject.toml", "[tool.ruff]");
    assert_eq!(
        Formatter::find(&project.path("a.py"), &project.root(), "python", &[], None),
        None
    );
}

#[test]
fn only_some_formatters_can_format_a_part() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for program in ["prettier", "pint"] {
        let dir = if program == "pint" {
            "vendor/bin"
        } else {
            "node_modules/.bin"
        };
        write(root, &format!("{dir}/{program}"), "");
    }
    let part = |name: &str, language| {
        Formatter::find(&root.join(name), root, language, &[], None)
            .unwrap()
            .part
    };
    assert_eq!(part("a.ts", "typescript"), PartOption::Prettier);
    assert_eq!(part("a.json", "json"), PartOption::Prettier);
    // Prettier は、CSS では範囲を無視し、Vue では全体を整形する。
    assert_eq!(part("a.css", "css"), PartOption::NotForLanguage);
    assert_eq!(part("a.vue", "vue"), PartOption::NotForLanguage);
    assert_eq!(part("a.php", "php"), PartOption::None);

    write(root, "biome.json", "{}");
    write(root, "node_modules/.bin/biome", "");
    assert_eq!(part("a.ts", "typescript"), PartOption::None);
}

/// 設定の画面で選んだときに使うものの名前。
fn chosen_name(project: &Project, file: &str, language: &str, tool: Tool) -> Option<&'static str> {
    project
        .find_chosen(file, language, Some(tool))
        .map(|formatter| formatter.name)
}

#[test]
fn the_chosen_formatter_wins_over_the_one_the_project_prefers() {
    let project = Project::new(&[
        "vendor/bin/pint",
        "vendor/bin/php-cs-fixer",
        ".php-cs-fixer.php",
        "node_modules/.bin/oxfmt",
        "node_modules/.bin/biome",
        "node_modules/.bin/prettier",
        "biome.json",
        ".oxfmtrc.json",
    ]);
    write(
        &project.root(),
        "pyproject.toml",
        "[tool.black]\n[tool.ruff.format]\n",
    );
    for (file, language, tool) in [
        ("a.php", "php", Tool::Pint),
        ("a.php", "php", Tool::PhpCsFixer),
        ("a.ts", "typescript", Tool::Oxfmt),
        ("a.ts", "typescript", Tool::Biome),
        ("a.ts", "typescript", Tool::Prettier),
        ("a.py", "python", Tool::Ruff),
        ("a.py", "python", Tool::Black),
    ] {
        assert_eq!(
            chosen_name(&project, file, language, tool),
            Some(tool.name())
        );
    }
}

#[test]
fn the_chosen_formatter_needs_no_configuration() {
    let project = Project::new(&[
        "packages/a/vendor/bin/php-cs-fixer",
        "packages/a/node_modules/.bin/biome",
        "packages/a/node_modules/.bin/oxfmt",
    ]);
    let fixer = project
        .find_chosen("packages/a/x.php", "php", Some(Tool::PhpCsFixer))
        .unwrap();
    assert_eq!(fixer.args, ["fix", "--using-cache=no"]);
    let biome = project
        .find_chosen("packages/a/src/x.ts", "typescript", Some(Tool::Biome))
        .unwrap();
    assert_eq!(biome.dir, project.path("packages/a"));
    let oxfmt = project
        .find_chosen("packages/a/src/x.ts", "typescript", Some(Tool::Oxfmt))
        .unwrap();
    assert_eq!(oxfmt.dir, project.path("packages/a"));
    for tool in [Tool::Ruff, Tool::Black] {
        let formatter = project
            .find_chosen("src/a.py", "python", Some(tool))
            .unwrap();
        assert_eq!(formatter.name, tool.name());
        assert_eq!(formatter.dir, project.root());
    }
}

#[test]
fn another_formatter_is_not_used_when_the_chosen_one_is_missing() {
    let project = Project::new(&["vendor/bin/pint", "node_modules/.bin/prettier"]);
    assert_eq!(
        chosen_name(&project, "a.php", "php", Tool::PhpCsFixer),
        None
    );
    assert_eq!(
        chosen_name(&project, "a.ts", "typescript", Tool::Biome),
        None
    );
}

const ASTRO_PLUGIN: &str = "node_modules/prettier-plugin-astro/package.json";

#[test]
fn astro_prefers_oxfmt_then_prettier_then_biome() {
    let files = [
        "node_modules/.bin/oxfmt",
        "node_modules/.bin/biome",
        "node_modules/.bin/prettier",
        "biome.json",
        ASTRO_PLUGIN,
    ];
    let project = Project::new(&files);
    assert_eq!(
        project.find("src/a.astro", "astro").unwrap().name,
        "Prettier"
    );
    // ほかの言語は、Biome が先のまま。
    assert_eq!(project.find("a.ts", "typescript").unwrap().name, "Biome");
    write(&project.root(), ".oxfmtrc.json", "{}");
    assert_eq!(project.find("src/a.astro", "astro").unwrap().name, "oxfmt");
}

#[test]
fn astro_without_the_prettier_plugin_uses_only_a_configured_biome() {
    let files = ["node_modules/.bin/biome", "node_modules/.bin/prettier"];
    let project = Project::new(&files);
    assert_eq!(project.find("a.astro", "astro"), None);
    assert_eq!(
        chosen_name(&project, "a.astro", "astro", Tool::Prettier),
        None
    );
    assert_eq!(
        chosen_name(&project, "a.astro", "astro", Tool::Biome),
        Some("Biome")
    );
    write(&project.root(), "biome.json", "{}");
    assert_eq!(project.find("a.astro", "astro").unwrap().name, "Biome");
}

#[test]
fn the_astro_plugin_is_looked_for_from_the_file_up_to_the_root() {
    // ファイルより上の、どの `node_modules` にあってもよい。
    for (program, plugin) in [
        ("node_modules/.bin/prettier", "packages/a"),
        ("packages/a/node_modules/.bin/prettier", ""),
    ] {
        let project = Project::new(&[program]);
        let dir = project
            .root()
            .join(plugin)
            .join("node_modules/prettier-plugin-astro");
        std::fs::create_dir_all(dir).unwrap();
        let formatter = project.find("packages/a/src/x.astro", "astro").unwrap();
        assert_eq!(formatter.program, project.path(program));
    }
    // ほかのパッケージ・ルートの外のものと、ディレクトリでないものは使わない。
    let project = Project::new(&[
        "node_modules/.bin/prettier",
        "packages/b/node_modules/prettier-plugin-astro/package.json",
        "packages/a/node_modules/prettier-plugin-astro",
    ]);
    write(project.temp.path(), ASTRO_PLUGIN, "");
    assert_eq!(project.find("packages/a/x.astro", "astro"), None);
}

#[test]
fn prettier_is_given_the_astro_file_name_and_no_plugin_at_first() {
    let project = Project::new(&["node_modules/.bin/prettier", ASTRO_PLUGIN]);
    for (file, name) in [("a.astro", "a.astro"), ("a.html", "a.html.astro")] {
        let formatter = project.find(file, "astro").unwrap();
        let args: [OsString; 2] = ["--stdin-filepath".into(), project.path(name).into()];
        assert_eq!(formatter.args, args);
        assert_eq!(formatter.plugin, Some("prettier-plugin-astro"));
        assert_eq!(formatter.part, PartOption::NotForLanguage);
        assert_eq!(formatter.input, Input::Stdin);
    }
    let formatter = project.find("a.ts", "typescript").unwrap();
    assert_eq!(formatter.plugin, None);
}

const SVELTE_PLUGIN: &str = "node_modules/prettier-plugin-svelte/package.json";

#[test]
fn svelte_prefers_oxfmt_then_prettier_then_biome() {
    let project = Project::new(&[
        "node_modules/.bin/oxfmt",
        "node_modules/.bin/biome",
        "node_modules/.bin/prettier",
        "biome.json",
        SVELTE_PLUGIN,
    ]);
    assert_eq!(
        project.find("src/a.svelte", "svelte").unwrap().name,
        "Prettier"
    );
    write(&project.root(), ".oxfmtrc.json", "{}");
    assert_eq!(
        project.find("src/a.svelte", "svelte").unwrap().name,
        "oxfmt"
    );
}

#[test]
fn svelte_without_its_prettier_plugin_uses_only_a_configured_biome() {
    // Astro のプラグインでは足りない。
    let project = Project::new(&[
        "node_modules/.bin/biome",
        "node_modules/.bin/prettier",
        ASTRO_PLUGIN,
    ]);
    assert_eq!(project.find("a.svelte", "svelte"), None);
    assert_eq!(
        chosen_name(&project, "a.svelte", "svelte", Tool::Prettier),
        None
    );
    assert_eq!(
        chosen_name(&project, "a.svelte", "svelte", Tool::Biome),
        Some("Biome")
    );
    write(&project.root(), "biome.json", "{}");
    assert_eq!(project.find("a.svelte", "svelte").unwrap().name, "Biome");
}

#[test]
fn prettier_is_given_the_svelte_file_name_and_its_plugin_to_retry_with() {
    let project = Project::new(&["node_modules/.bin/prettier", SVELTE_PLUGIN]);
    for (file, name) in [("a.svelte", "a.svelte"), ("a.html", "a.html.svelte")] {
        let formatter = project.find(file, "svelte").unwrap();
        let args: [OsString; 2] = ["--stdin-filepath".into(), project.path(name).into()];
        assert_eq!(formatter.args, args);
        assert_eq!(formatter.plugin, Some("prettier-plugin-svelte"));
        assert_eq!(formatter.part, PartOption::NotForLanguage);
        assert_eq!(formatter.input, Input::Stdin);
    }
}
