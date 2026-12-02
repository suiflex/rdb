use crate::{AppState, MainWindow, McpOption};
use rdb_cli::{
    build_server_spec, harnesses, register, supports_project, RegistrationError,
    RegistrationOptions, Scope,
};
use rdb_connstore::{Engine, SavedConnection};
use slint::{ComponentHandle, Model, ModelExt, ModelRc};

fn pick(options: &ModelRc<McpOption>, index: i32, selected: bool) {
    for (i, mut row) in options.iter().enumerate() {
        if (index == -1 || index == i as i32) && row.selected != selected {
            row.selected = selected;
            options.set_row_data(i, row);
        }
    }
}

fn saved_database(connection: &SavedConnection) -> &str {
    let name = match connection.engine {
        Engine::Sqlite => "main",
        Engine::Redis | Engine::Valkey => connection.database.as_deref().unwrap_or("0"),
        _ => connection.database.as_deref().unwrap_or(""),
    };
    if name == name.trim() && !name.contains(',') {
        name
    } else {
        ""
    }
}

fn refresh_selection(w: &MainWindow, rows: &ModelRc<McpOption>) {
    let selected = rows.iter().filter(|row| row.selected);
    w.set_mcp_connection_count(selected.count() as i32);
    w.set_mcp_missing_database(
        rows.iter()
            .any(|row| row.selected && row.databases.split(',').any(|s| s.trim().is_empty())),
    );
}

fn confirm_on_ui(title: &'static str, question: String) -> bool {
    let (reply, answer) = std::sync::mpsc::channel();
    slint::invoke_from_event_loop(move || {
        let _ = reply.send(confirm(title, &question));
    })
    .is_ok()
        && answer.recv().unwrap_or(false)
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
                    "{} — {} · {} ({})",
                    c.name,
                    c.engine.display(),
                    c.env_tag.as_str(),
                    c.id.split('-').next().unwrap_or(&c.id)
                )
                .into(),
                databases: saved_database(c).into(),
                environment: c.env_tag.as_str().to_ascii_lowercase().into(),
                selected: false,
            })
            .collect();
        let clients: Vec<_> = harnesses()
            .map(|h| McpOption {
                key: h.id().into(),
                label: h.id().into(),
                ..Default::default()
            })
            .collect();
        let connections = ModelRc::from(rows.as_slice());
        let selected = connections.clone().filter(|row| row.selected);
        w.set_mcp_selected_connections(std::rc::Rc::new(selected).into());
        w.set_mcp_connections(connections);
        w.set_mcp_harnesses(ModelRc::from(clients.as_slice()));
        w.set_mcp_connection_count(0);
        w.set_mcp_harness_count(0);
        w.set_mcp_global_only(Default::default());
        w.set_mcp_missing_database(false);
    });
    let weak = window.as_weak();
    window.on_pick_mcp_connection(move |i, value| {
        let Some(w) = weak.upgrade() else { return };
        let rows = w.get_mcp_connections();
        pick(&rows, i, value);
        refresh_selection(&w, &rows);
    });
    let weak = window.as_weak();
    window.on_edit_mcp_databases(move |i, value| {
        let Some(w) = weak.upgrade() else { return };
        let rows = w.get_mcp_selected_connections();
        if let Some(mut row) = rows.row_data(i as usize) {
            row.databases = value;
            rows.set_row_data(i as usize, row);
            refresh_selection(&w, &w.get_mcp_connections());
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
        let prefix = name.trim().to_owned();
        let mut registrations = Vec::new();
        let mut details = Vec::new();
        let targets = clients.iter().map(|h| h.id()).collect::<Vec<_>>().join(", ");
        for row in &rows {
            let server = format!("{prefix}-{}-{}", row.environment, row.key);
            let databases = row.databases.split(',').map(|s| s.trim().to_owned()).collect::<Vec<_>>();
            details.push(format!("{server}\n{} → {}", row.label, databases.join(", ")));
            for &harness in &clients {
                match build_server_spec(harness, server.clone(), &[row.key.as_str()], &databases, writes) {
                    Ok(spec) => registrations.push((harness, spec)),
                    Err(e) => {
                        w.set_mcp_status(format!("Warning: {e}").into());
                        return;
                    }
                }
            }
        }
        let selected_ids = ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        w.set_mcp_warning(false);
        w.set_mcp_registering(true);
        let scope = if project { folder.as_str() } else { "Current user" };
        let access = if writes { "Read and write" } else { "Read only" };
        let summary = format!("Harnesses: {targets}\nScope: {scope}\nAccess: {access}\n\n{}", details.join("\n\n"));
        if !confirm("Register these MCP entries?", &summary) {
            w.set_mcp_registering(false);
            w.set_mcp_status("Registration canceled.".into());
            return;
        }
        w.set_mcp_status("Registering…".into());
        let weak = w.as_weak();
        rt.spawn_blocking(move || {
            let mut failed = false;
            let mut messages = Vec::new();
            let mut incomplete = Vec::new();
            let mut files = Vec::new();
            for (harness, spec) in registrations {
                let mut result = register(harness, &spec, &options);
                if matches!(result, Err(RegistrationError::Conflict { .. })) {
                    let question = format!("{} already has a different configuration for {}. Replace it with the settings below?\n\n{summary}", harness.id(), spec.name);
                    if !confirm_on_ui("Replace existing MCP configuration?", question) {
                        incomplete.push(harness);
                        messages.push(format!("{}: kept existing configuration and permissions.", harness.id()));
                        continue;
                    }
                    let replacement = RegistrationOptions { force: true, ..options.clone() };
                    result = register(harness, &spec, &replacement);
                }
                if let Ok(result) = &result {
                    if let Some(path) = &result.target {
                        let target = (harness, path.clone());
                        if !files.contains(&target) { files.push(target); }
                    }
                } else { incomplete.push(harness); }
                failed |= result.is_err();
                messages.push(match result {
                    Ok(result) => format!("{}: {} ({})", harness.id(), result.action, result.name),
                    Err(error) => format!("Warning: {} could not register {}. {error}", harness.id(), spec.name),
                });
            }
            if selected_ids.len() > 1 && clients.iter().any(|h| h.is_delegated()) {
                messages.push(format!("For CLI-managed harnesses, remove any old combined entry named {prefix} through the harness."));
            }
            for (harness, path) in files {
                if incomplete.contains(&harness) { continue; }
                let migrate = || -> Result<String, RegistrationError> {
                    if !rdb_cli::matching_legacy(harness, &path, &prefix, &selected_ids)? { return Ok(String::new()); }
                    let question = format!("The separate entries are ready in {}. Remove the old combined entry {prefix} from {}?", harness.id(), path.display());
                    if !confirm_on_ui("Remove combined MCP entry?", question) {
                        return Ok(format!("{}: kept old combined entry {prefix}. Restart the harness to reload its servers.", harness.id()));
                    }
                    if rdb_cli::matching_legacy(harness, &path, &prefix, &selected_ids)? {
                        rdb_cli::unregister(harness, &prefix, &options)?;
                        return Ok(format!("{}: removed combined entry {prefix}.", harness.id()));
                    }
                    Ok("Old entry changed during review. Check the harness configuration.".into())
                };
                match migrate() {
                    Ok(message) if !message.is_empty() => messages.push(message),
                    Err(e) => { failed = true; messages.push(format!("Warning: {e}")); }
                    _ => {}
                }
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
    fn comma_in_saved_name_never_expands_permissions() {
        let mut c = SavedConnection::new("Example", Engine::Mongo, "", 0, "");
        c.database = Some("one,two".into());
        assert_eq!(saved_database(&c), "");
    }

    #[test]
    fn selection_can_include_one_all_or_no_rows() {
        let rows: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|key| McpOption {
                key: key.into(),
                label: key.into(),
                ..Default::default()
            })
            .collect();
        let model = ModelRc::from(rows.as_slice());
        let editors = model.clone().filter(|row| row.selected);
        let selected = || {
            editors
                .iter()
                .map(|r| r.key.to_string())
                .collect::<Vec<_>>()
        };
        pick(&model, 1, true);
        assert_eq!(selected(), ["b"]);
        let mut row = editors.row_data(0).unwrap();
        row.databases = "example".into();
        editors.set_row_data(0, row);
        assert_eq!(model.row_data(1).unwrap().databases.as_str(), "example");
        assert!(model.row_data(0).unwrap().databases.is_empty());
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
