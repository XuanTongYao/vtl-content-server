use super::{Buffer, Cache, Cell, Change, Entry, FileSigner, Files, Path, Paths};
use anyhow::{Context, Result};

pub(super) fn sign<'a>(
    files: &Files,
    cache: &Cache,
    available: &'a Cell<usize>,
    signer: &mut Option<FileSigner>,
    keys: &Path,
    suffixes: &[String],
) -> Result<Vec<Change<'a>>> {
    let targets: Vec<_> = files
        .iter()
        .filter(|(path, _)| suffixes.iter().any(|suffix| path.ends_with(suffix)))
        .map(|(path, file)| (path, file, format!("{path}.sig")))
        .collect();
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    // Check all input conflicts before loading a private key or producing signatures.
    let mut originals = Paths::default();
    for (path, file) in files {
        if matches!(file, Entry::Original(_)) {
            originals.add(path)?;
        }
    }
    for (_, _, target) in &targets {
        originals.add(target)?;
    }
    let key = match signer {
        Some(key) => key,
        None => signer.insert(FileSigner::load(keys)?),
    };
    let mut changes = Vec::with_capacity(targets.len());
    for (path, file, target) in targets {
        if files.contains_key(&target) {
            changes.push(Change::Delete(target.clone()));
        }
        let bytes = key
            .sign(&file.digest(cache)?)
            .with_context(|| format!("sign {path}"))?;
        let data = Buffer::new(available, &mut bytes.as_slice(), bytes.len() as u64)?;
        changes.push(Change::Create(target, data));
    }
    Ok(changes)
}
