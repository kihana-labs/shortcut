//! Lightweight built-in macOS self-updater backed by GitHub Releases.
//!
//! Uses only native macOS system tools (`/usr/bin/curl`, `/usr/bin/shasum`, `/usr/bin/ditto`,
//! `/usr/bin/xattr`, `/usr/bin/open`) — zero extra HTTP/TLS crates or external frameworks.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASE_API_URL: &str = "https://api.github.com/repos/kihana-labs/shortcut/releases/latest";

/// Metadata for a newer GitHub Release ready to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseUpdate {
    pub version: String,
    pub tag: String,
    pub zip_name: String,
    pub zip_url: String,
    pub checksums_url: Option<String>,
    pub html_url: String,
}

/// Live UI state for the built-in updater shared between Settings and the Menu Bar Tray.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseUpdate),
    Installing {
        version: String,
        stage: String,
    },
    Error(String),
}

/// Outcome returned by [`check_for_update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate,
    UpdateAvailable(ReleaseUpdate),
}

/// Minimal semantic version `(major, minor, patch, is_prerelease)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub is_prerelease: bool,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        let (core, is_prerelease) = match trimmed.split_once('-') {
            Some((c, _)) => (c, true),
            None => (trimmed, false),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        Some(Self {
            major,
            minor,
            patch,
            is_prerelease,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            // Stable release (is_prerelease = false) sorts higher than prerelease of same number.
            .then_with(|| other.is_prerelease.cmp(&self.is_prerelease))
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

fn target_arch_label() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

/// Checks GitHub Releases (`releases/latest`) for a newer version for this Mac architecture.
pub fn check_for_update() -> Result<CheckOutcome, String> {
    let output = Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: Shortcut/{CURRENT_VERSION}"),
            RELEASE_API_URL,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("failed to run curl: {err}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            "unable to reach GitHub Releases".to_string()
        } else {
            format!("update check failed: {stderr}")
        });
    }

    let body = String::from_utf8(output.stdout)
        .map_err(|_| "invalid UTF-8 response from GitHub".to_string())?;
    parse_release_response(&body, CURRENT_VERSION, target_arch_label())
}

fn parse_release_response(
    json_body: &str,
    current_version: &str,
    arch: &str,
) -> Result<CheckOutcome, String> {
    let release: GithubRelease =
        serde_json::from_str(json_body).map_err(|err| format!("invalid release JSON: {err}"))?;

    if release.draft || release.prerelease {
        return Ok(CheckOutcome::UpToDate);
    }

    let current = SemVer::parse(current_version)
        .ok_or_else(|| format!("invalid current version `{current_version}`"))?;
    let latest = SemVer::parse(&release.tag_name)
        .ok_or_else(|| format!("invalid release tag `{}`", release.tag_name))?;

    if latest <= current {
        return Ok(CheckOutcome::UpToDate);
    }

    let expected_suffix = format!("-{arch}.zip");
    let zip_asset = release
        .assets
        .iter()
        .find(|a| a.name.ends_with(&expected_suffix))
        .ok_or_else(|| {
            format!(
                "release {} has no macOS {arch} .zip asset",
                release.tag_name
            )
        })?;

    let checksums_url = release
        .assets
        .iter()
        .find(|a| a.name == "SHA256SUMS.txt")
        .map(|a| a.browser_download_url.clone());

    let clean_version = release
        .tag_name
        .trim()
        .strip_prefix('v')
        .unwrap_or(release.tag_name.trim())
        .to_string();

    Ok(CheckOutcome::UpdateAvailable(ReleaseUpdate {
        version: clean_version,
        tag: release.tag_name,
        zip_name: zip_asset.name.clone(),
        zip_url: zip_asset.browser_download_url.clone(),
        checksums_url,
        html_url: release.html_url,
    }))
}

/// Resolves the enclosing `Shortcut.app` bundle path when running from an installed macOS `.app`
/// (`<parent>/Shortcut.app/Contents/MacOS/shortcut`), or returns `None` for dev `cargo run` binaries.
pub fn current_app_bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    app_bundle_from_exe(&exe)
}

fn app_bundle_from_exe(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name().and_then(|n| n.to_str()) != Some("MacOS") {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name().and_then(|n| n.to_str()) != Some("Contents") {
        return None;
    }
    let bundle_dir = contents_dir.parent()?;
    let ext = bundle_dir.extension().and_then(|e| e.to_str())?;
    if ext.eq_ignore_ascii_case("app") {
        Some(bundle_dir.to_path_buf())
    } else {
        None
    }
}

/// Parses the expected hex SHA-256 hash for `asset_name` from a `SHA256SUMS.txt` file.
fn parse_checksum_for_file(sums_text: &str, asset_name: &str) -> Option<String> {
    for line in sums_text.lines() {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        if name == asset_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn sha256_file(path: &Path) -> Result<String, String> {
    let output = Command::new("/usr/bin/shasum")
        .args(["-a", "256"])
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("failed to run shasum: {err}"))?;
    if !output.status.success() {
        return Err("failed to compute SHA-256 checksum".to_string());
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .split_whitespace()
        .next()
        .map(|h| h.to_ascii_lowercase())
        .ok_or_else(|| "unexpected shasum output".to_string())
}

fn download_to_path(url: &str, dest: &Path, timeout_secs: &str) -> Result<(), String> {
    let status = Command::new("/usr/bin/curl")
        .args([
            "-fsSL",
            "--max-time",
            timeout_secs,
            "-H",
            &format!("User-Agent: Shortcut/{CURRENT_VERSION}"),
            "-o",
        ])
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| format!("download failed: {err}"))?;

    if !status.status.success() {
        let err = String::from_utf8_lossy(&status.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "download failed".to_string()
        } else {
            format!("download failed: {err}")
        });
    }
    Ok(())
}

/// Downloads, SHA-256 verifies, extracts, and schedules an atomic bundle swap + relaunch.
///
/// On `Ok(())`, the caller should quit the current process cleanly (`cx.quit()`) so the
/// detached helper finishes swapping `Shortcut.app` and reopens the new version.
pub fn download_and_schedule_install(update: &ReleaseUpdate) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err("in-app updates are only supported on macOS".to_string());
    }

    let app_bundle = current_app_bundle_path().ok_or_else(|| {
        "In-app updates apply to installed Shortcut.app bundles (dev build detected)".to_string()
    })?;
    let parent_dir = app_bundle
        .parent()
        .ok_or_else(|| "cannot determine install directory for Shortcut.app".to_string())?;

    // Quick writability probe before downloading the full archive.
    let probe = parent_dir.join(format!(".shortcut-update-probe-{}", std::process::id()));
    std::fs::write(&probe, b"")
        .map_err(|_| {
            format!(
                "No write access to {} — move Shortcut.app to a writable folder",
                parent_dir.display()
            )
        })?;
    let _ = std::fs::remove_file(&probe);

    let stage_dir = std::env::temp_dir().join(format!(
        "shortcut-update-{}-{}",
        update.version,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&stage_dir);
    std::fs::create_dir_all(&stage_dir)
        .map_err(|err| format!("failed to create update staging directory: {err}"))?;

    let result = (|| -> Result<(), String> {
        let zip_path = stage_dir.join(&update.zip_name);
        download_to_path(&update.zip_url, &zip_path, "180")?;

        // Verify SHA-256 checksum when SHA256SUMS.txt is published alongside the release.
        if let Some(sums_url) = &update.checksums_url {
            let sums_path = stage_dir.join("SHA256SUMS.txt");
            download_to_path(sums_url, &sums_path, "30")?;
            let sums_text = std::fs::read_to_string(&sums_path)
                .map_err(|err| format!("failed to read SHA256SUMS.txt: {err}"))?;
            let expected = parse_checksum_for_file(&sums_text, &update.zip_name)
                .ok_or_else(|| format!("SHA256SUMS.txt missing entry for {}", update.zip_name))?;
            let actual = sha256_file(&zip_path)?;
            if actual != expected {
                return Err("SHA-256 verification failed — update aborted".to_string());
            }
        }

        let extract_dir = stage_dir.join("extracted");
        std::fs::create_dir_all(&extract_dir)
            .map_err(|err| format!("failed to create extract dir: {err}"))?;

        let ditto_ok = Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(&zip_path)
            .arg(&extract_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !ditto_ok {
            return Err("failed to extract update archive".to_string());
        }

        let new_bundle = extract_dir.join("Shortcut.app");
        if !new_bundle.join("Contents/MacOS/shortcut").is_file() {
            return Err("extracted archive does not contain a valid Shortcut.app".to_string());
        }

        // Clear quarantine so ad-hoc signed releases relaunch smoothly.
        let _ = Command::new("/usr/bin/xattr")
            .args(["-cr"])
            .arg(&new_bundle)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        let backup_bundle = parent_dir.join(format!("Shortcut.app.old-{}", std::process::id()));

        // Spawn a detached shell helper that waits for our PID to exit, atomically swaps the
        // bundle (rolling back on error), cleans up temp files, and reopens Shortcut.app.
        let swap_script = r#"
pid="$1"
target="$2"
backup="$3"
incoming="$4"
stage="$5"

i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 150 ]; do
    sleep 0.1
    i=$((i + 1))
done

rm -rf "$backup"
if mv "$target" "$backup"; then
    if mv "$incoming" "$target"; then
        rm -rf "$backup" "$stage"
        /usr/bin/open "$target"
        exit 0
    else
        mv "$backup" "$target" 2>/dev/null || true
    fi
fi
rm -rf "$stage"
exit 1
"#;

        Command::new("/bin/sh")
            .args(["-c", swap_script, "shortcut-updater"])
            .arg(std::process::id().to_string())
            .arg(&app_bundle)
            .arg(&backup_bundle)
            .arg(&new_bundle)
            .arg(&stage_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|err| format!("failed to launch update installer: {err}"))?;

        Ok(())
    })();

    if result.is_err() {
        let _ = std::fs::remove_dir_all(&stage_dir);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semantic_versions_accurately() {
        let v010 = SemVer::parse("v0.1.0").unwrap();
        let v020 = SemVer::parse("0.2.0").unwrap();
        let v020_rc = SemVer::parse("v0.2.0-rc.1").unwrap();
        let v100 = SemVer::parse("v1.0.0").unwrap();

        assert!(v010 < v020_rc);
        assert!(v020_rc < v020);
        assert!(v020 < v100);
        assert_eq!(SemVer::parse("0.1.0"), Some(v010));
        assert_eq!(SemVer::parse("not-a-version"), None);
    }

    #[test]
    fn parses_github_release_and_matches_arch_zip() {
        let payload = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/kihana-labs/shortcut/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "Shortcut-0.2.0-arm64.dmg",
                    "browser_download_url": "https://example.com/Shortcut-0.2.0-arm64.dmg"
                },
                {
                    "name": "Shortcut-0.2.0-arm64.zip",
                    "browser_download_url": "https://example.com/Shortcut-0.2.0-arm64.zip"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://example.com/SHA256SUMS.txt"
                }
            ]
        }"#;

        let res = parse_release_response(payload, "0.1.0", "arm64").unwrap();
        let CheckOutcome::UpdateAvailable(update) = res else {
            panic!("expected update available");
        };
        assert_eq!(update.version, "0.2.0");
        assert_eq!(update.zip_name, "Shortcut-0.2.0-arm64.zip");
        assert_eq!(
            update.checksums_url.as_deref(),
            Some("https://example.com/SHA256SUMS.txt")
        );

        // Same or newer current version reports UpToDate
        assert_eq!(
            parse_release_response(payload, "0.2.0", "arm64").unwrap(),
            CheckOutcome::UpToDate
        );
        assert_eq!(
            parse_release_response(payload, "0.3.0", "arm64").unwrap(),
            CheckOutcome::UpToDate
        );
    }

    #[test]
    fn parses_sha256_sums_and_detects_app_bundle_paths() {
        let sums = "\
907c57dcde802681063220f28a8e246532cb727698e4ccd90e139a4752d1cb99  Shortcut-0.1.0-arm64.dmg
3b8ed8bd5c22062d12d00b992752e0694f1d9382ae9eb56081961ca079d812e2  Shortcut-0.1.0-arm64.zip
";
        assert_eq!(
            parse_checksum_for_file(sums, "Shortcut-0.1.0-arm64.zip").as_deref(),
            Some("3b8ed8bd5c22062d12d00b992752e0694f1d9382ae9eb56081961ca079d812e2")
        );
        assert_eq!(parse_checksum_for_file(sums, "missing.zip"), None);

        assert_eq!(
            app_bundle_from_exe(Path::new("/Applications/Shortcut.app/Contents/MacOS/shortcut")),
            Some(PathBuf::from("/Applications/Shortcut.app"))
        );
        assert_eq!(
            app_bundle_from_exe(Path::new("/Users/me/dev/shortcut/target/debug/shortcut")),
            None
        );
    }
}
