//! 画面のテストで使う言語。アダプタは、ソースの行を順に「実行」するスクリプト。

use anyhow::Result;
use serde_json::json;

use super::{Field, Input, Language, Setup, Text, argument};
use crate::debugger::process::Transport;
use crate::debugger::session::{Plan, StartRequest};

pub struct Fake;

static FIELDS: &[Field] = &[Field {
    key: "program",
    label: || "Program",
    hint: None,
    placeholder: || "",
    input: Input::Line,
    when: None,
}];

impl Language for Fake {
    fn id(&self) -> &'static str {
        "fake"
    }

    fn name(&self) -> Text {
        || "Fake"
    }

    fn file_types(&self) -> &'static [&'static str] {
        &["rust"]
    }

    fn fields(&self) -> &'static [Field] {
        FIELDS
    }

    fn prepare(&self, setup: &Setup) -> Result<Plan> {
        let source = setup.required_path(&FIELDS[0])?;
        let script = include_str!("fake/adapter.py");
        let args = vec!["-c".into(), script.into(), argument(&source)?];
        Ok(Plan {
            adapter: setup.adapter(setup.program("python3")?, args, Transport::Stdio),
            adapter_id: "fake".into(),
            request: StartRequest::Launch,
            arguments: json!({}),
            passing_stops: &[],
        })
    }
}
