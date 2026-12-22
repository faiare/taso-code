use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::{Aliases, alias_stub, aliases, class_map, prepare, write_launcher};

const FACADE: &str = r"<?php

namespace Illuminate\Support\Facades;

use Illuminate\Database\Eloquent\Model;
use Illuminate\Support\Str;

abstract class Facade
{
    public static function defaultAliases()
    {
        return new Collection([
            'DB' => DB::class,
            // 'Old' => Old::class,
            'Eloquent' => Model::class,
            'Str' => Str::class,
        ]);
    }

    protected static $other = [
        'Other' => Other::class,
    ];
}
";

fn write(app: &Path, path: &str, text: &str) {
    let file = app.join(path);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, text).unwrap();
}

fn with_framework() -> tempfile::TempDir {
    let app = tempfile::tempdir().unwrap();
    write(
        app.path(),
        "vendor/laravel/framework/src/Illuminate/Support/Facades/Facade.php",
        FACADE,
    );
    app
}

fn pairs(aliases: &Aliases) -> Vec<(&str, &str)> {
    aliases
        .iter()
        .map(|(alias, class)| (alias.as_str(), class.as_str()))
        .collect()
}

const DEFAULTS: [(&str, &str); 3] = [
    ("DB", r"Illuminate\Support\Facades\DB"),
    ("Eloquent", r"Illuminate\Database\Eloquent\Model"),
    ("Str", r"Illuminate\Support\Str"),
];

#[test]
fn an_app_without_its_own_aliases_uses_those_of_the_framework() {
    let app = with_framework();
    assert_eq!(pairs(&aliases(app.path())), DEFAULTS);
    write(
        app.path(),
        "config/app.php",
        "<?php\nreturn ['name' => 'x'];\n",
    );
    assert_eq!(pairs(&aliases(app.path())), DEFAULTS);
    // 配列を書かない形。後ろの項目を別名と取り違えない。
    write(
        app.path(),
        "config/app.php",
        "<?php\nreturn [\n    'aliases' => Facade::defaultAliases()->toArray(),\n    'X' => Y::class,\n];\n",
    );
    assert_eq!(pairs(&aliases(app.path())), DEFAULTS);
}

#[test]
fn aliases_of_the_app_are_merged_into_the_defaults() {
    let app = with_framework();
    write(
        app.path(),
        "config/app.php",
        r"<?php
use App\Support\Money as Cash;
use Illuminate\Support\Facades\Facade;
return [
    'providers' => [
        Foo::class,
    ],
    'aliases' => Facade::defaultAliases()->merge([
        'Money' => Cash::class,
        'Str' => \App\Support\Str::class,
    ])->toArray(),
];
",
    );
    assert_eq!(
        pairs(&aliases(app.path())),
        [
            DEFAULTS[0],
            DEFAULTS[1],
            ("Money", r"App\Support\Money"),
            ("Str", r"App\Support\Str"),
        ]
    );
}

#[test]
fn a_full_list_in_the_app_replaces_the_defaults() {
    let app = with_framework();
    write(
        app.path(),
        "config/app.php",
        "<?php\nreturn [\n    'aliases' => [\n        'DB' => Illuminate\\Support\\Facades\\DB::class,\n    ],\n];\n",
    );
    assert_eq!(pairs(&aliases(app.path())), [DEFAULTS[0]]);
}

#[test]
fn packages_add_aliases_unless_they_are_not_discovered() {
    let app = tempfile::tempdir().unwrap();
    let package = |name: &str, extra: Value| json!({"name": name, "extra": extra});
    let alias = |name: &str, class: &str| json!({"laravel": {"aliases": {name: class}}});
    let installed = json!({"packages": [
        package("a/octane", alias("Octane", r"Laravel\Octane\Facades\Octane")),
        package("a/telescope", alias("Telescope", r"Laravel\Telescope\Telescope")),
        // PHP の空の配列は `[]` になる。
        package("a/empty", json!([])),
        package("a/empty-aliases", json!({"laravel": {"aliases": []}})),
        {"name": "a/none"},
        // スタブに、クラスの名前でないものを書かない。
        package("a/odd", alias("Odd {} evil();", r"A\B")),
        package("a/odd2", alias("Odd", "A {} evil();")),
    ]});
    write(
        app.path(),
        "vendor/composer/installed.json",
        &installed.to_string(),
    );
    let manifest = |ignored: &str| json!({"extra": {"laravel": {"dont-discover": [ignored]}}});
    write(
        app.path(),
        "composer.json",
        &manifest("a/telescope").to_string(),
    );
    assert_eq!(
        pairs(&aliases(app.path())),
        [("Octane", r"Laravel\Octane\Facades\Octane")]
    );
    write(app.path(), "composer.json", &manifest("*").to_string());
    assert_eq!(pairs(&aliases(app.path())), []);
}

#[test]
fn a_missing_marker_is_not_an_empty_list() {
    assert_eq!(class_map("<?php\n", "'aliases'", ""), None);
    assert_eq!(
        class_map("'aliases' => [],", "'aliases'", ""),
        Some(Aliases::new())
    );
    assert_eq!(class_map("// 'aliases' => [],", "'aliases'", ""), None);
}

#[test]
fn the_stub_declares_a_class_for_each_alias() {
    let stub = alias_stub(&Aliases::from([("DB".into(), r"A\DB".into())]));
    assert!(stub.starts_with("<?php\n"));
    assert!(stub.ends_with("\nclass DB extends \\A\\DB {}\n"));
}

struct Prepared {
    dir: tempfile::TempDir,
    root: PathBuf,
}

impl Prepared {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir(&root).unwrap();
        Self { dir, root }
    }

    fn user(&self) -> PathBuf {
        self.dir.path().join("user")
    }

    fn run(&self) -> PathBuf {
        let base = self.dir.path().canonicalize().unwrap().join("stubs");
        prepare(&self.root, &self.root, &base, Some(&self.user())).unwrap()
    }

    fn config(&self) -> Value {
        let text = fs::read_to_string(self.run().join("phpactor/phpactor.json")).unwrap();
        serde_json::from_str(&text).unwrap()
    }
}

#[test]
fn additive_stubs_are_reachable_from_the_project() {
    let prepared = Prepared::new();
    let config = prepared.config();
    let model = config["worse_reflection.additive_stubs"][0]
        .as_str()
        .unwrap();
    assert!(model.starts_with("../"), "{model}");
    let model = prepared.root.canonicalize().unwrap().join(model);
    assert_eq!(fs::read_to_string(&model).unwrap(), super::MODEL_STUB);
    // 索引に入れると、本物の Model の代わりに定義として答えてしまう。
    let index = Path::new(config["indexer.stub_paths"][0].as_str().unwrap());
    assert!(!model.canonicalize().unwrap().starts_with(index));
}

#[test]
fn the_config_of_the_user_is_kept() {
    let prepared = Prepared::new();
    write(
        &prepared.user(),
        "phpactor/phpactor.json",
        r#"{"language_server_phpstan.enabled":true,"indexer.stub_paths":["/mine"]}"#,
    );
    write(&prepared.user(), "phpactor/phpactor.yml", "a: b\n");
    let config = prepared.config();
    assert_eq!(config["language_server_phpstan.enabled"], json!(true));
    let stubs = config["indexer.stub_paths"].as_array().unwrap();
    assert_eq!((stubs.len(), &stubs[0]), (2, &json!("/mine")));

    let yaml = prepared.run().join("phpactor/phpactor.yml");
    assert_eq!(fs::read_to_string(&yaml).unwrap(), "a: b\n");
    fs::remove_file(prepared.user().join("phpactor/phpactor.yml")).unwrap();
    prepared.run();
    assert!(!yaml.exists());

    // 読めない設定があっても、スタブは渡す。
    write(&prepared.user(), "phpactor/phpactor.json", "not json");
    assert_eq!(
        prepared.config()["indexer.stub_paths"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn each_project_has_its_own_stubs_and_unchanged_ones_are_not_rewritten() {
    let prepared = Prepared::new();
    let first = prepared.run();
    let stub = first.parent().unwrap().join("index/aliases.php");
    let written = fs::metadata(&stub).unwrap().modified().unwrap();
    assert_eq!(prepared.run(), first);
    assert_eq!(fs::metadata(&stub).unwrap().modified().unwrap(), written);

    let other = Prepared::new();
    assert_ne!(
        other.run().parent().unwrap().file_name(),
        first.parent().unwrap().file_name()
    );
}

#[test]
fn the_launcher_is_written_next_to_the_phar_it_runs() {
    let dir = tempfile::tempdir().unwrap();
    let phar = dir.path().join("phpactor.phar");
    let launcher = write_launcher(&phar).unwrap();
    assert_eq!(launcher, dir.path().join("launcher.php"));
    assert_eq!(fs::read_to_string(&launcher).unwrap(), super::LAUNCHER);
    let written = fs::metadata(&launcher).unwrap().modified().unwrap();
    write_launcher(&phar).unwrap();
    assert_eq!(
        fs::metadata(&launcher).unwrap().modified().unwrap(),
        written
    );
}
