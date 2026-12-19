//! `phtt update`: replace this binary with a verified GitHub release.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::config::Config;
use crate::service::{self, Platform};
use crate::ui;
use crate::{Ctx, RELEASE_REPO};

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The release target this binary was built for, per the archive table in docs/api.md.
pub fn target_triple() -> Option<&'static str> {
    let musl = cfg!(target_env = "musl");
    Some(match (std::env::consts::ARCH, std::env::consts::OS, musl) {
        ("x86_64", "linux", false) => "x86_64-unknown-linux-gnu",
        ("x86_64", "linux", true) => "x86_64-unknown-linux-musl",
        ("aarch64", "linux", false) => "aarch64-unknown-linux-gnu",
        ("x86_64", "macos", _) => "x86_64-apple-darwin",
        ("aarch64", "macos", _) => "aarch64-apple-darwin",
        ("x86_64", "windows", _) => "x86_64-pc-windows-msvc",
        _ => return None,
    })
}

pub fn archive_name(triple: &str) -> String {
    if triple.contains("windows") {
        format!("phtt-{triple}.zip")
    } else {
        format!("phtt-{triple}.tar.xz")
    }
}

fn binary_name(triple: &str) -> &'static str {
    if triple.contains("windows") {
        "phtt.exe"
    } else {
        "phtt"
    }
}

/// Parses `<hex>  <name>` and checks it against the bytes.
pub fn verify_sha256(checksum_file: &str, bytes: &[u8]) -> Result<()> {
    let expected = checksum_file
        .split_whitespace()
        .next()
        .context("empty checksum file")?
        .to_ascii_lowercase();
    let actual = hex::encode(Sha256::digest(bytes));
    if expected != actual {
        bail!("checksum mismatch: the download is corrupt or was tampered with");
    }
    Ok(())
}

/// Pulls `<archive stem>/phtt` out of the release archive.
pub fn extract_binary(archive: &str, bytes: &[u8], triple: &str) -> Result<Vec<u8>> {
    let stem = archive.trim_end_matches(".tar.xz").trim_end_matches(".zip");
    let wanted = format!("{stem}/{}", binary_name(triple));
    if archive.ends_with(".zip") {
        let mut zip =
            zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("invalid zip archive")?;
        let mut entry = zip
            .by_name(&wanted)
            .with_context(|| format!("{wanted} missing from the archive"))?;
        let mut out = Vec::new();
        entry.read_to_end(&mut out)?;
        return Ok(out);
    }
    let mut tar_bytes = Vec::new();
    lzma_rs::xz_decompress(&mut std::io::BufReader::new(bytes), &mut tar_bytes)
        .map_err(|e| anyhow::anyhow!("invalid xz archive: {e}"))?;
    let mut tar = tar::Archive::new(tar_bytes.as_slice());
    for entry in tar.entries()? {
        let mut entry = entry?;
        if entry.path()?.to_string_lossy().trim_start_matches("./") == wanted {
            let mut out = Vec::new();
            entry.read_to_end(&mut out)?;
            return Ok(out);
        }
    }
    bail!("{wanted} missing from the archive")
}

/// Swaps in the new binary by rename, keeping the old one as `phtt.prev`. Renaming works on
/// a running executable on every platform, unlike overwriting it.
pub fn replace_exe(exe: &Path, new_binary: &[u8]) -> Result<PathBuf> {
    let dir = exe.parent().context("executable has no parent directory")?;
    let staged = dir.join(".phtt.new");
    let prev = dir.join("phtt.prev");
    std::fs::write(&staged, new_binary).context("cannot write next to the executable")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    if prev.exists() {
        std::fs::remove_file(&prev).context("cannot remove the previous phtt.prev")?;
    }
    std::fs::rename(exe, &prev).context("cannot move the current executable aside")?;
    if let Err(e) = std::fs::rename(&staged, exe) {
        let _ = std::fs::rename(&prev, exe);
        return Err(e).context("cannot install the new executable");
    }
    Ok(prev)
}

/// `x.y.z` (a leading `v` and any `-pre` or `+build` suffix are ignored) as comparable numbers.
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim_start_matches('v').split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// True only when `latest` is strictly newer; unparseable tags never trigger an update.
pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((parse_version(latest), parse_version(current)), (Some(l), Some(c)) if l > c)
}

async fn fetch_release(ctx: &Ctx, version: Option<&str>) -> Result<Release> {
    let base = ctx.release_api.trim_end_matches('/');
    let url = match version {
        Some(v) => format!(
            "{base}/repos/{RELEASE_REPO}/releases/tags/v{}",
            v.trim_start_matches('v')
        ),
        None => format!("{base}/repos/{RELEASE_REPO}/releases/latest"),
    };
    get(ctx, &url)
        .await?
        .json()
        .await
        .context("unexpected release metadata")
}

/// Downloads, verifies and swaps in the release binary.
async fn install(ctx: &Ctx, release: &Release, triple: &str) -> Result<()> {
    let archive = archive_name(triple);
    let find = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.clone())
            .with_context(|| format!("release {} has no {name}", release.tag_name))
    };
    let archive_url = find(&archive)?;
    let checksum_url = find(&format!("{archive}.sha256"))?;
    let bytes = get(ctx, &archive_url).await?.bytes().await?;
    let checksum = get(ctx, &checksum_url).await?.text().await?;
    verify_sha256(&checksum, &bytes)?;
    let binary = extract_binary(&archive, &bytes, triple)?;
    replace_exe(&ctx.exe, &binary)?;
    Ok(())
}

/// Restarts the background service so it runs the new binary. `false` when none is registered.
pub fn restart_service(ctx: &Ctx) -> Result<bool> {
    let spec = ctx.service_spec();
    let registered = match ctx.platform {
        Platform::Windows => ctx
            .system
            .query(&service::state_probe(ctx.platform, &spec))
            .is_some(),
        _ => spec.unit_file(ctx.platform).exists(),
    };
    if registered {
        service::execute(
            ctx.system.as_ref(),
            &service::restart_plan(ctx.platform, &spec),
        )?;
    }
    Ok(registered)
}

pub async fn update(ctx: &Ctx, version: Option<&str>, check_only: bool) -> Result<()> {
    let triple = target_triple().context("no release is published for this platform")?;
    let release = fetch_release(ctx, version).await?;
    let tag = release.tag_name.trim_start_matches('v');
    let current = env!("CARGO_PKG_VERSION");
    if version.is_none() && !is_newer(tag, current) {
        println!(
            "{} phtt {current} is the latest release.",
            ui::green("up to date")
        );
        return Ok(());
    }
    if check_only {
        println!(
            "{} phtt {tag} is available (you have {current}). Run `phtt update` to install it.",
            ui::yellow("update")
        );
        return Ok(());
    }
    println!("Downloading phtt {tag} for {triple}...");
    install(ctx, &release, triple).await?;
    println!("Installed phtt {tag} (was {current}); the old binary is kept as phtt.prev.");
    if restart_service(ctx)? {
        println!("Background service restarted.");
    }
    Ok(())
}

/// The daily check run by the collector. Installs a newer release and returns its version.
/// Never downgrades, and leaves a failed download or an unwritable install dir untouched.
pub async fn auto_update(ctx: &Ctx) -> Result<Option<String>> {
    let Some(triple) = target_triple() else {
        return Ok(None);
    };
    let release = fetch_release(ctx, None).await?;
    let tag = release.tag_name.trim_start_matches('v').to_string();
    if !is_newer(&tag, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    install(ctx, &release, triple).await?;
    Ok(Some(tag))
}

/// `phtt update --auto on|off`.
pub fn set_auto(ctx: &Ctx, on: bool) -> Result<()> {
    let mut cfg = Config::load_required(&ctx.paths)?;
    cfg.auto_update = Some(on);
    cfg.save(&ctx.paths)?;
    if on {
        println!("Automatic updates are on. The background collector checks once a day.");
    } else {
        println!("Automatic updates are off. Run `phtt update` when you want a new release.");
    }
    Ok(())
}

async fn get(ctx: &Ctx, url: &str) -> Result<reqwest::Response> {
    let resp = ctx
        .http
        .get(url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json, */*")
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("cannot download {url}: {}", crate::api::describe(&e)))?;
    if !resp.status().is_success() {
        bail!("{url} answered {}", resp.status());
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_file_must_match() {
        let sum = hex::encode(Sha256::digest(b"abc"));
        verify_sha256(&format!("{sum}  phtt.tar.xz\n"), b"abc").unwrap();
        assert!(verify_sha256(&format!("{sum}  phtt.tar.xz"), b"abd").is_err());
    }

    #[test]
    fn archive_names_follow_the_release_table() {
        assert_eq!(
            archive_name("x86_64-unknown-linux-gnu"),
            "phtt-x86_64-unknown-linux-gnu.tar.xz"
        );
        assert_eq!(
            archive_name("x86_64-pc-windows-msvc"),
            "phtt-x86_64-pc-windows-msvc.zip"
        );
    }

    #[test]
    fn only_strictly_newer_releases_count() {
        assert!(is_newer("v0.3.0", "0.2.9"));
        assert!(is_newer("0.10.0", "0.9.5"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"), "never downgrade");
        assert!(
            !is_newer("nightly", "0.2.0"),
            "unparseable tags are ignored"
        );
    }

    #[cfg(unix)]
    #[test]
    fn replace_keeps_the_previous_binary() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("phtt");
        std::fs::write(&exe, b"old").unwrap();
        replace_exe(&exe, b"new").unwrap();
        replace_exe(&exe, b"newer").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"newer");
        assert_eq!(std::fs::read(dir.path().join("phtt.prev")).unwrap(), b"new");
    }
}
