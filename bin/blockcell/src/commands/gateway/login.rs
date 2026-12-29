use super::*;
use axum::extract::ConnectInfo;
use base64::{engine::general_purpose::STANDARD, Engine};
use rand::{rngs::StdRng, Rng, SeedableRng};
use serde_json::json;
use std::{
    collections::VecDeque,
    io::Cursor,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

const MAX_FAILURES: usize = 5;
const RETRY_WINDOW: Duration = Duration::from_secs(60);
const CAPTCHA_TTL: Duration = Duration::from_secs(120);
const COOLDOWN: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
pub(super) struct LoginRequest {
    password: String,
    pub(super) device: Option<String>,
    captcha_id: Option<String>,
    captcha: Option<String>,
}

#[derive(Serialize)]
struct Challenge {
    id: String,
    image: String,
    #[serde(skip)]
    answer: String,
    #[serde(skip)]
    created: Instant,
}

impl Challenge {
    fn new(now: Instant) -> Self {
        const DIGITS: [[u8; 7]; 10] = [
            [14, 17, 17, 17, 17, 17, 14],
            [4, 12, 4, 4, 4, 4, 14],
            [14, 17, 1, 2, 4, 8, 31],
            [30, 1, 1, 14, 1, 1, 30],
            [2, 6, 10, 18, 31, 2, 2],
            [31, 16, 16, 30, 1, 1, 30],
            [14, 16, 16, 30, 17, 17, 14],
            [31, 1, 2, 4, 8, 8, 8],
            [14, 17, 17, 14, 17, 17, 14],
            [14, 17, 17, 15, 1, 1, 14],
        ];
        let mut random = StdRng::from_entropy();
        let mut pixels = image::GrayImage::from_pixel(120, 40, image::Luma([244]));
        for _ in 0..340 {
            pixels.put_pixel(
                random.gen_range(0..120),
                random.gen_range(0..40),
                image::Luma([random.gen_range(90..220)]),
            );
        }
        let mut answer = String::new();
        for index in 0..5 {
            let digit = random.gen_range(0..10);
            answer.push(char::from(b'0' + digit));
            let top = random.gen_range(4..15);
            let left = index * 23 + random.gen_range(4..8);
            let slant = random.gen_range(-3..=3);
            for row in 0..21 {
                let offset = left + (row - 10) * slant / 10;
                for column in 0..15 {
                    if DIGITS[digit as usize][row as usize / 3] & (16 >> (column / 3)) != 0 {
                        pixels.put_pixel(
                            (offset + column) as u32,
                            (top + row) as u32,
                            image::Luma([43]),
                        );
                    }
                }
            }
        }
        let mut bytes = Cursor::new(Vec::new());
        pixels
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("fixed-size captcha PNG");
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            image: format!(
                "data:image/png;base64,{}",
                STANDARD.encode(bytes.into_inner())
            ),
            answer,
            created: now,
        }
    }
}

struct Attempts {
    failures: usize,
    expires: Instant,
    challenge: Option<Challenge>,
    retries: VecDeque<Instant>,
}

impl Attempts {
    fn blocked(&self) -> bool {
        self.retries.len() >= MAX_FAILURES
    }

    fn challenge(&mut self, now: Instant, refresh: Option<&str>) -> Option<&Challenge> {
        if self.failures < MAX_FAILURES || self.blocked() {
            return None;
        }
        if self.challenge.as_ref().is_none_or(|current| {
            let age = now.saturating_duration_since(current.created);
            age >= CAPTCHA_TTL || (refresh == Some(&current.id) && age >= Duration::from_secs(1))
        }) {
            self.challenge = Some(Challenge::new(now));
        }
        self.challenge.as_ref()
    }
}

#[derive(Default)]
pub(super) struct LoginRateLimiter(HashMap<IpAddr, Attempts>);

fn reply(status: StatusCode, body: serde_json::Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

fn locked() -> Response {
    reply(
        StatusCode::TOO_MANY_REQUESTS,
        json!({"error":"Too many failed login attempts"}),
    )
}

impl LoginRateLimiter {
    pub(super) fn verify(
        &mut self,
        ip: IpAddr,
        now: Instant,
        request: &LoginRequest,
        password: &str,
    ) -> Result<(), Response> {
        self.0.retain(|_, entry| entry.expires > now);
        let entry = self.0.entry(ip).or_insert_with(|| Attempts {
            failures: 0,
            expires: now + COOLDOWN,
            challenge: None,
            retries: VecDeque::new(),
        });
        if entry.blocked() {
            return Err(locked());
        }
        let challenged = entry.failures >= MAX_FAILURES;
        let verified = !challenged
            || entry.challenge.take().is_some_and(|challenge| {
                now.saturating_duration_since(challenge.created) < CAPTCHA_TTL
                    && request.captcha_id.as_ref() == Some(&challenge.id)
                    && request
                        .captcha
                        .as_deref()
                        .is_some_and(|code| secure_eq(code, &challenge.answer))
            });
        if verified && secure_eq(&request.password, password) {
            self.0.remove(&ip);
            return Ok(());
        }
        entry.expires = now + COOLDOWN;
        if challenged {
            entry
                .retries
                .retain(|time| now.saturating_duration_since(*time) < RETRY_WINDOW);
            entry.retries.push_back(now);
            if entry.blocked() {
                return Err(locked());
            }
        } else {
            entry.failures += 1;
        }
        let error = if verified {
            "Invalid password"
        } else {
            "Invalid captcha"
        };
        Err(reply(
            StatusCode::UNAUTHORIZED,
            json!({"error":error,"captcha":entry.challenge(now, None)}),
        ))
    }
}

pub(super) async fn login_challenge(
    State(state): State<GatewayState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let mut limiter = state.login_rate_limiter.lock().await;
    let now = Instant::now();
    let entry = limiter
        .0
        .get_mut(&peer.ip())
        .filter(|entry| entry.expires > now);
    if entry.as_ref().is_some_and(|entry| entry.blocked()) {
        return locked();
    }
    let captcha =
        entry.and_then(|entry| entry.challenge(now, params.get("refresh").map(String::as_str)));
    reply(StatusCode::OK, json!({"captcha":captcha}))
}

pub(super) async fn handle_login(
    State(state): State<GatewayState>,
    #[cfg(feature = "webui-legacy")] route: axum::extract::MatchedPath,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(request): Json<LoginRequest>,
) -> Response {
    if mcp::is_desktop() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if let Err(response) = state.login_rate_limiter.lock().await.verify(
        peer.ip(),
        Instant::now(),
        &request,
        &state.web_password,
    ) {
        return response;
    }
    #[cfg(feature = "webui-legacy")]
    if route.as_str() == "/v1/auth/login" {
        return match state.api_token.filter(|token| !token.is_empty()) {
            Some(token) => reply(StatusCode::OK, json!({"token":token})),
            None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        };
    }
    let token = state
        .web_access
        .lock()
        .await
        .issue(request.device.unwrap_or_default());
    reply(StatusCode::OK, json!({"token":token}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: IpAddr = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

    fn request(password: &str) -> LoginRequest {
        serde_json::from_value(json!({"password":password})).unwrap()
    }

    fn challenged(now: Instant) -> LoginRateLimiter {
        let mut limiter = LoginRateLimiter::default();
        for attempt in 1..=5 {
            let failure = limiter
                .verify(LOCAL, now, &request("wrong"), "correct")
                .unwrap_err();
            assert_eq!(failure.status(), StatusCode::UNAUTHORIZED);
            assert_eq!(limiter.0[&LOCAL].challenge.is_some(), attempt == 5);
        }
        limiter
    }

    fn solved(limiter: &LoginRateLimiter) -> LoginRequest {
        let challenge = limiter.0[&LOCAL].challenge.as_ref().unwrap();
        let receipt = json!(challenge);
        assert!(receipt["image"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,iVBOR"));
        assert!(receipt.get("answer").is_none());
        let mut form = request("correct");
        form.captcha_id = Some(challenge.id.clone());
        form.captcha = Some(challenge.answer.clone());
        form
    }

    #[test]
    fn captcha_gates_even_correct_password_then_resets_only_on_success() {
        let now = Instant::now();
        let mut limiter = challenged(now);
        let other = IpAddr::V4(std::net::Ipv4Addr::new(192, 0, 2, 1));
        assert!(limiter
            .verify(other, now, &request("correct"), "correct")
            .is_ok());
        assert!(limiter
            .verify(LOCAL, now, &request("correct"), "correct")
            .is_err());
        let mut form = solved(&limiter);
        form.password = "wrong".into();
        assert!(limiter.verify(LOCAL, now, &form, "correct").is_err());
        form.password = "correct".into();
        assert!(limiter.verify(LOCAL, now, &form, "correct").is_err());
        assert!(limiter
            .verify(LOCAL, now, &solved(&limiter), "correct")
            .is_ok());
        assert!(limiter
            .verify(LOCAL, now, &request("correct"), "correct")
            .is_ok());
    }

    #[test]
    fn refresh_rotates_only_the_current_challenge_without_extending_the_cooldown() {
        let now = Instant::now();
        let mut limiter = challenged(now);
        let previous = solved(&limiter);
        let id = previous.captcha_id.as_deref().unwrap();
        let entry = limiter.0.get_mut(&LOCAL).unwrap();
        assert_eq!(entry.challenge(now, Some(id)).unwrap().id, id);
        let later = now + Duration::from_secs(2);
        let replacement = entry.challenge(later, Some(id)).unwrap().id.clone();
        assert_ne!(replacement, id);
        assert_eq!(entry.challenge(later, None).unwrap().id, replacement);
        assert_eq!(entry.expires, now + COOLDOWN);
        assert!(limiter.verify(LOCAL, later, &previous, "correct").is_err());
        assert!(limiter
            .verify(LOCAL, later + COOLDOWN, &request("correct"), "correct")
            .is_ok());
    }

    #[test]
    fn expired_or_incorrect_captcha_is_rejected_and_retries_are_limited() {
        let now = Instant::now();
        let mut limiter = challenged(now);
        let expired = now + CAPTCHA_TTL;
        assert!(limiter
            .verify(LOCAL, expired, &solved(&limiter), "correct")
            .is_err());
        for _ in 0..4 {
            let mut form = solved(&limiter);
            form.captcha = Some("wrong".into());
            assert!(limiter.verify(LOCAL, expired, &form, "correct").is_err());
        }
        let failure = limiter
            .verify(LOCAL, expired, &request("correct"), "correct")
            .unwrap_err();
        assert_eq!(failure.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(limiter
            .verify(LOCAL, expired + COOLDOWN, &request("correct"), "correct")
            .is_ok());
    }
}
