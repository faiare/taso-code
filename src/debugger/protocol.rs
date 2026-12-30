//! 使う分だけの DAP の型。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// アダプタのできること。
#[expect(
    clippy::struct_excessive_bools,
    reason = "DAP の Capabilities の形に合わせる"
)]
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub supports_configuration_done_request: bool,
    pub supports_conditional_breakpoints: bool,
    pub supports_hit_conditional_breakpoints: bool,
    pub supports_log_points: bool,
    pub supports_evaluate_for_hovers: bool,
    pub exception_breakpoint_filters: Vec<ExceptionFilter>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ExceptionFilter {
    pub filter: String,
    #[serde(default)]
    pub default: bool,
}

/// 行に置くブレークポイント。行は 1 から数える。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceBreakpoint {
    pub line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hit_condition: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_message: Option<String>,
}

/// ブレークポイントについての、アダプタの答え。
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ReportedBreakpoint {
    pub id: Option<i64>,
    pub verified: bool,
    pub message: Option<String>,
    /// 実際に止まる行。
    pub line: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ThreadInfo {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Source {
    pub name: Option<String>,
    pub path: Option<PathBuf>,
    /// 0 でなければ、中身はディスクでなくアダプタが持つ。
    #[serde(rename = "sourceReference")]
    pub reference: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub source: Option<Source>,
    /// 1 から数える。
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub name: String,
    pub variables_reference: i64,
    /// 取るのに時間がかかる。頼まれるまで取らない。
    #[serde(default)]
    pub expensive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// 0 でなければ、中を開ける。
    #[serde(default)]
    pub variables_reference: i64,
}

/// 式を評価した結果。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Evaluated {
    pub result: String,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub variables_reference: i64,
}
