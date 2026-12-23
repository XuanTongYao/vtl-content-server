use super::{Buffer, Cache, Cell, Change, Entry, Files};
use anyhow::{Context, Result, ensure};
use glob::{MatchOptions, Pattern};
use serde::Deserialize;
use std::io::{BufWriter, IntoInnerError};
use toml::Value;

// Compile once per package, before reading any of its versions.
#[derive(Deserialize)]
#[serde(try_from = "String")]
pub struct Glob(Pattern);

impl TryFrom<String> for Glob {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Pattern::new(&s)
            .map(Self)
            .map_err(|e| format!("invalid glob {s:?}: {e}"))
    }
}

fn parse(file: &Entry, cache: &Cache) -> Result<Value> {
    let size = match file {
        Entry::Original(data) => {
            if let [chunk] = data.chunks.as_slice() {
                return toml::from_slice(&cache.read_chunk(chunk)?).context("invalid TOML");
            }
            data.size
        }
        Entry::Modified(data) => data.size,
    };
    let mut input = Vec::new();
    input.try_reserve_exact(size.try_into()?)?;
    file.for_each_chunk(cache, |bytes| {
        input.extend_from_slice(bytes);
        Ok(())
    })?;
    toml::from_slice(&input).context("invalid TOML")
}

// TOML serializes datetimes as tagged values. JSON needs strings, and
// serde_json would silently turn non-finite floats into null.
fn normalize(value: &mut Value) -> Result<()> {
    match value {
        Value::Datetime(dt) => *value = Value::String(dt.to_string()),
        Value::Float(n) => ensure!(n.is_finite(), "non-finite float is not valid JSON"),
        Value::Array(items) => items.iter_mut().try_for_each(normalize)?,
        Value::Table(table) => table.iter_mut().try_for_each(|(_, v)| normalize(v))?,
        _ => {}
    }
    Ok(())
}

fn json<'a>(file: &Entry, cache: &Cache, available: &'a Cell<usize>) -> Result<Buffer<'a>> {
    let mut value = parse(file, cache)?;
    normalize(&mut value)?;
    let mut writer = BufWriter::new(Buffer::empty(available));
    serde_json::to_writer(&mut writer, &value)?;
    Ok(writer.into_inner().map_err(IntoInnerError::into_error)?)
}

pub(super) fn convert<'a>(
    files: &Files,
    cache: &Cache,
    available: &'a Cell<usize>,
    patterns: &[Glob],
) -> Result<Vec<Change<'a>>> {
    let options = MatchOptions {
        require_literal_separator: true,
        ..MatchOptions::new()
    };
    let mut changes = Vec::new();
    for (path, file) in files {
        let Some(stem) = path.strip_suffix(".toml") else {
            continue;
        };
        if !patterns.iter().any(|p| p.0.matches_with(path, options)) {
            continue;
        }
        let data = json(file, cache, available).with_context(|| format!("toml_to_json {path}"))?;
        changes.push(Change::Delete(path.clone()));
        changes.push(Change::Create(format!("{stem}.json"), data));
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{Content, hash};

    #[test]
    fn utf8_across_chunk_and_spill_boundaries() -> Result<()> {
        let dir = tempfile::tempdir_in("target")?;
        let mut cache = Cache::new(dir.path());
        let raw = "title='你好'".as_bytes();
        let mut chunks = Vec::new();
        for mut part in [&raw[..8], &raw[8..]] {
            let size = part.len() as u64;
            chunks.extend(cache.generated(&mut part, size)?.chunks);
        }
        let file = Entry::Original(Content {
            size: raw.len() as u64,
            sha512: hash(raw),
            chunks,
        });
        let budget = Cell::new(11);
        let output = json(&file, &cache, &budget)?;
        assert_eq!(budget.get(), 0);
        let mut bytes = Vec::new();
        output.read(|reader| Ok(reader.read_to_end(&mut bytes)?))?;
        assert_eq!(bytes, r#"{"title":"你好"}"#.as_bytes());
        assert_eq!(output.size, bytes.len() as u64);
        drop(output);
        assert_eq!(budget.get(), 11);
        Ok(())
    }
}
