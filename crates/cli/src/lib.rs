use kurir::ServerSpec;
pub use kurir::{register, Error as RegistrationError, Harness, RegistrationOptions, Scope};

pub fn harnesses() -> impl Iterator<Item = Harness> {
    Harness::ALL.into_iter().filter(|h| !h.is_snippet_only())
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

pub fn build_server_spec(
    harness: Harness,
    server_name: String,
    connection_ids: &[&str],
    databases: &[String],
    allow_writes: bool,
) -> Result<ServerSpec, String> {
    let valid =
        |value: &str| !value.trim().is_empty() && value == value.trim() && !value.contains(',');
    if connection_ids.is_empty()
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
    fn env_and_argument_adapters_preserve_selected_ids() {
        for harness in [Harness::Cursor, Harness::ArsyCode] {
            let spec =
                build_server_spec(harness, "rdb".into(), &["a", "b"], &["main".into()], false)
                    .unwrap();
            if harness == Harness::Cursor {
                assert_eq!(spec.env["RDB_MCP_SCOPE_CONNECTION_IDS"], "a,b");
            } else {
                assert!(spec.args.contains(&"--connection=a,b".to_string()));
            }
            assert!(
                build_server_spec(harness, "rdb".into(), &["a,b"], &["main".into()], false)
                    .is_err()
            );
            assert!(
                build_server_spec(harness, "rdb".into(), &[], &["main".into()], false).is_err()
            );
        }
    }
}
