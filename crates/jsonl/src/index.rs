use crate::invalid;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const HEADER: u64 = 512;
const BLOCK: u64 = 512;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    modified: u128,
    identity: [u64; 4],
    sample: u32,
}

impl Stamp {
    pub fn read(file: &mut File) -> io::Result<Self> {
        let meta = file.metadata()?;
        let size = meta.len();
        let modified = meta
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            [
                meta.dev(),
                meta.ino(),
                meta.ctime() as u64,
                meta.ctime_nsec() as u64,
            ]
        };
        #[cfg(not(unix))]
        let identity = [
            meta.created()?
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos() as u64,
            0,
            0,
            0,
        ];
        let mut sample = crc32fast::Hasher::new();
        let mut bytes = [0; 1024];
        for start in [0, size.saturating_sub(1024)] {
            file.seek(SeekFrom::Start(start))?;
            let part = &mut bytes[..size.min(1024) as usize];
            file.read_exact(part)?;
            sample.update(part);
        }
        Ok(Self {
            size,
            modified,
            identity,
            sample: sample.finalize(),
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Header {
    pub stamp: Stamp,
    pub count: u64,
    pub extra: [u64; 4],
    pub generation: u64,
    width: usize,
}

pub struct Index<const WIDTH: usize> {
    file: File,
    pub header: Header,
    block: Option<u64>,
    data: Vec<u8>,
}

impl<const WIDTH: usize> Index<WIDTH> {
    fn position(count: u64) -> io::Result<u64> {
        let length =
            HEADER as u128 + count as u128 * WIDTH as u128 * 8 + count.div_ceil(BLOCK) as u128 * 4;
        length
            .try_into()
            .map_err(|_| invalid("invalid index length"))
    }

    pub fn open(path: &Path, stamp: &Stamp) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut bytes = [0; HEADER as usize];
        file.read_exact(&mut bytes)?;
        if &bytes[..8] != b"BCIDX001" || bytes[8..12] != crc32fast::hash(&bytes[12..]).to_le_bytes()
        {
            return Err(invalid("corrupt index header"));
        }
        let header: Header = serde_json::from_slice(&bytes[12..])?;
        if header.width != WIDTH
            || &header.stamp != stamp
            || file.metadata()?.len() != Self::position(header.count)?
        {
            return Err(invalid("stale index"));
        }
        Ok(Self {
            file,
            header,
            block: None,
            data: Vec::new(),
        })
    }

    pub fn get(&mut self, number: u64) -> io::Result<[u64; WIDTH]> {
        if number >= self.header.count {
            return Err(invalid("record outside snapshot"));
        }
        let block = number / BLOCK;
        if self.block != Some(block) {
            self.block = None;
            self.file
                .seek(SeekFrom::Start(Self::position(block * BLOCK)?))?;
            self.data.resize(
                (self.header.count - block * BLOCK).min(BLOCK) as usize * WIDTH * 8,
                0,
            );
            self.file.read_exact(&mut self.data)?;
            let mut checksum = [0; 4];
            self.file.read_exact(&mut checksum)?;
            if checksum != crc32fast::hash(&self.data).to_le_bytes() {
                return Err(invalid("bad offset checksum"));
            }
            self.block = Some(block);
        }
        let start = (number % BLOCK) as usize * WIDTH * 8;
        Ok(std::array::from_fn(|column| {
            let pos = start + column * 8;
            u64::from_le_bytes(self.data[pos..pos + 8].try_into().unwrap())
        }))
    }

    pub fn build(
        path: &Path,
        stamp: Stamp,
        generation: u64,
        fill: impl FnOnce(&mut Builder<WIDTH>) -> io::Result<()>,
    ) -> io::Result<Self> {
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
        let mut builder = Builder {
            file: temp.as_file_mut(),
            data: Vec::new(),
            header: Header {
                stamp: stamp.clone(),
                generation,
                width: WIDTH,
                ..Header::default()
            },
        };
        builder.file.seek(SeekFrom::Start(HEADER))?;
        fill(&mut builder)?;
        builder.finish()?;
        temp.persist(path).map_err(|error| error.error)?;
        Self::open(path, &stamp)
    }

    pub fn extend(
        mut self,
        path: &Path,
        stamp: Stamp,
        fill: impl FnOnce(&mut Builder<WIDTH>) -> io::Result<()>,
    ) -> io::Result<Self> {
        let count = self.header.count;
        let partial = count % BLOCK;
        if partial > 0 {
            self.get(count - 1)?;
        } else {
            self.data.clear();
        }
        let mut file = File::options().write(true).open(path)?;
        file.seek(SeekFrom::Start(Self::position(count - partial)?))?;
        self.header.stamp = stamp.clone();
        let mut builder = Builder {
            file: &mut file,
            data: self.data,
            header: self.header,
        };
        fill(&mut builder)?;
        builder.finish()?;
        Self::open(path, &stamp)
    }
}

pub struct Builder<'file, const WIDTH: usize> {
    file: &'file mut File,
    data: Vec<u8>,
    pub header: Header,
}

impl<const WIDTH: usize> Builder<'_, WIDTH> {
    pub fn push(&mut self, entry: [u64; WIDTH]) -> io::Result<()> {
        for value in entry {
            self.data.extend_from_slice(&value.to_le_bytes());
        }
        self.header.count += 1;
        if self.header.count % BLOCK == 0 {
            self.flush()?;
        }
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        if !self.data.is_empty() {
            self.file.write_all(&self.data)?;
            self.file
                .write_all(&crc32fast::hash(&self.data).to_le_bytes())?;
            self.data.clear();
        }
        Ok(())
    }
    fn finish(mut self) -> io::Result<()> {
        self.flush()?;
        let mut bytes = [b' '; HEADER as usize];
        bytes[..8].copy_from_slice(b"BCIDX001");
        serde_json::to_writer(&mut bytes[12..], &self.header)?;
        let checksum = crc32fast::hash(&bytes[12..]);
        bytes[8..12].copy_from_slice(&checksum.to_le_bytes());
        self.file.rewind()?;
        self.file.write_all(&bytes)?;
        self.file.sync_data()
    }
}
