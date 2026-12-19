//! App-wide preferences (theme, update-check, UI state, editor prefs) persisted
//! as `settings.json` in the same platform config dir as `connections.json`.
//!
//! Nothing here is secret, so unlike [`crate::store::ConnStore`] there is no
//! secret backend — it is a plain serde round-trip with a full-file flush on
//! each mutation (the struct is tiny).

use std::path::PathBuf;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::{ConnStoreError, Result};

/// Which color scheme the UI uses.
///
/// `System` defers to the OS appearance and is the default, so a machine set to
/// switch automatically — light by day, dark at night — carries the app with
/// it. The app never resolves this to a colour itself: it hands the mode to
/// Slint, which derives darkness from it and from the live platform value (see
/// `Tokens.dark` in `tokens.slint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
    Graphite,
    Midnight,
    Forest,
    Sand,
    Paper,
}

impl ThemeMode {
    /// Slint has no enum on the Rust side of the generated API, so the mode
    /// crosses as a small int. Keep in step with `Tokens.theme-mode`.
    pub fn to_index(self) -> i32 {
        match self {
            ThemeMode::System => 0,
            ThemeMode::Light => 1,
            ThemeMode::Dark => 2,
            ThemeMode::Graphite => 3,
            ThemeMode::Midnight => 4,
            ThemeMode::Forest => 5,
            ThemeMode::Sand => 6,
            ThemeMode::Paper => 7,
        }
    }

    /// Anything unrecognised falls back to following the system, which is the
    /// safe default rather than silently pinning a colour.
    pub fn from_index(i: i32) -> Self {
        match i {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            3 => ThemeMode::Graphite,
            4 => ThemeMode::Midnight,
            5 => ThemeMode::Forest,
            6 => ThemeMode::Sand,
            7 => ThemeMode::Paper,
            _ => ThemeMode::System,
        }
    }
}

/// With connection-scoped tabs off, what decides the connection a tab runs
/// on when the sidebar and the tab disagree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TabFocus {
    /// The sidebar's connection stays put; a tab of the same driver family
    /// runs on it.
    #[default]
    Sidebar,
    /// Opening a tab moves the sidebar to the connection the tab came from.
    Tab,
}

/// With `TabFocus::Sidebar`, when a tab run on another connection takes that
/// connection as its own (its colour dot changes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TabRebind {
    /// Once a query has actually run there.
    #[default]
    OnRun,
    /// As soon as the tab is opened against it.
    OnOpen,
}

/// UI state worth restoring across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct UiState {
    /// Names of sidebar groups the user has collapsed.
    pub collapsed_groups: Vec<String>,
    /// Last connection-picker filter text.
    pub last_filter: String,
    /// Place the workspace sidebar on the right instead of the left.
    pub sidebar_right: bool,
    /// Show query tabs belonging to the active connection only.
    pub query_tabs_by_connection: bool,
    /// Only read while `query_tabs_by_connection` is off.
    pub tab_focus: TabFocus,
    /// Only read while `query_tabs_by_connection` is off and `tab_focus` is
    /// `Sidebar`.
    pub tab_rebind: TabRebind,
}

/// Query-editor / results preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPrefs {
    pub font_size: u16,
    pub default_page_size: u32,
    pub history_max_entries: u16,
    /// Auto-append a short alias when accepting a table name from completion
    /// in FROM/JOIN position. `users` → `users u`, `order_items` → `order_items oi`.
    pub auto_table_alias: bool,
    /// Mark the failing line and token in the editor when a query errors.
    pub error_highlight: bool,
}

impl Default for EditorPrefs {
    fn default() -> Self {
        EditorPrefs {
            font_size: 13,
            default_page_size: 100,
            history_max_entries: 50,
            auto_table_alias: true,
            error_highlight: true,
        }
    }
}

/// All persisted app preferences. Container-level `#[serde(default)]` means an
/// absent or partial `settings.json` fills every missing field from
/// [`AppSettings::default`] — including `update_check = true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme: ThemeMode,
    /// Whether to check GitHub for a newer release on launch.
    pub update_check: bool,
    /// Unix seconds of the last update check, used to throttle to once/day.
    pub last_update_check: Option<i64>,
    pub ui_state: UiState,
    pub editor: EditorPrefs,
    /// Max collections listed per database for NoSQL engines (MongoDB). RDBMS
    /// table listings are unaffected. A large value effectively shows them all.
    pub nosql_collection_limit: u32,
    /// Download a newer release on the daily check without asking; the
    /// "ready to install" prompt still waits for the user.
    pub auto_install_updates: bool,
    /// Version that last ran, so the first launch on a newer one shows
    /// What's New. `None` on a fresh install: nothing to compare against.
    pub last_seen_version: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        AppSettings {
            theme: ThemeMode::default(),
            update_check: true,
            last_update_check: None,
            ui_state: UiState::default(),
            editor: EditorPrefs::default(),
            nosql_collection_limit: 200,
            auto_install_updates: false,
            last_seen_version: None,
        }
    }
}

/// Owns `settings.json` and flushes the whole file on each mutation.
pub struct SettingsStore {
    path: PathBuf,
    settings: AppSettings,
}

impl SettingsStore {
    /// Construct with an explicit path (used by tests and by callers that pin a
    /// directory). Loads the file if present, else starts from defaults.
    pub fn load(path: PathBuf) -> Result<Self> {
        let settings = if path.exists() {
            let raw = std::fs::read_to_string(&path)?;
            serde_json::from_str(&raw)?
        } else {
            AppSettings::default()
        };
        Ok(SettingsStore { path, settings })
    }

    /// Default location of `settings.json`: platform config dir for qualifier
    /// `dev`, org `dbm`, app `dbm` — the same dir as `connections.json`.
    pub fn default_path() -> Result<PathBuf> {
        let dirs = ProjectDirs::from("dev", "dbm", "dbm").ok_or(ConnStoreError::NoConfigDir)?;
        Ok(dirs.config_dir().join("settings.json"))
    }

    /// Open at the platform default path.
    pub fn open_default() -> Result<Self> {
        Self::load(Self::default_path()?)
    }

    /// Read-only view of the current settings.
    pub fn get(&self) -> &AppSettings {
        &self.settings
    }

    /// Mutate settings via a closure, then flush to disk.
    pub fn update(&mut self, f: impl FnOnce(&mut AppSettings)) -> Result<()> {
        f(&mut self.settings);
        self.flush()
    }

    fn flush(&self) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&self.settings)?;
        crate::atomic::write(&self.path, json.as_bytes(), false)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rdb-settings-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("settings.json")
    }

    #[test]
    fn defaults_when_file_absent() {
        let s = SettingsStore::load(tmp()).unwrap();
        assert_eq!(s.get().theme, ThemeMode::System);
        assert!(s.get().update_check);
        assert_eq!(s.get().last_update_check, None);
        assert_eq!(s.get().editor.default_page_size, 100);
        assert!(!s.get().ui_state.query_tabs_by_connection);
        assert_eq!(s.get().ui_state.tab_focus, TabFocus::Sidebar);
        assert_eq!(s.get().ui_state.tab_rebind, TabRebind::OnRun);
        assert_eq!(s.get().editor.history_max_entries, 50);
        assert!(s.get().editor.auto_table_alias);
        assert!(s.get().editor.error_highlight);
        assert_eq!(s.get().nosql_collection_limit, 200);
        assert!(!s.get().auto_install_updates);
        assert_eq!(s.get().last_seen_version, None);
    }

    #[test]
    fn round_trips_through_disk() {
        let path = tmp();
        let mut s = SettingsStore::load(path.clone()).unwrap();
        s.update(|s| {
            s.theme = ThemeMode::Dark;
            s.update_check = false;
            s.last_update_check = Some(1_700_000_000);
            s.ui_state.collapsed_groups = vec!["Prod".into()];
            s.ui_state.last_filter = "pg".into();
            s.ui_state.query_tabs_by_connection = true;
            s.ui_state.tab_focus = TabFocus::Tab;
            s.ui_state.tab_rebind = TabRebind::OnOpen;
            s.editor.font_size = 16;
            s.editor.history_max_entries = 100;
        })
        .unwrap();

        let reloaded = SettingsStore::load(path).unwrap();
        assert_eq!(reloaded.get().theme, ThemeMode::Dark);
        assert!(!reloaded.get().update_check);
        assert_eq!(reloaded.get().last_update_check, Some(1_700_000_000));
        assert_eq!(reloaded.get().ui_state.collapsed_groups, vec!["Prod"]);
        assert_eq!(reloaded.get().ui_state.last_filter, "pg");
        assert!(reloaded.get().ui_state.query_tabs_by_connection);
        assert_eq!(reloaded.get().ui_state.tab_focus, TabFocus::Tab);
        assert_eq!(reloaded.get().ui_state.tab_rebind, TabRebind::OnOpen);
        assert_eq!(reloaded.get().editor.font_size, 16);
        assert_eq!(reloaded.get().editor.history_max_entries, 100);
    }

    #[test]
    fn theme_names_and_indices_round_trip_through_settings() {
        let path = tmp();
        for (index, name, mode) in [
            (0, "system", ThemeMode::System),
            (1, "light", ThemeMode::Light),
            (2, "dark", ThemeMode::Dark),
            (3, "graphite", ThemeMode::Graphite),
            (4, "midnight", ThemeMode::Midnight),
            (5, "forest", ThemeMode::Forest),
            (6, "sand", ThemeMode::Sand),
            (7, "paper", ThemeMode::Paper),
        ] {
            assert_eq!(mode.to_index(), index);
            assert_eq!(ThemeMode::from_index(index), mode);
            let mut settings = SettingsStore::load(path.clone()).unwrap();
            settings.update(|s| s.theme = mode).unwrap();
            let raw = std::fs::read(&path).unwrap();
            let json: serde_json::Value = serde_json::from_slice(&raw).unwrap();
            assert_eq!(json["theme"], name);
            assert_eq!(SettingsStore::load(path.clone()).unwrap().get().theme, mode);
        }
        // An index the UI never sends must not pin a colour by accident.
        assert_eq!(ThemeMode::from_index(8), ThemeMode::System);
        assert_eq!(ThemeMode::from_index(-1), ThemeMode::System);
    }

    #[test]
    fn a_settings_file_written_before_system_existed_still_loads() {
        // Files from before the System variant pin light or dark explicitly;
        // adding a variant must not silently reset anyone's choice.
        let path = tmp();
        std::fs::write(&path, r#"{"theme":"light"}"#).unwrap();
        assert_eq!(
            SettingsStore::load(path).unwrap().get().theme,
            ThemeMode::Light
        );
    }

    #[test]
    fn partial_json_fills_missing_with_defaults() {
        let path = tmp();
        std::fs::write(&path, r#"{"theme":"dark"}"#).unwrap();
        let s = SettingsStore::load(path).unwrap();
        assert_eq!(s.get().theme, ThemeMode::Dark);
        // update_check missing from JSON -> default true, not false.
        assert!(s.get().update_check);
        assert_eq!(s.get().editor.default_page_size, 100);
        assert_eq!(s.get().editor.history_max_entries, 50);
        assert!(s.get().editor.auto_table_alias);
        assert!(s.get().editor.error_highlight);
    }
}
