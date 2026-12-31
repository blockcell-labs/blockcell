use super::{
    market::Status,
    package::{Manifest, Package, MAX_ARCHIVE},
    registry::{Installed, PackageSource, Registry},
    signature,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::Url;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_INDEX: usize = 2 * 1024 * 1024;
#[cfg(all(target_os = "macos", any(test, feature = "market-publisher")))]
pub(crate) mod publisher;
const STALE: &str = "市场目录已变化或过期，请重新刷新";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn https(value: &str) -> Result<Url, String> {
    let url = Url::parse(value).map_err(|_| "市场地址无效")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("市场仅允许不含凭据的 HTTPS 地址".into());
    }
    Ok(url)
}

struct Channel {
    url: Url,
    keys: signature::Keyring,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    key_id: String,
    payload: String,
    signature: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    #[serde(skip)]
    signer: String,
    sequence: u64,
    issued_at: u64,
    expires_at: u64,
    withdrawn: Vec<Withdrawal>,
    releases: Vec<Release>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Withdrawal {
    id: String,
    version: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Release {
    manifest: Manifest,
    platform: String,
    changes: String,
    url: String,
    size: usize,
    sha256: String,
}

impl Channel {
    fn message(id: &str, raw: &[u8]) -> Vec<u8> {
        let mut message = format!("blockcell.catalog.v1\0{id}\0").into_bytes();
        message.extend_from_slice(raw);
        message
    }
    fn configured() -> Result<Self, String> {
        Ok(Self {
            url: https(option_env!("BLOCKCELL_PLUGIN_MARKET_URL").ok_or("此构建未配置在线市场")?)?,
            keys: signature::Keyring::configured()?.clone(),
        })
    }

    fn decode(&self, bytes: &[u8]) -> Result<Catalog, String> {
        let catalog = self.verify_history(bytes)?;
        self.keys.catalog(&catalog.signer)?;
        Ok(catalog)
    }

    fn verify_history(&self, bytes: &[u8]) -> Result<Catalog, String> {
        if bytes.len() > MAX_INDEX {
            return Err("目录过大".into());
        }
        let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| "市场签名封套无效")?;
        let key = self.keys.historical(&envelope.key_id)?;
        let raw = STANDARD
            .decode(envelope.payload)
            .map_err(|_| "市场目录编码无效")?;
        signature::verify_bytes(
            key,
            &Self::message(&envelope.key_id, &raw),
            &envelope.signature,
        )
        .map_err(|_| "市场目录验签失败")?;
        let mut catalog: Catalog = serde_json::from_slice(&raw).map_err(|_| "市场目录格式无效")?;
        catalog.signer = envelope.key_id;
        if !(1..=9_007_199_254_740_991).contains(&catalog.sequence)
            || catalog.issued_at >= catalog.expires_at
            || catalog.expires_at > 253402300799
            || catalog.releases.len() > 512
            || catalog.withdrawn.len() > 4096
        {
            return Err("市场目录序号、期限或条数无效".into());
        }
        let mut ids = HashSet::new();
        let mut withdrawals = HashSet::new();
        for item in &catalog.withdrawn {
            if !item.id.starts_with("blockcell.market.")
                || item.id.len() > 128
                || semver::Version::parse(&item.version).is_err()
                || !withdrawals.insert((&item.id, &item.version))
            {
                return Err("市场撤回记录无效".into());
            }
        }
        for release in &catalog.releases {
            if !release.manifest.requires_signature()
                || !ids.insert(&release.manifest.id)
                || https(&release.url)?.origin() != self.url.origin()
                || !(1..=MAX_ARCHIVE).contains(&release.size)
                || release.sha256.len() != 64
                || !release
                    .sha256
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                || release.changes.len() > 4096
            {
                return Err("市场条目标识、下载地址、大小或摘要无效".into());
            }
        }
        Ok(catalog)
    }

    fn raw(&self, db: &Connection) -> Result<Option<Vec<u8>>, String> {
        db.query_row(
            "SELECT envelope FROM market_cache WHERE channel=?1",
            [self.url.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| "市场缓存读取失败".into())
    }

    fn cached(&self, db: &Connection) -> Result<Option<Catalog>, String> {
        self.raw(db)?.map(|bytes| self.decode(&bytes)).transpose()
    }

    fn store(&self, registry: &mut Registry, bytes: &[u8], time: u64) -> Result<(), String> {
        let next = self.decode(bytes)?;
        if !next.valid(time) {
            return Err(STALE.into());
        }
        let tx = registry
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "市场缓存忙")?;
        if let Some(old) = self.raw(&tx)? {
            let previous = self.verify_history(&old)?;
            if next.sequence < previous.sequence
                || (next.sequence == previous.sequence && old != bytes)
            {
                return Err("拒绝回退目录或同序号替换".into());
            }
            let withdrawals: HashSet<_> = next
                .withdrawn
                .iter()
                .map(|item| (&item.id, &item.version))
                .collect();
            if previous
                .withdrawn
                .iter()
                .any(|item| !withdrawals.contains(&(&item.id, &item.version)))
            {
                return Err("拒绝删除历史撤回记录".into());
            }
        }
        for item in &next.withdrawn {
            tx.execute("DELETE FROM plugin_activation WHERE id=?1 AND revision IN (SELECT revision FROM packages WHERE id=?1 AND json_extract(manifest,'$.version')=?2)", [&item.id,&item.version]).map_err(|_| "无法撤销市场插件授权")?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO market_cache(channel,envelope) VALUES(?1,?2)",
            rusqlite::params![self.url.as_str(), bytes],
        )
        .map_err(|_| "无法写入市场缓存")?;
        tx.commit().map_err(|_| "无法保存市场缓存".into())
    }
}

impl Catalog {
    fn valid(&self, time: u64) -> bool {
        self.issued_at <= time && time < self.expires_at
    }
    fn withdrawn(&self, manifest: &Manifest) -> bool {
        self.withdrawn
            .iter()
            .any(|entry| entry.id == manifest.id && entry.version == manifest.version)
    }
    fn select(
        &self,
        sequence: u64,
        id: &str,
        version: &str,
        time: u64,
    ) -> Result<&Release, String> {
        if sequence != self.sequence || !self.valid(time) {
            return Err(STALE.into());
        }
        let release = self
            .releases
            .iter()
            .find(|item| item.manifest.id == id && item.manifest.version == version)
            .ok_or(STALE)?;
        if self.withdrawn(&release.manifest) || release.platform != "macos" {
            return Err("此版本已撤回或不适用于 macOS".into());
        }
        release.manifest.check_metadata()?;
        Ok(release)
    }
}

impl Release {
    fn unpack(&self, bytes: &[u8], channel: &Channel) -> Result<Package, String> {
        self.check_archive(bytes)?;
        let package = Package::read_with_key(bytes, Some(&channel.keys))?;
        if package.manifest != self.manifest {
            return Err("插件清单与签名目录不符".into());
        }
        Ok(package)
    }

    fn check_archive(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() != self.size || format!("{:x}", Sha256::digest(bytes)) != self.sha256 {
            return Err("下载大小或 SHA-256 与签名目录不符".into());
        }
        Ok(())
    }
    fn status(&self, installed: &[Installed]) -> Status {
        let Some(item) = installed
            .iter()
            .find(|item| item.manifest.id == self.manifest.id)
        else {
            return Status::Install;
        };
        if item.source != PackageSource::Official || item.manifest.author != self.manifest.author {
            return Status::Conflict;
        }
        if item.manifest == self.manifest {
            return Status::Installed;
        }
        if let (Ok(next), Ok(old)) = (
            semver::Version::parse(&self.manifest.version),
            semver::Version::parse(&item.manifest.version),
        ) {
            if next.cmp_precedence(&old).is_gt() {
                if self.manifest.migration_from(&item.manifest).is_err() {
                    return Status::Incompatible;
                }
                return Status::Update;
            }
        }
        Status::Conflict
    }
}

pub(super) fn check_install(
    db: &Connection,
    manifest: &Manifest,
    sequence: Option<u64>,
) -> Result<(), String> {
    if sequence.is_none()
        && (!manifest.requires_signature() || option_env!("BLOCKCELL_PLUGIN_MARKET_URL").is_none())
    {
        return Ok(());
    }
    let channel = Channel::configured()?;
    let cached = if sequence.is_some() {
        channel.cached(db)?
    } else {
        channel
            .raw(db)?
            .map(|bytes| channel.verify_history(&bytes))
            .transpose()?
    };
    if cached
        .as_ref()
        .is_some_and(|catalog| catalog.withdrawn(manifest))
    {
        return Err("此版本已从市场撤回".into());
    }
    if let Some(sequence) = sequence {
        let release = cached.as_ref().ok_or(STALE)?.select(
            sequence,
            &manifest.id,
            &manifest.version,
            now(),
        )?;
        if release.manifest != *manifest {
            return Err(STALE.into());
        }
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Snapshot {
    signer: Option<String>,
    primary_key: Option<String>,
    sequence: u64,
    issued_at: u64,
    expires_at: u64,
    expired: bool,
    entries: Vec<Card>,
    error: Option<String>,
}

#[derive(Serialize)]
struct Card {
    manifest: Manifest,
    status: Status,
    changes: String,
    size: usize,
}

pub(super) fn snapshot(root: &Path, installed: &[Installed]) -> Option<Snapshot> {
    option_env!("BLOCKCELL_PLUGIN_MARKET_URL")?;
    let mut view = Snapshot {
        signer: None,
        primary_key: signature::Keyring::configured()
            .ok()
            .map(|keys| keys.primary.clone()),
        sequence: 0,
        issued_at: 0,
        expires_at: 0,
        expired: false,
        entries: Vec::new(),
        error: None,
    };
    match Channel::configured().and_then(|channel| channel.cached(&Registry::open(root)?.0)) {
        Err(error) => view.error = Some(error),
        Ok(None) => (),
        Ok(Some(catalog)) => {
            view.signer = Some(catalog.signer.clone());
            view.sequence = catalog.sequence;
            view.issued_at = catalog.issued_at;
            view.expires_at = catalog.expires_at;
            view.expired = !catalog.valid(now());
            view.entries = catalog
                .releases
                .iter()
                .filter(|release| {
                    release.platform == "macos"
                        && !catalog.withdrawn(&release.manifest)
                        && release.manifest.check_metadata().is_ok()
                })
                .map(|release| Card {
                    manifest: release.manifest.clone(),
                    status: release.status(installed),
                    changes: release.changes.clone(),
                    size: release.size,
                })
                .collect();
        }
    }
    Some(view)
}

async fn fetch(url: Url, limit: usize) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "无法初始化市场连接")?;
    let mut response = client
        .get(url)
        .send()
        .await
        .map_err(|_| "无法连接市场，请检查网络后重试")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("市场请求失败（{}）", response.status().as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|size| size > limit as u64)
    {
        return Err("市场下载超过大小限制".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "市场下载中断，请重试")? {
        if chunk.len() > limit - bytes.len() {
            return Err("市场下载超过大小限制".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub(super) async fn refresh(root: std::path::PathBuf) -> Result<(), String> {
    let channel = Channel::configured()?;
    let bytes = fetch(channel.url.clone(), MAX_INDEX).await?;
    super::commands::blocking(move || channel.store(&mut Registry::open(&root)?, &bytes, now()))
        .await
}

pub(super) async fn download(
    root: std::path::PathBuf,
    installed: &[Installed],
    sequence: u64,
    id: &str,
    version: &str,
) -> Result<Package, String> {
    let channel = Channel::configured()?;
    let (catalog, channel) = super::commands::blocking(move || {
        let catalog = channel.cached(&Registry::open(&root)?.0)?.ok_or(STALE)?;
        Ok((catalog, channel))
    })
    .await?;
    let release = catalog.select(sequence, id, version, now())?;
    if !matches!(release.status(installed), Status::Install | Status::Update) {
        return Err("本机已安装此版本或来源冲突，请刷新".into());
    }
    let bytes = fetch(https(&release.url)?, release.size).await?;
    let id = id.to_owned();
    let version = version.to_owned();
    super::commands::blocking(move || {
        let release = catalog.select(sequence, &id, &version, now())?;
        release.unpack(&bytes, &channel)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::{json, Value};

    fn config() -> Channel {
        Channel {
            url: Url::parse("https://market.example/index.json").unwrap(),
            keys: signature::Keyring::new(
                "test",
                &STANDARD.encode(SigningKey::from_bytes(&[19; 32]).verifying_key().as_bytes()),
                None,
            )
            .unwrap(),
        }
    }

    fn index(sequence: u64) -> Value {
        let mut manifest = serde_json::to_value(Package::bundled(false).unwrap().manifest).unwrap();
        manifest["id"] = json!("blockcell.market.demo");
        json!({"sequence":sequence,"issuedAt":100,"expiresAt":200,"withdrawn":[],"releases":[{
            "manifest":manifest,"platform":"macos","changes":"新版","url":"https://market.example/demo.zip","size":3,"sha256":format!("{:x}",Sha256::digest(b"zip"))
        }]})
    }

    fn sign(value: Value) -> Vec<u8> {
        let payload = serde_json::to_vec(&value).unwrap();
        let mut message = b"blockcell.catalog.v1\0test\0".to_vec();
        message.extend(&payload);
        let signature = SigningKey::from_bytes(&[19; 32]).sign(&message);
        serde_json::to_vec(&json!({"keyId":"test","payload":STANDARD.encode(payload),"signature":STANDARD.encode(signature.to_bytes())})).unwrap()
    }

    #[test]
    fn market_skips_updates_without_a_direct_storage_migration() {
        let root = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(root.path()).unwrap();
        registry
            .install(&Package::bundled(false).unwrap(), None)
            .unwrap();
        let mut installed = registry.list().unwrap();
        installed[0].source = PackageSource::Official;
        installed[0].manifest.id = "blockcell.market.demo".into();
        let mut value = index(1);
        let mut manifest = serde_json::to_value(&installed[0].manifest).unwrap();
        manifest["version"] = json!("2.0.0");
        manifest["storageVersion"] = json!(2);
        value["releases"][0]["manifest"] = manifest;
        let status = |value| config().decode(&sign(value)).unwrap().releases[0].status(&installed);
        assert_eq!(status(value.clone()), Status::Incompatible);
        value["releases"][0]["manifest"]["storageMigrations"] = json!([{"from":1,"rename":[]}]);
        assert_eq!(status(value), Status::Update);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn downloaded_package_must_match_both_signatures_and_the_publisher() {
        let channel = config();
        let mut value = index(1);
        let release = &mut value["releases"][0];
        let (bytes, _) = super::super::package_tests::signed_archive(
            &release["manifest"].to_string(),
            &SigningKey::from_bytes(&[19; 32]),
        );
        release["size"] = json!(bytes.len());
        release["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        let catalog = channel.decode(&sign(value.clone())).unwrap();
        let package = catalog.releases[0].unpack(&bytes, &channel).unwrap();
        assert!(package.runnable);
        value["releases"][0]["manifest"]["author"] = json!("Another publisher");
        let mismatch = channel.decode(&sign(value)).unwrap();
        assert!(mismatch.releases[0].unpack(&bytes, &channel).is_err());
    }

    #[test]
    fn cache_rejects_replay_equivocation_tampering_and_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let channel = config();
        let bytes = sign(index(2));
        channel.store(&mut registry, &bytes, 150).unwrap();
        channel.store(&mut registry, &bytes, 150).unwrap();
        assert!(channel.store(&mut registry, &sign(index(1)), 150).is_err());
        let mut changed = index(2);
        changed["expiresAt"] = json!(201);
        assert!(channel.store(&mut registry, &sign(changed), 150).is_err());
        let mut tampered: Value = serde_json::from_slice(&bytes).unwrap();
        tampered["payload"] = json!(STANDARD.encode(serde_json::to_vec(&index(3)).unwrap()));
        assert!(channel
            .store(&mut registry, &serde_json::to_vec(&tampered).unwrap(), 150)
            .is_err());
        assert!(channel.store(&mut registry, &sign(index(3)), 200).is_err());
        assert!(channel.store(&mut registry, &sign(index(3)), 99).is_err());
        let cached = channel.cached(&registry.0).unwrap().unwrap();
        assert_eq!(cached.sequence, 2);
        assert!(cached
            .select(2, "blockcell.market.demo", "1.2.0", 150)
            .is_ok());
        assert!(cached
            .select(2, "blockcell.market.demo", "1.2.0", 200)
            .is_err());
        assert!(cached
            .select(1, "blockcell.market.demo", "1.2.0", 150)
            .is_err());
    }

    #[test]
    fn withdrawal_revokes_activation_and_cannot_disappear() {
        let root = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(root.path()).unwrap();
        let channel = config();
        let mut value = index(2);
        let manifest = value["releases"][0]["manifest"].to_string();
        let id = "blockcell.market.demo";
        registry.0.execute("INSERT INTO packages(id,revision,manifest,digest,folder) VALUES(?1,'rev',?2,'test','test')", [id,&manifest]).unwrap();
        registry
            .0
            .execute(
                "INSERT INTO plugin_activation VALUES(?1,'rev','test')",
                [id],
            )
            .unwrap();
        assert!(registry.activation_epoch("rev").is_ok());
        value["withdrawn"] = json!([{"id":id,"version":"1.2.0"}]);
        channel.store(&mut registry, &sign(value), 150).unwrap();
        assert!(registry.activation_epoch("rev").is_err());
        assert!(channel.store(&mut registry, &sign(index(3)), 150).is_err());
    }

    #[test]
    fn releases_are_same_origin_bounded_and_withdrawable() {
        let channel = config();
        for url in [
            "http://market.example/a",
            "https://market.example:8443/a",
            "https://other.example/a",
            "https://user@market.example/a",
        ] {
            let mut invalid = index(1);
            invalid["releases"][0]["url"] = json!(url);
            assert!(channel.decode(&sign(invalid)).is_err());
        }
        let mut value = index(1);
        value["withdrawn"] = json!([{"id":"blockcell.market.demo","version":"1.2.0"}]);
        let catalog = channel.decode(&sign(value)).unwrap();
        assert!(catalog
            .select(1, "blockcell.market.demo", "1.2.0", 150)
            .is_err());
        let release = &catalog.releases[0];
        assert!(release.check_archive(b"zip").is_ok());
        assert!(release.check_archive(b"zi").is_err());
        assert!(release.check_archive(b"bad").is_err());
    }
}
