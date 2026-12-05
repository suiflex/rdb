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

fn server_suffixes(connections: &[SavedConnection]) -> Vec<String> {
    use std::collections::{HashMap, HashSet};
    let bases: Vec<_> = connections
        .iter()
        .map(|c| {
            let mut slug = c
                .name
                .split(|ch: char| !ch.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("-")
                .to_ascii_lowercase();
            if slug.is_empty() {
                slug = c.engine.key().into();
            }
            if c.env_tag.as_str() != "None" {
                slug.push('-');
                slug.push_str(&c.env_tag.as_str().to_ascii_lowercase());
            }
            slug
        })
        .collect();
    let mut counts = HashMap::new();
    for base in &bases {
        *counts.entry(base).or_insert(0) += 1;
    }
    let mut reserved: HashSet<_> = bases.iter().cloned().collect();
    let mut names = bases.clone();
    let mut indices: Vec<_> = (0..connections.len()).collect();
    indices.sort_by_key(|&i| &connections[i].id);
    for i in indices {
        if counts[&bases[i]] == 1 {
            continue;
        }
        names[i] = reserve_suffix(&bases[i], &connections[i].id, &mut reserved);
    }
    names
}

fn reserve_suffix(
    base: &str,
    id: &str,
    reserved: &mut std::collections::HashSet<String>,
) -> String {
    let mut candidate = format!("{base}-{}", id.chars().take(8).collect::<String>());
    let mut rest = id.chars().skip(8).filter(char::is_ascii_alphanumeric);
    while !reserved.insert(candidate.clone()) {
        candidate.push(rest.next().unwrap_or('0'));
    }
    candidate
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name == name.trim() && !name.contains(',')
}

fn saved_database(connection: &SavedConnection) -> String {
    let saved = connection.database.as_deref().filter(|s| !s.is_empty());
    let name = match connection.engine {
        Engine::Sqlite => "main",
        Engine::Redis | Engine::Valkey => saved.unwrap_or("0"),
        Engine::Clickhouse => saved.unwrap_or("default"),
        Engine::Oracle => saved.unwrap_or("FREEPDB1"),
        Engine::Postgres => saved.unwrap_or(&connection.user),
        Engine::Mongo if saved.is_none() => {
            return connection
                .params
                .as_deref()
                .and_then(|uri| rdb_connstore::parse_conn_url(uri).ok())
                .filter(|url| url.engine == Some(Engine::Mongo))
                .and_then(|url| url.database)
                .filter(|name| valid_name(name))
                .unwrap_or_default();
        }
        _ => saved.unwrap_or(""),
    };
    if valid_name(name) {
        name.to_owned()
    } else {
        String::new()
    }
}

fn apply_choices(row: &mut McpOption, mut names: Vec<String>) {
    names.sort();
    names.dedup();
    let skipped = names.iter().any(|name| !valid_name(name));
    let choices: Vec<_> = names
        .into_iter()
        .filter(|name| valid_name(name))
        .map(|name| crate::DatabaseChoice {
            selected: name == row.databases.as_str(),
            name: name.into(),
        })
        .collect();
    row.discovery = if choices.is_empty() {
        "No selectable databases found. Use Choose to enter names."
    } else if skipped {
        "Some names cannot be represented in the MCP configuration and were excluded."
    } else {
        ""
    }
    .into();
    row.choices = ModelRc::from(choices.as_slice());
}

fn database_scope(row: &McpOption) -> Vec<String> {
    if !row.all_databases && row.choices.row_count() == 0 && row.discovery != "Finding databases…"
    {
        return row
            .databases
            .split(',')
            .map(|name| name.trim().to_owned())
            .collect();
    }
    row.choices
        .iter()
        .filter(|choice| row.all_databases || choice.selected)
        .map(|choice| choice.name.to_string())
        .collect()
}

fn refresh_selection(w: &MainWindow, rows: &ModelRc<McpOption>) {
    for (i, mut row) in rows.iter().enumerate().filter(|(_, row)| row.selected) {
        let count = database_scope(&row)
            .iter()
            .filter(|s| !s.is_empty())
            .count() as i32;
        if row.scope_count != count {
            row.scope_count = count;
            rows.set_row_data(i, row);
        }
    }
    let selected = rows.iter().filter(|row| row.selected);
    w.set_mcp_connection_count(selected.count() as i32);
    w.set_mcp_missing_database(rows.iter().any(|row| {
        row.selected && {
            let scope = database_scope(&row);
            scope.is_empty() || scope.iter().any(String::is_empty)
        }
    }));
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

fn migrate_previous(
    harness: rdb_cli::Harness,
    path: &std::path::Path,
    options: &RegistrationOptions,
    previous: &[(String, Vec<String>)],
    messages: &mut Vec<String>,
) -> Result<bool, RegistrationError> {
    let matches = rdb_cli::legacy_entries(harness, path)?;
    let mut complete = true;
    for (name, ids) in previous.iter().filter(|(name, ids)| matches(name, ids)) {
        let question = format!(
            "The new entries are ready in {}. Remove the previous entry {name} from {}?",
            harness.id(),
            path.display()
        );
        if !confirm_on_ui("Remove previous MCP entry?", question) {
            messages.push(format!("{}: kept {name}.", harness.id()));
            continue;
        }
        // Re-read after confirmation because the harness can edit the file during review.
        match rdb_cli::matching_legacy(harness, path, name, ids).and_then(|same| {
            if same {
                rdb_cli::unregister(harness, name, options)?;
            }
            Ok(same)
        }) {
            Ok(true) => messages.push(format!("{}: removed {name}.", harness.id())),
            Ok(false) => messages.push(format!("{}: {name} changed during review.", harness.id())),
            Err(e) => {
                complete = false;
                messages.push(format!("Warning: {e}"));
            }
        }
    }
    Ok(complete)
}

pub(crate) fn wire(window: &MainWindow, state: &AppState) {
    let store = state.store.clone();
    let weak = window.as_weak();
    window.on_load_mcp_connections(move || {
        let Some(w) = weak.upgrade() else { return };
        let store = store.borrow();
        let connections = store.list();
        let rows: Vec<_> = connections
            .iter()
            .zip(server_suffixes(connections))
            .map(|(c, suffix)| McpOption {
                server_suffix: suffix.into(),
                connection_name: c.name.clone().into(),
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
                all_databases: true,
                environment: c.env_tag.as_str().to_ascii_lowercase().into(),
                ..Default::default()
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
    let store = state.store.clone();
    let rt = state.rt.clone();
    window.on_pick_mcp_connection(move |i, value| {
        let Some(w) = weak.upgrade() else { return };
        let rows = w.get_mcp_connections();
        pick(&rows, i, value);
        refresh_selection(&w, &rows);
        if !value {
            return;
        }
        for (index, mut row) in rows.iter().enumerate() {
            if !row.selected || !row.discovery.is_empty() || row.choices.row_count() > 0 {
                continue;
            }
            let store = store.borrow();
            let Some(connection) = store.get(row.key.as_str()) else {
                continue;
            };
            let engine = connection.engine;
            if engine == Engine::Sqlite {
                apply_choices(&mut row, vec!["main".into()]);
                rows.set_row_data(index, row);
                refresh_selection(&w, &rows);
                continue;
            }
            let Ok(cfg) = store.conn_config_for(row.key.as_str()) else {
                row.discovery =
                    "Could not read connection settings. Use Choose to enter names.".into();
                rows.set_row_data(index, row);
                continue;
            };
            row.discovery = "Finding databases…".into();
            rows.set_row_data(index, row);
            let task = rt.spawn(async move {
                rdb_runtime::AnyDriver::connect(engine, &cfg)
                    .await?
                    .list_databases()
                    .await
            });
            let rows = rows.clone();
            let weak = w.as_weak();
            slint::spawn_local(async move {
                let result = task.await;
                let Some(w) = weak.upgrade() else { return };
                let Some(mut row) = rows.row_data(index) else {
                    return;
                };
                if row.discovery != "Finding databases…" {
                    return;
                }
                match result {
                    Ok(Ok(names)) => apply_choices(&mut row, names),
                    _ => {
                        row.discovery =
                            "Could not list databases. Use Choose to enter names.".into()
                    }
                }
                rows.set_row_data(index, row);
                refresh_selection(&w, &w.get_mcp_connections());
            })
            .expect("MCP selection runs on the UI thread");
        }
    });
    let weak = window.as_weak();
    window.on_set_mcp_all_databases(move |i, all| {
        let Some(w) = weak.upgrade() else { return };
        let rows = w.get_mcp_selected_connections();
        if let Some(mut row) = rows.row_data(i as usize) {
            row.all_databases = all;
            rows.set_row_data(i as usize, row);
            refresh_selection(&w, &w.get_mcp_connections());
        }
    });
    let weak = window.as_weak();
    window.on_pick_mcp_database(move |i, j, selected| {
        let Some(w) = weak.upgrade() else { return };
        if let Some(row) = w.get_mcp_selected_connections().row_data(i as usize) {
            if let Some(mut choice) = row.choices.row_data(j as usize) {
                choice.selected = selected;
                row.choices.set_row_data(j as usize, choice);
                refresh_selection(&w, &w.get_mcp_connections());
            }
        }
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
        let mut registrations = Vec::with_capacity(rows.len() * clients.len());
        let mut new_names = std::collections::HashSet::new();
        let mut previous = Vec::new();
        let mut details = Vec::new();
        let targets = clients.iter().map(|h| h.id()).collect::<Vec<_>>().join(", ");
        for row in &rows {
            let server = format!("{prefix}-{}", row.server_suffix);
            previous.push((format!("{prefix}-{}-{}", row.environment, row.key), vec![row.key.to_string()]));
            let databases = database_scope(row);
            details.push(format!("{server}\n{} → {}", row.label, databases.join(", ")));
            // Each selected harness needs its own adapter-specific spec for this connection.
            let specs = clients.iter().map(|&harness| {
                build_server_spec(harness, server.clone(), &[row.key.as_str()], &databases, writes)
                    .map(|spec| (harness, spec))
            }).collect::<Result<Vec<_>, _>>();
            match specs {
                Ok(specs) => registrations.extend(specs),
                Err(e) => { w.set_mcp_status(format!("Warning: {e}").into()); return; }
            }
            new_names.insert(server);
        }
        if ids.len() > 1 { previous.push((prefix.clone(), ids.iter().map(|id| id.to_string()).collect())); }
        previous.retain(|(old, _)| !new_names.contains(old));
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
            if clients.iter().any(|h| h.is_delegated()) {
                messages.push("For CLI-managed harnesses, review and remove previous server names through the harness.".into());
            }
            for (harness, path) in files {
                if incomplete.contains(&harness) { continue; }
                match migrate_previous(harness, &path, &options, &previous, &mut messages) {
                    Ok(complete) => failed |= !complete,
                    Err(e) => { failed = true; messages.push(format!("Warning: {e}")); }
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
    fn connection_names_are_readable_and_collisions_are_unique() {
        let mut c = SavedConnection::new("Sample Store", Engine::Mongo, "", 0, "");
        c.env_tag = rdb_connstore::EnvTag::Staging;
        c.id = "12345678-a".into();
        assert_eq!(server_suffixes(&[c.clone()]), ["sample-store-staging"]);
        let mut other = c.clone();
        other.name = "Sample_Store".into();
        other.id = "12345678-b".into();
        let names = server_suffixes(&[c.clone(), other.clone()]);
        assert_ne!(names[0], names[1]);
        assert_eq!(names[0], "sample-store-staging-12345678");
        assert_eq!(
            server_suffixes(&[other, c]),
            [names[1].clone(), names[0].clone()]
        );
    }

    #[test]
    fn prefills_the_saved_target_or_engine_default() {
        for (engine, fallback) in [
            (Engine::Postgres, "demo_user"),
            (Engine::MySql, ""),
            (Engine::MariaDb, ""),
            (Engine::Mongo, ""),
            (Engine::Sqlite, "main"),
            (Engine::Redis, "0"),
            (Engine::Valkey, "0"),
            (Engine::Cassandra, ""),
            (Engine::Mssql, ""),
            (Engine::Oracle, "FREEPDB1"),
            (Engine::Clickhouse, "default"),
        ] {
            let mut c = SavedConnection::new("Example", engine, "", 0, "demo_user");
            assert_eq!(saved_database(&c), fallback, "{engine:?}");
            c.database = Some("example".into());
            assert_eq!(
                saved_database(&c),
                if engine == Engine::Sqlite {
                    "main"
                } else {
                    "example"
                }
            );
        }
    }

    #[test]
    fn mongo_uri_uses_database_path_and_ignores_auth_source() {
        let mut c = SavedConnection::new("Example", Engine::Mongo, "", 0, "");
        c.params = Some("mongodb+srv://example.invalid/demo?authSource=admin".into());
        assert_eq!(saved_database(&c), "demo");
        c.params = Some("mongodb://example.invalid/?authSource=admin".into());
        assert_eq!(saved_database(&c), "");
    }

    #[test]
    fn all_and_custom_scopes_share_a_fixed_catalog() {
        let mut row = McpOption {
            databases: "sample".into(),
            all_databases: true,
            ..Default::default()
        };
        assert!(database_scope(&row).is_empty());
        apply_choices(
            &mut row,
            ["sample", "demo", "sample", "one,two"]
                .map(String::from)
                .to_vec(),
        );
        assert_eq!(database_scope(&row), ["demo", "sample"]);
        row.all_databases = false;
        assert_eq!(database_scope(&row), ["sample"]);
        let mut choice = row.choices.row_data(0).unwrap();
        choice.selected = true;
        row.choices.set_row_data(0, choice);
        assert_eq!(database_scope(&row), ["demo", "sample"]);
    }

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
