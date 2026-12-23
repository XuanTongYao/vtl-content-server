use super::{Cache, Files, Glob, matches_any};
use anyhow::{Context, Result, ensure};
use std::fmt::Write;
use toml::Value;

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Datetime(dt) if dt.date.is_none() => "local time",
        Value::Datetime(dt) if dt.time.is_none() => "local date",
        Value::Datetime(dt) if dt.offset.is_none() => "local datetime",
        Value::Datetime(_) => "offset datetime",
        _ => value.type_str(),
    }
}

fn check(sample: &Value, actual: &Value, path: &mut String) -> Result<()> {
    let parent = path.len();
    match (sample, actual) {
        (Value::Table(fields), Value::Table(table)) => {
            for (key, expected) in fields {
                write!(path, "[{key:?}]")?;
                let value = table
                    .get(key)
                    .with_context(|| format!("{path}: missing key"))?;
                check(expected, value, path)?;
                path.truncate(parent);
            }
            if table.len() > fields.len() {
                for key in table.keys() {
                    ensure!(fields.contains_key(key), "{path}[{key:?}]: unexpected key");
                }
            }
        }
        (Value::Array(items), Value::Array(values)) => {
            // The package schema requires exactly one sample at every array level.
            for (i, value) in values.iter().enumerate() {
                write!(path, "[{i}]")?;
                check(&items[0], value, path)?;
                path.truncate(parent);
            }
        }
        _ => {
            let expected = kind(sample);
            let found = kind(actual);
            ensure!(
                expected == found,
                "{path}: expected {expected}, got {found}"
            );
        }
    }
    Ok(())
}

pub(super) fn validate(
    files: &Files,
    cache: &Cache,
    patterns: &[Glob],
    sample: &Value,
) -> Result<()> {
    for (path, file) in files {
        if path.ends_with(".toml") && matches_any(path, patterns) {
            file.parse_toml(cache)
                .and_then(|value| check(sample, &value, &mut String::from("$")))
                .with_context(|| format!("validate_toml {path}"))?;
        }
    }
    Ok(())
}
