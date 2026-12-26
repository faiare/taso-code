//! 命令ができなかった理由。

use super::pattern::PatternError;
use super::search::TooSlow;
use crate::localization::{tr, tr_format};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    NotFound,
    /// 検索に時間がかかりすぎる。
    TooSlow,
    Pattern(PatternError),
    NoMark(char),
    UnknownCommand(String),
    /// コマンドに渡せないもの。
    Arguments(String),
    /// 置換に使えないフラグ。
    UnknownFlag(char),
    NoFileName,
    /// 矩形の行が多すぎる。
    TooManyLines,
}

impl From<PatternError> for Message {
    fn from(error: PatternError) -> Self {
        Self::Pattern(error)
    }
}

impl From<TooSlow> for Message {
    fn from(_: TooSlow) -> Self {
        Self::TooSlow
    }
}

impl Message {
    /// 画面に出す文。
    pub fn text(&self) -> String {
        match self {
            Self::NotFound => tr!("見つかりません", "Not found", "찾을 수 없음").to_owned(),
            Self::TooSlow => tr!(
                "時間がかかりすぎるため、途中でやめました",
                "Stopped because it took too long",
                "시간이 너무 오래 걸려 중단했습니다"
            )
            .to_owned(),
            Self::Pattern(PatternError::Invalid) => tr!(
                "正規表現の書き方が正しくありません",
                "The regular expression is not valid",
                "정규식이 올바르지 않습니다"
            )
            .to_owned(),
            Self::Pattern(PatternError::TooComplex) => tr!(
                "正規表現が大きすぎます",
                "The regular expression is too large",
                "정규식이 너무 큽니다"
            )
            .to_owned(),
            Self::NoMark(name) => tr_format!(
                "マーク {name} はありません",
                "There is no mark {name}",
                "{name} 마크가 없습니다"
            ),
            Self::UnknownCommand(command) => tr_format!(
                "使えないコマンドです: {command}",
                "Not a supported command: {command}",
                "지원하지 않는 명령입니다: {command}"
            ),
            Self::Arguments(arguments) => tr_format!(
                "このコマンドには渡せません: {arguments}",
                "This command can't take: {arguments}",
                "이 명령에 전달할 수 없습니다: {arguments}"
            ),
            Self::UnknownFlag(flag) => tr_format!(
                "置換のフラグ {flag} は使えません",
                "The substitute flag {flag} is not supported",
                "치환 플래그 {flag}은(는) 사용할 수 없습니다"
            ),
            Self::NoFileName => tr!(
                "ファイルの名前を指定してください",
                "Enter a file name",
                "파일 이름을 지정하세요"
            )
            .to_owned(),
            Self::TooManyLines => tr!(
                "行が多すぎるため、まとめて入力できません",
                "Too many lines to type in at once",
                "줄이 너무 많아 한꺼번에 입력할 수 없습니다"
            )
            .to_owned(),
            Self::Pattern(PatternError::Unsupported(part)) => tr_format!(
                "正規表現の {part} は使えません",
                "{part} is not supported in regular expressions",
                "정규식에서 {part}은(는) 사용할 수 없습니다"
            ),
        }
    }
}
