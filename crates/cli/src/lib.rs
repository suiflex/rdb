use kurir::ServerSpec;
pub use kurir::{
    register, unregister, Error as RegistrationError, Harness, RegistrationOptions, Scope,
};

pub fn harnesses() -> impl Iterator<Item = Harness> {
    Harness::ALL.into_iter().filter(|h| {
        // Kurir 0.8 resolves Claude Desktop's config under macOS Application Support.
        !h.is_snippet_only() && (*h != Harness::ClaudeDesktop || cfg!(target_os = "macos"))
    })
}

/// These Kurir adapters persist a scoped stdio registration in the selected project.
pub fn supports_project(harness: Harness) -> bool {
    matches!(
        harness,
        Harness::ArsyCode
            | Harness::ClaudeCode
            | Harness::ClaudeCodeCli
            | Harness::Cursor
            | Harness::GeminiCli
            | Harness::OpenCode
            | Harness::OpenClaw
            | Harness::Omp
            | Harness::AntigravityCli
    )
}

/// Every connection in the old RDB entry must have a replacement.
pub fn matching_legacy(
    harness: Harness,
    path: &std::path::Path,
    name: &str,
    selected: &[String],
) -> Result<bool, RegistrationError> {
    Ok(legacy_entries(harness, path)?(name, selected))
}

/// Read one snapshot per harness when checking a batch of previous registrations.
pub fn legacy_entries(
    harness: Harness,
    path: &std::path::Path,
) -> Result<impl Fn(&str, &[String]) -> bool, RegistrationError> {
    let root = kurir::jsonc::load_object(path)?;
    Ok(move |name: &str, selected: &[String]| {
        let servers = match harness {
            Harness::OpenCode => &root["mcp"],
            Harness::OpenClaw | Harness::Zcode => &root["mcp"]["servers"],
            Harness::Zed => &root["context_servers"],
            Harness::Jcode => &root["mcp_servers"],
            _ => &root["mcpServers"],
        };
        let entry = &servers[name];
        let (command, env) = if harness == Harness::OpenCode {
            (entry["command"][0].as_str(), &entry["environment"])
        } else {
            (entry["command"].as_str(), &entry["env"])
        };
        let executable = command
            .and_then(|c| std::path::Path::new(c).file_name())
            .and_then(|s| s.to_str());
        let Some(ids) = env["RDB_MCP_SCOPE_CONNECTION_IDS"].as_str() else {
            return false;
        };
        let ids = ids.split(',').collect::<std::collections::BTreeSet<_>>();
        let selected: std::collections::BTreeSet<_> = selected.iter().map(String::as_str).collect();
        matches!(executable, Some("rdb-mcp" | "rdb-mcp.exe"))
            && !ids.contains("")
            && (ids == selected || (ids.len() > 1 && ids.is_subset(&selected)))
    })
}

pub fn build_server_spec(
    harness: Harness,
    server_name: String,
    connection_ids: &[&str],
    databases: &[String],
    allow_writes: bool,
) -> Result<ServerSpec, String> {
    let valid =
        |value: &str| !value.trim().is_empty() && value == value.trim() && !value.contains(',');
    if connection_ids.len() != 1
        || !connection_ids.iter().all(|id| valid(id))
        || databases.is_empty()
        || !databases.iter().all(|database| valid(database))
    {
        return Err("Select a connection and at least one database. Scope names cannot contain commas or surrounding spaces.".into());
    }
    let connections = connection_ids.join(",");
    let executable = format!("rdb-mcp{}", std::env::consts::EXE_SUFFIX);
    let sibling = std::env::current_exe()
        .map_err(|e| e.to_string())?
        .with_file_name(&executable);
    let command = if sibling.is_file() {
        sibling
            .to_str()
            .ok_or("The MCP server path must contain valid UTF-8.")?
    } else {
        &executable
    };
    let mut spec = ServerSpec::stdio(server_name, command, Vec::new());
    // These delegated adapters do not store literal environment values in the client config.
    if matches!(
        harness,
        Harness::ArsyCode | Harness::ClaudeCodeCli | Harness::GeminiCli | Harness::Hermes
    ) {
        spec.args = vec![
            "scoped".into(),
            format!("--connection={connections}"),
            format!("--databases={}", databases.join(",")),
        ];
        if allow_writes {
            spec.args.push("--allow-writes".into());
        }
    } else {
        spec.env
            .insert("RDB_MCP_SCOPE_CONNECTION_IDS".to_string(), connections);
        spec.env
            .insert("RDB_MCP_SCOPE_DATABASES".to_string(), databases.join(","));
        spec.env.insert(
            "RDB_MCP_ALLOW_WRITES".into(),
            u8::from(allow_writes).to_string(),
        );
    }
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_desktop_is_listed_only_on_macos() {
        assert_eq!(
            harnesses().any(|h| h == Harness::ClaudeDesktop),
            cfg!(target_os = "macos")
        );
        #[cfg(target_os = "macos")]
        {
            let reports = kurir::doctor(
                Some(Harness::ClaudeDesktop),
                &RegistrationOptions::default(),
            )
            .unwrap();
            let expected = std::env::home_dir()
                .unwrap()
                .join("Library/Application Support/Claude/claude_desktop_config.json");
            assert_eq!(reports[0].target.as_ref(), Some(&expected));
        }
    }

    #[test]
    fn server_spec_defaults_to_scoped_read_only_stdio() {
        let spec = build_server_spec(
            Harness::Cursor,
            "rdb-connection".into(),
            &["connection-id"],
            &["app".into()],
            false,
        )
        .unwrap();

        assert!(spec
            .command
            .unwrap()
            .ends_with(&format!("rdb-mcp{}", std::env::consts::EXE_SUFFIX)));
        assert_eq!(spec.transport, kurir::Transport::Stdio);
        assert_eq!(
            spec.env
                .get("RDB_MCP_SCOPE_CONNECTION_IDS")
                .map(String::as_str),
            Some("connection-id")
        );
        assert_eq!(
            spec.env.get("RDB_MCP_SCOPE_DATABASES").map(String::as_str),
            Some("app")
        );
        assert_eq!(spec.env["RDB_MCP_ALLOW_WRITES"], "0");
    }

    #[test]
    fn server_spec_enables_writes_only_for_explicit_opt_in() {
        let spec = build_server_spec(
            Harness::Cursor,
            "rdb-connection".into(),
            &["connection-id"],
            &["app".into()],
            true,
        )
        .unwrap();
        assert_eq!(
            spec.env.get("RDB_MCP_ALLOW_WRITES").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn rejects_ambiguous_database_scope() {
        assert!(build_server_spec(
            Harness::Cursor,
            "rdb".into(),
            &["id"],
            &["one,two".into()],
            false
        )
        .is_err());
    }

    #[test]
    fn arsy_persists_scope_in_stdio_arguments() {
        let spec = build_server_spec(
            Harness::ArsyCode,
            "rdb".into(),
            &["id"],
            &["db".into()],
            false,
        )
        .unwrap();
        assert_eq!(spec.args, ["scoped", "--connection=id", "--databases=db"]);
        assert!(spec.env.is_empty());
    }

    #[test]
    fn registers_a_project_without_overwriting_a_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let options = RegistrationOptions {
            cwd: dir.path().to_owned(),
            scope: Scope::Project,
            ..Default::default()
        };
        let mut spec =
            build_server_spec(Harness::Omp, "rdb".into(), &["id"], &["main".into()], false)
                .unwrap();
        let result = register(Harness::Omp, &spec, &options).unwrap();
        let config = result.target.unwrap();
        assert!(config.starts_with(dir.path()));
        let original = std::fs::read_to_string(&config).unwrap();
        assert!(original.contains("RDB_MCP_SCOPE_CONNECTION_IDS"));
        assert!(!register(Harness::Omp, &spec, &options).unwrap().changed);
        spec.env.insert("RDB_MCP_ALLOW_WRITES".into(), "1".into());
        assert!(matches!(
            register(Harness::Omp, &spec, &options),
            Err(kurir::Error::Conflict { .. })
        ));
        assert_eq!(std::fs::read_to_string(&config).unwrap(), original);
        let replacement = RegistrationOptions {
            force: true,
            ..options.clone()
        };
        assert!(register(Harness::Omp, &spec, &replacement).unwrap().changed);
        assert!(!register(Harness::Omp, &spec, &options).unwrap().changed);
        let updated = std::fs::read_to_string(config).unwrap();
        assert_eq!(updated.matches("RDB_MCP_SCOPE_CONNECTION_IDS").count(), 1);
    }

    #[test]
    fn separate_servers_coexist_and_migration_matches_only_the_combined_entry() {
        let dir = tempfile::tempdir().unwrap();
        let opts = RegistrationOptions {
            cwd: dir.path().into(),
            scope: Scope::Project,
            ..Default::default()
        };
        let harness = Harness::ClaudeCode;
        let ids = ["one".to_string(), "two".to_string()];
        let mut old =
            build_server_spec(harness, "rdb".into(), &["one"], &["alpha".into()], true).unwrap();
        old.env
            .insert("RDB_MCP_SCOPE_CONNECTION_IDS".into(), ids.join(","));
        let path = register(harness, &old, &opts).unwrap().target.unwrap();
        assert!(matching_legacy(harness, &path, "rdb", &ids).unwrap());
        assert!(!matching_legacy(harness, &path, "rdb", &ids[..1]).unwrap());
        let mut superset = ids.to_vec();
        superset.push("three".into());
        assert!(matching_legacy(harness, &path, "rdb", &superset).unwrap());
        for (id, database) in [("one", "alpha"), ("two", "beta")] {
            let spec = build_server_spec(
                harness,
                format!("rdb-{id}"),
                &[id],
                &[database.into()],
                false,
            )
            .unwrap();
            register(harness, &spec, &opts).unwrap();
            assert!(!register(harness, &spec, &opts).unwrap().changed);
        }
        assert!(matching_legacy(harness, &path, "rdb-one", &ids[..1]).unwrap());
        assert!(!matching_legacy(harness, &path, "rdb-one", &ids[1..]).unwrap());
        unregister(harness, "rdb", &opts).unwrap();
        let config = kurir::jsonc::load_object(&path).unwrap();
        let servers = config["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 2);
        for (id, database) in [("one", "alpha"), ("two", "beta")] {
            let env = &servers[&format!("rdb-{id}")]["env"];
            assert_eq!(env["RDB_MCP_SCOPE_CONNECTION_IDS"], id);
            assert_eq!(env["RDB_MCP_SCOPE_DATABASES"], database);
        }
    }

    #[test]
    fn env_and_argument_adapters_reject_combined_scopes() {
        for (harness, ids) in [
            (Harness::Cursor, &["a", "b"][..]),
            (Harness::Cursor, &["a,b"]),
            (Harness::Cursor, &[]),
            (Harness::ArsyCode, &["a", "b"]),
            (Harness::ArsyCode, &["a,b"]),
            (Harness::ArsyCode, &[]),
        ] {
            assert!(
                build_server_spec(harness, "rdb".into(), ids, &["main".into()], false).is_err()
            );
        }
    }
}
