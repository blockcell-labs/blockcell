use super::{now, Catalog, Channel, Envelope, Release, Withdrawal, MAX_INDEX};
use crate::plugins::{
    package::{self, Package},
    signature,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signer, SigningKey};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};
use tempfile::NamedTempFile;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Files = BTreeMap<String, Vec<u8>>;

fn collect(root: &Path) -> Result<Files> {
    if let Some(key) = std::env::var_os("BLOCKCELL_PLUGIN_SIGNING_KEY_FILE") {
        ensure_key_outside(Path::new(&key), root)?;
    }
    let folder = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(root)?;
    let files = package::collect(&folder, package::DirectoryKind::Publisher)?;
    if files.len() > 255 {
        return Err("源码目录超过 255 项".into());
    }
    Ok(files)
}

fn write_atomic(path: &Path, bytes: &[u8], replace: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    file.as_file().sync_all()?;
    if replace {
        file.persist(path)?;
    } else {
        file.persist_noclobber(path)?;
    }
    Ok(())
}

struct Publisher {
    key: SigningKey,
    channel: Channel,
}

fn pack(src: &Path, zip: &Path) -> Result<()> {
    let package = Package::from_files(collect(src)?, None)?;
    let bytes = package.archive()?;
    Package::read_with_key(&bytes, None)?;
    write_atomic(zip, &bytes, false)?;
    println!("未签名 ZIP: {}", zip.display());
    Ok(())
}

fn keygen(path: &Path) -> Result<()> {
    let mut seed = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut seed)?;
    let key = SigningKey::from_bytes(&seed);
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&seed)?;
    file.sync_all()?;
    println!(
        "BLOCKCELL_PLUGIN_PUBLIC_KEY={}",
        STANDARD.encode(key.verifying_key().as_bytes())
    );
    Ok(())
}

fn ensure_key_outside(path: &Path, directory: &Path) -> Result<()> {
    if path.canonicalize()?.starts_with(directory.canonicalize()?) {
        return Err("私钥不能放在插件源码或发布目录中".into());
    }
    Ok(())
}

fn load_key(path: &Path, out: &Path) -> Result<SigningKey> {
    ensure_key_outside(path, out)?;
    let mut file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.mode() & 0o077 != 0
        || metadata.len() != 32
    {
        return Err("私钥必须是仅限本人读取的 32 字节独立文件".into());
    }
    let mut seed = [0u8; 32];
    file.read_exact(&mut seed)?;
    Ok(SigningKey::from_bytes(&seed))
}

#[cfg(feature = "market-publisher")]
pub fn run_market_publisher() -> Result<()> {
    use std::env;
    let usage="plugin-market pack <源码目录> <输出.zip> | keygen <私钥文件> | init <发布目录> | publish <发布目录> <源码目录> <版本说明> | withdraw <发布目录> <ID> <版本> | renew <发布目录> | verify <发布目录> | verify-live <发布目录>";
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    let (out, change) = match args.as_slice() {
        [] | ["--help"] => {
            println!("{usage}");
            return Ok(());
        }
        ["pack", src, zip] => return pack(Path::new(src), Path::new(zip)),
        ["keygen", path] => return keygen(Path::new(path)),
        ["init", out] => (*out, Change::Init),
        ["publish", out, src, changes] => (*out, Change::Publish(Path::new(src), changes)),
        ["withdraw", out, id, version] => (*out, Change::Withdraw(id, version)),
        ["renew", out] => (*out, Change::Renew),
        ["verify" | "verify-live", out] => (*out, Change::Renew),
        _ => return Err(usage.into()),
    };
    let channel = Channel {
        url: super::https(
            &env::var("BLOCKCELL_PLUGIN_MARKET_URL")
                .map_err(|_| "请设置 BLOCKCELL_PLUGIN_MARKET_URL")?,
        )?,
        keys: signature::Keyring::new(
            &env::var("BLOCKCELL_PLUGIN_KEY_ID").map_err(|_| "请设置 BLOCKCELL_PLUGIN_KEY_ID")?,
            &env::var("BLOCKCELL_PLUGIN_PUBLIC_KEY")
                .map_err(|_| "请设置 BLOCKCELL_PLUGIN_PUBLIC_KEY")?,
            env::var_os("BLOCKCELL_PLUGIN_TRUSTED_KEYS")
                .map(|value| value.into_string().map_err(|_| "市场公钥列表编码无效"))
                .transpose()?
                .as_deref(),
        )?,
    };
    if !channel.url.path().ends_with("/index.json") || channel.url.query().is_some() {
        return Err("密钥标识不能为空，市场地址应以 /index.json 结尾且不带查询参数".into());
    }
    let out = Path::new(out);
    if matches!(args[0], "verify" | "verify-live") {
        let count = tauri::async_runtime::block_on(verify_release(
            &channel,
            out,
            args[0] == "verify-live",
        ))?;
        println!("已验证签名目录和 {count} 个可用插件包");
        return Ok(());
    }
    if matches!(change, Change::Init) {
        fs::create_dir_all(out)?;
    }
    let seed = env::var_os("BLOCKCELL_PLUGIN_SIGNING_KEY_FILE")
        .ok_or("请设置 BLOCKCELL_PLUGIN_SIGNING_KEY_FILE")?;
    let key = load_key(Path::new(&seed), out)?;
    if channel.keys.catalog(&channel.keys.primary)? != &key.verifying_key() {
        return Err("私钥与配置的市场公钥不匹配".into());
    }
    Publisher { key, channel }.update(out, change)
}

fn release_directory(path: &Path) -> Result<File> {
    Ok(File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?)
}

fn read_artifact(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 || meta.len() > limit as u64 {
        return Err("发布文件必须是独立的普通文件，且不得超限".into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != meta.len() {
        return Err("发布文件在读取时发生变化".into());
    }
    Ok(bytes)
}

fn audit_public_files(out: &Path, catalog: &Catalog) -> Result<()> {
    let active: std::collections::HashSet<_> = catalog
        .releases
        .iter()
        .filter(|release| !catalog.withdrawn(&release.manifest))
        .map(|release| release.sha256.as_str())
        .collect();
    for entry in fs::read_dir(out)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "发布文件名无效")?;
        if name == "index.json" {
            continue;
        }
        let digest = name
            .strip_suffix(".zip")
            .filter(|value| {
                value.len() == 64
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            })
            .ok_or("公开目录只能包含 index.json 和以 SHA-256 命名的 ZIP，请移出无关文件")?;
        if !entry.file_type()?.is_file() {
            return Err("公开目录不得包含链接或子目录".into());
        }
        if !active.contains(digest) {
            let archive = read_artifact(&entry.path(), package::MAX_ARCHIVE)?;
            if format!("{:x}", Sha256::digest(&archive)) != digest
                || !archive.starts_with(b"PK\x03\x04")
            {
                return Err("历史 ZIP 文件内容与归档名称不符".into());
            }
        }
    }
    Ok(())
}

async fn verify_release(channel: &Channel, out: &Path, live: bool) -> Result<usize> {
    let lock = release_directory(out)?;
    lock.try_lock_shared().map_err(|_| "发布目录正被使用")?;
    let index = read_artifact(&out.join("index.json"), MAX_INDEX)?;
    let catalog = channel.decode(&index)?;
    if !catalog.valid(now()) {
        return Err("发布目录已过期或尚未生效".into());
    }
    audit_public_files(out, &catalog)?;
    if live && super::fetch(channel.url.clone(), MAX_INDEX).await? != index {
        return Err("线上目录与待验收版本不一致".into());
    }
    let mut count = 0;
    for release in &catalog.releases {
        if catalog.withdrawn(&release.manifest) {
            continue;
        }
        let name = format!("{}.zip", release.sha256);
        let url = channel.url.join(&name)?;
        if release.platform != "macos" || url.as_str() != release.url {
            return Err("发布平台或归档地址不匹配".into());
        }
        let bytes = read_artifact(&out.join(name), release.size)?;
        if !release.unpack(&bytes, channel)?.runnable {
            return Err("市场包不符合运行要求".into());
        }
        if live && super::fetch(url, release.size).await? != bytes {
            return Err("线上插件包与发布文件不一致".into());
        }
        count += 1;
    }
    if live && super::fetch(channel.url.clone(), MAX_INDEX).await? != index {
        return Err("验收期间线上目录发生变化，请重新核对".into());
    }
    if !catalog.valid(now()) || read_artifact(&out.join("index.json"), MAX_INDEX)? != index {
        return Err("验收期间市场目录发生变化或过期".into());
    }
    Ok(count)
}

enum Change<'a> {
    Init,
    Publish(&'a Path, &'a str),
    Withdraw(&'a str, &'a str),
    Renew,
}

impl Publisher {
    fn signed_package(&self, src: &Path) -> Result<Package> {
        let mut files = collect(src)?;
        let envelope = signature::sign(&files, &self.channel.keys.primary, &self.key)?;
        files.insert("signature.json".into(), envelope);
        let trusted = Some(&self.channel.keys);
        let package = Package::from_files(files, trusted)?;
        Package::read_with_key(&package.archive()?, trusted)?;
        Ok(package)
    }

    fn encode(&self, catalog: &Catalog) -> Result<Vec<u8>> {
        let raw = serde_json::to_vec(catalog)?;
        let signature = self
            .key
            .sign(&Channel::message(&self.channel.keys.primary, &raw));
        let bytes = serde_json::to_vec(&Envelope {
            key_id: self.channel.keys.primary.clone(),
            payload: STANDARD.encode(raw),
            signature: STANDARD.encode(signature.to_bytes()),
        })?;
        self.channel.decode(&bytes)?;
        Ok(bytes)
    }

    fn update(&self, out: &Path, change: Change<'_>) -> Result<()> {
        fs::create_dir_all(out)?;
        let lock = release_directory(out)?;
        lock.try_lock().map_err(|_| "发布目录正被使用")?;
        let index = out.join("index.json");
        let init = matches!(change, Change::Init);
        let mut catalog = if init {
            if fs::read_dir(out)?.next().is_some() {
                return Err("仅允许在空目录初始化市场".into());
            }
            Catalog {
                signer: String::new(),
                sequence: 0,
                issued_at: 0,
                expires_at: 0,
                withdrawn: Vec::new(),
                releases: Vec::new(),
            }
        } else {
            self.channel.decode(&read_artifact(&index, MAX_INDEX)?)?
        };
        let mut artifact = None;
        match change {
            Change::Publish(src, changes) => {
                let package = self.signed_package(src)?;
                if !package.runnable {
                    return Err("市场包不符合工作区插件运行要求".into());
                }
                let bytes = package.archive()?;
                let manifest = package.manifest;
                if catalog.withdrawn(&manifest) {
                    return Err("不能重新发布已撤回版本".into());
                }
                if let Some(old) = catalog
                    .releases
                    .iter()
                    .find(|item| item.manifest.id == manifest.id)
                {
                    if old.manifest.author != manifest.author
                        || !Version::parse(&manifest.version)?
                            .cmp_precedence(&Version::parse(&old.manifest.version)?)
                            .is_gt()
                    {
                        return Err("发布者必须一致，且版本必须递增".into());
                    }
                    manifest.migration_from(&old.manifest)?;
                }
                let sha256 = format!("{:x}", Sha256::digest(&bytes));
                let name = format!("{sha256}.zip");
                let url = self.channel.url.join(&name)?.to_string();
                catalog
                    .releases
                    .retain(|entry| entry.manifest.id != manifest.id);
                catalog.releases.push(Release {
                    manifest,
                    platform: "macos".into(),
                    changes: changes.into(),
                    url,
                    size: bytes.len(),
                    sha256,
                });
                artifact = Some((out.join(name), bytes));
            }
            Change::Withdraw(id, version) => {
                let current = catalog
                    .releases
                    .iter()
                    .find(|entry| entry.manifest.id == id)
                    .ok_or("目录中没有此插件")?;
                if Version::parse(version)?
                    .cmp_precedence(&Version::parse(&current.manifest.version)?)
                    .is_gt()
                    || catalog
                        .withdrawn
                        .iter()
                        .any(|entry| entry.id == id && entry.version == version)
                {
                    return Err("撤回版本高于当前版本或已撤回".into());
                }
                catalog.withdrawn.push(Withdrawal {
                    id: id.into(),
                    version: version.into(),
                });
            }
            Change::Init | Change::Renew => {}
        }
        catalog.sequence += 1;
        catalog.issued_at = now();
        catalog.expires_at = catalog.issued_at + 7 * 86400;
        let bytes = self.encode(&catalog)?;
        if let Some((path, zip)) = artifact {
            if path.try_exists()? {
                if !path.symlink_metadata()?.is_file()
                    || path.metadata()?.len() != zip.len() as u64
                    || fs::read(&path)? != zip
                {
                    return Err("已有归档内容异常，拒绝覆盖".into());
                }
            } else {
                write_atomic(&path, &zip, false)?;
            }
            println!("ZIP: {}", path.display());
        }
        write_atomic(&index, &bytes, !init)?;
        println!(
            "目录 #{}: {}，有效期 7 天",
            catalog.sequence,
            index.display()
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::https;
    use super::*;
    use std::os::unix::fs::symlink;

    fn source(root: &Path, version: &str) {
        let (manifest, script, style) = crate::plugins::runtime::sample(false, false);
        fs::write(
            root.join("manifest.json"),
            manifest
                .replace("local.demo.stock-board", "blockcell.market.board")
                .replace("1.0.0", version),
        )
        .unwrap();
        fs::write(root.join("main.js"), script).unwrap();
        fs::write(root.join("styles.css"), style).unwrap();
    }

    fn publisher() -> Publisher {
        let key = SigningKey::from_bytes(&[29; 32]);
        let channel = Channel {
            url: https("https://example.org/plugins/index.json").unwrap(),
            keys: signature::Keyring::new(
                "test",
                &STANDARD.encode(key.verifying_key().as_bytes()),
                None,
            )
            .unwrap(),
        };
        Publisher { key, channel }
    }

    #[test]
    fn release_checks_reject_unexpected_files_and_non_regular_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("public");
        let tool = publisher();
        tool.update(&output, Change::Init).unwrap();
        let verify =
            || tauri::async_runtime::block_on(verify_release(&tool.channel, &output, false));
        assert_eq!(verify().unwrap(), 0);
        let extra = output.join(".env");
        fs::write(&extra, "not a public artifact").unwrap();
        assert!(verify().is_err());
        fs::remove_file(extra).unwrap();
        let artifact = output.join(format!("{}.zip", "0".repeat(64)));
        symlink(output.join("index.json"), &artifact).unwrap();
        assert!(verify().is_err());
        fs::remove_file(&artifact).unwrap();
        fs::write(&artifact, "not an archive").unwrap();
        assert!(verify().is_err());
        fs::remove_file(artifact).unwrap();
        let alias = dir.path().join("linked");
        symlink(&output, &alias).unwrap();
        assert!(
            tauri::async_runtime::block_on(verify_release(&tool.channel, &alias, false)).is_err()
        );
        assert!(tool.update(&alias, Change::Renew).is_err());
        let lock = File::open(&output).unwrap();
        lock.try_lock().unwrap();
        assert!(verify().is_err());
    }

    #[test]
    fn publishing_incompatible_storage_never_changes_the_live_index() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("public");
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        let tool = publisher();
        tool.update(&output, Change::Init).unwrap();
        let publish = |version: &str, schema: u32, migrations: serde_json::Value| {
            source(&src, version);
            let path = src.join("manifest.json");
            let mut manifest: serde_json::Value =
                serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            manifest["capabilities"] = serde_json::json!(["ui.workspace", "storage.private"]);
            manifest["storageVersion"] = schema.into();
            manifest["storageMigrations"] = migrations;
            fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            tool.update(&output, Change::Publish(&src, "升级"))
        };
        let index = || fs::read(output.join("index.json")).unwrap();
        publish("1.0.0", 1, serde_json::json!([])).unwrap();
        let first = index();
        assert!(publish("2.0.0", 2, serde_json::json!([])).is_err());
        assert_eq!(index(), first);
        publish("2.0.0", 2, serde_json::json!([{"from":1,"rename":[]}])).unwrap();
        let second = index();
        assert!(publish("3.0.0", 1, serde_json::json!([])).is_err());
        assert_eq!(index(), second);
        assert_eq!(
            tauri::async_runtime::block_on(verify_release(&tool.channel, &output, false)).unwrap(),
            1
        );
    }

    #[test]
    fn rotation_preserves_packages_and_cache_history_without_trusting_retired_catalogs() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("public");
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        source(&src, "1.0.0");
        let old = publisher();
        old.update(&output, Change::Init).unwrap();
        old.update(&output, Change::Publish(&src, "初版")).unwrap();
        let index = output.join("index.json");
        let original = fs::read(&index).unwrap();
        let mut registry = crate::plugins::registry::Registry::open(dir.path()).unwrap();
        old.channel.store(&mut registry, &original, now()).unwrap();
        let rotate = |role: &str| {
            let key = SigningKey::from_bytes(&[30; 32]);
            let extra = serde_json::json!([{"id":"test","publicKey":STANDARD.encode(old.key.verifying_key().as_bytes()),"role":role}]);
            let keys = signature::Keyring::new(
                "next",
                &STANDARD.encode(key.verifying_key().as_bytes()),
                Some(&extra.to_string()),
            )
            .unwrap();
            Publisher {
                key,
                channel: Channel {
                    url: old.channel.url.clone(),
                    keys,
                },
            }
        };
        let next = rotate("overlap");
        next.update(&output, Change::Renew).unwrap();
        let renewed = fs::read(index).unwrap();
        let compatible = rotate("packageOnly");
        assert!(compatible.channel.decode(&original).is_err());
        assert_eq!(
            tauri::async_runtime::block_on(verify_release(&compatible.channel, &output, false))
                .unwrap(),
            1
        );
        let retired = rotate("retired");
        assert!(
            tauri::async_runtime::block_on(verify_release(&retired.channel, &output, false))
                .is_err()
        );
        assert!(retired.channel.cached(&registry.0).is_err());
        let mut catalog = retired.channel.decode(&renewed).unwrap();
        assert_eq!(catalog.signer, "next");
        catalog.sequence = 1;
        assert!(retired
            .channel
            .store(&mut registry, &retired.encode(&catalog).unwrap(), now())
            .is_err());
        retired
            .channel
            .store(&mut registry, &renewed, now())
            .unwrap();
        assert_eq!(
            retired
                .channel
                .cached(&registry.0)
                .unwrap()
                .unwrap()
                .sequence,
            3
        );
    }

    #[test]
    fn publish_upgrade_withdraw_and_renew_roundtrip_through_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("public");
        let src = dir.path().join("src");
        fs::create_dir(&src).unwrap();
        source(&src, "1.0.0");
        let tool = publisher();
        let read = || {
            tool.channel
                .decode(&fs::read(output.join("index.json")).unwrap())
                .unwrap()
        };
        let publish = || tool.update(&output, Change::Publish(&src, "初版"));
        assert!(publish().is_err());
        tool.update(&output, Change::Init).unwrap();
        assert!(tool.update(&output, Change::Init).is_err());
        publish().unwrap();
        let catalog = read();
        let release = catalog
            .select(2, "blockcell.market.board", "1.0.0", now())
            .unwrap();
        let file = release
            .url
            .strip_prefix("https://example.org/plugins/")
            .unwrap();
        let zip = fs::read(output.join(file)).unwrap();
        assert_eq!(
            tauri::async_runtime::block_on(verify_release(&tool.channel, &output, false)).unwrap(),
            1
        );
        fs::write(output.join(file), b"corrupt").unwrap();
        assert!(
            tauri::async_runtime::block_on(verify_release(&tool.channel, &output, false)).is_err()
        );
        fs::write(output.join(file), &zip).unwrap();
        assert!(release.unpack(&zip, &tool.channel).unwrap().runnable);
        assert!(publish().is_err());
        source(&src, "2.0.0");
        publish().unwrap();
        source(&src, "1.5.0");
        assert!(publish().is_err());
        assert_eq!(read().sequence, 3);
        tool.update(&output, Change::Withdraw("blockcell.market.board", "2.0.0"))
            .unwrap();
        assert!(read()
            .select(4, "blockcell.market.board", "2.0.0", now())
            .is_err());
        source(&src, "2.0.0");
        assert!(publish().is_err());
        source(&src, "2.1.0");
        publish().unwrap();
        tool.update(&output, Change::Renew).unwrap();
        assert_eq!(read().sequence, 6);
        assert_eq!(read().withdrawn.len(), 1);
        assert_eq!(fs::read(output.join(file)).unwrap(), zip);
        fs::write(output.join("index.json"), b"broken").unwrap();
        assert!(tool.update(&output, Change::Renew).is_err());
        assert_eq!(fs::read(output.join("index.json")).unwrap(), b"broken");
    }

    #[test]
    fn local_pack_needs_no_key_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let zip = dir.path().join("share.zip");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/plugins/stock-board");
        pack(&src, &zip).unwrap();
        assert!(Package::read(&fs::read(&zip).unwrap()).unwrap().runnable);
        assert!(pack(&src, &zip).is_err());
    }

    #[test]
    fn private_seed_is_exclusive_and_never_in_public_directory() {
        let dir = tempfile::tempdir().unwrap();
        let seed = dir.path().join("key");
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        keygen(&seed).unwrap();
        assert!(keygen(&seed).is_err());
        assert!(load_key(&seed, dir.path()).is_err());
        assert!(load_key(&seed, &out).is_ok());
        fs::set_permissions(&seed, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load_key(&seed, &out).is_err());
    }

    #[test]
    fn source_rejects_unexpected_files_and_links() {
        let dir = tempfile::tempdir().unwrap();
        source(dir.path(), "1.0.0");
        fs::write(dir.path().join(".env"), b"private").unwrap();
        assert!(collect(dir.path()).is_err());
        fs::remove_file(dir.path().join(".env")).unwrap();
        symlink("main.js", dir.path().join("LICENSE")).unwrap();
        assert!(collect(dir.path()).is_err());
    }
}
