use super::*;
// ---------------------------------------------------------------------------
// Embedded WebUI static files
// ---------------------------------------------------------------------------

#[cfg(feature = "webui-legacy")]
#[derive(Embed)]
#[folder = "../../webui/dist"]
struct WebUiAssets;

#[cfg(feature = "webui-v2")]
#[derive(Embed)]
#[folder = "../../webui-v2/dist"]
struct WebUiV2Assets;

#[cfg(any(feature = "webui-v2", feature = "webui-legacy"))]
fn env_route(
    api_port: u16,
    public_base: &str,
    same_origin_https: bool,
) -> axum::routing::MethodRouter {
    let mut script = webui_env_js(api_port, public_base);
    if same_origin_https && public_base.trim().is_empty() {
        script.push_str(
            "\nif (location.protocol === 'https:') window.BLOCKCELL_API_BASE = location.origin;",
        );
    }
    let script = axum::body::Bytes::from(script);
    get(move || {
        let script = script.clone();
        async move {
            (
                [
                    (
                        header::CONTENT_TYPE,
                        "application/javascript; charset=utf-8",
                    ),
                    (header::CACHE_CONTROL, "no-store, no-cache, must-revalidate"),
                ],
                script,
            )
        }
    })
}

pub(super) fn router(config: &Config, api_port: u16) -> Router {
    #[cfg(not(any(feature = "webui-v2", feature = "webui-legacy")))]
    let _ = api_port;
    #[cfg(any(feature = "webui-v2", feature = "webui-legacy"))]
    let public_base = config
        .gateway
        .public_api_base
        .as_deref()
        .unwrap_or_default();
    let app = Router::new();
    #[cfg(feature = "webui-legacy")]
    let app = app
        .route("/env.js", env_route(api_port, public_base, false))
        .fallback(handle_webui_static);
    #[cfg(all(feature = "webui-v2", not(feature = "webui-legacy")))]
    let app = app.route(
        "/",
        get(|| async { axum::response::Redirect::temporary("/v2/") }),
    );
    #[cfg(feature = "webui-v2")]
    let app = app
        .route(
            "/v2",
            get(|| async { axum::response::Redirect::permanent("/v2/") }),
        )
        .route("/v2/", get(handle_v2_static))
        .route("/v2/env.js", env_route(api_port, public_base, true))
        .route("/v2/*path", get(handle_v2_static));
    app.layer(build_webui_cors_layer(config))
}

#[cfg(feature = "webui-v2")]
pub(super) async fn handle_v2_static(uri: axum::http::Uri) -> axum::response::Response {
    let path = uri.path().trim_start_matches("/v2/");
    let (file, cache) = match path {
        "" | "index.html" => ("index.html", "no-store"),
        "sw.js" | "app.webmanifest" | "icon-192.png" | "icon-512.png" => (path, "no-cache"),
        asset if asset.starts_with("assets/") => (asset, "public, max-age=31536000, immutable"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let Some(content) = WebUiV2Assets::get(file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = mime_guess::from_path(file).first_or_octet_stream();
    (
        [
            (header::CONTENT_TYPE, mime.as_ref()),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
            (
                header::CONTENT_SECURITY_POLICY,
                "frame-ancestors 'none'; base-uri 'none'; object-src 'none'; script-src 'self'",
            ),
        ],
        content.data,
    )
        .into_response()
}

#[cfg(feature = "webui-legacy")]
async fn handle_webui_static(uri: axum::http::Uri) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');
    // Try the exact path first, then fall back to index.html for SPA routing
    let file_path = if path.is_empty() { "index.html" } else { path };

    match WebUiAssets::get(file_path) {
        Some(content) => {
            let mime = mime_guess::from_path(file_path)
                .first_or_octet_stream()
                .to_string();
            let mut body: Vec<u8> = content.data.into();

            // Runtime injection: make WebUI load /env.js before the main bundle.
            // This allows changing backend address via config.json5 without rebuilding dist.
            if file_path == "index.html" {
                let html = String::from_utf8_lossy(&body);
                let injected = inject_env_js_into_index_html(&html);
                body = injected.into_bytes();
            }
            // index.html must never be cached: a stale index.html that references
            // old hashed JS/CSS bundle filenames causes a blank page after rebuild.
            // Hashed assets (/assets/*.js, /assets/*.css) are safe to cache forever.
            let cache_control = if file_path == "index.html" {
                "no-store, no-cache, must-revalidate"
            } else if file_path.starts_with("assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "public, max-age=3600"
            };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CACHE_CONTROL, cache_control.to_string()),
                ],
                body,
            )
                .into_response()
        }
        None => {
            // SPA fallback: serve index.html for any unknown route
            match WebUiAssets::get("index.html") {
                Some(content) => {
                    let mut body: Vec<u8> = content.data.into();
                    let html = String::from_utf8_lossy(&body);
                    let injected = inject_env_js_into_index_html(&html);
                    body = injected.into_bytes();
                    (
                        StatusCode::OK,
                        [
                            (header::CONTENT_TYPE, "text/html".to_string()),
                            (
                                header::CACHE_CONTROL,
                                "no-store, no-cache, must-revalidate".to_string(),
                            ),
                        ],
                        body,
                    )
                        .into_response()
                }
                None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
            }
        }
    }
}

#[cfg(feature = "webui-legacy")]
fn inject_env_js_into_index_html(html: &str) -> String {
    let tag = "<script src=\"/env.js\"></script>";
    if html.contains(tag) {
        return html.to_string();
    }
    if let Some(idx) = html.find("</head>") {
        let mut out = String::with_capacity(html.len() + tag.len() + 1);
        out.push_str(&html[..idx]);
        out.push_str(tag);
        out.push_str(&html[idx..]);
        return out;
    }
    format!("{}{}", tag, html)
}

#[cfg(any(test, feature = "webui-v2", feature = "webui-legacy"))]
fn webui_env_js(api_port: u16, public_base: &str) -> String {
    // JS runs in browser, can compute hostname dynamically.
    // If publicApiBase is provided, use it as-is.
    if !public_base.trim().is_empty() {
        format!(
            "window.BLOCKCELL_API_BASE = {};\nwindow.BLOCKCELL_WS_URL = (window.BLOCKCELL_API_BASE.startsWith('https://') ? 'wss://' : 'ws://') + window.BLOCKCELL_API_BASE.replace(/^https?:\\/\\//, '') + '/v1/ws';\n",
            serde_json::to_string(public_base).unwrap_or_else(|_| "\"\"".to_string())
        )
    } else {
        format!(
            "(function(){{\n  var proto = window.location.protocol;\n  var host = window.location.hostname;\n  var apiPort = {};\n  window.BLOCKCELL_API_BASE = proto + '//' + host + ':' + apiPort;\n  var wsProto = (proto === 'https:') ? 'wss://' : 'ws://';\n  window.BLOCKCELL_WS_URL = wsProto + host + ':' + apiPort + '/v1/ws';\n}})();\n",
            api_port
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "webui-v2")]
    #[test]
    fn embedded_v2_files_match_frontend_build() {
        let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../webui-v2/dist");
        assert!(WebUiV2Assets::get("index.html").is_some());
        for path in WebUiV2Assets::iter() {
            let data = WebUiV2Assets::get(&path).unwrap().data;
            assert!(
                data.as_ref() == std::fs::read(dist.join(path.as_ref())).unwrap(),
                "{path}"
            );
        }
    }

    #[test]
    fn blank_public_base_uses_the_browser_host_and_configured_api_port() {
        let script = webui_env_js(4281, "   ");
        assert_eq!(script, webui_env_js(4281, ""));
        assert!(script.contains("var apiPort = 4281;"));
        assert!(script.contains("window.location.hostname"));
        assert!(script.contains("'/v1/ws'"));
    }
}
