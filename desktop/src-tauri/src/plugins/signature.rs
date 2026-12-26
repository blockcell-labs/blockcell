use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Role {
    Overlap,
    PackageOnly,
    Retired,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AdditionalKey {
    id: String,
    public_key: String,
    role: Role,
}

#[derive(Clone)]
pub(super) struct Keyring {
    pub primary: String,
    entries: BTreeMap<String, (VerifyingKey, Role)>,
}

impl Keyring {
    pub fn configured() -> Result<&'static Self, String> {
        static KEYS: std::sync::OnceLock<Result<Keyring, String>> = std::sync::OnceLock::new();
        KEYS.get_or_init(|| {
            Self::new(
                option_env!("BLOCKCELL_PLUGIN_KEY_ID").ok_or("缺少市场密钥标识")?,
                option_env!("BLOCKCELL_PLUGIN_PUBLIC_KEY").ok_or("缺少市场公钥")?,
                option_env!("BLOCKCELL_PLUGIN_TRUSTED_KEYS"),
            )
        })
        .as_ref()
        .map_err(Clone::clone)
    }

    pub fn new(id: &str, public: &str, extra: Option<&str>) -> Result<Self, String> {
        let additional: Vec<AdditionalKey> = serde_json::from_str(extra.unwrap_or("[]"))
            .map_err(|_| "BLOCKCELL_PLUGIN_TRUSTED_KEYS 格式无效")?;
        if additional.len() > 15 {
            return Err("市场公钥总数不得超过 16".into());
        }
        let mut ring = Self {
            primary: id.into(),
            entries: BTreeMap::new(),
        };
        ring.insert(id, public, Role::Overlap)?;
        for item in additional {
            ring.insert(&item.id, &item.public_key, item.role)?;
        }
        Ok(ring)
    }

    fn insert(&mut self, id: &str, public: &str, role: Role) -> Result<(), String> {
        if !(1..=64).contains(&id.len())
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err("市场密钥标识仅允许 1–64 位字母、数字、点、横线或下划线".into());
        }
        let bytes: [u8; 32] = STANDARD
            .decode(public)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or("应用签名公钥配置无效")?;
        let key = VerifyingKey::from_bytes(&bytes).map_err(|_| "应用签名公钥无效")?;
        if key.is_weak()
            || self.entries.contains_key(id)
            || self.entries.values().any(|(known, _)| known == &key)
        {
            return Err("市场公钥不安全或密钥标识、公钥重复".into());
        }
        self.entries.insert(id.into(), (key, role));
        Ok(())
    }

    fn lookup(&self, id: &str) -> Result<&(VerifyingKey, Role), String> {
        self.entries
            .get(id)
            .ok_or_else(|| "当前应用不信任此签名密钥".into())
    }

    pub fn catalog(&self, id: &str) -> Result<&VerifyingKey, String> {
        let (key, role) = self.lookup(id)?;
        if !matches!(role, Role::Overlap) {
            return Err("目录签名密钥已停用，请刷新在线目录".into());
        }
        Ok(key)
    }

    pub fn historical(&self, id: &str) -> Result<&VerifyingKey, String> {
        Ok(&self.lookup(id)?.0)
    }
}

#[test]
fn pinned_keys_reject_invalid_or_ambiguous_configuration() {
    let public = STANDARD.encode(
        ed25519_dalek::SigningKey::from_bytes(&[71; 32])
            .verifying_key()
            .as_bytes(),
    );
    let other = STANDARD.encode(
        ed25519_dalek::SigningKey::from_bytes(&[72; 32])
            .verifying_key()
            .as_bytes(),
    );
    for (id, encoded, role) in [
        ("main", &other, "overlap"),
        ("other", &public, "retired"),
        ("bad id", &other, "overlap"),
        ("other", &other, "unknown"),
    ] {
        let extra = serde_json::json!([{"id":id,"publicKey":encoded,"role":role}]);
        assert!(Keyring::new("main", &public, Some(&extra.to_string())).is_err());
    }
    assert!(Keyring::new("main", &STANDARD.encode([0; 32]), None).is_err());
    assert!(Keyring::new("main", "invalid", None).is_err());
    assert!(Keyring::new("", &public, None).is_err());
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Envelope {
    key_id: String,
    files: Vec<Entry>,
    signature: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    sha256: String,
    size: usize,
}

pub(super) fn verify(
    files: &BTreeMap<String, Vec<u8>>,
    trusted: Option<&Keyring>,
) -> Result<String, String> {
    let envelope: Envelope = serde_json::from_slice(
        files
            .get("signature.json")
            .ok_or("此标识要求有效的插件签名")?,
    )
    .map_err(|_| "插件签名格式无效")?;
    let (key, role) = trusted
        .ok_or("未配置有效的插件信任密钥")?
        .lookup(&envelope.key_id)?;
    if matches!(role, Role::Retired) {
        return Err("插件签名密钥已退役".into());
    }
    let entries = file_entries(files);
    if entries != envelope.files {
        return Err("插件内容与签名文件列表不一致".into());
    }
    verify_bytes(
        key,
        &payload(&envelope.key_id, &entries)?,
        &envelope.signature,
    )?;
    Ok(envelope.key_id)
}

fn file_entries(files: &BTreeMap<String, Vec<u8>>) -> Vec<Entry> {
    files
        .iter()
        .filter(|(path, _)| path.as_str() != "signature.json")
        .map(|(path, data)| Entry {
            path: path.clone(),
            sha256: format!("{:x}", Sha256::digest(data)),
            size: data.len(),
        })
        .collect()
}

fn payload(id: &str, entries: &[Entry]) -> Result<Vec<u8>, String> {
    let mut payload = format!("blockcell.package.v1\0{id}\0").into_bytes();
    serde_json::to_writer(&mut payload, &entries).map_err(|_| "无法编码文件列表")?;
    Ok(payload)
}

#[cfg(any(test, feature = "market-publisher"))]
pub(super) fn sign(
    files: &BTreeMap<String, Vec<u8>>,
    id: &str,
    key: &ed25519_dalek::SigningKey,
) -> Result<Vec<u8>, String> {
    use ed25519_dalek::Signer;
    let files = file_entries(files);
    let signature = STANDARD.encode(key.sign(&payload(id, &files)?).to_bytes());
    serde_json::to_vec(&Envelope {
        key_id: id.into(),
        files,
        signature,
    })
    .map_err(|_| "无法生成插件签名".into())
}

pub(super) fn verify_bytes(
    key: &VerifyingKey,
    payload: &[u8],
    signature: &str,
) -> Result<(), String> {
    let signature = STANDARD
        .decode(signature)
        .ok()
        .and_then(|bytes| Signature::from_slice(&bytes).ok())
        .ok_or("插件签名格式无效")?;
    key.verify_strict(payload, &signature)
        .map_err(|_| "插件签名校验失败".into())
}
