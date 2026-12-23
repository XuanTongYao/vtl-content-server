use crate::{
    manifest::{Chunk, Content, hash, object_path, valid_hash},
    source::Blobs,
};
use anyhow::{Result, ensure};
use fastcdc::v2020::{Normalization, StreamCDC};
use sha2::{Digest, Sha512};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::Read,
    path::Path,
};

const MIB: usize = 1024 * 1024;
const MIN: usize = MIB;
const AVG: usize = 4 * MIB;
pub const MAX: usize = 16 * MIB;

pub struct Cache<'a> {
    root: &'a Path,
    files: BTreeMap<String, Content>,
    active: HashSet<String>,
    linked: BTreeSet<String>,
}

impl<'a> Cache<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self {
            root,
            files: BTreeMap::new(),
            active: HashSet::new(),
            linked: BTreeSet::new(),
        }
    }

    pub fn load(root: &'a Path) -> Result<Self> {
        let mut cache = Self::new(root);
        let file = root.join("cache.json");
        if file.exists() {
            cache.files = serde_json::from_slice(&fs::read(file)?)?;
        }
        Ok(cache)
    }

    pub fn materialize(&mut self, id: &str, blobs: &mut Blobs) -> Result<Content> {
        // A working-tree path can change between builds. Only Git IDs identify immutable bytes.
        if matches!(blobs, Blobs::Worktree) {
            return blobs.read(id, |reader, size| split(reader, size, self.root));
        }
        let key = format!("fastcdc-v2020:{MIN}:{AVG}:{MAX}:level1:0:{id}");
        let first = self.active.insert(key.clone());
        if first
            && !self.files.get(&key).is_some_and(|data| {
                valid_hash(&data.sha512)
                    && data.chunks.iter().all(|c| {
                        valid_hash(&c.sha512) && self.root.join(object_path(&c.sha512)).is_file()
                    })
            })
        {
            let data = blobs.read(id, |reader, size| split(reader, size, self.root))?;
            self.files.insert(key.clone(), data);
        }
        Ok(self.files[&key].clone())
    }

    pub fn read_chunk(&self, chunk: &Chunk) -> Result<Vec<u8>> {
        Ok(fs::read(self.root.join(object_path(&chunk.sha512)))?)
    }

    pub fn generated(&mut self, reader: &mut dyn Read, size: u64) -> Result<Content> {
        let data = split(reader, size, self.root)?;
        // Keep the final output's chunks alive across gc, just like Git-backed content.
        let key = format!("generated:{}", data.sha512);
        self.active.insert(key.clone());
        self.files.insert(key, data.clone());
        Ok(data)
    }

    pub fn link_chunks(&mut self, data: &Content, stage: &Path) -> Result<()> {
        for chunk in &data.chunks {
            if self.linked.insert(chunk.sha512.clone()) {
                let path = object_path(&chunk.sha512);
                let from = self.root.join(&path);
                let to = stage.join(path);
                fs::create_dir_all(to.parent().unwrap())?;
                if fs::hard_link(&from, &to).is_err() {
                    fs::copy(from, to)?;
                }
            }
        }
        Ok(())
    }

    pub fn save(mut self) -> Result<BTreeSet<String>> {
        self.files.retain(|key, _| self.active.contains(key));
        let tmp = self.root.join("cache.tmp");
        fs::write(&tmp, serde_json::to_vec(&self.files)?)?;
        fs::rename(tmp, self.root.join("cache.json"))?;
        Ok(self.linked)
    }

    pub fn gc(&self) -> Result<()> {
        let keep: HashSet<_> = self
            .files
            .values()
            .flat_map(|f| f.chunks.iter().map(|c| c.sha512.as_str()))
            .collect();
        let directory = self.root.join("objects");
        let mut removed = 0;
        if directory.exists() {
            for file in fs::read_dir(directory)? {
                let file = file?;
                let name = file.file_name();
                if file.file_type()?.is_file()
                    && let Some(sha) = name.to_str().and_then(|s| s.strip_suffix(".bin"))
                    && valid_hash(sha)
                    && !keep.contains(sha)
                {
                    fs::remove_file(file.path())?;
                    removed += 1;
                }
            }
        }
        println!("Removed {removed} unreferenced cached objects");
        Ok(())
    }
}

fn save_chunk(root: &Path, data: &[u8]) -> Result<Chunk> {
    let sha512 = hash(data);
    let path = root.join(object_path(&sha512));
    if !path.exists() {
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = root.join("chunk.tmp");
        fs::write(&tmp, data)?;
        fs::rename(tmp, path)?;
    }
    Ok(Chunk {
        sha512,
        size: data.len() as u64,
    })
}

fn split(reader: &mut dyn Read, size: u64, root: &Path) -> Result<Content> {
    if size <= MIN as u64 {
        let mut buf = vec![0; size as usize];
        reader.read_exact(&mut buf)?;
        if buf.is_empty() {
            return Ok(Content {
                size,
                sha512: hash(&buf),
                chunks: Vec::new(),
            });
        }
        let chunk = save_chunk(root, &buf)?;
        return Ok(Content {
            size,
            sha512: chunk.sha512.clone(),
            chunks: vec![chunk],
        });
    }
    let mut chunks = Vec::new();
    let mut whole = Sha512::new();
    let mut total = 0;
    for item in StreamCDC::with_level_and_seed(reader, MIN, AVG, MAX, Normalization::Level1, 0) {
        let item = item.map_err(|e| anyhow::anyhow!("FastCDC: {e}"))?;
        whole.update(&item.data);
        total += item.data.len() as u64;
        chunks.push(save_chunk(root, &item.data)?);
    }
    ensure!(
        total == size,
        "truncated blob: expected {size}, read {total}"
    );
    Ok(Content {
        size,
        sha512: base16ct::lower::encode_string(&whole.finalize()),
        chunks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{self, Read};

    #[test]
    fn cdc_resynchronizes_after_an_insertion() -> Result<()> {
        let dir = tempfile::tempdir_in("target")?;
        let mut bytes = Vec::with_capacity(32 * MIB + 8);
        let mut x = 0x842a38c8ad834da2_u64;
        for _ in 0..4 * MIB {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            bytes.extend(x.to_le_bytes());
        }
        let before = split(&mut bytes.as_slice(), bytes.len() as u64, dir.path())?;
        bytes.splice(MIB..MIB, *b"inserted");
        let after = split(&mut bytes.as_slice(), bytes.len() as u64, dir.path())?;
        assert_eq!(after.sha512, hash(&bytes));
        assert_ne!(before.sha512, after.sha512);
        assert!(after.chunks.iter().any(|c| before.chunks.contains(c)));
        assert!(after.chunks.iter().all(|c| c.size <= MAX as u64));
        Ok(())
    }

    #[test]
    #[ignore = "stream more than 4 GiB; run with --release -- --ignored"]
    fn stream_large_file() -> Result<()> {
        let dir = tempfile::tempdir_in("target")?;
        let size = (1_u64 << 32) + 123;
        let data = split(&mut io::repeat(0).take(size), size, dir.path())?;
        assert_eq!(data.chunks.iter().map(|c| c.size).sum::<u64>(), size);
        assert!(data.chunks.iter().all(|c| c.size <= MAX as u64));
        assert_eq!(data.size, size);
        Ok(())
    }
}
