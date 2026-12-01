use crate::{AppState, MainWindow, McpOption};
use rdb_cli::{
    build_server_spec, harnesses, register, supports_project, RegistrationError,
    RegistrationOptions, Scope,
};
use rdb_connstore::{Engine, SavedConnection};
use slint::{ComponentHandle, Model, ModelRc};

fn pick(options: &ModelRc<McpOption>, index: i32, selected: bool) {
    for (i, mut row) in options.iter().enumerate() {
        if (index == -1 || index == i as i32) && row.selected != selected {
            row.selected = selected;
            options.set_row_data(i, row);
        }
    }
}

fn saved_databases<'a>(connections: impl Iterator<Item = &'a SavedConnection>) -> String {
    let mut databases = Vec::new();
    for connection in connections {
        let name = match connection.engine {
            Engine::Sqlite => "main",
            Engine::Redis | Engine::Valkey => connection.database.as_deref().unwrap_or("0"),
            _ => connection.database.as_deref().unwrap_or(""),
        };
        // The MCP allowlist uses commas as separators and trims each value.
        if !name.is_empty()
            && name == name.trim()
            && !name.contains(',')
            && !databases.contains(&name)
        {
            databases.push(name);
        }
    }
    databases.join(", ")
}

fn confirm(title: &str, description: &str) -> bool {
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(description)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}

pub(crate) fn wire(window: &MainWindow, state: &AppState) {
    let store = state.store.clone();
    let weak = window.as_weak();
    window.on_load_mcp_connections(move || {
        let Some(w) = weak.upgrade() else { return };
        let rows: Vec<_> = store
            .borrow()
            .list()
            .iter()
            .map(|c| McpOption {
                key: c.id.clone().into(),
                label: format!(
                    "{} — {} ({})",
                    c.name,
                    c.engine.display(),
                    c.id.split('-').next().unwrap_or(&c.id)
                )
                .into(),
                selected: false,
            })
            .collect();
        let clients: Vec<_> = harnesses()
            .map(|h| McpOption {
                key: h.id().into(),
                label: h.id().into(),
                selected: false,
            })
            .collect();
        w.set_mcp_connections(ModelRc::from(rows.as_slice()));
        w.set_mcp_harnesses(ModelRc::from(clients.as_slice()));
        w.set_mcp_connection_count(0);
        w.set_mcp_harness_count(0);
        w.set_mcp_global_only(Default::default());
        w.set_mcp_databases_edited(false);
        w.set_mcp_databases(Default::default());
    });
    let store = state.store.clone();
    let weak = window.as_weak();
    window.on_pick_mcp_connection(move |i, value| {
        let Some(w) = weak.upgrade() else { return };
        let rows = w.get_mcp_connections();
        pick(&rows, i, value);
        let selected: Vec<_> = rows.iter().filter(|r| r.selected).collect();
        w.set_mcp_connection_count(selected.len() as i32);
        if selected.is_empty() {
            w.set_mcp_databases_edited(false);
        }
        if !w.get_mcp_databases_edited() {
            let store = store.borrow();
            let connections = store
                .list()
                .iter()
                .filter(|c| selected.iter().any(|row| row.key == c.id.as_str()));
            w.set_mcp_databases(saved_databases(connections).into());
        }
    });
    let weak = window.as_weak();
    window.on_pick_mcp_harness(move |i, value| {
        let Some(w) = weak.upgrade() else { return };
        let rows = w.get_mcp_harnesses();
        pick(&rows, i, value);
        let selected: Vec<_> = rows.iter().filter(|r| r.selected).collect();
        w.set_mcp_harness_count(selected.len() as i32);
        let global_only = selected
            .iter()
            .filter(|row| !row.key.parse().is_ok_and(supports_project))
            .map(|row| row.label.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        w.set_mcp_global_only(global_only.into());
    });
    window.on_choose_mcp_project(|previous| {
        let mut dialog = rfd::FileDialog::new();
        if !previous.is_empty() {
            dialog = dialog.set_directory(previous.as_str());
        }
        dialog
            .pick_folder()
            .and_then(|p| p.to_str().map(Into::into))
            .unwrap_or(previous)
    });
    let store = state.store.clone();
    let weak = window.as_weak();
    let rt = state.rt.clone();
    window.on_register_mcp(move |name, writes, project, folder| {
        let Some(w) = weak.upgrade() else { return };
        if w.get_mcp_registering() {
            return;
        }
        w.set_mcp_warning(true);
        let rows: Vec<_> = w
            .get_mcp_connections()
            .iter()
            .filter(|r| r.selected)
            .collect();
        let ids: Vec<_> = rows.iter().map(|r| r.key.as_str()).collect();
        let clients: Vec<rdb_cli::Harness> = w
            .get_mcp_harnesses()
            .iter()
            .filter(|r| r.selected)
            .filter_map(|r| r.key.parse().ok())
            .collect();
        if clients.is_empty()
            || ids.is_empty()
            || ids
                .iter()
                .any(|id| !store.borrow().list().iter().any(|c| c.id == *id))
        {
            w.set_mcp_status("Warning: Select existing connections and at least one harness.".into());
            return;
        }
        let mut options = RegistrationOptions::default();
        if project {
            let dir = std::path::Path::new(folder.as_str());
            if !dir.is_absolute() || !dir.is_dir() || !clients.iter().copied().all(supports_project)
            {
                w.set_mcp_status(
                    "Warning: Choose an existing project folder and project-compatible harnesses.".into(),
                );
                return;
            }
            options.scope = Scope::Project;
            options.cwd = dir.to_owned();
        }
        let databases: Vec<_> = w
            .get_mcp_databases()
            .split(',')
            .map(|s| s.trim().to_owned())
            .collect();
        let mut registrations = Vec::new();
        for harness in clients {
            match build_server_spec(harness, name.trim().to_owned(), &ids, &databases, writes) {
                Ok(spec) => registrations.push((harness, spec)),
                Err(e) => {
                    w.set_mcp_status(format!("Warning: {e}").into());
                    return;
                }
            }
        }
        w.set_mcp_warning(false);
        w.set_mcp_registering(true);
        let targets = registrations.iter().map(|(h, _)| h.id()).collect::<Vec<_>>().join(", ");
        let scope = if project { folder.as_str() } else { "Current user" };
        let access = if writes { "Read and write" } else { "Read only" };
        let summary = format!(
            "Server: {}\nHarnesses: {targets}\nScope: {scope}\nConnections: {}\nDatabases: {}\nAccess: {access}",
            name.trim(), rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>().join(", "), databases.join(", ")
        );
        if !confirm("Register this MCP server?", &summary) {
            w.set_mcp_registering(false);
            w.set_mcp_status("Registration canceled.".into());
            return;
        }
        w.set_mcp_status("Registering…".into());
        let weak = w.as_weak();
        rt.spawn_blocking(move || {
            let mut failed = false;
            let mut messages = Vec::new();
            for (harness, spec) in registrations {
                let mut result = register(harness, &spec, &options);
                if matches!(result, Err(RegistrationError::Conflict { .. })) {
                    let question = format!("{} already has a different configuration for {}. Replace it with the settings below?\n\n{summary}", harness.id(), spec.name);
                    let (reply, answer) = std::sync::mpsc::channel();
                    if slint::invoke_from_event_loop(move || {
                        let _ = reply.send(confirm("Replace existing MCP configuration?", &question));
                    }).is_err() {
                        return;
                    }
                    if !answer.recv().unwrap_or(false) {
                        messages.push(format!("{}: kept existing configuration and permissions.", harness.id()));
                        continue;
                    }
                    let replacement = RegistrationOptions { force: true, ..options.clone() };
                    result = register(harness, &spec, &replacement);
                }
                failed |= result.is_err();
                messages.push(match result {
                    Ok(result) => format!("{}: {} ({})", harness.id(), result.action, result.name),
                    Err(error) => format!("Warning: {} registration failed. {error}", harness.id()),
                });
            }
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = weak.upgrade() {
                    w.set_mcp_warning(failed);
                    w.set_mcp_registering(false);
                    w.set_mcp_status(messages.join("\n\n").into());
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
            let message = install();
            w.set_mcp_warning(message.starts_with("Could not"));
            w.set_mcp_status(message.into());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiple_connections_prefill_distinct_saved_databases() {
        let rows = [
            (Engine::Postgres, Some("catalog")),
            (Engine::Mongo, Some("events")),
            (Engine::Postgres, Some("catalog")),
            (Engine::Sqlite, Some("/sample.db")),
            (Engine::Valkey, None),
            (Engine::Mongo, None),
            (Engine::Postgres, Some("a,b")),
        ]
        .map(|(engine, database)| {
            let mut connection = SavedConnection::new("Example", engine, "", 0, "");
            connection.database = database.map(str::to_owned);
            connection
        });
        assert_eq!(saved_databases(rows.iter()), "catalog, events, main, 0");
        assert_eq!(saved_databases(rows[..1].iter()), "catalog");
        assert_eq!(saved_databases(rows[5..].iter()), "");
    }

    #[test]
    fn selection_can_include_one_all_or_no_rows() {
        let rows: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|key| McpOption {
                key: key.into(),
                label: key.into(),
                selected: false,
            })
            .collect();
        let model = ModelRc::from(rows.as_slice());
        let selected = || {
            model
                .iter()
                .filter(|r| r.selected)
                .map(|r| r.key.to_string())
                .collect::<Vec<_>>()
        };
        pick(&model, 1, true);
        assert_eq!(selected(), ["b"]);
        pick(&model, -1, true);
        assert_eq!(selected(), ["a", "b"]);
        pick(&model, 0, false);
        assert_eq!(selected(), ["b"]);
        pick(&model, -1, false);
        assert!(selected().is_empty());
    }

    #[cfg(target_os = "macos")]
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
