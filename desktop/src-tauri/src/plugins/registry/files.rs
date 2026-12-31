use super::{db_error, Registry, STALE};
use crate::plugins::{
    package::{self, Package},
    signature::Keyring,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn directory(parent: &Path, name: &str, create: bool) -> Result<PathBuf, String> {
    if name.is_empty()
        || !package::portable_component(name)
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-+_".contains(&byte))
    {
        return Err("无效插件目录".into());
    }
    let path = parent.join(name);
    if create {
        match fs::create_dir(&path) {
            Ok(()) => (),
            Err(reason) if reason.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(reason) => return Err(reason.to_string()),
        }
    }
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Err("插件目录不存在或为链接".into());
    }
    #[cfg(windows)]
    package::open_entry(&path, true).map_err(|reason| reason.to_string())?;
    Ok(path)
}

impl Registry {
    fn parent(&self, id: &str, create: bool) -> Result<PathBuf, String> {
        directory(&directory(&self.1, "installed", create)?, id, create)
    }

    pub(super) fn write_version(
        &self,
        package: &Package,
        revision: &str,
    ) -> Result<String, String> {
        let parent = self.parent(&package.manifest.id, true)?;
        let folder = format!("{}-{}", package.manifest.version, &revision[..8]);
        let stage = tempfile::tempdir_in(&parent).map_err(|reason| reason.to_string())?;
        for (name, data) in &package.files {
            if !package::allowed(name, false) || name.ends_with('/') {
                return Err("安装包路径无效".into());
            }
            let path = stage.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).map_err(|reason| reason.to_string())?;
            fs::File::create_new(path)
                .and_then(|mut file| std::io::Write::write_all(&mut file, data))
                .map_err(|reason| reason.to_string())?;
        }
        fs::rename(stage.path(), parent.join(&folder)).map_err(|reason| reason.to_string())?;
        Ok(folder)
    }

    pub(super) fn read_version(&self, id: &str, folder: &str) -> Result<Package, String> {
        let path = directory(&self.parent(id, false)?, folder, false)?;
        #[cfg(unix)]
        let root = fs::File::open(path).map_err(|reason| reason.to_string())?;
        #[cfg(windows)]
        let root = path;
        let files = package::collect(&root, package::DirectoryKind::Installed)
            .map_err(|reason| reason.to_string())?;
        Package::from_files(files, Keyring::configured().ok())
    }

    pub(super) fn folders(&self, id: &str) -> Result<Vec<String>, String> {
        let mut query = self
            .0
            .prepare("SELECT folder,previous_folder FROM packages WHERE id=?1")
            .map_err(db_error)?;
        let mut rows = query.query([id]).map_err(db_error)?;
        let Some(row) = rows.next().map_err(db_error)? else {
            return Ok(Vec::new());
        };
        let names: [Option<String>; 2] =
            [row.get(0).map_err(db_error)?, row.get(1).map_err(db_error)?];
        Ok(names.into_iter().flatten().collect())
    }

    pub(super) fn discard(&self, id: &str, folders: Vec<String>) {
        let Ok(parent) = self.parent(id, false) else {
            return;
        };
        for folder in folders {
            if let Ok(path) = directory(&parent, &folder, false) {
                let _ = fs::remove_dir_all(path);
            }
        }
        let _ = fs::remove_dir(parent);
    }

    pub fn location(&self, id: &str, revision: &str) -> Result<PathBuf, String> {
        let folder: String = self
            .0
            .query_row(
                "SELECT folder FROM packages WHERE id=?1 AND revision=?2",
                [id, revision],
                |row| row.get(0),
            )
            .map_err(|_| STALE)?;
        directory(&self.parent(id, false)?, &folder, false)
    }
}
