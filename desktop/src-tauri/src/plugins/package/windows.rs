use super::{allowed, collect_file, DirectoryKind, MAX_FILE};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE,
};

pub(crate) fn open_entry(path: &Path, directory: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let metadata = file.metadata()?;
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.is_dir() != directory
        || (!directory
            && (!metadata.is_file() || info.nNumberOfLinks != 1 || metadata.len() > MAX_FILE))
    {
        return Err(io::Error::other("插件目录或文件不安全，拒绝链接和超大文件"));
    }
    Ok(file)
}

pub(crate) fn collect(
    root: &Path,
    source: DirectoryKind,
) -> Result<BTreeMap<String, Vec<u8>>, Box<dyn std::error::Error>> {
    let mut files = BTreeMap::new();
    let mut total = 0;
    let mut pending = vec![String::new()];
    let mut parents = vec![open_entry(root, true)?];
    let mut count = 0;
    while let Some(prefix) = pending.pop() {
        for item in fs::read_dir(root.join(&prefix))? {
            let item = item?;
            let leaf = item.file_name().into_string().map_err(|_| "文件名无效")?;
            let name = format!("{prefix}{leaf}");
            if (source == DirectoryKind::Project && name == ".git") || leaf == ".DS_Store" {
                continue;
            }
            let folder = item.file_type()?.is_dir();
            count += 1;
            if count > 32768
                || (source != DirectoryKind::Installed && name == "signature.json")
                || !(folder && name == "assets" || allowed(&name, folder))
            {
                return Err(format!("源码目录包含禁止条目或超过数量限制：{name}").into());
            }
            let entry = open_entry(&item.path(), folder)?;
            if folder {
                parents.push(entry);
                pending.push(format!("{name}/"));
            } else {
                let size = entry.metadata()?.len();
                collect_file(&mut files, &mut total, name, entry, size)?;
            }
        }
    }
    Ok(files)
}
