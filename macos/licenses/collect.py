"""アプリに組み込んだオープンソースのライセンス文を集めて、標準出力に書く。

macos/bundle.sh が、release のビルドの後に呼ぶ。クレートの分は cargo-about が集め、Cargo の
一覧に出ないもの（Ghostty・Zig・Rust の標準ライブラリ・アイコン・配色）をここで足す。
本文の見つからないものがあれば、欠けたまま配らないように失敗する。
"""

import html
import json
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
TEXTS = HERE / "texts"
ROOT = HERE.parent.parent

# このリポジトリのクレート。アプリと同じライセンス。
OWN_CRATES = {"taso-code", "tree-sitter-blade", "tree-sitter-tokens"}

# パッケージに本文が入っていないクレートと、上流のリポジトリから写した本文（texts/）。
MISSING_TEXTS = {
    "block2": "objc2",
    "objc-sys": "objc2",
    "objc2": "objc2",
    "objc2-app-kit": "objc2",
    "objc2-encode": "objc2",
    "objc2-foundation": "objc2",
    "rust-i18n-macro": "rust-i18n",
    "rust-i18n-support": "rust-i18n",
    "seahash": "seahash",
    "taffy": "taffy",
    "tree-sitter-bash": "tree-sitter-2017",
    "tree-sitter-css": "tree-sitter-css",
    "tree-sitter-diff": "tree-sitter-diff",
    "tree-sitter-go": "tree-sitter-2014",
    "tree-sitter-html": "tree-sitter-2014",
    "tree-sitter-javascript": "tree-sitter-2014",
    "tree-sitter-json": "tree-sitter-2014",
    "tree-sitter-make": "tree-sitter-make",
    "tree-sitter-md": "tree-sitter-md",
    "tree-sitter-properties": "tree-sitter-xml",
    "tree-sitter-python": "tree-sitter-python",
    "tree-sitter-toml-ng": "tree-sitter-toml-ng",
    "tree-sitter-typescript": "tree-sitter-2017",
    "tree-sitter-xml": "tree-sitter-xml",
}

# クレートでないもの。
OTHERS = {
    "Zig standard library and compiler runtime": "zig",
    "GitHub color scheme (primer/primitives)": "primer",
    "Gruvbox color scheme (morhetz/gruvbox)": "gruvbox",
    "Everforest color scheme (sainnhe/everforest)": "everforest",
}


class Notices:
    """本文ごとの、それを使うもの。空白の違いだけの本文は 1 つにまとめる。"""

    def __init__(self):
        self.entries = {}

    def add(self, user, text):
        key = " ".join(text.split())
        if not key:
            sys.exit(f"{user} のライセンスの本文が空です")
        users, _ = self.entries.setdefault(key, (set(), text.strip("\n").rstrip()))
        users.add(user)

    def write(self, out):
        entries = sorted(
            (sorted(users, key=str.lower), text) for users, text in self.entries.values()
        )
        for users, text in entries:
            out.write("=" * 80 + "\n")
            out.writelines(f"{user}\n" for user in users)
            out.write("-" * 80 + "\n\n" + text + "\n\n")


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE).stdout.decode()


def license_files(directory):
    files = sorted(
        file
        for file in directory.iterdir()
        if file.is_file() and re.match(r"licen[sc]e|copying|notice", file.name, re.IGNORECASE)
    )
    return [file.read_text(encoding="utf-8") for file in files]


def add_crates(notices):
    try:
        output = run(
            "cargo", "about", "generate", "--format", "json", "--locked", "--fail",
            "--config", str(HERE / "about.toml"),
        )
    except subprocess.CalledProcessError:
        sys.exit(
            "cargo about が失敗しました。入っていなければ、次で入れてください:\n"
            "  cargo install cargo-about --version 0.9.3 --locked --features cli"
        )
    for license in json.loads(output)["licenses"]:
        for used in license["used_by"]:
            crate = used["crate"]
            name = crate["name"]
            if name in OWN_CRATES:
                continue
            user = f"{name} {crate['version']}"
            directory = Path(crate["manifest_path"]).parent
            if name == "gpui-kit-assets":
                icons = (directory / "LICENSE-LUCIDE").read_text(encoding="utf-8")
                notices.add("Lucide icons", icons)
            # source_path がなければ、パッケージの中に見つからず、cargo-about がひな型で補った本文。
            # Apache-2.0 の本文は誰のものでも同じだが、ほかは著作権表示が抜けている。
            if license.get("source_path") or license["id"] == "Apache-2.0":
                notices.add(user, license["text"])
            elif texts := license_files(directory):
                for text in texts:
                    notices.add(user, text)
            elif name in MISSING_TEXTS:
                notices.add(user, own_text(MISSING_TEXTS[name]))
            else:
                sys.exit(
                    f"{user}（{license['id']}）のパッケージに、ライセンスの本文がありません。"
                    "上流のものを macos/licenses/texts に置き、MISSING_TEXTS に足してください"
                )


def own_text(name):
    return (TEXTS / f"{name}.txt").read_text(encoding="utf-8")


def ghostty_source():
    """いまの release のビルドが使った、libghostty-vt のソース。"""
    # ビルドは済んでいるので、場所を尋ねるだけ。
    output = run("cargo", "build", "--release", "--locked", "--message-format=json")
    for line in output.splitlines():
        message = json.loads(line)
        if message["reason"] == "build-script-executed" and "libghostty-vt-sys" in message["package_id"]:
            sources = list(Path(message["out_dir"]).glob("src/libghostty-vt-*"))
            if len(sources) == 1:
                return sources[0]
    sys.exit("libghostty-vt のソースが見つかりません")


def add_ghostty(notices):
    source = ghostty_source()
    notices.add("Ghostty (libghostty-vt)", (source / "LICENSE").read_text(encoding="utf-8"))
    report = json.loads((source / "deps/libghostty-vt-third-party.json").read_text())
    for package in report["third_party"]:
        if package["use"] != "linked":
            continue
        directory = source / (package.get("path") or f"zig-pkg/{package['hash']}")
        texts = license_files(directory)
        if not texts:
            sys.exit(f"Ghostty の {package['name']} に、ライセンスの本文がありません")
        for text in texts:
            notices.add(f"{package['name']} {package['version']} (in libghostty-vt)", text)


def add_rust(notices):
    """標準ライブラリ。ツールチェーンに付いてくる著作権表示から、中身の本文を取り出す。"""
    page = Path(run("rustc", "--print", "sysroot").strip(), "share/doc/rust/COPYRIGHT-library.html")
    in_tree, separator, crates = page.read_text(encoding="utf-8").partition(
        '<h2 id="out-of-tree-dependencies">'
    )
    if not separator:
        sys.exit(f"{page} の書式が変わっています")
    notices.add("Rust standard library", plain(in_tree.partition("<body")[2].partition(">")[2]))
    # Apache-2.0 か MIT を選べる。MIT の本文は著作権者が空欄のひな型なので、Apache-2.0 を使う。
    for name in ("Apache-2.0", "Unicode-3.0", "LLVM-exception"):
        text = (page.parent / f"licenses/{name}.txt").read_text(encoding="utf-8")
        notices.add("Rust standard library", text)
    for crate in crates.split("<h3>")[1:]:
        title = plain(crate.partition("</h3>")[0]).removeprefix("📦").strip()
        for text in re.findall(r"<pre>(.*?)</pre>", crate, re.DOTALL):
            notices.add(f"{title} (in the Rust standard library)", html.unescape(text))


def plain(page):
    text = html.unescape(re.sub(r"<[^>]+>", "", page))
    lines = (line.strip() for line in text.splitlines())
    return re.sub(r"\n{3,}", "\n\n", "\n".join(lines)).strip()


def main():
    notices = Notices()
    add_crates(notices)
    add_ghostty(notices)
    add_rust(notices)
    for user, name in OTHERS.items():
        notices.add(user, own_text(name))
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stdout.write(
        "Taso Code includes the following open source software.\n"
        "Each section lists the software, followed by its license.\n\n"
    )
    notices.write(sys.stdout)


main()
