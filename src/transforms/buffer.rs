use anyhow::{Result, ensure};
use std::{
    cell::Cell,
    fs::File,
    io::{self, Read, Seek},
};

// All modified files in a version draw from one budget. A file retains its
// in-memory prefix even when the remaining bytes require temporary storage.
pub(super) struct Buffer<'a> {
    available: &'a Cell<usize>,
    memory: Vec<u8>,
    spill: Option<File>,
    pub size: u64,
}

impl<'a> Buffer<'a> {
    pub fn new(available: &'a Cell<usize>, input: &mut dyn Read, size: u64) -> Result<Self> {
        let len = size.min(available.get() as u64) as usize;
        let memory = vec![0; len];
        available.set(available.get() - len);
        let mut data = Self {
            available,
            memory,
            spill: None,
            size,
        };
        input.read_exact(&mut data.memory)?;
        let extra = size - len as u64;
        if extra > 0 {
            // Anonymous on Unix and delete-on-close on Windows.
            let mut spill = tempfile::tempfile()?;
            ensure!(
                io::copy(&mut input.take(extra), &mut spill)? == extra,
                "short transform output"
            );
            data.spill = Some(spill);
        }
        Ok(data)
    }

    pub fn read<T>(&self, consume: impl FnOnce(&mut dyn Read) -> Result<T>) -> Result<T> {
        let mut memory = self.memory.as_slice();
        if let Some(mut spill) = self.spill.as_ref() {
            spill.rewind()?;
            consume(&mut memory.chain(spill))
        } else {
            consume(&mut memory)
        }
    }
}

impl Drop for Buffer<'_> {
    fn drop(&mut self) {
        self.available.set(self.available.get() + self.memory.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "allocates 1 GiB; run in release mode"]
    fn spill_above_one_gib() -> Result<()> {
        let budget = Cell::new(super::super::MEMORY_LIMIT);
        let size = (1_u64 << 30) + 123;
        let data = Buffer::new(&budget, &mut io::repeat(42), size)?;
        assert_eq!(data.memory.len(), 1 << 30);
        assert_eq!(data.spill.as_ref().unwrap().metadata()?.len(), 123);
        assert_eq!(
            data.read(|reader| Ok(io::copy(reader, &mut io::sink())?))?,
            size
        );
        drop(data);
        assert_eq!(budget.get(), 1 << 30);
        Ok(())
    }

    #[test]
    fn shared_prefix_budget_spills_only_excess_and_releases_on_failure() -> Result<()> {
        let budget = Cell::new(5);
        let first = Buffer::new(&budget, &mut &b"abc"[..], 3)?;
        assert!(first.spill.is_none());
        let second = Buffer::new(&budget, &mut &b"12345"[..], 5)?;
        assert_eq!(second.memory, b"12");
        assert_eq!(second.spill.as_ref().unwrap().metadata()?.len(), 3);
        for _ in 0..2 {
            let mut bytes = Vec::new();
            second.read(|input| Ok(input.read_to_end(&mut bytes)?))?;
            assert_eq!(bytes, b"12345");
        }
        assert_eq!(budget.get(), 0);
        drop(first);
        assert_eq!(budget.get(), 3);
        assert!(Buffer::new(&budget, &mut &b"1234"[..], 6).is_err());
        assert_eq!(budget.get(), 3);
        drop(second);
        assert_eq!(budget.get(), 5);
        let large = Buffer::new(&budget, &mut io::repeat(0), 8)?;
        assert_eq!(large.memory.len(), 5);
        assert_eq!(large.spill.as_ref().unwrap().metadata()?.len(), 3);
        Ok(())
    }
}
