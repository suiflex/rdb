//! Startup "a newer version is out" check.
//!
//! Network and version comparison live here as small pure-ish helpers;
//! `main.rs` orchestrates: it reads the throttle/toggle off the settings store
//! on the UI thread, does the HTTP GET on a background thread, then hops back
//! via `invoke_from_event_loop` to show the banner and persist the timestamp.

use std::fs;
use std::path::{Path, PathBuf};

use semver::Version;

const RELEASES_LATEST: &str = "https://api.github.com/repos/suiflex/rdb/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/suiflex/rdb/releases/latest";
const DAY_SECS: i64 = 86_400;

/// How the running binary was installed, which decides the upgrade advice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMethod {
    Homebrew,
    Scoop,
    /// curl installer, manual copy, or unknown.
    Other,
}

impl InstallMethod {
    pub fn detect() -> Self {
        let exe = std::env::current_exe().ok();
        let exe_dir = exe
            .as_deref()
            .and_then(|exe| fs::canonicalize(exe).ok())
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let cask_dirs: Vec<PathBuf> = if cfg!(target_os = "macos") {
            ["/opt/homebrew", "/usr/local"]
                .iter()
                .filter_map(|prefix| cask_exe_dir(Path::new(prefix)))
                .collect()
        } else {
            Vec::new()
        };
        Self::from_exe_path(exe.as_deref()).with_cask(exe_dir.as_deref(), &cask_dirs)
    }

    /// The cask moves RDB.app into the appdir, so a cask install's exe path
    /// carries no Homebrew marker. Only the bundle the cask installed is
    /// Homebrew's; a manual copy elsewhere keeps Restart to Update.
    fn with_cask(self, exe_dir: Option<&Path>, cask_exe_dirs: &[PathBuf]) -> Self {
        match (self, exe_dir) {
            (InstallMethod::Other, Some(dir)) if cask_exe_dirs.iter().any(|c| c == dir) => {
                InstallMethod::Homebrew
            }
            (method, _) => method,
        }
    }

    fn from_exe_path(path: Option<&Path>) -> Self {
        let Some(p) = path else {
            return InstallMethod::Other;
        };
        let s = p.to_string_lossy().to_lowercase();
        // Formula installs run from the Cellar; a cask app is caught by
        // `with_cask`, since it runs from /Applications.
        if s.contains("/cellar/") || s.contains("/caskroom/") || s.contains("/homebrew/") {
            InstallMethod::Homebrew
        } else if s.contains("/scoop/apps/") || s.contains("\\scoop\\apps\\") {
            InstallMethod::Scoop
        } else {
            InstallMethod::Other
        }
    }

    /// One-line upgrade instruction to show in the banner.
    pub fn upgrade_hint(self) -> &'static str {
        match self {
            // macOS is served by the cask (RDB.app), Linux by the formula.
            InstallMethod::Homebrew if cfg!(target_os = "macos") => "Run: brew upgrade --cask rdb",
            InstallMethod::Homebrew => "Run: brew upgrade rdb",
            InstallMethod::Scoop => "Run: scoop update rdb",
            InstallMethod::Other => "Open the download page",
        }
    }

    /// Whether the in-app "Restart to Update" flow (`self_update.rs`) can run
    /// for this install. Homebrew/Scoop are never eligible — self-updating a
    /// package-manager-owned install would fight `brew upgrade`/`scoop
    /// update`, so those keep the plain hint + release-page link below.
    /// `Other` still needs `self_update::is_swappable` to confirm this
    /// specific binary is actually a layout we know how to swap (a real
    /// `.app` bundle on macOS, a recognized target on Windows) — a dev build
    /// or unsupported platform falls back to the same hint-only behavior.
    pub fn self_update_supported(self, exe: Option<&std::path::Path>) -> bool {
        // The updater downloads the latest stable release.
        option_env!("RDB_NIGHTLY_TAG").is_none()
            && self == InstallMethod::Other
            && crate::self_update::is_swappable(exe)
    }
}

/// `Contents/MacOS` of the RDB.app installed by the cask under `prefix`. The
/// cask links `bin/rdb-cli` into that bundle, wherever `--appdir` put it.
fn cask_exe_dir(prefix: &Path) -> Option<PathBuf> {
    if !prefix.join("Caskroom/rdb").is_dir() {
        return None;
    }
    let link = prefix.join("bin/rdb-cli");
    let cli = match fs::symlink_metadata(&link) {
        // Casks from before v0.50.0 had no `binary` stanza: assume the
        // default appdir.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            PathBuf::from("/Applications/RDB.app/Contents/MacOS/rdb-cli")
        }
        // A dangling link means the cask's bundle is gone.
        _ => fs::canonicalize(&link).ok()?,
    };
    cli.parent().map(Path::to_path_buf)
}

/// Clicking the banner opens the release page — still the only action for
/// Homebrew/Scoop (fighting the package manager) and for any `Other` install
/// this build can't safely swap in place. Installs where
/// `InstallMethod::self_update_supported` is true get the "Restart to
/// Update" flow instead (see `self_update.rs`).
pub fn release_page() -> &'static str {
    RELEASES_PAGE
}

/// Fire a native desktop notification inviting the user to update. Best-effort:
/// any platform/permission failure is swallowed so it never disrupts startup.
pub fn notify_update(version: &str, hint: &str) {
    let _ = notify_rust::Notification::new()
        .summary(&format!("RDB {version} is available"))
        .body(&format!("A new version is out — {hint}."))
        .show();
}

/// True if `latest_tag` (e.g. "v1.2.0") is a strictly newer semver than the
/// running `current` version. Unparseable input is treated as "not newer" so a
/// malformed tag never nags the user.
pub fn is_newer(latest_tag: &str, current: &str) -> bool {
    let latest = latest_tag.trim_start_matches('v');
    match (Version::parse(latest), Version::parse(current)) {
        (Ok(l), Ok(c)) => l > c,
        _ => false,
    }
}

/// Throttle: check at most once per day.
pub fn due_for_check(last_check: Option<i64>, now: i64) -> bool {
    match last_check {
        Some(t) => now.saturating_sub(t) >= DAY_SECS,
        None => true,
    }
}

/// Blocking GitHub API call returning the latest release tag. Returns `None` on
/// any network/parse error — a failed check is silent, never fatal.
pub fn fetch_latest_tag() -> Option<String> {
    release_field(RELEASES_LATEST, "tag_name")
}

/// The release body (markdown notes) for `version`, e.g. "0.46.0", for the
/// What's New dialog. Silent `None` on failure, like the tag check.
pub fn fetch_release_notes(version: &str) -> Option<String> {
    release_field(
        &format!("https://api.github.com/repos/suiflex/rdb/releases/tags/v{version}"),
        "body",
    )
}

fn release_field(url: &str, field: &str) -> Option<String> {
    let mut response = ureq::get(url)
        .header("User-Agent", "rdb-update-check")
        .header("Accept", "application/vnd.github+json")
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(8)))
        .build()
        .call()
        .ok()?;
    let body = response.body_mut().read_to_string().ok()?;
    let json: serde_json::Value = serde_json::from_str(&body).ok()?;
    json.get(field)?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_install_self_update_respects_build_channel() {
        let exe = Some(Path::new(
            "/Applications/RDB Nightly.app/Contents/MacOS/rdb",
        ));
        let expected =
            option_env!("RDB_NIGHTLY_TAG").is_none() && crate::self_update::is_swappable(exe);
        assert_eq!(InstallMethod::Other.self_update_supported(exe), expected);
        assert!(!InstallMethod::Homebrew.self_update_supported(exe));
        assert!(!InstallMethod::Scoop.self_update_supported(exe));
    }

    #[test]
    fn detects_homebrew_and_scoop_from_path() {
        let brew = PathBuf::from("/opt/homebrew/Cellar/rdb/1.0.0/bin/rdb");
        assert_eq!(
            InstallMethod::from_exe_path(Some(&brew)),
            InstallMethod::Homebrew
        );
        // Intel-Mac cask staging dir: matches neither `/cellar/` nor
        // `/homebrew/`, so it used to fall through to `Other`.
        let cask = PathBuf::from("/usr/local/Caskroom/rdb/1.0.0/RDB.app/Contents/MacOS/rdb");
        assert_eq!(
            InstallMethod::from_exe_path(Some(&cask)),
            InstallMethod::Homebrew
        );
        let scoop = PathBuf::from(r"C:\Users\me\scoop\apps\rdb\current\rdb.exe");
        assert_eq!(
            InstallMethod::from_exe_path(Some(&scoop)),
            InstallMethod::Scoop
        );
        let other = PathBuf::from("/usr/local/bin/rdb");
        assert_eq!(
            InstallMethod::from_exe_path(Some(&other)),
            InstallMethod::Other
        );
        assert_eq!(InstallMethod::from_exe_path(None), InstallMethod::Other);
    }

    #[test]
    fn only_the_cask_bundle_is_homebrew() {
        let cask = Path::new("/Applications/RDB.app/Contents/MacOS");
        let manual = Path::new("/Users/sample/Applications/RDB.app/Contents/MacOS");
        for (dir, expected) in [
            (cask, InstallMethod::Homebrew),
            (manual, InstallMethod::Other),
        ] {
            let method = InstallMethod::from_exe_path(Some(&dir.join("rdb")));
            assert_eq!(method.with_cask(Some(dir), &[cask.into()]), expected);
        }
        let other = InstallMethod::Other;
        assert_eq!(other.with_cask(Some(cask), &[]), InstallMethod::Other);
        assert_eq!(other.with_cask(None, &[cask.into()]), InstallMethod::Other);
        let both = [manual.to_path_buf(), cask.to_path_buf()];
        assert_eq!(other.with_cask(Some(cask), &both), InstallMethod::Homebrew);
        let scoop = InstallMethod::Scoop;
        assert_eq!(scoop.with_cask(Some(cask), &[cask.into()]), scoop);
    }

    #[cfg(unix)]
    #[test]
    fn cask_bundle_comes_from_the_rdb_cli_link() {
        let root = tempfile::tempdir().unwrap();
        let prefix = root.path().join("brew");
        let macos = root.path().join("apps/RDB.app/Contents/MacOS");
        fs::create_dir_all(prefix.join("bin")).unwrap();
        fs::create_dir_all(&macos).unwrap();
        fs::write(macos.join("rdb-cli"), b"").unwrap();
        let link = prefix.join("bin/rdb-cli");
        std::os::unix::fs::symlink(macos.join("rdb-cli"), &link).unwrap();

        // No Caskroom record: not a cask install.
        assert_eq!(cask_exe_dir(&prefix), None);
        fs::create_dir_all(prefix.join("Caskroom/rdb")).unwrap();
        let expected = fs::canonicalize(&macos).unwrap();
        assert_eq!(cask_exe_dir(&prefix), Some(expected));
        // The bundle is gone: the dangling link names nothing.
        fs::remove_file(macos.join("rdb-cli")).unwrap();
        assert_eq!(cask_exe_dir(&prefix), None);
        // No link at all: a pre-v0.50.0 cask in the default appdir.
        fs::remove_file(&link).unwrap();
        let default = PathBuf::from("/Applications/RDB.app/Contents/MacOS");
        assert_eq!(cask_exe_dir(&prefix), Some(default));
    }

    #[test]
    fn version_comparison() {
        assert!(is_newer("v1.2.0", "1.1.0"));
        assert!(is_newer("1.2.0", "1.1.9"));
        assert!(!is_newer("v1.0.0", "1.0.0")); // equal is not newer
        assert!(!is_newer("v0.9.0", "1.0.0")); // older
        assert!(!is_newer("garbage", "1.0.0")); // unparseable -> no nag
    }

    #[test]
    fn throttle_window() {
        assert!(due_for_check(None, 1_000_000));
        assert!(due_for_check(Some(0), DAY_SECS));
        assert!(!due_for_check(Some(1000), 1000 + DAY_SECS - 1));
        assert!(due_for_check(Some(1000), 1000 + DAY_SECS));
    }
}
