//! Tests for the `nexus link` / `nexus unlink` project-config logic.
//!
//! These tests exercise the `nexus_core::config` functions that underpin
//! `nexus link` and `nexus unlink`: saving, loading, removing, and resolving
//! project information from `.nexus/config.toml`.

use nexus_core::config::{
    load_project_config, remove_project_section, resolve_project_id, save_project_config,
    ProjectConfig, ProjectInfo,
};
use std::fs;
use std::path::PathBuf;

/// Helper: create a unique temp directory for each test.
fn temp_dir(suffix: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("nexus-link-test-{}-{}", std::process::id(), suffix));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

// ---------------------------------------------------------------------------
// save / load roundtrip
// ---------------------------------------------------------------------------

#[test]
fn test_save_and_load_project_config() {
    let dir = temp_dir("save-load");

    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "11111111-2222-4333-8444-555555555555".to_string(),
            name: "My Nexus Project".to_string(),
            slug: "my-nexus-project".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };

    // Save
    save_project_config(Some(&dir), &config).unwrap();

    // File should exist
    let config_path = dir.join(".nexus/config.toml");
    assert!(config_path.exists(), ".nexus/config.toml must be created");

    // Load back
    let loaded = load_project_config(Some(&dir))
        .unwrap()
        .expect("config should be Some");

    let project = loaded.project.expect("project section should be present");
    assert_eq!(project.id, "11111111-2222-4333-8444-555555555555");
    assert_eq!(project.name, "My Nexus Project");
    assert_eq!(project.slug, "my-nexus-project");

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_save_project_config_creates_nexus_dir() {
    let dir = temp_dir("creates-dir");

    // .nexus/ does not exist yet
    assert!(!dir.join(".nexus").exists());

    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "abc".to_string(),
            name: "Test".to_string(),
            slug: "test".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };

    save_project_config(Some(&dir), &config).unwrap();
    assert!(dir.join(".nexus").is_dir());
    assert!(dir.join(".nexus/config.toml").exists());

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_load_project_config_returns_none_when_missing() {
    let dir = temp_dir("load-missing");

    let result = load_project_config(Some(&dir)).unwrap();
    assert!(
        result.is_none(),
        "should return None when file does not exist"
    );

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// remove_project_section
// ---------------------------------------------------------------------------

#[test]
fn test_remove_project_section() {
    let dir = temp_dir("remove-section");

    // First, save a config with project info
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "to-be-removed".to_string(),
            name: "Removal Target".to_string(),
            slug: "removal-target".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    // Remove the project section
    let removed = remove_project_section(Some(&dir)).unwrap();
    assert!(removed, "should return true when project was removed");

    // Load again: project should be gone
    let loaded = load_project_config(Some(&dir))
        .unwrap()
        .expect("file should still exist");
    assert!(
        loaded.project.is_none(),
        "project section should be None after removal"
    );

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_remove_project_section_returns_false_when_no_project() {
    let dir = temp_dir("remove-no-project");

    // Save a config WITHOUT a project section
    let config = ProjectConfig {
        project: None,
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    let removed = remove_project_section(Some(&dir)).unwrap();
    assert!(
        !removed,
        "should return false when no project section existed"
    );

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_remove_project_section_returns_false_when_no_file() {
    let dir = temp_dir("remove-no-file");

    // No .nexus/config.toml at all
    let removed = remove_project_section(Some(&dir)).unwrap();
    assert!(
        !removed,
        "should return false when config file does not exist"
    );

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// resolve_project_id
// ---------------------------------------------------------------------------

#[test]
fn test_resolve_project_id_from_config() {
    let dir = temp_dir("resolve-config");

    // Write a project config
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "11111111-2222-4333-8444-555555555555".to_string(),
            name: "Test Project".to_string(),
            slug: "test-project".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    // Resolve without CLI override: should read from config
    let resolved = resolve_project_id(None, Some(&dir)).unwrap();
    assert_eq!(resolved, "11111111-2222-4333-8444-555555555555");

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_project_id_with_flag_override() {
    let dir = temp_dir("resolve-flag");

    // Write a project config with one ID
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "config-id-111".to_string(),
            name: "Config Project".to_string(),
            slug: "config-proj".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    // CLI flag should override config
    let resolved = resolve_project_id(Some("cli-id-999"), Some(&dir)).unwrap();
    assert_eq!(resolved, "cli-id-999");

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_project_id_errors_when_nothing_set() {
    let dir = temp_dir("resolve-nothing");

    // No config, no CLI flag
    let result = resolve_project_id(None, Some(&dir));
    assert!(
        result.is_err(),
        "should error when no project ID is available"
    );

    let err_msg = result.unwrap_err().to_string();
    assert!(
        err_msg.contains("No project ID found"),
        "error should mention missing project ID, got: {}",
        err_msg
    );

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_project_id_skips_empty_cli_flag() {
    let dir = temp_dir("resolve-empty-flag");

    // Config has a real ID
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "real-id".to_string(),
            name: "Real".to_string(),
            slug: "real".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    // Empty string CLI flag should fall through to config
    let resolved = resolve_project_id(Some(""), Some(&dir)).unwrap();
    assert_eq!(resolved, "real-id");

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_resolve_project_id_skips_empty_config_id() {
    let dir = temp_dir("resolve-empty-config");

    // Config has an empty ID
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "".to_string(),
            name: "Empty".to_string(),
            slug: "empty".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    // No CLI flag, empty config ID: should error
    let result = resolve_project_id(None, Some(&dir));
    assert!(result.is_err(), "empty config ID should not resolve");

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Config file content verification
// ---------------------------------------------------------------------------

#[test]
fn test_project_config_toml_content() {
    let dir = temp_dir("toml-content");

    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "uuid-123".to_string(),
            name: "Content Check".to_string(),
            slug: "content-check".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();

    // Read raw TOML and verify structure
    let raw = fs::read_to_string(dir.join(".nexus/config.toml")).unwrap();
    assert!(
        raw.contains("[project]"),
        "should contain [project] section"
    );
    assert!(raw.contains("uuid-123"), "should contain the project ID");
    assert!(
        raw.contains("Content Check"),
        "should contain the project name"
    );

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_save_overwrites_existing_config() {
    let dir = temp_dir("overwrite");

    // Write first config
    let config1 = ProjectConfig {
        project: Some(ProjectInfo {
            id: "first-id".to_string(),
            name: "First".to_string(),
            slug: "first".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config1).unwrap();

    // Overwrite with second config
    let config2 = ProjectConfig {
        project: Some(ProjectInfo {
            id: "second-id".to_string(),
            name: "Second".to_string(),
            slug: "second".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config2).unwrap();

    // Should load the second config
    let loaded = load_project_config(Some(&dir))
        .unwrap()
        .expect("config should exist");
    let project = loaded.project.expect("project should exist");
    assert_eq!(project.id, "second-id");
    assert_eq!(project.name, "Second");

    // Cleanup
    let _ = fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Cached agent_owner tool flavor
// ---------------------------------------------------------------------------

#[test]
fn test_agent_owner_roundtrip() {
    use nexus_core::config::{load_agent_owner, update_agent_owner};
    let dir = temp_dir("agent-owner-roundtrip");

    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "11111111-2222-4333-8444-555555555555".to_string(),
            name: "Claude Project".to_string(),
            slug: "claude-project".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();
    assert_eq!(load_agent_owner(Some(&dir)), None);

    assert!(update_agent_owner(Some(&dir), Some("claude-cli")).unwrap());
    assert_eq!(load_agent_owner(Some(&dir)).as_deref(), Some("claude-cli"));

    // Idempotent: no rewrite when the cached value already matches.
    assert!(!update_agent_owner(Some(&dir), Some("claude-cli")).unwrap());
    // A backend that supplies nothing must not clobber the cached value.
    assert!(!update_agent_owner(Some(&dir), None).unwrap());
    assert_eq!(load_agent_owner(Some(&dir)).as_deref(), Some("claude-cli"));

    // A flavor change is picked up.
    assert!(update_agent_owner(Some(&dir), Some("opencode")).unwrap());
    assert_eq!(load_agent_owner(Some(&dir)).as_deref(), Some("opencode"));
}

#[test]
fn test_run_target_roundtrip() {
    use nexus_core::api::RunTarget;
    use nexus_core::config::{load_run_target, update_run_target};
    let dir = temp_dir("run-target-roundtrip");
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: "11111111-2222-4333-8444-555555555555".to_string(),
            name: "Claude Project".to_string(),
            slug: "claude-project".to_string(),
            agent_owner: Some("claude-cli".to_string()),
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();
    assert_eq!(load_run_target(Some(&dir)), None);

    let target = RunTarget {
        tool: "claude".to_string(),
        workspace: Some("zellij".to_string()),
        layout: Some(".nexus/claude/nexus-claude.kdl".to_string()),
        config: None,
        tool_args: Vec::new(),
    };
    assert!(update_run_target(Some(&dir), Some(&target)).unwrap());
    assert_eq!(load_run_target(Some(&dir)), Some(target.clone()));
    assert!(!update_run_target(Some(&dir), Some(&target)).unwrap());
    // agent_owner survives the rewrite.
    assert_eq!(
        nexus_core::config::load_agent_owner(Some(&dir)).as_deref(),
        Some("claude-cli")
    );
    // An older backend without run_target clears the cache.
    assert!(update_run_target(Some(&dir), None).unwrap());
    assert_eq!(load_run_target(Some(&dir)), None);
}

#[test]
fn test_start_gate_cached_only_for_the_linked_project() {
    use nexus_core::api::StartGate;
    use nexus_core::config::{load_start_gate, update_start_gate};
    let id = "11111111-2222-4333-8444-555555555555";
    let dir = temp_dir("start-gate-project");
    let config = ProjectConfig {
        project: Some(ProjectInfo {
            id: id.to_string(),
            name: "Gateway Project".to_string(),
            slug: "gateway-project".to_string(),
            agent_owner: None,
            run_target: None,
            start_gate: None,
            env_secrets: None,
        }),
        mcp: None,
        mcp_extra: None,
        plugins: None,
        config: None,
        run: None,
        env: None,
    };
    save_project_config(Some(&dir), &config).unwrap();
    let blocked = StartGate {
        blocked: true,
        path: Some("nexus_gateway".to_string()),
        reason: Some("gateway_binding_open".to_string()),
        decided_at: None,
    };
    // Another project's gate (a pull with --project-id) is not cached.
    let other = "99999999-2222-4333-8444-555555555555";
    assert!(!update_start_gate(Some(&dir), other, Some(&blocked)).unwrap());
    assert_eq!(load_start_gate(Some(&dir)), None);

    assert!(update_start_gate(Some(&dir), id, Some(&blocked)).unwrap());
    assert_eq!(load_start_gate(Some(&dir)), Some(blocked.clone()));
    assert!(!update_start_gate(Some(&dir), id, Some(&blocked)).unwrap());
    // Another project cannot clear it either.
    assert!(!update_start_gate(Some(&dir), other, None).unwrap());
    assert_eq!(load_start_gate(Some(&dir)), Some(blocked));
    // An older backend without the field clears it.
    assert!(update_start_gate(Some(&dir), id, None).unwrap());
    assert_eq!(load_start_gate(Some(&dir)), None);
}

#[test]
fn test_pull_cache_updates_preserve_local_run_workspace() {
    // `nexus pull` rewrites agent_owner / run_target in config.toml; the
    // personal `[run] workspace` preference must survive.
    use nexus_core::api::RunTarget;
    use nexus_core::config::{load_run_workspace, update_agent_owner, update_run_target};
    let dir = temp_dir("run-workspace-preserved");
    fs::create_dir_all(dir.join(".nexus")).unwrap();
    fs::write(
        dir.join(".nexus").join("config.toml"),
        "[project]\nid = \"11111111-2222-4333-8444-555555555555\"\nname = \"P\"\n\n[run]\nworkspace = \"none\"\n",
    )
    .unwrap();
    assert_eq!(load_run_workspace(Some(&dir)).as_deref(), Some("none"));

    update_agent_owner(Some(&dir), Some("claude-cli")).unwrap();
    update_run_target(
        Some(&dir),
        Some(&RunTarget {
            tool: "claude".into(),
            workspace: Some("zellij".into()),
            layout: None,
            config: None,
            tool_args: Vec::new(),
        }),
    )
    .unwrap();
    assert_eq!(load_run_workspace(Some(&dir)).as_deref(), Some("none"));
}

#[test]
fn test_agent_owner_absent_in_legacy_config() {
    use nexus_core::config::load_agent_owner;
    let dir = temp_dir("agent-owner-legacy");
    fs::create_dir_all(dir.join(".nexus")).unwrap();
    // A config.toml written before the field existed must still parse.
    fs::write(
        dir.join(".nexus").join("config.toml"),
        "[project]\nid = \"11111111-2222-4333-8444-555555555555\"\nname = \"Legacy\"\n",
    )
    .unwrap();

    let loaded = load_project_config(Some(&dir)).unwrap().unwrap();
    assert_eq!(loaded.project.unwrap().agent_owner, None);
    assert_eq!(load_agent_owner(Some(&dir)), None);
}

#[test]
fn test_agent_owner_noop_without_linked_project() {
    use nexus_core::config::{load_agent_owner, update_agent_owner};
    let dir = temp_dir("agent-owner-unlinked");
    assert!(!update_agent_owner(Some(&dir), Some("claude-cli")).unwrap());
    assert_eq!(load_agent_owner(Some(&dir)), None);
}

#[test]
fn test_config_writes_keep_unknown_tables_and_keys() {
    let dir = temp_dir("keep-unknown");
    fs::create_dir_all(dir.join(".nexus")).unwrap();
    let path = dir.join(".nexus/config.toml");
    fs::write(
        &path,
        "[project]\nid = \"p-1\"\nname = \"Demo\"\nslug = \"demo\"\nteam_note = \"keep me\"\n\n[custom]\nflag = true\n",
    )
    .unwrap();

    // A cache update keeps the unknown table and the unknown sibling key.
    assert!(nexus_core::config::update_agent_owner(Some(&dir), Some("claude-cli")).unwrap());
    let doc: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(doc["custom"]["flag"].as_bool(), Some(true));
    assert_eq!(doc["project"]["team_note"].as_str(), Some("keep me"));
    assert_eq!(doc["project"]["agent_owner"].as_str(), Some("claude-cli"));

    // Removing the project section keeps the unknown table.
    assert!(remove_project_section(Some(&dir)).unwrap());
    let doc: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert!(doc.get("project").is_none());
    assert_eq!(doc["custom"]["flag"].as_bool(), Some(true));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_config_write_refuses_to_replace_an_unreadable_file() {
    let dir = temp_dir("unreadable");
    fs::create_dir_all(dir.join(".nexus")).unwrap();
    let path = dir.join(".nexus/config.toml");
    fs::write(&path, "[project\nbroken").unwrap();
    let config = ProjectConfig::default();
    assert!(save_project_config(Some(&dir), &config).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "[project\nbroken");
    let _ = fs::remove_dir_all(&dir);
}
