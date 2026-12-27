//! Compatibility for the positional interface shipped before the command tree.
use super::Failure;
use serde_json::Value;
use std::io::Write;
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Style {
    None,
    Json,
    Migration,
    Checkpoint,
}
pub fn normalize(mut args: Vec<String>) -> (Vec<String>, Style) {
    let mut globals = Vec::new();
    if let Some(i) = args.iter().position(|a| a == "--cluster") {
        if i + 1 < args.len() {
            globals.extend(args.drain(i..=i + 1));
        }
    }
    let a = &args[1..];
    let mut command = Vec::<String>::new();
    let style = match a.first().map(String::as_str) {
        Some("registry") if a.len() == 2 => {
            command.extend(["shard".into(), "list".into()]);
            Style::Json
        }
        Some("membership") if a.len() == 3 => {
            command.extend(["request".into(), "apply".into(), a[2].clone()]);
            Style::Json
        }
        Some("replicas") if a.len() == 3 => {
            command.extend(["replica".into(), "list".into(), a[2].clone()]);
            Style::Json
        }
        Some("begin") if a.len() == 9 => {
            command.extend(["migration".into(), "begin".into()]);
            command.extend_from_slice(&a[4..]);
            command.extend(["--request-id".into(), format!("{}:{}", a[2], a[3])]);
            Style::Migration
        }
        Some("poll" | "abort") if a.len() == 4 => {
            command.extend([
                "migration".into(),
                if a[0] == "poll" { "poll" } else { "abort" }.into(),
                format!("{}:{}", a[2], a[3]),
            ]);
            Style::Migration
        }
        Some("checkpoint") if a.len() == 3 && a[1].contains(':') => {
            command.extend([
                "checkpoint".into(),
                "shard".into(),
                a[2].clone(),
                "--address".into(),
                a[1].clone(),
            ]);
            Style::Checkpoint
        }
        _ => {
            args.extend(globals);
            return (args, Style::None);
        }
    };
    let mut converted = vec![args[0].clone()];
    if style != Style::Checkpoint {
        converted.extend(["--endpoint".into(), a[1].clone()]);
    }
    converted.extend(globals);
    converted.extend(command);
    (converted, style)
}
pub fn render(
    writer: &mut dyn Write,
    style: Style,
    result: &Result<Value, Failure>,
) -> std::io::Result<()> {
    let Ok(value) = result else {
        return Ok(());
    };
    match style {
        Style::Json => {
            serde_json::to_writer_pretty(&mut *writer, value)?;
            writeln!(writer)
        }
        Style::Migration => writeln!(
            writer,
            "nonce={}:{} generation={} outcome={}",
            value["client"],
            value["sequence"],
            value["generation"],
            value["outcome"].as_str().unwrap_or("pending")
        ),
        Style::Checkpoint => writeln!(
            writer,
            "owner={} checkpoint={} term={}",
            value["owner"], value["index"], value["term"]
        ),
        Style::None => Ok(()),
    }
}
