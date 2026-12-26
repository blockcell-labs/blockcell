use super::{GatewayState, Json, State};
use anyhow::{anyhow, ensure, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use ring::{
    aead, agreement, hkdf,
    rand::{SecureRandom, SystemRandom},
    signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_FIXED_SIGNING},
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) fn contact() -> Option<String> {
    std::env::var("BLOCKCELL_WEB_PUSH_CONTACT")
        .ok()
        .filter(|value| {
            value.starts_with("mailto:")
                && value.contains('@')
                && value.len() <= 254
                && !value.contains(char::is_whitespace)
        })
}

fn database(base: &Path) -> Result<Connection> {
    let path = base.join("web_push.sqlite");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Err(error) = options.open(&path) {
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
    }
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS identity(id INTEGER PRIMARY KEY, private BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS subscriptions(agent TEXT, device BLOB, endpoint TEXT NOT NULL, public BLOB NOT NULL, auth BLOB NOT NULL, PRIMARY KEY(agent,device));")?;
    Ok(db)
}

fn identity(db: &Connection) -> Result<EcdsaKeyPair> {
    let rng = SystemRandom::new();
    let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
    if !db
        .prepare("SELECT 1 FROM identity WHERE id=1")?
        .exists([])?
    {
        let key = EcdsaKeyPair::generate_pkcs8(algorithm, &rng)
            .map_err(|_| anyhow!("push key generation"))?;
        db.execute(
            "INSERT OR IGNORE INTO identity VALUES(1,?1)",
            [key.as_ref()],
        )?;
    }
    let bytes: Vec<u8> = db.query_row("SELECT private FROM identity WHERE id=1", [], |row| {
        row.get(0)
    })?;
    EcdsaKeyPair::from_pkcs8(algorithm, &bytes, &rng).map_err(|_| anyhow!("invalid push identity"))
}

pub(super) async fn config(State(state): State<GatewayState>) -> Json<Value> {
    if contact().is_none() {
        return Json(json!({"publicKey":null}));
    }
    let base = state.paths.base.clone();
    let result = blockcell_core::blocking::spawn_blocking(move || -> Result<_> {
        Ok(B64.encode(identity(&database(&base)?)?.public_key()))
    })
    .await;
    match result {
        Ok(Ok(key)) => Json(json!({"publicKey":key})),
        _ => Json(json!({"error":"无法读取推送配置"})),
    }
}

#[derive(Deserialize)]
pub(super) struct Registration {
    action: String,
    agent: String,
    device: String,
    subscription: Option<Subscription>,
}

#[derive(Deserialize)]
struct Subscription {
    endpoint: String,
    keys: Keys,
}
#[derive(Deserialize)]
struct Keys {
    p256dh: String,
    auth: String,
}

fn endpoint(value: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(value)?;
    ensure!(
        value.len() <= 4096
            && url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.path().len() > 1
    );
    let host = url.host_str().unwrap_or_default();
    ensure!(
        matches!(
            host,
            "fcm.googleapis.com" | "updates.push.services.mozilla.com" | "web.push.apple.com"
        ) || host.ends_with(".push.apple.com")
            || host.ends_with(".notify.windows.com")
    );
    Ok(url)
}

fn device_hash(device: &str) -> Option<Vec<u8>> {
    (device.len() == 64 && device.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| Sha256::digest(device).to_vec())
}

fn register(db: &Connection, input: Registration) -> Result<bool> {
    let device = device_hash(&input.device).ok_or_else(|| anyhow!("invalid device"))?;
    let agent = input.agent;
    match input.action.as_str() {
        "subscribe" => {
            ensure!(contact().is_some());
            let sub = input
                .subscription
                .ok_or_else(|| anyhow!("subscription missing"))?;
            endpoint(&sub.endpoint)?;
            let public = B64.decode(sub.keys.p256dh)?;
            let auth = B64.decode(sub.keys.auth)?;
            ensure!(public.len() == 65 && auth.len() == 16);
            let _ = encrypt(&public, &auth, b"validation")
                .map_err(|_| anyhow!("invalid subscription"))?;
            db.execute("INSERT INTO subscriptions(agent,device,endpoint,public,auth) VALUES(?1,?2,?3,?4,?5)
                ON CONFLICT(agent,device) DO UPDATE SET endpoint=excluded.endpoint,public=excluded.public,auth=excluded.auth",
                params![agent,device,sub.endpoint,public,auth])?;
        }
        "unsubscribe" => {
            db.execute(
                "DELETE FROM subscriptions WHERE agent=?1 AND device=?2",
                params![agent, device],
            )?;
        }
        "status" => (),
        _ => return Err(anyhow!("unknown action")),
    }
    Ok(db
        .prepare("SELECT 1 FROM subscriptions WHERE agent=?1 AND device=?2")?
        .exists(params![agent, device])?)
}

pub(super) async fn manage(
    State(state): State<GatewayState>,
    Json(input): Json<Registration>,
) -> Json<Value> {
    let Ok(agent) = super::resolve_requested_agent_id(&state.config, Some(&input.agent)) else {
        return Json(json!({"error":"智能体不可用"}));
    };
    let base = state.paths.base.clone();
    let result = blockcell_core::blocking::spawn_blocking(move || {
        register(&database(&base)?, Registration { agent, ..input })
    })
    .await;
    match result {
        Ok(Ok(active)) => Json(json!({"active":active})),
        _ => Json(json!({"error":"无法更新推送订阅，请检查网关配置和浏览器推送服务。"})),
    }
}

type CryptoResult<T> = Result<T, ring::error::Unspecified>;
struct Length(usize);
impl hkdf::KeyType for Length {
    fn len(&self) -> usize {
        self.0
    }
}

fn expand<const SIZE: usize>(key: &hkdf::Prk, info: &[&[u8]]) -> CryptoResult<[u8; SIZE]> {
    let mut bytes = [0; SIZE];
    key.expand(info, Length(SIZE))?.fill(&mut bytes)?;
    Ok(bytes)
}

fn encrypt(public: &[u8], auth: &[u8], message: &[u8]) -> CryptoResult<Vec<u8>> {
    let rng = SystemRandom::new();
    let secret = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng)?;
    let sender = secret.compute_public_key()?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, public);
    let shared = agreement::agree_ephemeral(secret, &peer, |bytes| {
        hkdf::Salt::new(hkdf::HKDF_SHA256, auth).extract(bytes)
    })?;
    let material = expand::<32>(&shared, &[b"WebPush: info\0", public, sender.as_ref()])?;
    let mut salt = [0; 16];
    rng.fill(&mut salt)?;
    let key = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(&material);
    let cek = expand::<16>(&key, &[b"Content-Encoding: aes128gcm\0"])?;
    let nonce = expand::<12>(&key, &[b"Content-Encoding: nonce\0"])?;
    let cipher = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek)?);
    let mut record = message.to_vec();
    record.push(2);
    cipher.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::empty(),
        &mut record,
    )?;
    Ok([
        salt.as_slice(),
        &4096u32.to_be_bytes(),
        &[65],
        sender.as_ref(),
        &record,
    ]
    .concat())
}

fn authorization(key: &EcdsaKeyPair, url: &reqwest::Url, subject: &str) -> CryptoResult<String> {
    let claims = json!({"aud":url.origin().ascii_serialization(),"exp":chrono::Utc::now().timestamp()+3600,"sub":subject});
    let token = format!(
        "{}.{}",
        B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#),
        B64.encode(claims.to_string())
    );
    let signature = key.sign(&SystemRandom::new(), token.as_bytes())?;
    Ok(format!(
        "vapid t={token}.{}, k={}",
        B64.encode(signature),
        B64.encode(key.public_key())
    ))
}

#[derive(Clone)]
pub(super) struct Target {
    base: PathBuf,
    agent: String,
    device: Vec<u8>,
    run: String,
}

impl Target {
    pub(super) fn new(base: &Path, agent: &str, run: &str, frame: &Value) -> Option<Self> {
        let device = device_hash(frame.get("push_device")?.as_str()?)?;
        contact()?;
        Some(Self {
            base: base.into(),
            agent: agent.into(),
            device,
            run: run.into(),
        })
    }

    pub(super) fn notify(&self, status: &'static str) {
        if !matches!(status, "completed" | "failed" | "waiting") {
            return;
        }
        let target = self.clone();
        tokio::spawn(async move {
            if target.deliver(status).await.is_err() {
                tracing::warn!("Web Push delivery failed");
            }
        });
    }

    async fn deliver(self, status: &str) -> Result<()> {
        let target = self.clone();
        let recipient = blockcell_core::blocking::spawn_blocking(move || -> Result<_> {
            let db = database(&target.base)?;
            let row = db
                .query_row(
                    "SELECT endpoint,public,auth FROM subscriptions WHERE agent=?1 AND device=?2",
                    params![target.agent, target.device],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Vec<u8>>(1)?,
                            row.get::<_, Vec<u8>>(2)?,
                        ))
                    },
                )
                .optional()?;
            let Some((url, public, auth)) = row else {
                return Ok(None);
            };
            Ok(Some((url, public, auth, identity(&db)?)))
        })
        .await??;
        let Some((address, public, auth, key)) = recipient else {
            return Ok(());
        };
        let url = endpoint(&address)?;
        let subject = contact().ok_or_else(|| anyhow!("push disabled"))?;
        let header = authorization(&key, &url, &subject).map_err(|_| anyhow!("push signature"))?;
        let payload = json!({"run":self.run,"status":status});
        let body = encrypt(&public, &auth, payload.to_string().as_bytes())
            .map_err(|_| anyhow!("push payload"))?;
        let response = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?
            .post(url)
            .header("Authorization", header)
            .header("Content-Encoding", "aes128gcm")
            .header("Content-Type", "application/octet-stream")
            .header("TTL", if status == "waiting" { "60" } else { "3600" })
            .header("Topic", &self.run)
            .body(body)
            .send()
            .await?;
        if matches!(response.status().as_u16(), 404 | 410) {
            blockcell_core::blocking::spawn_blocking(move || -> Result<_> {
                Ok(database(&self.base)?.execute(
                    "DELETE FROM subscriptions WHERE agent=?1 AND device=?2 AND endpoint=?3",
                    params![self.agent, self.device, address],
                )?)
            })
            .await??;
        } else {
            ensure!(response.status().is_success())
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_endpoints_are_restricted_to_https_providers() {
        for value in [
            "https://fcm.googleapis.com/fcm/send/id",
            "https://updates.push.services.mozilla.com/wpush/v2/id",
            "https://web.push.apple.com/id",
        ] {
            assert!(endpoint(value).is_ok());
        }
        for value in [
            "http://fcm.googleapis.com/id",
            "https://fcm.googleapis.com:444/id",
            "https://web.push.apple.com@localhost/id",
            "https://localhost@web.push.apple.com/id",
            "https://fcm.googleapis.com.example.org/id",
            "https://127.0.0.1/id",
        ] {
            assert!(endpoint(value).is_err());
        }
    }

    #[test]
    fn push_keys_survive_reopening_the_gateway_database() {
        let directory = tempfile::tempdir().unwrap();
        let load = || identity(&database(directory.path()).unwrap()).unwrap();
        assert_eq!(load().public_key().as_ref(), load().public_key().as_ref());
        assert!(encrypt(&[0; 65], &[0; 16], b"test").is_err());
    }

    #[test]
    #[ignore = "requires Node.js for independent Web Push interoperability verification"]
    fn push_interop() {
        use std::process::Command;
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../webui-v2/tests/push-interop.mjs"
        );
        let receiver = Command::new("node").arg(script).output().unwrap();
        assert!(receiver.status.success());
        let key = identity(&database(tempfile::tempdir().unwrap().path()).unwrap()).unwrap();
        let url = endpoint("https://web.push.apple.com/id").unwrap();
        let header = authorization(&key, &url, "mailto:fixture@example.com").unwrap();
        let body = encrypt(&receiver.stdout, &[1; 16], b"test payload").unwrap();
        assert!(Command::new("node")
            .arg(script)
            .arg(header)
            .arg(B64.encode(body))
            .status()
            .unwrap()
            .success());
    }
}
