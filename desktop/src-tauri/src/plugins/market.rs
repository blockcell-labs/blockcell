use super::{
    package::{Manifest, Package},
    registry::Installed,
};
use semver::Version;
use serde::Serialize;
use std::sync::OnceLock;

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Status {
    Install,
    Update,
    Installed,
    Conflict,
    Incompatible,
}

#[derive(Serialize)]
pub(super) struct Entry {
    manifest: &'static Manifest,
    pub status: Status,
}

fn samples() -> Result<&'static [Package; 2], String> {
    static SAMPLES: OnceLock<Result<[Package; 2], String>> = OnceLock::new();
    SAMPLES
        .get_or_init(|| Ok([Package::bundled(false)?, Package::bundled(true)?]))
        .as_ref()
        .map_err(Clone::clone)
}

fn status(installed: &[Installed], package: &Package) -> Status {
    let Some(current) = installed
        .iter()
        .find(|item| item.manifest.id == package.manifest.id)
    else {
        return Status::Install;
    };
    if !current.runnable {
        return Status::Conflict;
    }
    if current.digest == package.digest {
        return Status::Installed;
    }
    if let (Ok(next), Ok(old)) = (
        Version::parse(&package.manifest.version),
        Version::parse(&current.manifest.version),
    ) {
        if next.cmp_precedence(&old).is_gt() {
            return Status::Update;
        }
    }
    Status::Conflict
}

pub(super) fn catalog(installed: &[Installed]) -> Result<Vec<Entry>, String> {
    Ok(samples()?
        .iter()
        .map(|package| Entry {
            manifest: &package.manifest,
            status: status(installed, package),
        })
        .collect())
}

pub(super) fn preview(
    id: &str,
    version: &str,
) -> Result<(super::runtime::Preview, &'static Manifest), String> {
    use super::runtime::{Preview, DEMO_ID, SEARCH_ID};
    if let Some(package) = samples()?.iter().find(|package| {
        package.runnable && package.manifest.id == id && package.manifest.version == version
    }) {
        match id {
            DEMO_ID => return Ok((Preview::Board, &package.manifest)),
            SEARCH_ID => return Ok((Preview::Search, &package.manifest)),
            _ => {}
        }
    }
    Err("只能试用当前随应用提供的样例".into())
}

pub(super) fn resolve(installed: &[Installed], id: &str, version: &str) -> Result<Package, String> {
    samples()?
        .iter()
        .find(|package| {
            package.manifest.id == id
                && package.manifest.version == version
                && matches!(status(installed, package), Status::Install | Status::Update)
        })
        .cloned()
        .ok_or_else(|| "样例不存在、已安装或与本地版本冲突，请刷新后重试".into())
}
