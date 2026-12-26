//! 見張りを引き受けたサーバー（`ServerKind::registers_watchers`）に知らせる、プロジェクトの
//! ファイルの変更。
//!
//! rust-analyzer に自分で見張らせると、ディレクトリを 1 つずつ見張り、数が多いプロジェクトでは
//! 準備に数十秒かかる。そこで見張りを引き受け、サーバーの登録した見張り（[`Registrations`]）に
//! 合うものをこちらから知らせる。
//!
//! 見張りの知らせには、移したディレクトリのパスしか入らないことがある。サーバーはファイルごとに
//! 頼んでくるので、ディレクトリは中のファイルに直す。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use lsp_types::{FileChangeType, FileEvent, RegistrationParams, UnregistrationParams};

use super::watch_registrations::Registrations;
use super::{ServerKind, php_files, uri};
use crate::file_watcher::FileChanges;

/// 1 つのサーバーに知らせるファイル。ディスクを読むので、バックグラウンドで使う。
pub struct WatchedFiles {
    kind: ServerKind,
    root: PathBuf,
    /// サーバーの登録した見張り。登録してくるまでは `None` で、サーバーごとに決めたものを知らせる。
    registrations: Option<Registrations>,
    /// 前にあったファイル。要るサーバーだけが持つ（[`Self::needs_known`]）。
    known: Option<BTreeSet<PathBuf>>,
}

impl WatchedFiles {
    pub fn new(kind: ServerKind, root: PathBuf) -> Self {
        let mut files = Self {
            kind,
            root,
            registrations: None,
            known: None,
        };
        files.list();
        files
    }

    pub fn register(&mut self, params: RegistrationParams) {
        let is_first = self.registrations.is_none();
        let registrations = self
            .registrations
            .get_or_insert_with(|| Registrations::new(self.root.clone()));
        if registrations.register(params) {
            self.list();
        } else if is_first {
            // ほかの機能の登録だけだった。
            self.registrations = None;
        }
    }

    pub fn unregister(&mut self, params: UnregistrationParams) {
        if let Some(registrations) = &mut self.registrations
            && registrations.unregister(params)
        {
            self.list();
        }
    }

    /// 一覧を作り直す。
    fn list(&mut self) {
        self.known = self.needs_known().then(|| self.files_in(&self.root));
    }

    /// 前にあったファイルの一覧が要るか。
    ///
    /// rust-analyzer と gopls は、消えたディレクトリの中のファイルを 1 つずつ知らせないと気づかない。
    /// php-taso-lsp はディレクトリの削除も頼んでくるので、`vendor` の数万のパスを持たずに済ませる。
    fn needs_known(&self) -> bool {
        matches!(self.kind, ServerKind::RustAnalyzer | ServerKind::Gopls)
            || self
                .registrations
                .as_ref()
                .is_some_and(Registrations::tells_creation_from_change)
    }

    /// `changes` を一覧に反映して、サーバーに知らせる形にする。
    pub fn update(&mut self, changes: &FileChanges) -> Vec<FileEvent> {
        if self.kind == ServerKind::Php && self.registrations.is_none() {
            return changes
                .paths()
                .iter()
                .filter_map(|path| php_files::file_event(path, &self.root))
                .collect();
        }
        let mut reported = BTreeSet::new();
        if changes.needs_rescan() {
            reported.append(&mut self.files_changed_in(&self.root));
        }
        for path in changes.paths() {
            if self.ignores(path) {
                continue;
            }
            if self.watches(path) {
                reported.insert(path.clone());
            }
            reported.append(&mut self.files_changed_in(path));
        }
        reported
            .into_iter()
            .filter_map(|path| {
                let change = self.change_of(&path);
                if let Some(registrations) = &self.registrations
                    && !registrations.wants(&path, change)
                {
                    return None;
                }
                Some(FileEvent::new(uri::from_path(&path)?, change))
            })
            .collect()
    }

    /// `path` に起きたことを、いまのディスクと一覧から決め、一覧に反映する。一覧がなければ、
    /// 作られたファイルも変わったことにする。
    fn change_of(&mut self, path: &Path) -> FileChangeType {
        match fs::metadata(path) {
            Err(_) => {
                if let Some(known) = &mut self.known {
                    known.remove(path);
                }
                FileChangeType::DELETED
            }
            Ok(found) if found.is_dir() => FileChangeType::CREATED,
            Ok(_) => {
                let known = self.known.as_mut();
                if known.is_some_and(|known| known.insert(path.to_path_buf())) {
                    FileChangeType::CREATED
                } else {
                    FileChangeType::CHANGED
                }
            }
        }
    }

    /// サーバーに関わる種類のファイルか。
    fn watches(&self, path: &Path) -> bool {
        match &self.registrations {
            Some(registrations) => registrations.watches(path),
            None => self.kind == ServerKind::RustAnalyzer && is_read_by_rust_analyzer(path),
        }
    }

    /// サーバーの求めによらず、知らせないパスか。
    fn ignores(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return true;
        };
        if self.registrations.is_none() {
            return is_ignored(path, &self.root);
        }
        // Git を使うたびに一時的なファイルが作られて消え、すべての削除を頼むサーバー
        // （php-taso-lsp）が、そのたびに索引を調べてしまう。
        relative.iter().any(|name| name == ".git")
    }

    /// `dir` の中に、前にあったファイルと、いまあるファイル。
    fn files_changed_in(&self, dir: &Path) -> BTreeSet<PathBuf> {
        let mut files = if self.is_walked(dir) {
            self.files_in(dir)
        } else {
            BTreeSet::new()
        };
        if let Some(known) = &self.known {
            files.extend(
                known
                    .range(dir.to_path_buf()..)
                    .take_while(|path| path.starts_with(dir))
                    .cloned(),
            );
        }
        files
    }

    /// 中を調べるディレクトリか。途中に [`is_skipped`] のものがあれば調べない。
    fn is_walked(&self, dir: &Path) -> bool {
        dir.is_dir()
            && dir
                .ancestors()
                .take_while(|dir| *dir != self.root)
                .all(|dir| !is_skipped(dir))
    }

    /// `dir` の中の、サーバーに関わるファイル。
    /// ディレクトリへのシンボリックリンクはたどらない（循環しうるため）。
    fn files_in(&self, dir: &Path) -> BTreeSet<PathBuf> {
        // すべての削除だけを頼むサーバー（php-taso-lsp）のために、いまあるファイルをすべて集めない。
        // 一覧を持つなら、後で消えたことを知らせるものも入れる。
        let lists_deleted = self.needs_known();
        let is_listed = |path: &Path| match &self.registrations {
            Some(registrations) if !lists_deleted => {
                registrations.wants(path, FileChangeType::CREATED)
                    || registrations.wants(path, FileChangeType::CHANGED)
            }
            _ => self.watches(path),
        };
        let mut files = BTreeSet::new();
        let mut dirs = vec![dir.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    if !is_skipped(&path) {
                        dirs.push(path);
                    }
                } else if is_listed(&path) {
                    files.insert(path);
                }
            }
        }
        files
    }
}

/// 数が多く、ソースのないことが多いので、中を調べないディレクトリか。中のファイルが 1 つずつ
/// 変われば、登録したサーバーには知らせる。
fn is_skipped(dir: &Path) -> bool {
    is_hidden(dir) || dir.ends_with("node_modules") || is_build_output(dir)
}

/// rust-analyzer が読む種類のファイルか。見張りを登録してくる（プロジェクトを読み込む）まで使う。
fn is_read_by_rust_analyzer(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "rs" || extension == "md")
        || path.file_name().is_some_and(|name| {
            ["Cargo.toml", "Cargo.lock", "rust-analyzer.toml"]
                .iter()
                .any(|read| name == *read)
        })
}

/// 登録してくるまでの rust-analyzer に、知らせなくてよいパスか。隠しディレクトリの中と、
/// ビルドの出力（ビルドスクリプトが作ったソースは除く）。
fn is_ignored(path: &Path, root: &Path) -> bool {
    let Ok(relative) = path.strip_prefix(root) else {
        return true;
    };
    let mut dir = root.to_path_buf();
    let mut parts = relative.components();
    while let Some(part) = parts.next() {
        dir.push(part);
        if is_hidden(&dir) {
            return true;
        }
        if is_build_output(&dir) {
            let generated = parts
                .skip_while(|part| part.as_os_str() != "build")
                .any(|part| part.as_os_str() == "out");
            return !(generated && is_read_by_rust_analyzer(path));
        }
    }
    false
}

fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

/// cargo の出力先か。同じ名前のモジュールのディレクトリと、`Cargo.toml` の隣かで見分ける。
fn is_build_output(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| name == "target")
        && dir.with_file_name("Cargo.toml").is_file()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn write(root: &Path, path: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "").unwrap();
    }

    fn project(files: &[&str]) -> (tempfile::TempDir, PathBuf, WatchedFiles) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        for file in files {
            write(&root, file);
        }
        let files = WatchedFiles::new(ServerKind::RustAnalyzer, root.clone());
        (dir, root, files)
    }

    fn update(files: &mut WatchedFiles, changes: &FileChanges) -> Vec<(String, FileChangeType)> {
        let root = uri::from_path(&files.root).unwrap();
        files
            .update(changes)
            .into_iter()
            .map(|event| {
                let path = event.uri.as_str().strip_prefix(root.as_str()).unwrap();
                (path.trim_start_matches('/').to_owned(), event.typ)
            })
            .collect()
    }

    fn changed(root: &Path, paths: &[&str]) -> FileChanges {
        FileChanges::of(paths.iter().map(|path| root.join(path)))
    }

    fn rescan(root: &Path) -> FileChanges {
        let changes = FileChanges::of((0..3_000).map(|ix| root.join(format!("{ix}"))));
        assert!(changes.needs_rescan());
        changes
    }

    #[test]
    fn only_files_that_rust_analyzer_reads_are_reported() {
        let (_dir, root, mut files) = project(&[
            "Cargo.toml",
            "Cargo.lock",
            "README.md",
            "src/main.rs",
            "src/target/mod.rs",
            "src/logo.png",
            "target/debug/build/a/out/generated.rs",
            "target/debug/a.rs",
            ".git/a.rs",
            ".claude/worktrees/a/src/main.rs",
        ]);
        write(&root, "src/new.rs");
        fs::remove_file(root.join("README.md")).unwrap();

        let sent = update(
            &mut files,
            &changed(
                &root,
                &[
                    "Cargo.toml",
                    "Cargo.lock",
                    "README.md",
                    "src/main.rs",
                    "src/new.rs",
                    "src/target/mod.rs",
                    "src/logo.png",
                    "target",
                    "target/debug/build/a/out/generated.rs",
                    "target/debug/a.rs",
                    ".git/a.rs",
                    ".claude/worktrees/a/src/main.rs",
                    "/outside.rs",
                ],
            ),
        );

        let sent: Vec<_> = sent
            .iter()
            .map(|(path, typ)| (path.as_str(), *typ))
            .collect();
        assert_eq!(
            sent,
            [
                ("Cargo.lock", FileChangeType::CHANGED),
                ("Cargo.toml", FileChangeType::CHANGED),
                ("README.md", FileChangeType::DELETED),
                ("src/main.rs", FileChangeType::CHANGED),
                ("src/new.rs", FileChangeType::CREATED),
                ("src/target/mod.rs", FileChangeType::CHANGED),
                (
                    "target/debug/build/a/out/generated.rs",
                    FileChangeType::CREATED
                ),
            ]
        );
    }

    #[test]
    fn a_moved_directory_is_reported_as_the_files_in_it() {
        let (_dir, root, mut files) = project(&["Cargo.toml", "src/old/a.rs", "src/older.rs"]);
        fs::rename(root.join("src/old"), root.join("src/new")).unwrap();

        assert_eq!(
            update(&mut files, &changed(&root, &["src/old", "src/new"])),
            [
                ("src/new/a.rs".to_owned(), FileChangeType::CREATED),
                ("src/old/a.rs".to_owned(), FileChangeType::DELETED),
            ]
        );
        // 移動した先も覚えている。
        fs::remove_dir_all(root.join("src/new")).unwrap();
        assert_eq!(
            update(&mut files, &changed(&root, &["src/new"])),
            [("src/new/a.rs".to_owned(), FileChangeType::DELETED)]
        );
    }

    #[test]
    fn every_file_is_reported_when_the_changes_are_unknown() {
        let (_dir, root, mut files) = project(&[
            "Cargo.toml",
            "src/gone.rs",
            "src/main.rs",
            "target/debug/a.rs",
            "node_modules/a/README.md",
        ]);
        fs::remove_file(root.join("src/gone.rs")).unwrap();
        write(&root, "src/new.rs");

        assert_eq!(
            update(&mut files, &rescan(&root)),
            [
                ("Cargo.toml".to_owned(), FileChangeType::CHANGED),
                ("src/gone.rs".to_owned(), FileChangeType::DELETED),
                ("src/main.rs".to_owned(), FileChangeType::CHANGED),
                ("src/new.rs".to_owned(), FileChangeType::CREATED),
            ]
        );
    }
    fn register(files: &mut WatchedFiles, watchers: &Value) {
        files.register(
            serde_json::from_value(json!({"registrations": [{
                "id": "watch",
                "method": "workspace/didChangeWatchedFiles",
                "registerOptions": {"watchers": watchers},
            }]}))
            .unwrap(),
        );
    }

    /// php-taso-lsp の登録する見張り。
    fn php_watchers() -> Value {
        json!([
            {"globPattern": "**/*.php"},
            {"globPattern": "**/database/schema/*-schema.{sql,dump}"},
            {"globPattern": "**", "kind": 4},
        ])
    }

    fn php_project(files: &[&str], watchers: &Value) -> (tempfile::TempDir, PathBuf, WatchedFiles) {
        let (dir, root, _) = project(files);
        let mut files = WatchedFiles::new(ServerKind::Php, root.clone());
        register(&mut files, watchers);
        (dir, root, files)
    }

    #[test]
    fn a_php_server_is_told_what_it_registered_except_the_inside_of_git() {
        let (_dir, root, mut files) = php_project(
            &[
                "app/User.php",
                "app/notes.txt",
                "database/schema/mysql-schema.sql",
                "storage/framework/views/a.php",
                "node_modules/a/b.php",
                ".git/hooks/a.php",
            ],
            &php_watchers(),
        );
        assert!(files.known.is_none(), "vendor の一覧を持たない");

        let sent = update(
            &mut files,
            &changed(
                &root,
                &[
                    "app/User.php",
                    "app/notes.txt",
                    "app/gone.txt",
                    "database/schema/mysql-schema.sql",
                    "storage/framework/views/a.php",
                    "node_modules/a/b.php",
                    ".git/hooks/a.php",
                    ".git/index.lock",
                    "/outside.php",
                ],
            ),
        );

        assert_eq!(
            sent,
            [
                ("app/User.php", FileChangeType::CHANGED),
                ("app/gone.txt", FileChangeType::DELETED),
                ("database/schema/mysql-schema.sql", FileChangeType::CHANGED),
                ("node_modules/a/b.php", FileChangeType::CHANGED),
                ("storage/framework/views/a.php", FileChangeType::CHANGED),
            ]
            .map(|(path, typ)| (path.to_owned(), typ))
        );
    }

    #[test]
    fn a_moved_directory_is_told_as_a_deletion_and_the_registered_files_in_it() {
        let (_dir, root, mut files) = php_project(
            &[
                "src/A.php",
                "src/b/B.php",
                "src/c.txt",
                "src/node_modules/d.php",
                "src/.hidden.php",
            ],
            &php_watchers(),
        );
        fs::rename(root.join("src"), root.join("domain")).unwrap();

        assert_eq!(
            update(&mut files, &changed(&root, &["src", "domain"])),
            [
                ("domain/.hidden.php".to_owned(), FileChangeType::CHANGED),
                ("domain/A.php".to_owned(), FileChangeType::CHANGED),
                ("domain/b/B.php".to_owned(), FileChangeType::CHANGED),
                ("src".to_owned(), FileChangeType::DELETED),
            ]
        );
    }

    #[test]
    fn creations_are_told_from_changes_when_only_one_of_them_is_registered() {
        let (_dir, root, mut files) = php_project(
            &["old.php", "old.txt"],
            &json!([
                {"globPattern": "*.php", "kind": 1},
                {"globPattern": "*.txt", "kind": 2},
            ]),
        );
        write(&root, "new.php");
        write(&root, "new.txt");
        let all = changed(&root, &["old.php", "old.txt", "new.php", "new.txt"]);

        assert_eq!(
            update(&mut files, &all),
            [
                ("new.php".to_owned(), FileChangeType::CREATED),
                ("old.txt".to_owned(), FileChangeType::CHANGED),
            ]
        );
        // 作られたことは、もう知らせた。
        assert_eq!(
            update(&mut files, &all),
            [
                ("new.txt".to_owned(), FileChangeType::CHANGED),
                ("old.txt".to_owned(), FileChangeType::CHANGED),
            ]
        );
    }

    #[test]
    fn nothing_is_told_after_the_registration_is_removed() {
        let (_dir, root, mut files) = php_project(&["a.php"], &php_watchers());
        files.unregister(
            serde_json::from_value(json!({"unregisterations": [{
                "id": "watch",
                "method": "workspace/didChangeWatchedFiles",
            }]}))
            .unwrap(),
        );
        assert_eq!(update(&mut files, &changed(&root, &["a.php"])), []);
    }

    #[test]
    fn a_registration_of_another_capability_keeps_what_is_told_without_one() {
        let (_dir, root, mut files) = project(&["src/main.rs"]);
        files.register(
            serde_json::from_value(json!({"registrations": [
                {"id": "save", "method": "textDocument/didSave"}
            ]}))
            .unwrap(),
        );
        assert_eq!(
            update(&mut files, &changed(&root, &["src/main.rs"])),
            [("src/main.rs".to_owned(), FileChangeType::CHANGED)]
        );
    }

    #[test]
    fn rust_analyzer_is_told_what_it_registered_for_each_crate() {
        let (_dir, root, mut files) = project(&[
            "a/src/lib.rs",
            "a/build.json",
            "b/src/lib.rs",
            ".claude/a.rs",
        ]);
        let uri = |path: &str| {
            uri::from_path(&root.join(path))
                .unwrap()
                .as_str()
                .to_owned()
        };
        register(
            &mut files,
            &json!([
                {"globPattern": {"baseUri": uri("a"), "pattern": "**/*.rs"}},
                {"globPattern": root.join("a/build.json")},
                {"globPattern": {"baseUri": uri(".claude"), "pattern": "**/*.rs"}},
            ]),
        );

        assert_eq!(
            update(
                &mut files,
                &changed(
                    &root,
                    &[
                        "a/src/lib.rs",
                        "a/build.json",
                        "b/src/lib.rs",
                        ".claude/a.rs"
                    ]
                )
            ),
            [
                // 隠しディレクトリは調べないので、初めて見たことになる。
                (".claude/a.rs".to_owned(), FileChangeType::CREATED),
                ("a/build.json".to_owned(), FileChangeType::CHANGED),
                ("a/src/lib.rs".to_owned(), FileChangeType::CHANGED),
            ]
        );
        // 消えたディレクトリは、中のファイルごとに知らせる。
        fs::remove_dir_all(root.join("a")).unwrap();
        assert_eq!(
            update(&mut files, &changed(&root, &["a"])),
            [
                ("a/build.json".to_owned(), FileChangeType::DELETED),
                ("a/src/lib.rs".to_owned(), FileChangeType::DELETED),
            ]
        );
    }

    #[test]
    fn gopls_is_told_each_file_of_a_removed_directory() {
        let (_dir, root, _) = project(&["go.mod", "pkg/a.go", "pkg/sub/b.go", "pkg/notes.txt"]);
        let mut files = WatchedFiles::new(ServerKind::Gopls, root.clone());
        register(
            &mut files,
            &json!([{"globPattern": "**/*.{go,mod,sum,work}"}]),
        );
        fs::remove_dir_all(root.join("pkg")).unwrap();

        assert_eq!(
            update(&mut files, &changed(&root, &["pkg"])),
            [
                ("pkg/a.go".to_owned(), FileChangeType::DELETED),
                ("pkg/sub/b.go".to_owned(), FileChangeType::DELETED),
            ]
        );
    }

    #[test]
    fn only_rust_analyzer_is_told_about_rust_files_before_it_registers() {
        let (_dir, root, _) = project(&["src/main.rs", "README.md"]);
        for kind in [
            ServerKind::Gopls,
            ServerKind::Ty,
            ServerKind::Terraform,
            ServerKind::SourceKit,
        ] {
            let mut files = WatchedFiles::new(kind, root.clone());
            assert_eq!(
                update(&mut files, &changed(&root, &["src/main.rs", "README.md"])),
                [],
                "{kind:?}"
            );
        }
    }
}
