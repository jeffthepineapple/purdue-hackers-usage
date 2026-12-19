use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use phtt_core::{Agent, Env};
use serde::{Deserialize, Serialize};

use crate::paths::{write_atomic, Paths};

/// `config.toml`. Written by `setup` and the `sources`/`pause` commands, re-read by `run`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Server origin. `None` uses the compiled-in default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    /// Agents whose usage is collected.
    pub sources: Vec<Agent>,
    /// Records older than this are never uploaded. `None` imports the whole history.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backfill_since_ms: Option<i64>,
    pub paused: bool,
    /// The collector installs new releases by itself. `None` means on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<bool>,
    /// Additional directories per agent, added with `phtt sources add`.
    pub extra_roots: BTreeMap<Agent, Vec<PathBuf>>,
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Option<Config>> {
        let file = paths.config_file();
        match std::fs::read_to_string(&file) {
            Ok(text) => Ok(Some(
                toml::from_str(&text).context("config.toml is not valid")?,
            )),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).context("cannot read config.toml"),
        }
    }

    /// Loads the config of a device that ran `phtt setup`.
    pub fn load_required(paths: &Paths) -> Result<Config> {
        Config::load(paths)?.context("phtt is not set up yet; run `phtt setup`")
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        let text = toml::to_string_pretty(self)?;
        write_atomic(&paths.config_file(), text.as_bytes(), false)
    }

    pub fn server_url(&self, override_url: Option<&str>) -> String {
        let url = override_url
            .or(self.server.as_deref())
            .unwrap_or(phtt_core::consts::DEFAULT_SERVER_URL);
        url.trim_end_matches('/').to_string()
    }

    pub fn auto_update_on(&self) -> bool {
        self.auto_update.unwrap_or(true)
    }

    pub fn enabled(&self, agent: Agent) -> bool {
        self.sources.contains(&agent)
    }

    /// The adapter environment: the process environment plus configured extra roots.
    pub fn env(&self, base: &Env) -> Env {
        let mut env = base.clone();
        for (agent, roots) in &self.extra_roots {
            env.extra_roots
                .entry(*agent)
                .or_default()
                .extend(roots.iter().cloned());
        }
        env
    }
}

/// `credentials.json`, readable only by the user. Unix gets mode 0600; on Windows the file
/// inherits the ACL of the user's `%APPDATA%`, which only that user and administrators can read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    /// Unknown when the token was supplied with `--token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    pub device_token: String,
}

impl Credentials {
    pub fn load(paths: &Paths) -> Result<Option<Credentials>> {
        read_json(&paths.credentials_file())
    }

    pub fn save(&self, paths: &Paths) -> Result<()> {
        let text = serde_json::to_vec_pretty(self)?;
        write_atomic(&paths.credentials_file(), &text, true)
    }

    pub fn delete(paths: &Paths) -> Result<bool> {
        match std::fs::remove_file(paths.credentials_file()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e).context("cannot delete credentials.json"),
        }
    }
}

fn read_json<T: serde::de::DeserializeOwned>(file: &Path) -> Result<Option<T>> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).context("credentials.json is not valid")?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).context("cannot read credentials.json"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        let mut cfg = Config {
            server: Some("https://example.test".into()),
            sources: vec![Agent::Codex, Agent::ClaudeCode],
            backfill_since_ms: Some(42),
            paused: true,
            ..Config::default()
        };
        cfg.extra_roots
            .insert(Agent::Omp, vec![PathBuf::from("/data/omp")]);
        cfg.save(&paths).unwrap();
        let text = std::fs::read_to_string(paths.config_file()).unwrap();
        assert!(text.contains("claude-code"), "agents are stored by slug");
        assert_eq!(Config::load(&paths).unwrap(), Some(cfg));
    }

    #[cfg(unix)]
    #[test]
    fn credentials_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        Credentials {
            device_id: None,
            device_token: "phtt_dt_x".into(),
        }
        .save(&paths)
        .unwrap();
        let mode = std::fs::metadata(paths.credentials_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
