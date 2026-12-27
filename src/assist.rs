//! 言語サーバーのない言語（Java・Kotlin・C#）の、組み込みの補完と定義へ移動。
//!
//! フル機能の言語サーバーは重く、プログラムを動かす。ここでは、開いているファイルの字句だけから
//! 分かることに絞る。プロジェクトの索引は作らず、型も推論しない（`foo.` の後のメンバーは出さない）。
//! プログラムを動かさないので、制限モードでも、単体のファイルのウィンドウでも使える。

pub mod completion;
pub mod definition;
#[expect(
    dead_code,
    clippy::unused_self,
    reason = "outline is not filled in yet"
)]
pub mod outline;
pub mod vocabulary;

/// 組み込みで扱う言語。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AssistLanguage {
    Java,
    Kotlin,
    CSharp,
}

impl AssistLanguage {
    /// ハイライトの言語の名前（`languages::language_for`）から決める。
    pub fn of(language: &str) -> Option<Self> {
        match language {
            "java" => Some(Self::Java),
            "kotlin" => Some(Self::Kotlin),
            "csharp" => Some(Self::CSharp),
            _ => None,
        }
    }
}
