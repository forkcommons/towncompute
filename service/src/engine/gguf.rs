//! Read the table of contents of a model file: how many bytes are experts
//! (kept in normal memory) and how many are the big lookup table.

use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;

use anyhow::{bail, ensure, Result};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub experts: u64,
    pub table: u64,
}

struct Reader(BufReader<File>);

impl Reader {
    fn u32(&mut self) -> Result<u32> {
        let mut bytes = [0; 4];
        self.0.read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }
    fn u64(&mut self) -> Result<u64> {
        let mut bytes = [0; 8];
        self.0.read_exact(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }
    fn skip(&mut self, bytes: u64) -> Result<()> {
        self.0.seek_relative(i64::try_from(bytes)?)?;
        Ok(())
    }
    fn string(&mut self) -> Result<String> {
        let len = self.u64()?;
        ensure!(len <= 4096, "a name is too long");
        let mut bytes = vec![0; len as usize];
        self.0.read_exact(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
    /// Skip one value; returns it when it is a u32 (for the alignment).
    fn value(&mut self, kind: u32) -> Result<Option<u32>> {
        match kind {
            0 | 1 | 7 => self.skip(1)?,
            2 | 3 => self.skip(2)?,
            4 => return Ok(Some(self.u32()?)),
            5 | 6 => self.skip(4)?,
            10..=12 => self.skip(8)?,
            8 => {
                let len = self.u64()?;
                self.skip(len)?;
            }
            9 => {
                let (kind, count) = (self.u32()?, self.u64()?);
                ensure!(kind != 9, "nested list");
                ensure!(count <= 100_000_000, "list is too long");
                let size = match kind {
                    0 | 1 | 7 => 1,
                    2 | 3 => 2,
                    4..=6 => 4,
                    10..=12 => 8,
                    8 => {
                        for _ in 0..count {
                            self.value(8)?;
                        }
                        return Ok(None);
                    }
                    other => bail!("unknown value type {other}"),
                };
                self.skip(count * size)?;
            }
            other => bail!("unknown value type {other}"),
        }
        Ok(None)
    }
}

pub fn read(path: &Path) -> Result<Parts> {
    let file = File::open(path)?;
    let file_size = file.metadata()?.len();
    let mut r = Reader(BufReader::new(file));
    ensure!(r.u32()? == 0x4655_4747, "not a GGUF file");
    ensure!((2..=3).contains(&r.u32()?), "unknown GGUF version");
    let (tensors, values) = (r.u64()?, r.u64()?);
    ensure!(
        tensors <= 1_000_000 && values <= 1_000_000,
        "damaged header"
    );
    let mut align = 32;
    for _ in 0..values {
        let key = r.string()?;
        let kind = r.u32()?;
        let value = r.value(kind)?;
        if key == "general.alignment" {
            align = u64::from(value.unwrap_or(32)).max(1);
        }
    }
    let mut starts = Vec::new();
    for _ in 0..tensors {
        let name = r.string()?;
        let dims = r.u32()?;
        ensure!(dims <= 8, "damaged header");
        r.skip(u64::from(dims) * 8 + 4)?;
        starts.push((r.u64()?, name));
    }
    let data = r.0.stream_position()?.div_ceil(align) * align;
    starts.sort();
    let mut parts = Parts::default();
    for (index, (start, name)) in starts.iter().enumerate() {
        let end = match starts.get(index + 1) {
            Some((next, _)) => *next,
            None => file_size.saturating_sub(data),
        };
        let size = end.saturating_sub(*start);
        if name.contains("_exps.") {
            parts.experts += size;
        } else if name.starts_with("per_layer_token_embd") {
            parts.table += size;
        }
    }
    Ok(parts)
}
