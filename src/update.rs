//! `agentctl update`: replace the running binary with the latest GitHub release asset after
//! verifying it against the release's SHA256SUMS.

use crate::ui::Sink;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;

pub const REPO: &str = "inhesrom/agentctl";
const BIN: &str = if cfg!(windows) {
    "agentctl.exe"
} else {
    "agentctl"
};

/// Release asset for the platform this binary was built for.
pub fn asset_name(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("linux", "x86_64") => "agentctl-x86_64-unknown-linux-musl.tar.gz",
        ("linux", "aarch64") => "agentctl-aarch64-unknown-linux-musl.tar.gz",
        ("macos", "x86_64") => "agentctl-x86_64-apple-darwin.tar.gz",
        ("macos", "aarch64") => "agentctl-aarch64-apple-darwin.tar.gz",
        ("windows", "x86_64") => "agentctl-x86_64-pc-windows-msvc.zip",
        _ => return None,
    })
}

pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let core = s.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

pub fn expected_sha(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut parts = l.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == asset).then(|| hash.to_ascii_lowercase())
    })
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .build()
        .into()
}

fn get(url: &str, accept: &str) -> Result<Vec<u8>> {
    let mut req = agent()
        .get(url)
        .header(
            "User-Agent",
            concat!("agentctl/", env!("CARGO_PKG_VERSION")),
        )
        .header("Accept", accept);
    if let Ok(tok) = std::env::var("GITHUB_TOKEN")
        && !tok.is_empty()
        && url.starts_with("https://api.github.com/")
    {
        req = req.header("Authorization", format!("Bearer {tok}"));
    }
    let mut resp = req.call().with_context(|| format!("GET {url}"))?;
    Ok(resp
        .body_mut()
        .with_config()
        .limit(200 * 1024 * 1024)
        .read_to_vec()?)
}

fn api_base() -> String {
    std::env::var("AGENTCTL_UPDATE_API")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://api.github.com".into())
}

fn extract(archive: &[u8], asset: &str) -> Result<Vec<u8>> {
    use std::io::Read;
    if asset.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive))?;
        for i in 0..zip.len() {
            let mut f = zip.by_index(i)?;
            let name = f.name()?.to_string();
            let is_bin = name.rsplit(['/', '\\']).next() == Some(BIN);
            if is_bin && f.is_file() {
                let mut out = vec![];
                f.read_to_end(&mut out)?;
                return Ok(out);
            }
        }
    } else {
        let gz = flate2::read::GzDecoder::new(archive);
        let mut tar = tar::Archive::new(gz);
        for entry in tar.entries()? {
            let mut entry = entry?;
            let path = entry.path()?.into_owned();
            if path.file_name().and_then(|n| n.to_str()) == Some(BIN)
                && entry.header().entry_type().is_file()
            {
                let mut out = vec![];
                entry.read_to_end(&mut out)?;
                return Ok(out);
            }
        }
    }
    bail!("{BIN} not found in the release archive")
}

/// The latest release compared with this binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    /// This binary's version, e.g. `0.1.4`.
    pub current: String,
    /// The latest release's tag, e.g. `v0.1.5`.
    pub tag: String,
    /// The latest release is newer than this binary.
    pub newer: bool,
    release: Value,
}

#[cfg(all(test, feature = "tui"))]
impl UpdateInfo {
    /// An `UpdateInfo` without release assets (installing it fails), for tests.
    pub fn fake(current: &str, tag: &str, newer: bool) -> UpdateInfo {
        UpdateInfo {
            current: current.into(),
            tag: tag.into(),
            newer,
            release: Value::Null,
        }
    }
}

/// Ask GitHub for the latest release.
pub fn check() -> Result<UpdateInfo> {
    let current = env!("CARGO_PKG_VERSION");
    let url = format!("{}/repos/{REPO}/releases/latest", api_base());
    let rel: Value = serde_json::from_slice(&get(&url, "application/vnd.github+json")?)
        .context("unexpected GitHub API response")?;
    let tag = rel
        .get("tag_name")
        .and_then(Value::as_str)
        .context("latest release has no tag")?
        .to_string();
    let latest =
        parse_version(&tag).with_context(|| format!("unrecognised release tag '{tag}'"))?;
    let cur = parse_version(current).expect("crate version is semver");
    Ok(UpdateInfo {
        current: current.into(),
        newer: latest > cur,
        tag,
        release: rel,
    })
}

/// Download the release in `info`, verify it against its SHA256SUMS and replace this binary.
pub fn install(info: &UpdateInfo, sink: &mut dyn Sink) -> Result<()> {
    let (current, tag, rel) = (&info.current, &info.tag, &info.release);
    let asset = asset_name(std::env::consts::OS, std::env::consts::ARCH)
        .context("no prebuilt agentctl for this platform; build from source")?;
    let assets = rel
        .get("assets")
        .and_then(Value::as_array)
        .context("release has no assets")?;
    let url_of = |name: &str| {
        assets.iter().find_map(|a| {
            (a.get("name").and_then(Value::as_str) == Some(name))
                .then(|| a.get("browser_download_url").and_then(Value::as_str))
                .flatten()
                .map(String::from)
        })
    };
    let asset_url = url_of(asset).with_context(|| format!("release {tag} has no {asset}"))?;
    let sums_url =
        url_of("SHA256SUMS").with_context(|| format!("release {tag} has no SHA256SUMS"))?;

    sink.warn(format!("Downloading {asset} ({tag})..."));
    let sums = String::from_utf8(get(&sums_url, "application/octet-stream")?)?;
    let archive = get(&asset_url, "application/octet-stream")?;
    let want = expected_sha(&sums, asset)
        .with_context(|| format!("SHA256SUMS has no entry for {asset}"))?;
    let got: String = Sha256::digest(&archive)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != want {
        bail!("checksum mismatch for {asset}: expected {want}, got {got}");
    }
    let bin = extract(&archive, asset)?;

    let tmp = std::env::temp_dir().join(format!("agentctl-update-{}-{BIN}", std::process::id()));
    std::fs::write(&tmp, &bin).with_context(|| format!("writing {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    let result = self_replace::self_replace(&tmp);
    let _ = std::fs::remove_file(&tmp);
    result.context("replacing the agentctl binary (do you have write access to it?)")?;
    sink.info(format!("Updated agentctl v{current} -> {tag}"));
    Ok(())
}

/// `agentctl update [--check] [--force]`
pub fn update(check_only: bool, force: bool, sink: &mut dyn Sink) -> Result<()> {
    let info = check()?;
    let (current, tag) = (&info.current, &info.tag);
    if !info.newer && !force {
        sink.info(format!(
            "agentctl v{current} is up to date (latest release: {tag})"
        ));
        return Ok(());
    }
    if check_only {
        if info.newer {
            sink.info(format!(
                "Update available: v{current} -> {tag}. Run `agentctl update`."
            ));
        } else {
            sink.info(format!(
                "agentctl v{current} is up to date (latest release: {tag})"
            ));
        }
        return Ok(());
    }
    install(&info, sink)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.1.2"), Some((0, 1, 2)));
        assert_eq!(parse_version("1.10.0-rc.1"), Some((1, 10, 0)));
        assert_eq!(parse_version("v1.2"), None);
        assert!(parse_version("v0.2.0") > parse_version("0.1.9"));
    }

    #[test]
    fn assets() {
        assert_eq!(
            asset_name("linux", "x86_64"),
            Some("agentctl-x86_64-unknown-linux-musl.tar.gz")
        );
        assert_eq!(
            asset_name("windows", "x86_64"),
            Some("agentctl-x86_64-pc-windows-msvc.zip")
        );
        assert_eq!(
            asset_name("macos", "aarch64"),
            Some("agentctl-aarch64-apple-darwin.tar.gz")
        );
        assert_eq!(asset_name("freebsd", "x86_64"), None);
        assert!(
            asset_name(std::env::consts::OS, std::env::consts::ARCH).is_some()
                || cfg!(not(any(
                    target_os = "linux",
                    target_os = "macos",
                    target_os = "windows"
                )))
        );
    }

    #[test]
    fn extracts_tar_gz_and_zip() {
        use std::io::Write;
        let payload = b"binary-bytes";
        // tar.gz
        let mut tb = tar::Builder::new(flate2::write::GzEncoder::new(
            vec![],
            flate2::Compression::default(),
        ));
        let mut h = tar::Header::new_gnu();
        h.set_size(payload.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        tb.append_data(&mut h, BIN, &payload[..]).unwrap();
        let tgz = tb.into_inner().unwrap().finish().unwrap();
        assert_eq!(extract(&tgz, "x.tar.gz").unwrap(), payload);
        // zip
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        zw.start_file(BIN, zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(payload).unwrap();
        let z = zw.finish().unwrap().into_inner();
        assert_eq!(extract(&z, "x.zip").unwrap(), payload);
        assert!(extract(&z, "x.tar.gz").is_err());
    }

    #[test]
    fn sums() {
        let s = "abc123  agentctl-x86_64-apple-darwin.tar.gz\nDEF456 *agentctl-x86_64-pc-windows-msvc.zip\n";
        assert_eq!(
            expected_sha(s, "agentctl-x86_64-apple-darwin.tar.gz").as_deref(),
            Some("abc123")
        );
        assert_eq!(
            expected_sha(s, "agentctl-x86_64-pc-windows-msvc.zip").as_deref(),
            Some("def456")
        );
        assert_eq!(expected_sha(s, "nope"), None);
    }
}
