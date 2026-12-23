mod buffer;
mod sign;
mod toml_to_json;
mod validate_toml;

use crate::{
    chunk::Cache,
    manifest::{Content, File},
    signing::FileSigner,
    source::{Paths, check_path},
};
use anyhow::{Context, Result, ensure};
use buffer::Buffer;
use glob::{MatchOptions, Pattern};
use serde::Deserialize;
use sha2::{Digest, Sha512};
use std::{cell::Cell, collections::BTreeMap, path::Path};

const MEMORY_LIMIT: usize = 1024 * 1024 * 1024;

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

fn matches_any(path: &str, patterns: &[Glob]) -> bool {
    let options = MatchOptions {
        require_literal_separator: true,
        ..MatchOptions::new()
    };
    patterns.iter().any(|p| p.0.matches_with(path, options))
}

// Tuple fields are positional arguments. Each variant declares its own types.
#[derive(Deserialize)]
#[serde(tag = "name", content = "params", rename_all = "snake_case")]
pub enum Processor {
    Sign((Vec<Glob>,)),
    TomlToJson((Vec<Glob>,)),
    ValidateToml((Vec<Glob>, toml::Value)),
}

impl Processor {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Sign(_) => "sign",
            Self::TomlToJson(_) => "toml_to_json",
            Self::ValidateToml(_) => "validate_toml",
        }
    }
}

type Files<'a> = BTreeMap<String, Entry<'a>>;

enum Entry<'a> {
    Original(Content),
    Modified(Buffer<'a>),
}

impl Entry<'_> {
    fn for_each_chunk(
        &self,
        cache: &Cache,
        mut consume: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Original(data) => {
                for chunk in &data.chunks {
                    consume(&cache.read_chunk(chunk)?)?;
                }
                Ok(())
            }
            Self::Modified(data) => data.read(|reader| {
                let mut block = [0; 8192];
                loop {
                    let n = reader.read(&mut block)?;
                    if n == 0 {
                        return Ok(());
                    }
                    consume(&block[..n])?;
                }
            }),
        }
    }

    fn parse_toml(&self, cache: &Cache) -> Result<toml::Value> {
        let size = match self {
            Self::Original(data) => {
                if let [chunk] = data.chunks.as_slice() {
                    return toml::from_slice(&cache.read_chunk(chunk)?).context("invalid TOML");
                }
                data.size
            }
            Self::Modified(data) => data.size,
        };
        let mut input = Vec::new();
        input.try_reserve_exact(size.try_into()?)?;
        self.for_each_chunk(cache, |bytes| {
            input.extend_from_slice(bytes);
            Ok(())
        })?;
        toml::from_slice(&input).context("invalid TOML")
    }

    fn digest(&self, cache: &Cache) -> Result<[u8; 64]> {
        if let Self::Original(data) = self {
            let mut digest = [0; 64];
            base16ct::lower::decode(&data.sha512, &mut digest)
                .map_err(|_| anyhow::anyhow!("invalid cached file SHA-512"))?;
            return Ok(digest);
        }
        let mut hash = Sha512::new();
        self.for_each_chunk(cache, |bytes| {
            hash.update(bytes);
            Ok(())
        })?;
        Ok(hash.finalize().into())
    }
}

// A processor can replace a file by deleting it and creating its successor.
// Operations stay private to this step until the next snapshot is assembled.
enum Change<'a> {
    Create(String, Buffer<'a>),
    Delete(String),
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "reserved for processors that move files")
    )]
    Rename(String, String),
}

fn apply<'a>(files: &mut Files<'a>, changes: Vec<Change<'a>>) -> Result<()> {
    for change in changes {
        let (from, to) = match change {
            Change::Create(path, data) => {
                check_path(&path)?;
                ensure!(!files.contains_key(&path), "path conflict: {path}");
                files.insert(path, Entry::Modified(data));
                continue;
            }
            Change::Delete(path) => (path, None),
            Change::Rename(path, target) => {
                check_path(&target)?;
                (path, Some(target))
            }
        };
        check_path(&from)?;
        let prefix = format!("{from}/");
        let paths: Vec<_> = if files.contains_key(&from) {
            vec![from.clone()]
        } else {
            files
                .range(prefix.clone()..)
                .take_while(|(path, _)| path.starts_with(&prefix))
                .map(|(path, _)| path.clone())
                .collect()
        };
        ensure!(!paths.is_empty(), "missing path: {from}");
        for path in paths {
            let entry = files.remove(&path).unwrap();
            if let Some(to) = &to {
                let target = format!("{to}{}", &path[from.len()..]);
                ensure!(!files.contains_key(&target), "path conflict: {target}");
                files.insert(target, entry);
            }
        }
    }
    let mut paths = Paths::default();
    for path in files.keys() {
        paths.add(path)?;
    }
    Ok(())
}

pub struct Session<'a> {
    available: Cell<usize>,
    keys: &'a Path,
    signers: BTreeMap<String, Option<FileSigner>>,
}

impl<'a> Session<'a> {
    pub fn new(keys: &'a Path) -> Self {
        Self {
            available: Cell::new(MEMORY_LIMIT),
            keys,
            signers: BTreeMap::new(),
        }
    }

    pub fn run(
        &mut self,
        originals: Vec<File>,
        processors: &[Processor],
        cache: &mut Cache,
        product: &str,
    ) -> Result<Vec<File>> {
        let mut files: Files = originals
            .into_iter()
            .map(|file| (file.path, Entry::Original(file.data)))
            .collect();
        for processor in processors {
            let changes = match processor {
                Processor::ValidateToml((patterns, sample)) => {
                    validate_toml::validate(&files, cache, patterns, sample)?;
                    continue;
                }
                Processor::TomlToJson((patterns,)) => {
                    toml_to_json::convert(&files, cache, &self.available, patterns)?
                }
                Processor::Sign((patterns,)) => sign::sign(
                    &files,
                    cache,
                    &self.available,
                    self.signers.entry(product.to_owned()).or_default(),
                    &self.keys.join(product),
                    patterns,
                )?,
            };
            if !changes.is_empty() {
                apply(&mut files, changes).with_context(|| processor.name())?;
            }
        }
        ensure!(!files.is_empty(), "processors removed all files");
        files
            .into_iter()
            .map(|(path, entry)| {
                let data = match entry {
                    Entry::Original(data) => data,
                    Entry::Modified(data) => data
                        .read(|reader| cache.generated(reader, data.size))
                        .with_context(|| path.clone())?,
                };
                Ok(File { path, data })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_visible_at_step_boundaries_and_moves_preserve_storage() -> Result<()> {
        let dir = tempfile::tempdir_in("target")?;
        let cache = Cache::new(dir.path());
        let available = Cell::new(2);
        let mut files = Files::new();
        let create = Change::Create(
            "first/sub/data".into(),
            Buffer::new(&available, &mut &b"abc"[..], 3)?,
        );
        assert!(files.is_empty());
        apply(&mut files, vec![create])?;
        let changes = vec![
            Change::Rename("first".into(), "second".into()),
            Change::Rename("second/sub/data".into(), "second/data.bin".into()),
        ];
        assert!(files.contains_key("first/sub/data"));
        apply(&mut files, changes)?;
        assert_eq!(files.len(), 1);
        assert_eq!(available.get(), 0);
        assert_eq!(
            files["second/data.bin"].digest(&cache)?,
            <[u8; 64]>::from(Sha512::digest(b"abc"))
        );
        apply(&mut files, vec![Change::Delete("second".into())])?;
        assert_eq!(available.get(), 2);
        assert!(files.is_empty());
        Ok(())
    }

    #[test]
    fn conflicts_precede_key_loading_and_unmatched_files_skip_it() -> Result<()> {
        let dir = tempfile::tempdir_in("target")?;
        let mut cache = Cache::new(dir.path());
        let mut session = Session::new(dir.path());
        let processors = [Processor::Sign((vec![Glob(Pattern::new("**/*.exe")?)],))];
        let file = |path: &str| File {
            path: path.into(),
            data: Content {
                size: 0,
                sha512: crate::manifest::hash(&[]),
                chunks: Vec::new(),
            },
        };
        for conflict in [
            "dir/a.exe.SIG",
            "dir/a.exe.sig/nested",
            "dir/a.exe.SIG/child",
        ] {
            let error = session
                .run(
                    vec![file("dir/a.exe"), file(conflict)],
                    &processors,
                    &mut cache,
                    "game",
                )
                .err()
                .unwrap();
            assert!(format!("{error:#}").contains("dir/a.exe.sig"), "{error:#}");
        }
        let files = session.run(vec![file("dir/a.EXE")], &processors, &mut cache, "game")?;
        assert_eq!(files.len(), 1);
        assert_eq!(session.available.get(), MEMORY_LIMIT);
        Ok(())
    }
}
