fn main() {
    let sources = ["src/parser.c", "src/scanner.c", "src/stream.c"];
    cc::Build::new()
        .std("c11")
        .include("src")
        .files(sources)
        // 生成された `parser.c` の、使わない変数。
        .flag_if_supported("-Wno-unused-but-set-variable")
        .compile("tree-sitter-tokens");
    for source in sources {
        println!("cargo:rerun-if-changed={source}");
    }
}
