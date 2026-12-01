use crate::{AppState, MainWindow};
use rdb_cli::{
    build_server_spec, harnesses, register, supports_project, RegistrationOptions, Scope,
};
use rdb_connstore::{Engine, SavedConnection};
use slint::{ComponentHandle, ModelRc, SharedString};

fn label(connection: &SavedConnection) -> String {
    format!("{} — {}", connection.name, connection.id)
}

pub(crate) fn wire(window: &MainWindow, state: &AppState) {
    window.on_mcp_supports_project(|id| id.parse().is_ok_and(supports_project));
    let names: Vec<SharedString> = harnesses().map(|h| h.id().into()).collect();
    window.set_mcp_harnesses(ModelRc::from(names.as_slice()));
    let store = state.store.clone();
    let weak = window.as_weak();
    window.on_load_mcp_connections(move || {
        if let Some(w) = weak.upgrade() {
            let labels: Vec<SharedString> = store
                .borrow()
                .list()
                .iter()
                .map(|c| label(c).into())
                .collect();
            w.set_mcp_connections(ModelRc::from(labels.as_slice()));
        }
    });
    let store = state.store.clone();
    let weak = window.as_weak();
    window.on_mcp_default_database(move |choice| {
        store
            .borrow()
            .list()
            .iter()
            .find(|c| label(c) == choice.as_str())
            .map(|c| match c.engine {
                Engine::Sqlite => "main",
                Engine::Redis | Engine::Valkey => c.database.as_deref().unwrap_or("0"),
                _ => c.database.as_deref().unwrap_or(""),
            })
            .unwrap_or("")
            .into()
    });
    let store = state.store.clone();
    let rt = state.rt.clone();
    window.on_register_mcp(move |choice, databases, harness, name, writes, project| {
        let Some(w) = weak.upgrade() else { return };
        if w.get_mcp_registering() {
            return;
        }
        let store = store.borrow();
        let Some(conn) = store.list().iter().find(|c| label(c) == choice.as_str()) else {
            w.set_mcp_status("Choose an existing saved connection.".into());
            return;
        };
        let databases: Vec<String> = databases.split(',').map(|s| s.trim().to_owned()).collect();
        let Some(harness) = harnesses().find(|h| h.id() == harness.as_str()) else {
            return;
        };
        let spec = match build_server_spec(
            harness,
            name.trim().to_owned(),
            &conn.id,
            &databases,
            writes,
        ) {
            Ok(spec) => spec,
            Err(e) => {
                w.set_mcp_status(e.into());
                return;
            }
        };
        drop(store);
        let mut options = RegistrationOptions::default();
        if project {
            if !supports_project(harness) {
                w.set_mcp_status("Choose user scope for this agent client.".into());
                return;
            }
            let Some(dir) = rfd::FileDialog::new().pick_folder() else {
                return;
            };
            options.scope = Scope::Project;
            options.cwd = dir;
        }
        w.set_mcp_registering(true);
        w.set_mcp_status("Registering…".into());
        let weak = w.as_weak();
        rt.spawn_blocking(move || {
            let message = match register(harness, &spec, &options) {
                Ok(result) => format!("{}: {} ({})", result.action, result.name, harness.id()),
                Err(error) => error.to_string(),
            };
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    w.set_mcp_registering(false);
                    w.set_mcp_status(message.into());
                }
            });
        });
    });
    #[cfg(target_os = "macos")]
    wire_cli_link(window);
}

#[cfg(target_os = "macos")]
fn wire_cli_link(window: &MainWindow) {
    let (Ok(exe), Some(home)) = (std::env::current_exe(), std::env::home_dir()) else {
        return;
    };
    let Some(bundle) = crate::self_update::macos_bundle_root(&exe) else {
        return;
    };
    // A link into a mounted DMG or an App Translocation directory would break after ejecting it.
    if !bundle.starts_with("/Applications") && !bundle.starts_with(home.join("Applications")) {
        return;
    }
    let cli = exe.with_file_name("rdb-cli");
    if !cli.is_file() {
        return;
    }
    let bin = home.join(".local/bin");
    let install = move || match link_cli(&cli, &bin) {
        Ok(()) => {
            "CLI ready in ~/.local/bin. If your terminal cannot find it, add ~/.local/bin to PATH."
                .to_owned()
        }
        Err(error) => format!("Could not link ~/.local/bin/rdb-cli: {error}"),
    };
    window.set_can_link_cli(true);
    window.set_mcp_status(install().into());
    let weak = window.as_weak();
    window.on_link_cli(move || {
        if let Some(w) = weak.upgrade() {
            w.set_mcp_status(install().into());
        }
    });
}

#[cfg(target_os = "macos")]
fn link_cli(cli: &std::path::Path, bin: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(bin)?;
    let dest = bin.join("rdb-cli");
    match std::os::unix::fs::symlink(cli, &dest) {
        Err(e)
            if e.kind() == std::io::ErrorKind::AlreadyExists
                && std::fs::read_link(dest).is_ok_and(|p| p == cli) =>
        {
            Ok(())
        }
        result => result,
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn links_cli_twice_and_preserves_an_existing_command() {
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("bundled-cli");
        let bin = dir.path().join("bin");
        link_cli(&cli, &bin).unwrap();
        link_cli(&cli, &bin).unwrap();
        let dest = bin.join("rdb-cli");
        assert_eq!(std::fs::read_link(&dest).unwrap(), cli);
        std::fs::remove_file(&dest).unwrap();
        std::fs::write(&dest, "existing").unwrap();
        assert!(link_cli(&cli, &bin).is_err());
        assert_eq!(std::fs::read_to_string(dest).unwrap(), "existing");
    }
}
