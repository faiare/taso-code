//! フォーマッタの選び方と実行、`.editorconfig`。

mod editorconfig;
mod find;
mod run;

use std::fs;
use std::path::Path;

/// `root` の下の `relative` に、親ディレクトリを作って書く。
fn write(root: &Path, relative: &str, contents: &str) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}
