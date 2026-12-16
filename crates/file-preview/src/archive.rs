use super::*;
use std::{collections::HashSet, io::Write, time::Instant};

pub(super) enum Input {
    File(File),
    Memory(Cursor<Vec<u8>>),
}
impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::File(file) => file.read(buf),
            Self::Memory(cursor) => cursor.read(buf),
        }
    }
}
impl Seek for Input {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        match self {
            Self::File(file) => file.seek(pos),
            Self::Memory(cursor) => cursor.seek(pos),
        }
    }
}

pub(super) fn safe_name(raw: &str) -> Result<String> {
    let name = raw.trim_start_matches("./").trim_end_matches('/');
    if name.len() > 1024
        || name.contains(['\\', ':'])
        || name.chars().any(char::is_control)
        || name.split('/').count() > 48
        || name
            .split('/')
            .any(|part| matches!(part.trim(), "" | "." | "..") || part.ends_with([' ', '.']))
    {
        return Err("包含不安全的文件路径".into());
    }
    Ok(name.into())
}

#[derive(serde::Serialize)]
struct Item {
    path: String,
    size: u64,
    compressed: Option<u64>,
    encrypted: bool,
}

struct Scan<'a> {
    request: &'a Request,
    start: Instant,
    items: Vec<Item>,
    names: HashSet<String>,
    total: u64,
    selected: Option<String>,
    directory: Option<&'a Path>,
    result: Option<Vec<u8>>,
    written: usize,
}

impl<'a> Scan<'a> {
    fn new(
        request: &'a Request,
        selected: Option<&str>,
        directory: Option<&'a Path>,
    ) -> Result<Self> {
        Ok(Self {
            request,
            start: Instant::now(),
            items: vec![],
            names: HashSet::new(),
            total: 0,
            selected: selected.map(safe_name).transpose()?,
            directory,
            result: None,
            written: 0,
        })
    }
    fn check(&self) -> Result<()> {
        if self.request.cancelled.load(Ordering::Relaxed) || self.start.elapsed().as_secs() >= 25 {
            return Err("已取消或解析超时".into());
        }
        Ok(())
    }
    fn add(&mut self, item: Item) -> Result<bool> {
        self.check()?;
        if self.items.len() >= 10000 || !self.names.insert(item.path.clone()) {
            return Err("归档条目过多或路径重复".into());
        }
        self.total = self.total.saturating_add(item.size);
        let wanted = self
            .selected
            .as_ref()
            .map_or(self.directory.is_some(), |path| {
                path == &item.path
                    || (self.directory.is_some() && item.path.starts_with(&format!("{path}/")))
            });
        if wanted && (item.size > MAX_MEMBER || self.total > 256 * MIB && self.selected.is_none()) {
            return Err("解压超过限制：单文件 32 MiB，合计 256 MiB".into());
        }
        self.items.push(item);
        Ok(wanted)
    }
    fn consume(&mut self, input: impl Read) -> Result<()> {
        let item = self.items.last().ok_or("没有文件")?;
        let data = limited(input, item.size)?;
        if data.len() as u64 != item.size {
            return Err("成员长度不匹配".into());
        }
        self.check()?;
        if let Some(directory) = self.directory {
            self.written += data.len();
            if self.written > 256 * MIB as usize {
                return Err("解压总量超限".into());
            }
            let target = directory.join(&item.path);
            std::fs::create_dir_all(target.parent().ok_or("目录错误")?)
                .map_err(|_| "目录创建失败")?;
            File::create_new(target)
                .and_then(|mut file| file.write_all(&data))
                .map_err(|_| "无法安全写入文件")?;
        } else {
            self.result = Some(data);
        }
        Ok(())
    }
    fn tar(&mut self, input: impl Read) -> Result<()> {
        let mut reader = tar::Archive::new(input.take(260 * MIB));
        for (index, entry) in reader.entries().map_err(|_| "TAR 目录错误")?.enumerate() {
            self.check()?;
            if index >= 10000 {
                return Err("条目过多".into());
            }
            let entry = entry.map_err(|_| "TAR 文件损坏或超过限额")?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = safe_name(
                entry
                    .path()
                    .map_err(|_| "无效文件名")?
                    .to_str()
                    .ok_or("文件名不是 UTF-8")?,
            )?;
            if self.add(Item {
                path,
                size: entry.size(),
                compressed: None,
                encrypted: false,
            })? {
                self.consume(entry)?;
            }
        }
        if reader.into_inner().limit() == 0 {
            return Err("归档流超过 260 MiB".into());
        }
        Ok(())
    }
    fn run(&mut self, mut input: Input, name: &str) -> Result<()> {
        let mut magic = [0; 4];
        input.read_exact(&mut magic).map_err(|_| "归档不完整")?;
        input.rewind().map_err(|_| "归档不可读")?;
        let lower = name.to_ascii_lowercase();
        if magic.starts_with(b"PK") {
            let mut reader = zip::ZipArchive::new(input).map_err(|_| "ZIP 目录损坏或不受支持")?;
            if reader.len() > 10000 {
                return Err("条目过多".into());
            }
            for index in 0..reader.len() {
                let entry = reader
                    .by_index_raw(index)
                    .map_err(|_| "无法读取 ZIP 成员")?;
                if !entry.is_file() || entry.is_symlink() {
                    continue;
                }
                let item = Item {
                    path: safe_name(entry.name())?,
                    size: entry.size(),
                    compressed: Some(entry.compressed_size()),
                    encrypted: entry.encrypted(),
                };
                drop(entry);
                if self.add(item)? {
                    let entry = match self.request.password.as_deref() {
                        Some(password) => reader.by_index_decrypt(index, password.as_bytes()),
                        None => reader.by_index(index),
                    }
                    .map_err(|_| "密码错误或压缩算法不受支持")?;
                    self.consume(entry)?;
                }
            }
        } else if magic.starts_with(&[0x1f, 0x8b]) {
            let reader = flate2::read::MultiGzDecoder::new(input);
            if lower.ends_with(".tgz") || lower.ends_with(".tar.gz") {
                self.tar(reader)?;
            } else {
                let data = limited(reader, MAX_MEMBER)?;
                let path = safe_name(
                    Path::new(name)
                        .file_stem()
                        .and_then(|part| part.to_str())
                        .ok_or("无文件名")?,
                )?;
                if self.add(Item {
                    path,
                    size: data.len() as u64,
                    compressed: None,
                    encrypted: false,
                })? {
                    self.consume(data.as_slice())?;
                }
            }
        } else if lower.ends_with(".tar") {
            self.tar(input)?;
        } else if (lower.ends_with(".7z") && magic == [0x37, 0x7a, 0xbc, 0xaf])
            || (lower.ends_with(".rar") && magic == *b"Rar!")
            || ((lower.ends_with(".tar.xz") || lower.ends_with(".txz"))
                && magic == [0xfd, 0x37, 0x7a, 0x58])
            || ((lower.ends_with(".tar.bz2") || lower.ends_with(".tbz2"))
                && magic.starts_with(b"BZh"))
        {
            self.secondary(input)?;
        } else {
            return Err("无法识别归档格式".into());
        }
        self.check()
    }

    #[cfg(target_os = "macos")]
    fn secondary(&mut self, input: Input) -> Result<()> {
        use std::process::{Command, Stdio};
        let Input::File(file) = input else {
            return Err("请先提取此归档".into());
        };
        let mut child = Command::new("/usr/bin/bsdtar")
            .args(["-cf", "-", "--format=pax", "@-"])
            .stdin(file)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "系统归档读取器不可用")?;
        let stdout = child.stdout.take().ok_or("归档读取失败")?;
        let (done, stop) = std::sync::mpsc::channel();
        let cancelled = self.request.cancelled.clone();
        let start = self.start;
        let watcher = std::thread::spawn(move || loop {
            if let Ok(Some(status)) = child.try_wait() {
                return Ok(status);
            }
            if stop.recv_timeout(std::time::Duration::from_millis(100))
                != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                || cancelled.load(Ordering::Relaxed)
                || start.elapsed().as_secs() >= 25
            {
                let _ = child.kill();
                return child.wait();
            }
        });
        let result = self.tar(stdout);
        if result.is_err() {
            let _ = done.send(());
        }
        let status = watcher
            .join()
            .map_err(|_| "归档读取异常")?
            .map_err(|_| "归档读取失败")?;
        result?;
        if !status.success() {
            return Err("系统不支持该归档或文件已加密".into());
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    fn secondary(&mut self, _input: Input) -> Result<()> {
        Err("此平台暂不支持该归档".into())
    }
}

pub(super) fn list(input: Input, name: &str, request: &Request) -> Result<Output> {
    let mut scan = Scan::new(request, None, None)?;
    scan.run(input, name)?;
    Ok(Output::Json(json!({"items":scan.items,"total":scan.total})))
}
pub(super) fn member(input: Input, name: &str, entry: &str, request: &Request) -> Result<Vec<u8>> {
    let mut scan = Scan::new(request, Some(entry), None)?;
    scan.run(input, name)?;
    scan.result.ok_or_else(|| "未找到归档成员".into())
}
pub(super) fn extract(input: Input, name: &str, request: &Request, root: &Path) -> Result<Output> {
    let parent = Path::new(name).parent().ok_or("无效目录")?;
    let destination = root.join(parent).canonicalize().map_err(|_| "目录不存在")?;
    if !destination.starts_with(root) {
        return Err("目标超出工作区".into());
    }
    let stem = Path::new(name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("files");
    let staging = tempfile::Builder::new()
        .prefix(&format!("{stem}-"))
        .tempdir_in(destination)
        .map_err(|_| "无法创建提取目录")?;
    let mut scan = Scan::new(request, request.entry.as_deref(), Some(staging.path()))?;
    scan.run(input, name)?;
    if std::fs::read_dir(staging.path())
        .map_err(|_| "提取失败")?
        .next()
        .is_none()
    {
        return Err("没有可提取的普通文件".into());
    }
    let directory = parent.join(staging.path().file_name().ok_or("无效目录")?);
    let _ = staging.keep();
    Ok(Output::Json(
        json!({"directory":directory.to_string_lossy().replace('\\',"/")}),
    ))
}

pub(super) fn check_workbook(bytes: &[u8]) -> Result<()> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| "无效工作簿")?;
    if zip.len() > 2048 {
        return Err("工作簿条目过多".into());
    }
    let mut remaining = 24 * MIB;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(|_| "工作簿受保护或损坏")?;
        let size = entry.size();
        remaining = remaining.checked_sub(size).ok_or("工作簿解压体积过大")?;
        limited(entry, size)?;
    }
    Ok(())
}
