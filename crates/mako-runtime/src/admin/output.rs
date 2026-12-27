use super::{args::Format, Failure};
use serde_json::{json, Value};
use std::{collections::BTreeSet, io::Write};

pub fn envelope(command: &str, result: &Result<Value, Failure>, elapsed_ms: u128) -> Value {
    match result {
        Ok(value) => {
            json!({"schema_version":1,"command":command,"ok":true,"data":value,"elapsed_ms":elapsed_ms})
        }
        Err(error) => json!({"schema_version":1,"command":command,"ok":false,"data":error.data,
            "error":{"code":error.kind,"message":error.message,"exit_code":error.exit},"elapsed_ms":elapsed_ms}),
    }
}
pub fn render(output: &mut dyn Write, format: Format, value: &Value) -> std::io::Result<()> {
    match format {
        Format::Json => {
            serde_json::to_writer_pretty(&mut *output, value)?;
            writeln!(output)
        }
        Format::Jsonl => {
            serde_json::to_writer(&mut *output, value)?;
            writeln!(output)
        }
        Format::Table | Format::Csv | Format::Tsv => {
            let data = value.get("data").unwrap_or(value);
            if let Some(error) = value.get("error") {
                if matches!(format, Format::Table) {
                    writeln!(
                        output,
                        "ERROR {}: {}",
                        cell(&error["code"]),
                        cell(&error["message"])
                    )?;
                }
            }
            if matches!(format, Format::Table) {
                if let Some(object) = data.as_object() {
                    let arrays: Vec<_> = object.iter().filter(|(_, v)| v.is_array()).collect();
                    if arrays.len() > 1 {
                        for (key, value) in object.iter().filter(|(_, v)| !v.is_array()) {
                            writeln!(output, "{key}: {}", cell(value))?;
                        }
                        for (key, array) in arrays {
                            writeln!(output, "{key}:")?;
                            render(output, format, array)?;
                        }
                        return Ok(());
                    }
                }
            }
            let (rows, metadata) = rows(data);
            if matches!(format, Format::Table) {
                if let Some(metadata) = metadata {
                    for (key, value) in metadata {
                        if !value.is_array() {
                            writeln!(output, "{key}: {}", cell(value))?;
                        }
                    }
                }
            }
            let keys: BTreeSet<_> = rows
                .iter()
                .filter_map(|r| r.as_object())
                .flat_map(|m| m.keys().cloned())
                .collect();
            let keys: Vec<_> = if keys.is_empty() {
                vec!["value".to_string()]
            } else {
                keys.into_iter().collect()
            };
            let values: Vec<Vec<String>> = rows
                .iter()
                .map(|row| {
                    keys.iter()
                        .map(|key| {
                            cell(row.get(key).unwrap_or(if key == "value" {
                                row
                            } else {
                                &Value::Null
                            }))
                        })
                        .collect()
                })
                .collect();
            match format {
                Format::Csv | Format::Tsv => {
                    let delimiter = if matches!(format, Format::Csv) {
                        ','
                    } else {
                        '\t'
                    };
                    delimited(output, &keys, delimiter)?;
                    for row in &values {
                        delimited(output, row, delimiter)?;
                    }
                }
                _ => {
                    if rows.is_empty() {
                        return writeln!(output, "(no rows)");
                    }
                    let widths: Vec<_> = keys
                        .iter()
                        .enumerate()
                        .map(|(i, k)| {
                            values
                                .iter()
                                .map(|r| r[i].chars().count())
                                .max()
                                .unwrap_or(0)
                                .max(k.len())
                                .min(100)
                        })
                        .collect();
                    for row in std::iter::once(&keys).chain(values.iter()) {
                        for (i, text) in row.iter().enumerate() {
                            let shown: String = text.chars().take(100).collect();
                            if i != 0 {
                                write!(output, "  ")?;
                            }
                            write!(output, "{shown:width$}", width = widths[i])?;
                        }
                        writeln!(output)?;
                    }
                }
            }
            Ok(())
        }
    }
}
fn rows(data: &Value) -> (Vec<&Value>, Option<&serde_json::Map<String, Value>>) {
    if let Some(array) = data.as_array() {
        return (array.iter().collect(), None);
    }
    if let Some(object) = data.as_object() {
        for key in [
            "endpoints",
            "shards",
            "tables",
            "routes",
            "migrations",
            "receipts",
            "contexts",
            "peers",
        ] {
            if let Some(Value::Array(array)) = object.get(key) {
                return (array.iter().collect(), Some(object));
            }
        }
    }
    (vec![data], None)
}
fn cell(value: &Value) -> String {
    let value = match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        _ => value.to_string(),
    };
    value
        .chars()
        .flat_map(|c| {
            if c.is_control() {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect()
}
fn delimited(output: &mut dyn Write, row: &[String], delimiter: char) -> std::io::Result<()> {
    for (i, value) in row.iter().enumerate() {
        if i != 0 {
            write!(output, "{delimiter}")?;
        }
        if value.contains([delimiter, '"', '\r', '\n']) {
            write!(output, "\"{}\"", value.replace('"', "\"\""))?;
        } else {
            write!(output, "{value}")?;
        }
    }
    writeln!(output)
}

/// Results must never truncate a saved request, profile or script. Exclusive
/// creation also rejects symlinks and hard links to existing inputs.
pub fn create_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            std::io::Error::new(
                error.kind(),
                format!(
                    "output already exists: {}; choose a new filename",
                    path.display()
                ),
            )
        } else {
            error
        }
    })
}
