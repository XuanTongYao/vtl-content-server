use anyhow::{Result, ensure};
use std::{
    cell::Cell,
    fs::File,
    io::{self, Read, Seek, Write},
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
    pub fn empty(available: &'a Cell<usize>) -> Self {
        Self {
            available,
            memory: Vec::new(),
            spill: None,
            size: 0,
        }
    }

    pub fn new(available: &'a Cell<usize>, input: &mut dyn Read, size: u64) -> Result<Self> {
        let mut data = Self::empty(available);
        data.memory
            .reserve_exact(size.min(available.get() as u64) as usize);
        ensure!(
            io::copy(&mut input.take(size), &mut data)? == size,
            "short transform output"
        );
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

impl Write for Buffer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let n = if let Some(spill) = &mut self.spill {
            spill.write(bytes)?
        } else if self.available.get() > 0 || bytes.is_empty() {
            let n = self.available.get().min(bytes.len());
            self.memory.extend_from_slice(&bytes[..n]);
            self.available.set(self.available.get() - n);
            n
        } else {
            // Anonymous on Unix and delete-on-close on Windows.
            self.spill.insert(tempfile::tempfile()?).write(bytes)?
        };
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(spill) = &mut self.spill {
            spill.flush()?;
        }
        Ok(())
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
