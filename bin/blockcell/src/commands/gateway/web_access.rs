use super::*;
use axum::{extract::MatchedPath, Extension};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{sync::watch, time::Instant};
use uuid::Uuid;

pub(super) const LOGIN_HOURS: u64 = 7 * 24;
const LIMIT: usize = 64;

#[derive(Default)]
pub(super) struct Sessions(Vec<Session>);

struct Session {
    id: String,
    digest: [u8; 32],
    device: String,
    created: i64,
    deadline: Instant,
    signal: watch::Sender<()>,
}

#[derive(Clone)]
pub(super) struct Lease {
    id: String,
    deadline: Instant,
    signal: watch::Receiver<()>,
}

impl Lease {
    pub(super) fn expired(&self) -> bool {
        self.deadline <= Instant::now() || self.signal.has_changed().is_err()
    }

    pub(super) async fn wait(mut lease: Option<Self>) {
        let Some(active) = lease.as_mut() else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = tokio::time::sleep_until(active.deadline) => (),
            _ = active.signal.changed() => (),
        }
    }
}

impl Sessions {
    fn prune(&mut self) {
        let now = Instant::now();
        self.0.retain(|entry| entry.deadline > now);
    }

    pub(super) fn issue(&mut self, device: String) -> String {
        self.prune();
        if self.0.len() >= LIMIT {
            self.0.remove(0);
        }
        let secret = Uuid::new_v4().simple().to_string();
        self.0.push(Session {
            id: Uuid::new_v4().to_string(),
            digest: Sha256::digest(secret.as_bytes()).into(),
            device: device
                .chars()
                .filter(|ch| !ch.is_control())
                .take(48)
                .collect(),
            created: chrono::Utc::now().timestamp_millis(),
            deadline: Instant::now() + Duration::from_secs(LOGIN_HOURS * 3600),
            signal: watch::channel(()).0,
        });
        format!("web2_{secret}")
    }

    pub(super) fn authenticate(&mut self, secret: &str) -> Option<Lease> {
        self.prune();
        let digest: [u8; 32] = Sha256::digest(secret.as_bytes()).into();
        let entry = self.0.iter().find(|entry| entry.digest == digest)?;
        Some(Lease {
            id: entry.id.clone(),
            deadline: entry.deadline,
            signal: entry.signal.subscribe(),
        })
    }

    #[cfg(feature = "webui-v2")]
    pub(super) fn devices(&mut self) -> Vec<Value> {
        self.prune();
        self.0.iter().rev().map(|session| json!({"device":session.device,"id":session.id,"created":session.created})).collect()
    }

    pub(super) fn revoke(&mut self, id: &str) {
        self.0.retain(|entry| entry.id != id);
    }
}

pub(super) fn allowed(req: &Request<axum::body::Body>) -> bool {
    let Some(route) = req.extensions().get::<MatchedPath>() else {
        return false;
    };
    matches!(
        (req.method().as_str(), route.as_str()),
        (
            "GET",
            "/v1/web-agents"
                | "/v1/pool/status"
                | "/v1/sessions"
                | "/v1/sessions/:id"
                | "/v1/web-projects"
                | "/v1/web-projects/:id/workbench"
                | "/v1/web-runs"
                | "/v1/tasks"
                | "/v1/files/download"
        ) | ("GET" | "POST", "/v1/web-access" | "/v1/web-push")
            | ("POST", "/v1/files/upload" | "/v1/web-sessions/search" | "/v1/web-sessions/remove")
            | ("PUT", "/v1/sessions/:id/rename")
    )
}

pub(super) async fn agents(State(state): State<GatewayState>) -> Json<Value> {
    let agents: Vec<_> = state
        .config
        .agents
        .list
        .iter()
        .map(|agent| json!({"id":agent.id,"name":agent.name,"enabled":agent.enabled}))
        .collect();
    Json(json!({"agents":{"list":agents}}))
}

fn share(address: &str) -> Option<Value> {
    let url = reqwest::Url::parse(address.trim()).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "/" | "/v2/")
        || matches!(url.host_str()?, "localhost" | "[::1]" | "0.0.0.0")
        || url.host_str()?.starts_with("127.")
    {
        return None;
    }
    qr(url.as_str())
}

pub(super) fn qr(address: &str) -> Option<Value> {
    let code = qrcode::QrCode::new(address.as_bytes()).ok()?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(224, 224)
        .build();
    Some(
        json!({"address":address,"image":format!("data:image/svg+xml;base64,{}",STANDARD.encode(svg))}),
    )
}

pub(super) async fn list(
    State(state): State<GatewayState>,
    current: Option<Extension<Lease>>,
) -> impl IntoResponse {
    let entries: Vec<_> = state
        .web_access
        .lock()
        .await
        .0
        .iter()
        .rev()
        .filter(|entry| entry.deadline > Instant::now())
        .map(|entry| {
            json!({
                "id":entry.id,"device":entry.device,"created":entry.created,
                "current":current.as_ref().is_some_and(|lease| lease.id == entry.id)
            })
        })
        .collect();
    let link = std::env::var("BLOCKCELL_WEB_PUBLIC_URL")
        .ok()
        .and_then(|address| share(&address));
    (
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({"sessions":entries,"share":link})),
    )
}

#[derive(Deserialize)]
pub(super) struct Revoke {
    id: String,
}

pub(super) async fn revoke(
    State(state): State<GatewayState>,
    current: Option<Extension<Lease>>,
    Json(request): Json<Revoke>,
) -> Json<Value> {
    let id = if request.id == "current" {
        current.map(|lease| lease.id.clone()).unwrap_or_default()
    } else {
        request.id
    };
    state.web_access.lock().await.revoke(&id);
    Json(json!({"ok":true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn leases_expire_and_evict_independently() {
        let mut sessions = Sessions::default();
        let first = sessions.issue(String::new());
        let lease = sessions.authenticate(&first[5..]).unwrap();
        for _ in 0..LIMIT {
            sessions.issue(String::new());
        }
        assert!(lease.expired());
        assert!(sessions.authenticate(&first[5..]).is_none());
        let last = sessions.issue(String::new());
        sessions.0.last_mut().unwrap().deadline = Instant::now();
        assert!(sessions.authenticate(&last[5..]).is_none());
        assert_eq!(sessions.0.len(), LIMIT - 1);
    }

    #[test]
    fn shares_only_clean_https_entrypoints() {
        for address in [
            "http://example.org/",
            "https://localhost/",
            "https://127.0.0.1/",
            "https://user:pass@example.org/",
            "https://example.org/?token=x",
            "https://example.org/#secret",
            "https://example.org/v1/",
        ] {
            assert!(share(address).is_none());
        }
        assert_eq!(
            share("https://example.org/v2/").unwrap()["address"],
            "https://example.org/v2/"
        );
    }
}
