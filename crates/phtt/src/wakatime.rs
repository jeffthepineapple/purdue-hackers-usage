//! Points WakaTime editor plugins at this server, so coding time needs no extra setup. The
//! plugins read `~/.wakatime.cfg`; this sets `api_url` and `api_key` there and nothing else.
//! A config that already names another server or key is left alone, so nobody's real WakaTime
//! account is redirected.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::Ctx;

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Written,
    /// The file already uses another `api_url` or `api_key`.
    Kept,
}

/// `$WAKATIME_HOME/.wakatime.cfg` when set, else `~/.wakatime.cfg`, as the plugins resolve it.
pub fn config_path(ctx: &Ctx) -> PathBuf {
    let dir = ctx
        .base_env
        .var("WAKATIME_HOME")
        .map_or_else(|| ctx.base_env.home.clone(), PathBuf::from);
    dir.join(".wakatime.cfg")
}

fn key_of(line: &str) -> Option<(&str, &str)> {
    let (k, v) = line.split_once('=')?;
    Some((k.trim(), v.trim()))
}

fn ours(text: &str, api_url: &str) -> bool {
    text.lines()
        .any(|l| key_of(l).is_some_and(|(k, v)| k == "api_url" && v == api_url))
}

pub fn install(path: &Path, api_url: &str, token: &str) -> Result<Outcome> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let foreign = text
        .lines()
        .filter_map(key_of)
        .any(|(k, v)| matches!(k, "api_key" | "api_url") && !v.is_empty())
        && !ours(&text, api_url);
    if foreign {
        return Ok(Outcome::Kept);
    }
    let mut kept: Vec<&str> = text
        .lines()
        .filter(|l| !key_of(l).is_some_and(|(k, _)| matches!(k, "api_key" | "api_url")))
        .collect();
    let added = [format!("api_url = {api_url}"), format!("api_key = {token}")];
    match kept.iter().position(|l| l.trim() == "[settings]") {
        Some(i) => {
            for (n, line) in added.iter().enumerate() {
                kept.insert(i + 1 + n, line);
            }
        }
        None => {
            kept.push("[settings]");
            kept.extend(added.iter().map(String::as_str));
        }
    }
    write_private(path, &(kept.join("\n") + "\n"))?;
    Ok(Outcome::Written)
}

/// Removes the lines `install` wrote. Returns whether anything was removed.
pub fn remove(path: &Path, api_url: &str) -> Result<bool> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Ok(false);
    };
    if !ours(&text, api_url) {
        return Ok(false);
    }
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !key_of(l).is_some_and(|(k, _)| matches!(k, "api_key" | "api_url")))
        .collect();
    if kept
        .iter()
        .all(|l| l.trim().is_empty() || l.trim() == "[settings]")
    {
        std::fs::remove_file(path)?;
    } else {
        write_private(path, &(kept.join("\n") + "\n"))?;
    }
    Ok(true)
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://t.example/api/coding";

    #[test]
    fn fresh_file_is_written_and_removed_again() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(".wakatime.cfg");
        assert_eq!(install(&p, URL, "tok").unwrap(), Outcome::Written);
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            format!("[settings]\napi_url = {URL}\napi_key = tok\n")
        );
        assert!(remove(&p, URL).unwrap());
        assert!(!p.exists());
    }

    #[test]
    fn a_real_wakatime_account_is_never_redirected() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(".wakatime.cfg");
        let mine = "[settings]\napi_key = waka_real\n";
        std::fs::write(&p, mine).unwrap();
        assert_eq!(install(&p, URL, "tok").unwrap(), Outcome::Kept);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), mine);
        assert!(!remove(&p, URL).unwrap());
    }

    #[test]
    fn other_settings_survive_and_a_new_token_replaces_the_old() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(".wakatime.cfg");
        std::fs::write(&p, "[settings]\ndebug = true\n").unwrap();
        install(&p, URL, "one").unwrap();
        install(&p, URL, "two").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("debug = true") && text.contains("api_key = two"));
        assert!(!text.contains("one"));
        assert!(remove(&p, URL).unwrap());
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "[settings]\ndebug = true\n"
        );
    }
}
