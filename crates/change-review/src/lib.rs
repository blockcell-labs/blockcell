use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Error, ErrorKind, Result, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

mod baseline;
pub use baseline::{Baseline, Check};

#[derive(Clone, Deserialize, Serialize)]
pub struct Scope {
    pub directory: PathBuf,
    pub turn: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Entry {
    pub path: String,
    pub before: Option<String>,
    pub after: String,
    pub turn: String,
    pub head: String,
    pub revision: String,
}

pub fn key(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

pub fn eligible(path: &str) -> bool {
    !path.split('/').any(|part| {
        let name = part.to_ascii_lowercase();
        matches!(
            name.as_str(),
            ".git"
                | ".ssh"
                | ".aws"
                | ".gnupg"
                | ".npmrc"
                | ".netrc"
                | "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | "id_dsa"
        ) || name.starts_with(".env")
            || name.starts_with("credentials")
            || name
                .rsplit_once('.')
                .is_some_and(|(_, ext)| matches!(ext, "key" | "pem" | "p12" | "pfx" | "jks"))
    })
}

pub struct Journal {
    directory: PathBuf,
    _lock: File,
}

impl Journal {
    pub fn open(directory: &Path) -> Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.recursive(true).create(directory)?;
        if directory.symlink_metadata()?.file_type().is_symlink() {
            return Err(Error::other("审阅目录无效"));
        }
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(directory.join("lock"))?;
        lock.try_lock()
            .map_err(|_| Error::new(ErrorKind::WouldBlock, "正在更新项目修改，请稍后重试"))?;
        for item in fs::read_dir(directory)? {
            let item = item?;
            if item.file_type()?.is_file()
                && item.path().extension().is_some_and(|ext| ext == "pending")
            {
                fs::remove_file(item.path())?;
            }
        }
        Ok(Self {
            directory: directory.into(),
            _lock: lock,
        })
    }

    fn file(&self, path: &str) -> PathBuf {
        self.directory.join(format!("{}.json", key(path)))
    }

    fn files(&self) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for item in fs::read_dir(&self.directory)? {
            let item = item?;
            if item.file_type()?.is_file()
                && item.path().extension().is_some_and(|ext| ext == "json")
            {
                files.push(item.path());
            }
        }
        Ok(files)
    }

    fn read(&self, file: &Path) -> Result<Entry> {
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || meta.len() > 13 * 1024 * 1024 {
            return Err(Error::other("无效的修改记录"));
        }
        let entry: Entry = serde_json::from_slice(&fs::read(file)?)?;
        if self.file(&entry.path) != file || !eligible(&entry.path) {
            return Err(Error::other("修改记录路径不匹配"));
        }
        Ok(entry)
    }

    pub fn get(&self, path: &str) -> Result<Option<Entry>> {
        match self.read(&self.file(path)) {
            Ok(entry) => Ok(Some(entry)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn list(&self) -> Result<Vec<Entry>> {
        self.files()?.iter().map(|file| self.read(file)).collect()
    }

    pub fn remove(&self, path: &str) -> Result<()> {
        match fs::remove_file(self.file(path)) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn prepare(&self, entry: &Entry) -> Result<Pending> {
        let target = self.file(&entry.path);
        let bytes = serde_json::to_vec(entry)?;
        let mut size = bytes.len() as u64;
        let mut count = 0;
        for item in fs::read_dir(&self.directory)? {
            let item = item?;
            let file = item.path();
            if file != target && file != self.directory.join("lock") && item.file_type()?.is_file()
            {
                size += item.metadata()?.len();
                count += 1;
            }
        }
        if size > 32 * 1024 * 1024 || count >= 256 {
            return Err(Error::other("待审阅修改已达上限，请先处理部分文件"));
        }
        let pending = Pending {
            temp: self.directory.join(format!("{}.pending", Uuid::new_v4())),
            target,
        };
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.write(true).create_new(true).open(&pending.temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(pending)
    }
}

pub struct Pending {
    temp: PathBuf,
    target: PathBuf,
}

impl Pending {
    pub fn publish(self) -> Result<()> {
        fs::rename(&self.temp, &self.target)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.temp);
    }
}
