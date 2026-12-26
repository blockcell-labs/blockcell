pub mod index;

use fs2::FileExt;
use index::{Builder, Index, Stamp};
use serde::{de::DeserializeOwned, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

pub const MAX_LINE: usize = 64 * 1024 * 1024;
const MAX_PAGE: u64 = 128 * 1024 * 1024;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn scan(
    file: &mut File,
    span: Range<u64>,
    mut visit: impl FnMut(u64, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let len = span
        .end
        .checked_sub(span.start)
        .ok_or_else(|| invalid("reversed range"))?;
    file.seek(SeekFrom::Start(span.start))?;
    let mut reader = BufReader::with_capacity(128 * 1024, file.take(len));
    let mut offset = span.start;
    let mut line = Vec::new();
    while offset < span.end {
        line.clear();
        let bytes = reader
            .by_ref()
            .take(MAX_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if bytes == 0 {
            return Err(invalid("file truncated during scan"));
        }
        if bytes > MAX_LINE {
            return Err(invalid("JSONL record exceeds byte limit"));
        }
        visit(offset, &line)?;
        offset += bytes as u64;
    }
    Ok(())
}

pub fn reverse_lines(file: &mut File, lines: usize, budget: usize) -> io::Result<Vec<u8>> {
    let mut end = file.metadata()?.len();
    let mut data = Vec::new();
    let mut found = 0;
    if lines == 0 {
        return Ok(data);
    }
    while end > 0 {
        let size = end.min(65536).min(budget.saturating_sub(data.len()) as u64) as usize;
        if size == 0 {
            return Err(invalid("reverse read exceeds byte budget"));
        }
        end -= size as u64;
        file.seek(SeekFrom::Start(end))?;
        let mut block = vec![0; size];
        file.read_exact(&mut block)?;
        for pos in memchr::memrchr_iter(b'\n', &block) {
            if data.is_empty() && pos + 1 == size {
                continue;
            }
            found += 1;
            if found == lines {
                data.extend(block[pos + 1..].iter().rev());
                data.reverse();
                return Ok(data);
            }
        }
        data.extend(block.iter().rev());
    }
    data.reverse();
    Ok(data)
}

pub fn append_bytes(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    let size = file.metadata()?.len();
    if bytes.is_empty() {
        return Ok(());
    }
    let mut separator = false;
    if size > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0];
        file.read_exact(&mut last)?;
        separator = last[0] != b'\n';
        if separator {
            let tail = reverse_lines(file, 1, MAX_LINE)?;
            if !tail.iter().all(u8::is_ascii_whitespace) {
                serde_json::from_slice::<serde::de::IgnoredAny>(&tail)?;
            }
        }
    }
    file.seek(SeekFrom::End(0))?;
    let result = (|| {
        if separator {
            file.write_all(b"\n")?;
        }
        file.write_all(bytes)?;
        file.sync_data()
    })();
    if result.is_err() {
        file.set_len(size)?;
        file.sync_data()?;
    }
    result
}

pub struct Page<T> {
    pub start: u64,
    pub rows: Vec<T>,
}

pub struct JsonlFile {
    path: PathBuf,
    file: File,
    index: Index<1>,
}

fn lock(path: &Path) -> io::Result<File> {
    let name = path
        .file_name()
        .ok_or_else(|| invalid("missing filename"))?
        .to_string_lossy();
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_file_name(format!(".{name}.lock")))?;
    FileExt::lock_exclusive(&file)?;
    Ok(file)
}

fn offsets(file: &mut File, span: Range<u64>, builder: &mut Builder<1>) -> io::Result<()> {
    scan(file, span, |position, line| {
        if !line.iter().all(u8::is_ascii_whitespace)
            && serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok()
        {
            builder.push([position])?;
        }
        Ok(())
    })
}

impl JsonlFile {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref();
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            return Err(invalid("expected .jsonl path"));
        }
        let _lock = lock(path)?;
        Self::open_locked(path, false)
    }
    fn open_locked(path: &Path, rebuild: bool) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true).read(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(path)?;
        let stamp = Stamp::read(&mut file)?;
        let side = path.with_extension("idx");
        let index = match Index::open(&side, &stamp) {
            Ok(existing) if !rebuild => existing,
            _ => {
                let size = stamp.size;
                Index::build(&side, stamp, 0, |builder| {
                    offsets(&mut file, 0..size, builder)
                })?
            }
        };
        Ok(Self {
            path: path.to_owned(),
            file,
            index,
        })
    }
    pub fn len(&self) -> u64 {
        self.index.header.count
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn rebuild_index(&mut self) -> io::Result<()> {
        let _lock = lock(&self.path)?;
        *self = Self::open_locked(&self.path, true)?;
        Ok(())
    }
    pub fn verify_index(&mut self) -> io::Result<()> {
        let _lock = lock(&self.path)?;
        let mut file = File::open(&self.path)?;
        let stamp = Stamp::read(&mut file)?;
        let mut index = Index::<1>::open(&self.path.with_extension("idx"), &stamp)?;
        let mut count = 0;
        scan(&mut file, 0..stamp.size, |pos, line| {
            if serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok() {
                if index.get(count)?[0] != pos {
                    return Err(invalid("incorrect record offset"));
                }
                count += 1;
            }
            Ok(())
        })?;
        if count != index.header.count {
            return Err(invalid("incorrect record count"));
        }
        Ok(())
    }
    fn offset(&mut self, position: u64) -> io::Result<u64> {
        if position == self.len() {
            return Ok(self.index.header.stamp.size);
        }
        match self.index.get(position) {
            Ok([value]) => Ok(value),
            Err(_) => {
                *self = Self::open_locked(&self.path, true)?;
                Ok(self.index.get(position)?[0])
            }
        }
    }
    fn snapshot(&self) -> io::Result<File> {
        let guard = lock(&self.path)?;
        if Stamp::read(&mut File::open(&self.path)?)? != self.index.header.stamp {
            return Err(invalid("file changed, reopen snapshot"));
        }
        Ok(guard)
    }
    pub fn visit<T: DeserializeOwned>(
        &mut self,
        range: Range<u64>,
        visitor: impl FnMut(T) -> io::Result<()>,
    ) -> io::Result<()> {
        self.visit_bounded(range, u64::MAX, visitor)
    }
    fn visit_bounded<T: DeserializeOwned>(
        &mut self,
        range: Range<u64>,
        budget: u64,
        mut visitor: impl FnMut(T) -> io::Result<()>,
    ) -> io::Result<()> {
        let guard = self.snapshot()?;
        if range.start > range.end || range.end > self.len() {
            return Err(invalid("invalid record range"));
        }
        let span = self.offset(range.start)?..self.offset(range.end)?;
        if span.end.saturating_sub(span.start) > budget {
            return Err(invalid("oversized page"));
        }
        drop(guard);
        let mut count = 0;
        scan(&mut self.file, span, |_, line| {
            match serde_json::from_slice(line) {
                Ok(record) => {
                    visitor(record)?;
                    count += 1;
                }
                Err(error) if serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok() => {
                    return Err(error.into())
                }
                Err(_) => {}
            }
            Ok(())
        })?;
        if count != range.end - range.start {
            return Err(invalid("record count changed"));
        }
        Ok(())
    }
    pub fn read_range<T: DeserializeOwned>(&mut self, range: Range<u64>) -> io::Result<Vec<T>> {
        let mut rows = Vec::new();
        self.visit_bounded(range, MAX_PAGE, |row| {
            rows.push(row);
            Ok(())
        })?;
        Ok(rows)
    }
    pub fn read<T: DeserializeOwned>(&mut self, number: u64) -> io::Result<T> {
        self.read_range(number..number.saturating_add(1))?
            .pop()
            .ok_or_else(|| invalid("missing record"))
    }
    pub fn tail<T: DeserializeOwned>(&mut self, count: u64) -> io::Result<Vec<T>> {
        self.read_range(self.len().saturating_sub(count)..self.len())
    }
    pub fn page<T: DeserializeOwned>(
        &mut self,
        before: Option<u64>,
        limit: u64,
        budget: u64,
    ) -> io::Result<Page<T>> {
        let guard = self.snapshot()?;
        let end = before.unwrap_or(self.len()).min(self.len());
        let mut start = end.saturating_sub(limit);
        let mut high = end;
        let minimum = self.offset(end)?.saturating_sub(budget.min(MAX_PAGE));
        while start < high {
            let middle = start + (high - start) / 2;
            if self.offset(middle)? < minimum {
                start = middle + 1;
            } else {
                high = middle;
            }
        }
        if start == end && end > 0 && limit > 0 {
            return Err(invalid("record exceeds page budget"));
        }
        drop(guard);
        Ok(Page {
            start,
            rows: self.read_range(start..end)?,
        })
    }
    pub fn append<T: Serialize>(&mut self, record: &T) -> io::Result<()> {
        self.append_batch(std::slice::from_ref(record))
    }
    pub fn append_batch<T: Serialize>(&mut self, records: &[T]) -> io::Result<()> {
        if records.is_empty() {
            return Ok(());
        }
        let mut bytes = Vec::new();
        for record in records {
            let start = bytes.len();
            serde_json::to_writer(&mut bytes, record)?;
            bytes.push(b'\n');
            if bytes.len() - start > MAX_LINE || bytes.len() as u64 > MAX_PAGE {
                return Err(invalid("oversized append"));
            }
        }
        let _lock = lock(&self.path)?;
        let mut current = Self::open_locked(&self.path, false)?;
        let start = current.index.header.stamp.size;
        append_bytes(&mut current.file, &bytes)?;
        let stamp = Stamp::read(&mut current.file)?;
        let end = stamp.size;
        let extended = current
            .index
            .extend(&self.path.with_extension("idx"), stamp, |builder| {
                offsets(&mut current.file, start..end, builder)
            });
        *self = match extended {
            Ok(index) => Self {
                path: self.path.clone(),
                file: current.file,
                index,
            },
            Err(_) => Self::open_locked(&self.path, true)?,
        };
        Ok(())
    }
}
