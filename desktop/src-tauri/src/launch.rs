use std::ffi::OsString;

pub(crate) const GATEWAY_FLAG: &str = "--desktop-gateway";

#[derive(Debug, Eq, PartialEq)]
pub enum Launch {
    Desktop,
    Cli,
    Gateway(u16),
}

pub fn route(args: &[OsString]) -> Result<Launch, &'static str> {
    match args {
        [] => Ok(Launch::Desktop),
        [flag, ..] if flag != GATEWAY_FLAG => Ok(Launch::Cli),
        [_, port] => port
            .to_str()
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .map(Launch::Gateway)
            .ok_or("Invalid Desktop gateway port"),
        _ => Err("Expected --desktop-gateway <port>"),
    }
}

pub fn gateway_args(port: u16) -> Vec<String> {
    vec![
        "gateway".into(),
        "--host".into(),
        "127.0.0.1".into(),
        "--no-webui".into(),
        "--desktop-mcp-stdin".into(),
        #[cfg(any(windows, target_os = "macos"))]
        "--desktop-project-stdin".into(),
        "--port".into(),
        port.to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_launch_opens_the_desktop() {
        assert_eq!(route(&[]), Ok(Launch::Desktop));
        for argument in [
            "agent", "gateway", "setup", "status", "--help", "-V", "invalid",
        ] {
            assert_eq!(route(&[argument.into()]), Ok(Launch::Cli));
        }
    }

    #[test]
    fn internal_gateway_is_local_and_requires_the_desktop_handshake() {
        assert_eq!(
            route(&[GATEWAY_FLAG.into(), "32123".into()]),
            Ok(Launch::Gateway(32123))
        );
        assert_eq!(
            gateway_args(32123),
            [
                "gateway",
                "--host",
                "127.0.0.1",
                "--no-webui",
                "--desktop-mcp-stdin",
                #[cfg(any(windows, target_os = "macos"))]
                "--desktop-project-stdin",
                "--port",
                "32123"
            ]
        );
    }

    #[test]
    fn internal_gateway_rejects_bad_ports_and_extra_flags() {
        assert!(route(&[GATEWAY_FLAG.into()]).is_err());
        for port in ["", "0", "-1", "65536", "abc"] {
            assert!(route(&[GATEWAY_FLAG.into(), port.into()]).is_err());
        }
        let extra = [GATEWAY_FLAG, "80", "--host", "0.0.0.0"].map(OsString::from);
        assert!(route(&extra).is_err());
    }
}
