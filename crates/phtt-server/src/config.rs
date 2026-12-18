use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use phtt_core::consts;
use url::{Host, Url};

/// Server configuration, read once from the environment at start.
#[derive(Debug, Clone)]
pub struct Config {
    /// Origin without a trailing slash, for example `https://phtt.example.org`.
    pub public_url: String,
    pub bind: SocketAddr,
    pub database_path: PathBuf,
    pub cli_client_id: String,
    pub id_issuer: String,
    pub dev_login: bool,
    /// Header carrying the real client address when a proxy terminates connections
    /// (for example `X-Forwarded-For`). Unset means the socket peer address is used.
    pub client_ip_header: Option<String>,
    /// GitHub API origin. Tests point this at a local mock.
    pub github_api: String,
    /// Token for GitHub's GraphQL API. Public contribution data needs no scopes. Unset turns
    /// commit tracking off.
    pub github_token: Option<String>,
    /// Seconds between refreshes of every linked GitHub account.
    pub activity_poll_secs: u64,
    pub github_events_poll_secs: u64,
}

impl Config {
    pub fn from_env() -> Result<Config> {
        Config::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config> {
        let get = |key: &str| get(key).filter(|v| !v.trim().is_empty());
        let public_url =
            parse_public_url(&get("PUBLIC_URL").unwrap_or_else(|| "http://127.0.0.1:8787".into()))?;
        let bind = get("BIND")
            .unwrap_or_else(|| "0.0.0.0:8787".into())
            .parse()
            .context("BIND must be an address like 0.0.0.0:8787")?;
        let dev_login = match get("PHTT_DEV_LOGIN").as_deref() {
            None | Some("0") => false,
            Some("1") => true,
            Some(other) => bail!("PHTT_DEV_LOGIN must be 0 or 1, got {other:?}"),
        };
        let id_issuer = get("ID_ISSUER")
            .unwrap_or_else(|| consts::ID_ISSUER.into())
            .trim_end_matches('/')
            .to_string();
        Url::parse(&id_issuer).with_context(|| format!("ID_ISSUER is not a URL: {id_issuer:?}"))?;
        if dev_login && !is_loopback(&public_url) {
            bail!(
                "PHTT_DEV_LOGIN=1 is allowed only when PUBLIC_URL is a loopback address, got {}",
                public_url
            );
        }
        Ok(Config {
            public_url,
            bind,
            database_path: get("DATABASE_PATH")
                .unwrap_or_else(|| "./phtt.db".into())
                .into(),
            cli_client_id: get("PHTT_CLI_CLIENT_ID")
                .unwrap_or_else(|| consts::CLI_CLIENT_ID.into()),
            id_issuer,
            dev_login,
            client_ip_header: get("CLIENT_IP_HEADER"),
            github_api: get("GITHUB_API_URL")
                .unwrap_or_else(|| "https://api.github.com".into())
                .trim_end_matches('/')
                .to_string(),
            github_token: get("GITHUB_TOKEN"),
            github_events_poll_secs: match get("GITHUB_EVENTS_POLL_SECS") {
                None => 60,
                Some(v) => v
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .context("GITHUB_EVENTS_POLL_SECS must be a whole number of seconds")?,
            },
            activity_poll_secs: match get("ACTIVITY_POLL_SECS") {
                None => 900,
                Some(v) => v
                    .parse()
                    .ok()
                    .filter(|n| *n >= 1)
                    .context("ACTIVITY_POLL_SECS must be a whole number of seconds")?,
            },
        })
    }

    pub fn secure_cookies(&self) -> bool {
        self.public_url.starts_with("https://")
    }

    /// `client_id` of the dashboard, the URL of its CIMD document.
    pub fn web_client_id(&self) -> String {
        format!("{}/oauth/web.json", self.public_url)
    }

    pub fn redirect_uri(&self) -> String {
        format!("{}/auth/callback", self.public_url)
    }
}

/// The dashboard is served from the origin root, so `PUBLIC_URL` must be a bare origin.
fn parse_public_url(raw: &str) -> Result<String> {
    let url = Url::parse(raw).with_context(|| format!("PUBLIC_URL is not a URL: {raw:?}"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        bail!("PUBLIC_URL must be an http or https origin, got {raw:?}");
    }
    if url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
    {
        bail!("PUBLIC_URL must be an origin with no path, query, or credentials, got {raw:?}");
    }
    Ok(url.origin().ascii_serialization())
}

fn is_loopback(public_url: &str) -> bool {
    let Ok(url) = Url::parse(public_url) else {
        return false;
    };
    match url.host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => IpAddr::V4(ip).is_loopback(),
        Some(Host::Ipv6(ip)) => IpAddr::V6(ip).is_loopback(),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(pairs: &[(&str, &str)]) -> Result<Config> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_lookup(|k| map.get(k).cloned())
    }

    #[test]
    fn defaults_match_the_contract() {
        let c = load(&[]).unwrap();
        assert_eq!(c.public_url, "http://127.0.0.1:8787");
        assert_eq!(c.bind.to_string(), "0.0.0.0:8787");
        assert_eq!(c.database_path, PathBuf::from("./phtt.db"));
        assert_eq!(c.cli_client_id, consts::CLI_CLIENT_ID);
        assert_eq!(c.id_issuer, consts::ID_ISSUER);
        assert!(!c.dev_login);
        assert!(!c.secure_cookies());
    }

    #[test]
    fn dev_login_requires_a_loopback_public_url() {
        let err = load(&[
            ("PHTT_DEV_LOGIN", "1"),
            ("PUBLIC_URL", "https://phtt.example.org"),
        ])
        .unwrap_err();
        assert!(err.to_string().contains("loopback"), "{err}");
        assert!(load(&[
            ("PHTT_DEV_LOGIN", "1"),
            ("PUBLIC_URL", "http://10.0.0.5:8787")
        ])
        .is_err());
        for ok in [
            "http://127.0.0.1:8787",
            "http://localhost:3000",
            "http://[::1]:8787",
        ] {
            assert!(
                load(&[("PHTT_DEV_LOGIN", "1"), ("PUBLIC_URL", ok)])
                    .unwrap()
                    .dev_login,
                "{ok}"
            );
        }
    }

    #[test]
    fn public_url_is_normalized_to_an_origin() {
        let c = load(&[("PUBLIC_URL", "https://phtt.example.org/")]).unwrap();
        assert_eq!(c.public_url, "https://phtt.example.org");
        assert!(c.secure_cookies());
        assert_eq!(c.web_client_id(), "https://phtt.example.org/oauth/web.json");
        assert!(load(&[("PUBLIC_URL", "https://phtt.example.org/app")]).is_err());
    }
}
