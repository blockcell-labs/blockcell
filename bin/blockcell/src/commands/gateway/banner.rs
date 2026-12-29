use super::*;
// ---------------------------------------------------------------------------
// Startup banner — colored, boxed output for key information
// ---------------------------------------------------------------------------

/// ANSI color helpers
mod ansi {
    pub const RESET: &str = "\x1b[0m";
    pub const BOLD: &str = "\x1b[1m";
    pub const DIM: &str = "\x1b[2m";
    pub const GREEN: &str = "\x1b[32m";
    pub const YELLOW: &str = "\x1b[33m";
    pub const CYAN: &str = "\x1b[36m";
    pub const WHITE: &str = "\x1b[97m";
    pub const BG_YELLOW: &str = "\x1b[43m";
    // 24-bit true-color matching the Logo.tsx palette
    pub const ORANGE: &str = "\x1b[38;2;234;88;12m"; // #ea580c
    pub const NEON_GREEN: &str = "\x1b[38;2;0;255;157m"; // #00ff9d
}

pub(super) fn generate_temp_password() -> String {
    use rand::{distributions::Alphanumeric, rngs::OsRng, Rng};
    loop {
        let password: String = OsRng
            .sample_iter(Alphanumeric)
            .take(12)
            .map(char::from)
            .collect();
        if password.bytes().any(|byte| byte.is_ascii_digit())
            && password.bytes().any(|byte| byte.is_ascii_alphabetic())
        {
            return password;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn print_startup_banner(
    config: &Config,
    manager: &ChannelManager,
    host: &str,
    webui_host: &str,
    webui_port: u16,
    web_password: &str,
    webui_pass_is_temp: bool,
    is_exposed: bool,
    bind_addr: &str,
    webui_disabled: bool,
) {
    let ver = env!("CARGO_PKG_VERSION");
    let (model, provider, source) = active_model_and_provider(config);
    let model_label = if source == "modelPool" {
        match provider {
            Some(p) => format!("{} (modelPool: {})", model, p),
            None => format!("{} (modelPool)", model),
        }
    } else {
        model
    };

    // ── Logo + Header ──
    eprintln!();
    //  Layered hexagon logo — bold & colorful (matches Logo.tsx)
    let o = ansi::ORANGE;
    let g = ansi::NEON_GREEN;
    let r = ansi::RESET;

    eprintln!("           {o}▄▄▄▄▄▄▄{r}");
    eprintln!("       {o}▄█████████████▄{r}");
    eprintln!("     {o}▄████▀▀     ▀▀████▄{r}      {o}▄▄{r}");
    eprintln!("    {o}▐███▀{r}   {g}█████{r}   {o}▀███▌{r}    {o}████{r}");
    eprintln!("    {o}▐███{r}    {g}█████{r}    {o}███▌{r}     {o}▀▀{r}");
    eprintln!("    {o}▐███{r}    {g}█████{r}    {o}███▌{r}");
    eprintln!("    {o}▐███{r}    {g}█████{r}    {o}███▌{r}");
    eprintln!("    {o}▐███▄{r}   {g}▀▀▀▀▀{r}   {o}▄███▌{r}");
    eprintln!("     {o}▀████▄▄     ▄▄████▀{r}");
    eprintln!("   {o}▄▄{r}  {o}▀█████████████▀{r}");
    eprintln!("  {o}████{r}     {o}▀▀▀▀▀▀▀{r}");
    eprintln!("   {o}▀▀{r}");
    eprintln!();
    eprintln!(
        "  {}{}  BLOCKCELL GATEWAY v{}  {}",
        ansi::BOLD,
        ansi::CYAN,
        ver,
        ansi::RESET
    );
    eprintln!("  {}Model: {}{}", ansi::DIM, model_label, ansi::RESET);
    eprintln!();

    // ── WebUI Password box ──
    let box_w = 62;
    if webui_disabled {
        // --no-webui：WebUI 没起，别显示一个连不上的地址和用不到的密码
    } else if webui_pass_is_temp {
        // Temp password — show prominently, warn it changes each restart
        eprintln!("  {}┌{}┐{}", ansi::YELLOW, "─".repeat(box_w), ansi::RESET);
        let pw_label = "🔑 WebUI Password: ";
        let pw_visible = 2 + display_width(pw_label) + web_password.len();
        let pw_pad = box_w.saturating_sub(pw_visible);
        eprintln!(
            "  {}│{}  {}{}{}{}{}{}│",
            ansi::YELLOW,
            ansi::RESET,
            ansi::BOLD,
            ansi::YELLOW,
            pw_label,
            web_password,
            ansi::RESET,
            " ".repeat(pw_pad),
        );
        let hint1 = "  Temporary — changes every restart. Set gateway.webuiPass";
        let hint1_pad = box_w.saturating_sub(hint1.len());
        eprintln!(
            "  {}│{}  {}Temporary — changes every restart. Set gateway.webuiPass{}{}{}│{}",
            ansi::YELLOW,
            ansi::RESET,
            ansi::DIM,
            ansi::RESET,
            " ".repeat(hint1_pad),
            ansi::YELLOW,
            ansi::RESET,
        );
        let hint2 = "  in config.json5 for a stable password.";
        let hint2_pad = box_w.saturating_sub(hint2.len());
        eprintln!(
            "  {}│{}  {}in config.json5 for a stable password.{}{}{}│{}",
            ansi::YELLOW,
            ansi::RESET,
            ansi::DIM,
            ansi::RESET,
            " ".repeat(hint2_pad),
            ansi::YELLOW,
            ansi::RESET,
        );
        eprintln!("  {}└{}┘{}", ansi::YELLOW, "─".repeat(box_w), ansi::RESET);
    } else {
        // Configured stable password
        let web_password = "••••••••";
        eprintln!("  {}┌{}┐{}", ansi::GREEN, "─".repeat(box_w), ansi::RESET);
        let pw_label = "🔑 WebUI Password: ";
        let pw_visible = 2 + display_width(pw_label) + display_width(web_password);
        let pw_pad = box_w.saturating_sub(pw_visible);
        eprintln!(
            "  {}│{}  {}{}{}{}{}{}│",
            ansi::GREEN,
            ansi::RESET,
            ansi::BOLD,
            ansi::GREEN,
            pw_label,
            web_password,
            ansi::RESET,
            " ".repeat(pw_pad),
        );
        let hint = "  Configured via gateway.webuiPass in config.json5";
        let hint_pad = box_w.saturating_sub(hint.len());
        eprintln!(
            "  {}│{}  {}Configured via gateway.webuiPass in config.json5{}{}{}│{}",
            ansi::GREEN,
            ansi::RESET,
            ansi::DIM,
            ansi::RESET,
            " ".repeat(hint_pad),
            ansi::GREEN,
            ansi::RESET,
        );
        eprintln!("  {}└{}┘{}", ansi::GREEN, "─".repeat(box_w), ansi::RESET);
    }
    eprintln!();

    // ── Security warning ──
    if is_exposed && webui_pass_is_temp {
        eprintln!(
            "  {}{}⚠  SECURITY: Binding to {} with a temporary WebUI password.{}",
            ansi::BG_YELLOW,
            ansi::BOLD,
            host,
            ansi::RESET
        );
        eprintln!(
            "  {}   Review gateway.apiToken in config.json5 before exposing to the network.{}",
            ansi::YELLOW,
            ansi::RESET
        );
        eprintln!();
    }

    // ── Channels status ──
    eprintln!("  {}{}Channels{}", ansi::BOLD, ansi::WHITE, ansi::RESET);

    let mut enabled_routes = Vec::new();
    let mut disabled = Vec::new();
    for plugin in blockcell_channels::channel_plugin_catalog() {
        let channel = plugin.channel;
        let schema = blockcell_channels::schema::channel_schema(channel);
        let health = manager.health(channel);
        if health.planned == 0 {
            disabled.push(format!("○ {} — {:?}", schema.name, health.state));
            continue;
        }
        for label in blockcell_channels::account::listener_labels(config, channel) {
            let account = label.split_once(':').map(|(_, account)| account);
            let owner = config
                .resolve_effective_channel_owner(channel, account)
                .unwrap_or("default");
            enabled_routes.push(format!("● {label} -> agent={owner}  {:?}", health.state));
        }
    }

    // Enabled channels box (green)
    if !enabled_routes.is_empty() {
        let content_width = enabled_routes
            .iter()
            .map(|line| display_width(&format!("  {}", line)))
            .max()
            .unwrap_or(0);
        let box_w = content_width.max(62);
        eprintln!("  {}┌{}┐{}", ansi::GREEN, "─".repeat(box_w), ansi::RESET);
        for line in &enabled_routes {
            let rendered = format!("  {}", line);
            let pad = box_w.saturating_sub(display_width(&rendered));
            eprintln!(
                "  {}│{} {}{}{}{}│{}",
                ansi::GREEN,
                ansi::RESET,
                ansi::BOLD,
                line,
                ansi::RESET,
                " ".repeat(pad),
                ansi::RESET,
            );
        }
        eprintln!("  {}└{}┘{}", ansi::GREEN, "─".repeat(box_w), ansi::RESET);
    }

    // Disabled/unconfigured channels (dim, no box)
    if !disabled.is_empty() {
        for line in &disabled {
            eprintln!("  {}  {}{}", ansi::DIM, line, ansi::RESET);
        }
    }

    if enabled_routes.is_empty() {
        eprintln!(
            "  {}  No channels enabled. WebSocket is the only input.{}",
            ansi::DIM,
            ansi::RESET,
        );
    }
    eprintln!();

    // ── Server info ──
    eprintln!("  {}{}Server{}", ansi::BOLD, ansi::WHITE, ansi::RESET);

    eprintln!(
        "  {}HTTP/WS:{}  http://{}",
        ansi::CYAN,
        ansi::RESET,
        bind_addr,
    );
    if webui_disabled {
        eprintln!(
            "  {}WebUI:{}   skipped (--no-webui)",
            ansi::CYAN,
            ansi::RESET,
        );
    } else {
        if cfg!(feature = "webui-legacy") {
            eprintln!(
                "  {}Legacy WebUI:{} http://{}:{}/",
                ansi::CYAN,
                ansi::RESET,
                webui_host,
                webui_port,
            );
        }
        if cfg!(feature = "webui-v2") {
            eprintln!(
                "  {}WebUI V2:{} http://{}:{}/v2/",
                ansi::CYAN,
                ansi::RESET,
                webui_host,
                webui_port,
            );
        }
    }

    let api_base = config
        .gateway
        .public_api_base
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
        .unwrap_or_else(|| format!("http://{}", bind_addr));
    eprintln!(
        "  {}API:{}     POST {}/v1/chat  |  GET {}/v1/health  |  GET {}/v1/ws",
        ansi::CYAN,
        ansi::RESET,
        api_base,
        api_base,
        api_base,
    );
    eprintln!();

    // ── Ready ──
    eprintln!(
        "  {}{}✓ Gateway ready.{} Press {}Ctrl+C{} to stop.",
        ansi::BOLD,
        ansi::GREEN,
        ansi::RESET,
        ansi::BOLD,
        ansi::RESET,
    );
    eprintln!();
}

/// Calculate the visible display width of a string (ignoring ANSI escape codes).
/// This is a simplified version — counts ASCII printable chars.
fn display_width(s: &str) -> usize {
    let mut w = 0usize;
    let mut in_escape = false;
    for ch in s.chars() {
        if in_escape {
            if ch.is_ascii_alphabetic() {
                in_escape = false;
            }
            continue;
        }
        if ch == '\x1b' {
            in_escape = true;
            continue;
        }
        // CJK characters are typically 2 columns wide
        if ch as u32 >= 0x4E00 && ch as u32 <= 0x9FFF {
            w += 2;
        } else {
            w += 1;
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::generate_temp_password;

    #[test]
    fn temporary_webui_password_is_twelve_random_letters_and_digits() {
        let first = generate_temp_password();
        for _ in 0..64 {
            let password = generate_temp_password();
            assert_eq!(password.len(), 12);
            assert!(password.bytes().all(|byte| byte.is_ascii_alphanumeric()));
            assert!(password.bytes().any(|byte| byte.is_ascii_digit()));
            assert!(password.bytes().any(|byte| byte.is_ascii_alphabetic()));
            assert_ne!(first, password);
        }
    }
}
