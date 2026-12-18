use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::model::{Agent, UsageRecord};

/// Where adapters look for data. Tests build one by hand; the CLI builds one from the process.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub home: PathBuf,
    /// Environment variables adapters may consult, such as `CODEX_HOME`.
    pub vars: HashMap<String, String>,
    /// User-supplied extra roots per agent (`phtt sources add`).
    pub extra_roots: HashMap<Agent, Vec<PathBuf>>,
}

impl Env {
    /// Captures the home directory and the variables adapters consult.
    pub fn from_process() -> Env {
        const KEYS: [&str; 7] = [
            "CODEX_HOME",
            "CLAUDE_CONFIG_DIR",
            "PI_CODING_AGENT_DIR",
            "OMP_CODING_AGENT_DIR",
            "XDG_CONFIG_HOME",
            "APPDATA",
            "WAKATIME_HOME",
        ];
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_default();
        let vars = KEYS
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_string(), v)))
            .collect();
        Env {
            home,
            vars,
            extra_roots: HashMap::new(),
        }
    }

    pub fn var(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

/// Result of probing one agent without reading any transcript content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub agent: Agent,
    /// Existing directories that hold session files.
    pub roots: Vec<PathBuf>,
    pub session_files: usize,
    /// Host application detected next to the agent, for example `T3 Code`.
    pub hosts: Vec<String>,
}

impl Discovery {
    pub fn found(&self) -> bool {
        !self.roots.is_empty()
    }
}

/// Reads one agent's session files.
///
/// The scan engine owns file walking, offsets, and persistence. An adapter only turns lines
/// into records, so it stays a pure function of its input and is easy to test with fixtures.
pub trait Adapter: Send + Sync {
    fn agent(&self) -> Agent;

    /// Existing directories that may contain session files, honoring env overrides and
    /// `env.extra_roots`.
    fn roots(&self, env: &Env) -> Vec<PathBuf>;

    /// True for files that hold sessions (not title caches, indexes, and so on).
    fn is_session_file(&self, path: &Path) -> bool;

    /// Per-file parser state at offset zero. Persisted by the engine between scans, so keep it
    /// small and JSON-serializable. Use it for facts that span lines, such as the current model.
    fn initial_state(&self, _path: &Path) -> Value {
        Value::Null
    }

    /// Parses one complete line. Push zero or more records onto `out`.
    ///
    /// * Ignore lines you do not understand. Never panic and never log line content.
    /// * Reject cheaply before parsing JSON. Real histories are gigabytes.
    /// * Emit the same `event_id` again when a later line corrects an earlier call. The server
    ///   and local queue replace by `event_id`.
    fn parse_line(&self, path: &Path, line: &str, state: &mut Value, out: &mut Vec<UsageRecord>);

    /// Probes for installation and session files. Default implementation walks `roots`.
    fn discover(&self, env: &Env) -> Discovery {
        let roots = self.roots(env);
        let session_files = roots
            .iter()
            .map(|root| count_session_files(self, root))
            .sum();
        Discovery {
            agent: self.agent(),
            roots,
            session_files,
            hosts: Vec::new(),
        }
    }
}

fn count_session_files<A: Adapter + ?Sized>(adapter: &A, root: &Path) -> usize {
    let mut count = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(path),
                Ok(t) if t.is_file() && adapter.is_session_file(&path) => count += 1,
                _ => {}
            }
        }
    }
    count
}
