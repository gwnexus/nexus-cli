//! Tests for nexus_core::config module.

use nexus_core::config::{
    save_project_config, Config, ConfigSource, LocalConfigOverrides, McpSource, OutputPreference,
    ProjectConfig,
};
use std::fs;
use std::path::PathBuf;

/// Helper: create a unique temp directory for each test.
fn temp_dir(suffix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "nexus-config-layer-test-{}-{}",
        std::process::id(),
        suffix
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_config_default_values() {
    let config = Config::default();
    assert_eq!(config.api_url, "https://nexus.gatewarden.eu");
    assert_eq!(config.default_output, OutputPreference::Table);
    assert!(!config.no_color);
    assert_eq!(config.mcp_source, McpSource::Npm);
    assert_eq!(config.run.launch_countdown_secs, 5);
    assert!(config.code_signals);
}

#[test]
fn test_config_path_uses_xdg_style() {
    let path = Config::path().unwrap();
    let path_str = path.to_string_lossy();

    assert!(
        path_str.contains(".config/nexus/config.toml"),
        "expected XDG-style path, got: {}",
        path_str
    );
}

#[test]
fn test_config_dir_path() {
    let dir = Config::dir().unwrap();
    let dir_str = dir.to_string_lossy();

    assert!(dir_str.ends_with(".config/nexus"));
}

#[test]
fn test_config_toml_roundtrip() {
    let config = Config {
        api_url: "https://custom.nexus.api".to_string(),
        default_output: OutputPreference::Json,
        no_color: true,
        mcp_source: McpSource::Local,
        check_updates: false,
        code_signals: false,
        run: nexus_core::config::RunConfig::default(),
    };

    let serialized = toml::to_string_pretty(&config).unwrap();
    let deserialized: Config = toml::from_str(&serialized).unwrap();

    assert_eq!(deserialized.api_url, config.api_url);
    assert_eq!(deserialized.default_output, config.default_output);
    assert_eq!(deserialized.no_color, config.no_color);
    assert_eq!(deserialized.mcp_source, config.mcp_source);
    assert_eq!(deserialized.code_signals, config.code_signals);
}

#[test]
fn test_config_backward_compat_minimal() {
    // Simulate an old config file with only api_url
    let toml_str = r#"api_url = "https://legacy.nexus.api""#;
    let config: Config = toml::from_str(toml_str).unwrap();

    assert_eq!(config.api_url, "https://legacy.nexus.api");
    // Defaults should fill in
    assert_eq!(config.default_output, OutputPreference::Table);
    assert!(!config.no_color);
    assert_eq!(config.mcp_source, McpSource::Npm);
    assert!(config.check_updates); // default true
}

#[test]
fn test_config_set_invalid_check_updates() {
    let mut config = Config::default();
    let result = config.set("check_updates", "maybe");
    assert!(result.is_err());
}

#[test]
fn test_output_preference_display() {
    assert_eq!(OutputPreference::Table.to_string(), "table");
    assert_eq!(OutputPreference::Json.to_string(), "json");
    assert_eq!(OutputPreference::Plain.to_string(), "plain");
}

#[test]
fn test_output_preference_from_str() {
    assert_eq!(
        "table".parse::<OutputPreference>().unwrap(),
        OutputPreference::Table
    );
    assert_eq!(
        "json".parse::<OutputPreference>().unwrap(),
        OutputPreference::Json
    );
    assert_eq!(
        "plain".parse::<OutputPreference>().unwrap(),
        OutputPreference::Plain
    );
    assert_eq!(
        "JSON".parse::<OutputPreference>().unwrap(),
        OutputPreference::Json
    );
}

#[test]
fn test_output_preference_from_str_invalid() {
    assert!("xml".parse::<OutputPreference>().is_err());
    assert!("".parse::<OutputPreference>().is_err());
}

#[test]
fn test_output_preference_serde_roundtrip() {
    let prefs = vec![
        OutputPreference::Table,
        OutputPreference::Json,
        OutputPreference::Plain,
    ];
    for pref in prefs {
        let json = serde_json::to_string(&pref).unwrap();
        let deserialized: OutputPreference = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, pref);
    }
}

#[test]
fn test_config_set_valid_keys() {
    let mut config = Config::default();

    config.set("api_url", "https://new.url").unwrap();
    assert_eq!(config.api_url, "https://new.url");

    config.set("default_output", "json").unwrap();
    assert_eq!(config.default_output, OutputPreference::Json);

    config.set("no_color", "true").unwrap();
    assert!(config.no_color);

    config.set("mcp_source", "local").unwrap();
    assert_eq!(config.mcp_source, McpSource::Local);

    config.set("mcp_source", "npm").unwrap();
    assert_eq!(config.mcp_source, McpSource::Npm);

    config.set("check_updates", "false").unwrap();
    assert!(!config.check_updates);

    config.set("check_updates", "true").unwrap();
    assert!(config.check_updates);

    config.set("code_signals", "false").unwrap();
    assert!(!config.code_signals);
    assert!(config.set("code_signals", "maybe").is_err());

    config.set("run.launch_countdown_secs", "10").unwrap();
    assert_eq!(config.run.launch_countdown_secs, 10);

    config.set("run.launch_countdown_secs", "0").unwrap();
    assert_eq!(config.run.launch_countdown_secs, 0);
}

#[test]
fn test_config_set_invalid_key() {
    let mut config = Config::default();
    let result = config.set("unknown_key", "value");
    assert!(result.is_err());
}

#[test]
fn test_config_set_invalid_bool() {
    let mut config = Config::default();
    let result = config.set("no_color", "maybe");
    assert!(result.is_err());
}

#[test]
fn test_config_set_invalid_output() {
    let mut config = Config::default();
    let result = config.set("default_output", "xml");
    assert!(result.is_err());
}

#[test]
fn test_config_set_invalid_mcp_source() {
    let mut config = Config::default();
    let result = config.set("mcp_source", "docker");
    assert!(result.is_err());
}

#[test]
fn test_run_config_launch_countdown_secs_default() {
    let run = nexus_core::config::RunConfig::default();
    assert_eq!(run.launch_countdown_secs, 5);
}

#[test]
fn test_run_config_launch_countdown_secs_toml_roundtrip() {
    let mut config = Config::default();
    config.set("run.launch_countdown_secs", "3").unwrap();

    let serialized = toml::to_string_pretty(&config).unwrap();
    let deserialized: Config = toml::from_str(&serialized).unwrap();
    assert_eq!(deserialized.run.launch_countdown_secs, 3);
}

#[test]
fn test_run_config_launch_countdown_secs_zero() {
    let mut config = Config::default();
    config.set("run.launch_countdown_secs", "0").unwrap();
    assert_eq!(config.run.launch_countdown_secs, 0);
}

#[test]
fn test_config_set_invalid_countdown_secs() {
    let mut config = Config::default();
    assert!(config.set("run.launch_countdown_secs", "five").is_err());
    assert!(config.set("run.launch_countdown_secs", "-1").is_err());
    assert!(config.set("run.launch_countdown_secs", "").is_err());
}

#[test]
fn test_config_backward_compat_no_countdown() {
    // Old config without [run] section: defaults should fill in
    let toml_str = r#"api_url = "https://legacy.nexus.api""#;
    let config: Config = toml::from_str(toml_str).unwrap();
    assert_eq!(config.run.launch_countdown_secs, 5);
}

#[test]
fn test_mcp_source_display() {
    assert_eq!(McpSource::Npm.to_string(), "npm");
    assert_eq!(McpSource::Local.to_string(), "local");
}

#[test]
fn test_mcp_source_from_str() {
    assert_eq!("npm".parse::<McpSource>().unwrap(), McpSource::Npm);
    assert_eq!("local".parse::<McpSource>().unwrap(), McpSource::Local);
    assert_eq!("NPM".parse::<McpSource>().unwrap(), McpSource::Npm);
    assert_eq!("LOCAL".parse::<McpSource>().unwrap(), McpSource::Local);
}

#[test]
fn test_mcp_source_from_str_invalid() {
    assert!("docker".parse::<McpSource>().is_err());
    assert!("".parse::<McpSource>().is_err());
}

#[test]
fn test_mcp_source_serde_roundtrip() {
    let sources = vec![McpSource::Npm, McpSource::Local];
    for src in sources {
        let json = serde_json::to_string(&src).unwrap();
        let deserialized: McpSource = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized, src);
    }
}

// ---------------------------------------------------------------------------
// Layered config: project-local overrides vs global (git-style precedence)
// ---------------------------------------------------------------------------

#[test]
fn test_local_config_overrides_set_valid_keys() {
    let mut overrides = LocalConfigOverrides::default();

    overrides
        .set("api_url", "https://staging.nexus.api")
        .unwrap();
    assert_eq!(
        overrides.api_url.as_deref(),
        Some("https://staging.nexus.api")
    );

    overrides.set("default_output", "json").unwrap();
    assert_eq!(overrides.default_output, Some(OutputPreference::Json));

    overrides.set("no_color", "true").unwrap();
    assert_eq!(overrides.no_color, Some(true));
}

#[test]
fn test_local_config_overrides_set_invalid_key() {
    let mut overrides = LocalConfigOverrides::default();
    // mcp_source is a global-only key; not supported for --local scope.
    assert!(overrides.set("mcp_source", "local").is_err());
    assert!(overrides.set("unknown_key", "value").is_err());
}

#[test]
fn test_local_config_overrides_set_invalid_bool() {
    let mut overrides = LocalConfigOverrides::default();
    assert!(overrides.set("no_color", "maybe").is_err());
}

#[test]
fn test_project_config_toml_roundtrip_with_local_overrides() {
    let project_config = ProjectConfig {
        project: None,
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: Some(LocalConfigOverrides {
            api_url: Some("https://staging.nexus.api".to_string()),
            default_output: Some(OutputPreference::Json),
            no_color: Some(true),
        }),
        run: None,
        env: None,
    };

    let serialized = toml::to_string_pretty(&project_config).unwrap();
    assert!(serialized.contains("[config]"));
    assert!(serialized.contains("staging.nexus.api"));

    let deserialized: ProjectConfig = toml::from_str(&serialized).unwrap();
    let overrides = deserialized
        .config
        .expect("config section should roundtrip");
    assert_eq!(
        overrides.api_url.as_deref(),
        Some("https://staging.nexus.api")
    );
    assert_eq!(overrides.default_output, Some(OutputPreference::Json));
    assert_eq!(overrides.no_color, Some(true));
}

#[test]
fn test_project_config_without_config_section_omits_it() {
    // Zero migration cost: a ProjectConfig with no local overrides must not
    // emit an empty `[config]` section into .nexus/config.toml.
    let project_config = ProjectConfig::default();
    let serialized = toml::to_string_pretty(&project_config).unwrap();
    assert!(!serialized.contains("[config]"));
}

#[test]
fn test_load_effective_falls_back_to_default_without_any_config() {
    let dir = temp_dir("no-config-anywhere");
    // No global config file exists at HOME in this sandboxed check; we only
    // control the local layer here, so assert the local-absent case behaves
    // like plain Config::load(): default values, Default provenance or
    // Global provenance depending on whether a global file happens to exist
    // on the test machine. We only assert what local-scope guarantees: no
    // local override in effect.
    let effective = Config::load_effective_with_provenance(Some(&dir)).unwrap();
    assert!(effective.local_path.is_none());
    assert_ne!(effective.api_url_source, ConfigSource::Local);
    assert_ne!(effective.default_output_source, ConfigSource::Local);
    assert_ne!(effective.no_color_source, ConfigSource::Local);
}

#[test]
fn test_load_effective_prefers_local_api_url_over_global() {
    let dir = temp_dir("local-api-url-precedence");

    let project_config = ProjectConfig {
        project: None,
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: Some(LocalConfigOverrides {
            api_url: Some("https://staging-release--nexus.netlify.app".to_string()),
            default_output: None,
            no_color: None,
        }),
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &project_config).unwrap();

    let effective = Config::load_effective_with_provenance(Some(&dir)).unwrap();

    assert_eq!(
        effective.config.api_url,
        "https://staging-release--nexus.netlify.app"
    );
    assert_eq!(effective.api_url_source, ConfigSource::Local);
    assert!(effective.local_path.is_some());

    // Keys not set locally must not be reported as local.
    assert_ne!(effective.default_output_source, ConfigSource::Local);
    assert_ne!(effective.no_color_source, ConfigSource::Local);
}

#[test]
fn test_load_effective_partial_override_only_affects_set_keys() {
    let dir = temp_dir("partial-override");

    let project_config = ProjectConfig {
        project: None,
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: Some(LocalConfigOverrides {
            api_url: None,
            default_output: Some(OutputPreference::Json),
            no_color: None,
        }),
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &project_config).unwrap();

    let effective = Config::load_effective_with_provenance(Some(&dir)).unwrap();

    assert_eq!(effective.config.default_output, OutputPreference::Json);
    assert_eq!(effective.default_output_source, ConfigSource::Local);
    // api_url was not overridden locally.
    assert_ne!(effective.api_url_source, ConfigSource::Local);
}

#[test]
fn test_load_effective_no_local_file_uses_only_global_layer() {
    let dir = temp_dir("no-local-file");
    // No .nexus/config.toml written at all in this directory.
    let effective = Config::load_effective_with_provenance(Some(&dir)).unwrap();
    assert!(effective.local_path.is_none());
    assert_eq!(
        effective.config.api_url,
        Config::load().unwrap().api_url,
        "without a local override, the effective api_url must equal the global one"
    );
}

#[test]
fn test_config_source_display() {
    assert_eq!(ConfigSource::Local.to_string(), "local");
    assert_eq!(ConfigSource::Global.to_string(), "global");
    assert_eq!(ConfigSource::Default.to_string(), "default");
}

// ---------------------------------------------------------------------------
// agent_owner-driven run.default_tool
// ---------------------------------------------------------------------------

#[test]
fn test_run_config_default_tool_is_unset_by_default() {
    // "Unset" must be distinguishable from an explicit "opencode", otherwise
    // `nexus run` cannot tell whether it may derive the tool from agent_owner.
    let run = nexus_core::config::RunConfig::default();
    assert_eq!(run.default_tool, None);
}

#[test]
fn test_run_config_default_tool_roundtrip_and_omitted_when_unset() {
    let config = Config::default();
    let serialized = toml::to_string_pretty(&config).unwrap();
    assert!(
        !serialized.contains("default_tool"),
        "unset default_tool must not be written back: {serialized}"
    );

    let mut config = Config::default();
    config.set("run.default_tool", "claude").unwrap();
    let serialized = toml::to_string_pretty(&config).unwrap();
    let deserialized: Config = toml::from_str(&serialized).unwrap();
    assert_eq!(deserialized.run.default_tool.as_deref(), Some("claude"));
}

#[test]
fn test_run_config_reads_pre_existing_explicit_default_tool() {
    // Config files written before this change carry an explicit value; it must
    // keep winning over any agent_owner derivation.
    let config: Config = toml::from_str("[run]\ndefault_tool = \"opencode\"\n").unwrap();
    assert_eq!(config.run.default_tool.as_deref(), Some("opencode"));
}

#[test]
fn test_tool_for_agent_owner() {
    use nexus_core::config::tool_for_agent_owner;
    assert_eq!(tool_for_agent_owner(Some("claude-cli")), "claude");
    assert_eq!(tool_for_agent_owner(Some("opencode")), "opencode");
    // "both" is ambiguous and unknown/absent flavors are legacy workspaces:
    // all stay on the platform default.
    assert_eq!(tool_for_agent_owner(Some("both")), "opencode");
    assert_eq!(tool_for_agent_owner(Some("something-else")), "opencode");
    assert_eq!(tool_for_agent_owner(None), "opencode");
}

#[test]
fn test_config_code_signals_defaults_on_for_older_files() {
    // Config files written before the key existed keep the reports on.
    let config: Config = toml::from_str("api_url = \"https://nexus.example\"\n").unwrap();
    assert!(config.code_signals);
    let config: Config = toml::from_str("code_signals = false\n").unwrap();
    assert!(!config.code_signals);
}

#[cfg(unix)]
#[test]
fn test_project_config_symlink_out_of_the_workspace_is_refused() {
    use nexus_core::config::{load_project_config, update_run_target};
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("victim.toml");
    std::fs::write(
        &target,
        "[project]\nid = \"p\"\nslug = \"s\"\nname = \"n\"\n",
    )
    .unwrap();
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join(".nexus")).unwrap();
    std::os::unix::fs::symlink(&target, ws.path().join(".nexus/config.toml")).unwrap();
    assert!(load_project_config(Some(ws.path())).is_err());
    assert!(update_run_target(Some(ws.path()), None).is_err());
    assert!(std::fs::read_to_string(&target)
        .unwrap()
        .contains("id = \"p\""));
    // A symlinked .nexus directory is refused too.
    let ws2 = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), ws2.path().join(".nexus")).unwrap();
    assert!(load_project_config(Some(ws2.path())).is_err());
    // A regular file inside the workspace still works.
    let ws3 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws3.path().join(".nexus")).unwrap();
    std::fs::copy(&target, ws3.path().join(".nexus/config.toml")).unwrap();
    assert!(load_project_config(Some(ws3.path())).unwrap().is_some());
}

#[cfg(unix)]
#[test]
fn test_project_config_dir_outside_or_into_a_linked_git_is_refused() {
    use nexus_core::config::load_project_config;
    // `.nexus` outside the workspace, its config.toml pointing back in.
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("real.toml"), "").unwrap();
    std::os::unix::fs::symlink(
        ws.path().join("real.toml"),
        outside.path().join("config.toml"),
    )
    .unwrap();
    std::os::unix::fs::symlink(outside.path(), ws.path().join(".nexus")).unwrap();
    assert!(load_project_config(Some(ws.path())).is_err());
    // `.git` is a symlink to an in-workspace directory; the config links
    // into it.
    let ws2 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws2.path().join("gitdata")).unwrap();
    std::fs::write(ws2.path().join("gitdata/config"), "").unwrap();
    std::os::unix::fs::symlink(ws2.path().join("gitdata"), ws2.path().join(".git")).unwrap();
    std::fs::create_dir_all(ws2.path().join(".nexus")).unwrap();
    std::os::unix::fs::symlink("../.git/config", ws2.path().join(".nexus/config.toml")).unwrap();
    assert!(load_project_config(Some(ws2.path())).is_err());
}

#[cfg(unix)]
#[test]
fn test_project_config_into_a_gitfile_directory_is_refused() {
    use nexus_core::config::load_project_config;
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("admin")).unwrap();
    std::fs::write(ws.path().join("admin/config.toml"), "").unwrap();
    std::fs::write(ws.path().join(".git"), "gitdir: admin\n").unwrap();
    std::fs::create_dir_all(ws.path().join(".nexus")).unwrap();
    std::os::unix::fs::symlink("../admin/config.toml", ws.path().join(".nexus/config.toml"))
        .unwrap();
    assert!(load_project_config(Some(ws.path())).is_err());
    // A directory name with a trailing space is kept as written.
    let ws2 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws2.path().join("admin ")).unwrap();
    std::fs::write(ws2.path().join("admin /config"), "").unwrap();
    std::fs::write(ws2.path().join(".git"), "gitdir: admin \n").unwrap();
    std::fs::create_dir_all(ws2.path().join(".nexus")).unwrap();
    std::os::unix::fs::symlink("../admin /config", ws2.path().join(".nexus/config.toml")).unwrap();
    assert!(load_project_config(Some(ws2.path())).is_err());
    // A gitfile ending in a bare CR names `admin`.
    let ws3 = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws3.path().join("admin")).unwrap();
    std::fs::write(ws3.path().join("admin/config"), "").unwrap();
    std::fs::write(ws3.path().join(".git"), "gitdir: admin\r").unwrap();
    std::fs::create_dir_all(ws3.path().join(".nexus")).unwrap();
    std::os::unix::fs::symlink("../admin/config", ws3.path().join(".nexus/config.toml")).unwrap();
    assert!(load_project_config(Some(ws3.path())).is_err());
}

#[cfg(unix)]
#[test]
fn test_load_effective_errors_when_the_local_config_cannot_be_checked() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("unsearchable-config");
    fs::create_dir_all(dir.join(".nexus")).unwrap();
    fs::write(dir.join(".nexus/config.toml"), "[config]\n").unwrap();
    fs::set_permissions(dir.join(".nexus"), fs::Permissions::from_mode(0o000)).unwrap();
    // Root can search any directory; the check is meaningless there.
    let searchable = fs::metadata(dir.join(".nexus/config.toml")).is_ok();
    let result = Config::load_effective(Some(&dir));
    fs::set_permissions(dir.join(".nexus"), fs::Permissions::from_mode(0o755)).unwrap();
    if !searchable {
        assert!(result.is_err(), "{result:?}");
    }
    // A missing file still means defaults.
    fs::remove_file(dir.join(".nexus/config.toml")).unwrap();
    assert!(Config::load_effective(Some(&dir)).is_ok());
    let _ = fs::remove_dir_all(&dir);
}
