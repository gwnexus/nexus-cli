//! Functional tests for the machine-readable output: `--json` prints one
//! object on stdout (text on stderr) and the exit codes are fixed for
//! `nexus run --dry-run`, `nexus status` and `nexus preflight`.

mod common;
use common::*;
use serde_json::{json, Value};

const AF_EXPORT: &str = "/api/mcp/agent-files#af_export";

fn gate(blocked: bool, path: &str, reason: Option<&str>) -> Backend {
    Backend {
        start_gate: Some(json!({"blocked": blocked, "path": path, "reason": reason,
                                "decided_at": "2026-12-15T10:00:00Z"})),
        ..Default::default()
    }
}

/// The single JSON object on stdout.
#[track_caller]
fn object(out: &Run) -> Value {
    serde_json::from_str(out.stdout.trim()).unwrap_or_else(|e| {
        panic!(
            "stdout is not one JSON object ({e}):\n{}\n--- stderr\n{}",
            out.stdout, out.stderr
        )
    })
}

fn dry_run(ws: &Workspace, api: &MockApi) -> Run {
    ws.nexus(api, &["run", "--dry-run", "--json"])
}

#[test]
fn open_binding_is_refused_with_exit_10() {
    let (api, ws) = setup(&gate(true, "nexus_gateway", Some("gateway_binding_open")));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = dry_run(&ws, &api);
    assert_eq!(out.code, Some(10), "{}", out.stderr);
    let v = object(&out);
    assert_eq!(v["schema"], "nexus.cli.run.v1");
    assert_eq!(v["cli_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(v["project_id"], PROJECT_ID);
    assert_eq!(v["decision"], "refuse");
    assert_eq!(v["exit_code"], 10);
    assert_eq!(v["start_gate"]["reason"], "gateway_binding_open");
    assert_eq!(v["start_gate"]["blocked"], true);
    assert_eq!(v["start_gate"]["decided_at"], "2026-12-15T10:00:00Z");
    let gate_row = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "start-gate")
        .unwrap();
    assert_eq!(gate_row["status"], "fail");
    assert!(out.stderr.contains("agent start refused"), "{}", out.stderr);
}

#[test]
fn unreadable_steps_are_refused_with_exit_10() {
    let (api, ws) = setup(&gate(true, "nexus_gateway", Some("setup_steps_unreadable")));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = dry_run(&ws, &api);
    assert_eq!(out.code, Some(10), "{}", out.stderr);
    let v = object(&out);
    assert_eq!(v["start_gate"]["reason"], "setup_steps_unreadable");
    assert_eq!(v["decision"], "refuse");
}

#[test]
fn direct_provider_would_start_with_exit_0() {
    let (api, ws) = setup(&gate(false, "direct_provider", None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = dry_run(&ws, &api);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    let v = object(&out);
    assert_eq!(v["decision"], "start");
    assert_eq!(v["exit_code"], 0);
    assert_eq!(v["start_gate"]["path"], "direct_provider");
    assert!(v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["status"] != "fail"));
    // The env table and other text stay off stdout.
    assert!(!out.stdout.contains("NEXUS_API_URL"), "{}", out.stdout);
}

#[test]
fn unreachable_hub_exits_30() {
    let (api, ws) = setup(&gate(false, "nexus_gateway", None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    api.route("POST", AF_EXPORT, 503, json!({"error": "down"}));
    let out = dry_run(&ws, &api);
    assert_eq!(out.code, Some(30), "{}", out.stderr);
    let v = object(&out);
    assert_eq!(v["decision"], "unknown");
    assert!(v["start_gate"].is_null());
}

#[test]
fn not_linked_or_not_logged_in_exits_20() {
    let (api, _) = setup(&gate(false, "direct_provider", None));
    let unlinked = Workspace::unlinked();
    let out = dry_run(&unlinked, &api);
    assert_eq!(out.code, Some(20), "{}", out.stderr);
    assert!(object(&out)["error"]
        .as_str()
        .unwrap()
        .contains("not linked"));
    let ws = Workspace::new();
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus_env(&api, &["run", "--dry-run", "--json"], &[]);
    assert_eq!(out.code, Some(20), "{}", out.stderr);
    assert!(object(&out)["error"]
        .as_str()
        .unwrap()
        .contains("not logged in"));
}

#[test]
fn nexus_token_authenticates_without_credentials_file() {
    let (api, ws) = setup(&gate(false, "direct_provider", None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus_env(
        &api,
        &["run", "--dry-run", "--json"],
        &[("NEXUS_TOKEN", "test-token")],
    );
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert_eq!(object(&out)["decision"], "start");
}

#[test]
fn human_run_refusal_uses_the_same_exit_code() {
    let (api, ws) = setup(&gate(true, "nexus_gateway", Some("gateway_binding_open")));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus(&api, &["run", "--dry-run", "--skip-checks"]);
    assert_eq!(out.code, Some(10), "{}", out.all());
}

#[test]
fn status_json_reports_the_gate_and_exit_code() {
    let (api, ws) = setup(&gate(
        true,
        "nexus_gateway",
        Some("gateway_source_unusable"),
    ));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus(&api, &["status", "--json"]);
    assert_eq!(out.code, Some(10), "{}", out.stderr);
    let v = object(&out);
    assert_eq!(v["schema"], "nexus.cli.status.v1");
    assert_eq!(v["decision"], "refuse");
    assert_eq!(v["start_gate"]["reason"], "gateway_source_unusable");
    assert_eq!(v["pending"], false);
    assert!(v["files"].is_array());

    let (api, ws) = setup(&Backend {
        agent_files: vec![(".nexus/AGENTS.md".into(), "# Agents\n".into())],
        ..gate(false, "direct_provider", None)
    });
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus(&api, &["status", "--json"]);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert_eq!(object(&out)["decision"], "start");
    assert_eq!(object(&out)["pending"], false);
    // A pending change is a failed check.
    std::fs::write(
        ws.dir.join(".nexus/AGENTS.md"),
        "# Agents\nchanged locally\n",
    )
    .unwrap();
    let out = ws.nexus(&api, &["status", "--json"]);
    let v = object(&out);
    assert_eq!(v["pending"], true, "{v}");
    assert_eq!(out.code, Some(11), "{}", out.stderr);
}

/// An answer without a start gate: `nexus run` refuses any start, so status
/// and preflight report the same refusal.
#[test]
fn answer_without_a_gate_is_a_refusal() {
    let (api, ws) = setup(&Backend::default());
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus(&api, &["status", "--json"]);
    assert_eq!(out.code, Some(10), "{}", out.stderr);
    assert_eq!(object(&out)["decision"], "refuse");
    let out = ws.nexus(&api, &["preflight", "--json", "--no-live"]);
    assert_eq!(out.code, Some(10), "{}", out.stderr);
    assert_eq!(object(&out)["decision"], "refuse");
    let out = dry_run(&ws, &api);
    assert_eq!(out.code, Some(10), "{}", out.stderr);
}

/// A dry run on a recorded direct gate still reports a failed export: a
/// refused token exits 20, no answer 30.
#[test]
fn dry_run_on_cached_gate_reports_export_failures() {
    for (status, code) in [(401, 20), (503, 30)] {
        let (api, ws) = setup(&gate(false, "direct_provider", None));
        ws.nexus(&api, &["pull", "--trust"]).assert_ok();
        api.route("POST", AF_EXPORT, status, json!({"error": "x"}));
        let out = dry_run(&ws, &api);
        assert_eq!(out.code, Some(code), "{}", out.stderr);
        let v = object(&out);
        assert_eq!(v["decision"], "unknown");
        assert!(v.as_object().unwrap().contains_key("tool"), "{v}");
        let out = ws.nexus(&api, &["run", "--dry-run"]);
        assert_eq!(out.code, Some(code), "{}", out.stderr);
    }
}

/// A config that cannot be read stops the trust check before anything
/// else; the error still ends with one object.
#[test]
fn unreadable_config_still_prints_one_object() {
    let (api, ws) = setup(&gate(false, "direct_provider", None));
    ws.write(".nexus/config.toml", "not = [valid toml\n");
    for args in [
        &["status", "--json"][..],
        &["--output", "json", "status"][..],
        &["preflight", "--json", "--no-live"][..],
        &["--output", "json", "preflight", "--no-live"][..],
        &["run", "--dry-run", "--json"][..],
    ] {
        let out = ws.nexus_env(
            &api,
            args,
            &[("NEXUS_PRIVATE_TOKEN", "test-token"), ("NEXUS_API_URL", "")],
        );
        assert_ne!(out.code, Some(0), "{}", out.stderr);
        let v = object(&out);
        assert!(v["error"].is_string(), "{args:?}: {v}");
    }
}

/// A token the export refuses is "not logged in" in preflight too.
#[test]
fn preflight_export_401_exits_20() {
    let (api, ws) = setup(&gate(false, "direct_provider", None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    api.route("POST", AF_EXPORT, 401, json!({"error": "unauthorized"}));
    let out = ws.nexus(&api, &["preflight", "--json", "--no-live"]);
    assert_eq!(out.code, Some(20), "{}", out.stderr);
}

/// Without --json, a dry run outside a linked workspace or without a token
/// exits 20 as well.
#[test]
fn human_dry_run_not_linked_or_logged_in_exits_20() {
    let (api, _) = setup(&Backend::default());
    let ws = Workspace::unlinked();
    let out = ws.nexus(&api, &["run", "--dry-run"]);
    assert_eq!(out.code, Some(20), "{}", out.stderr);

    let (api, ws) = setup(&gate(false, "direct_provider", None));
    let out = ws.nexus_env(&api, &["run", "--dry-run"], &[]);
    assert_eq!(out.code, Some(20), "{}", out.stderr);
}

/// An error after the capture still ends with one JSON object.
#[test]
fn setup_error_still_prints_one_object() {
    let (api, ws) = setup(&gate(false, "direct_provider", None));
    for args in [
        &["--api-url", "http://example.com", "status", "--json"][..],
        &[
            "--api-url",
            "http://example.com",
            "run",
            "--dry-run",
            "--json",
        ][..],
    ] {
        let out = ws.nexus(&api, args);
        assert_ne!(out.code, Some(0), "{}", out.stderr);
        let v = object(&out);
        assert!(v["error"].is_string(), "{v}");
        if v["schema"] == "nexus.cli.run.v1" {
            assert!(v.as_object().unwrap().contains_key("tool"), "{v}");
        }
        assert_eq!(v["exit_code"], json!(out.code.unwrap()), "{v}");
    }
}

#[test]
fn status_outside_a_linked_workspace_exits_20() {
    let (api, _) = setup(&Backend::default());
    let ws = Workspace::unlinked();
    let out = ws.nexus(&api, &["status", "--json"]);
    assert_eq!(out.code, Some(20), "{}", out.stderr);
    assert_eq!(object(&out)["schema"], "nexus.cli.status.v1");
}

#[test]
fn preflight_json_is_one_object() {
    let (api, ws) = setup(&gate(true, "nexus_gateway", Some("gateway_binding_open")));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus(&api, &["preflight", "--json", "--no-live"]);
    let v = object(&out);
    assert_eq!(v["schema"], "nexus.cli.preflight.v1");
    assert_eq!(v["project_id"], PROJECT_ID);
    assert_eq!(out.code, v["exit_code"].as_i64().map(|c| c as i32));
    assert!(v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["id"] == "start-gate"));
    // Text such as the section titles goes to stderr only.
    assert!(out.stderr.contains("Preflight"), "{}", out.stderr);
}

#[test]
fn env_files_outside_the_allow_list_are_reported_by_name() {
    let (api, ws) = setup(&gate(false, "direct_provider", None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let config = ws.read(".nexus/config.toml");
    ws.write(
        ".nexus/config.toml",
        &format!("{config}\n[env]\nallow = [\"MYAPP_*\", \"NODE_OPTIONS\"]\n"),
    );
    ws.write(
        ".env.nexus.local",
        "FOO_SECRET=value-one\nMYAPP_KEY=value-two\nHEADROOM_DEBUG=1\nNODE_OPTIONS=value-three\n",
    );
    for args in [&["run", "--dry-run", "--json"][..], &["status", "--json"]] {
        let out = ws.nexus(&api, args);
        assert_eq!(out.code, Some(0), "{}", out.stderr);
        let v = object(&out);
        assert_eq!(v["env_filter"]["mode"], "enforce");
        assert_eq!(v["env_filter"]["not_allowed"], json!(["FOO_SECRET"]));
        let row = v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "env-allow-list")
            .unwrap();
        assert_eq!(row["status"], "warn");
        assert!(row["message"].as_str().unwrap().contains("FOO_SECRET"));
        for value in ["value-one", "value-two", "value-three"] {
            assert!(!out.all().contains(value), "{}", out.all());
        }
    }
    // The section survives a pull.
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    assert!(ws.read(".nexus/config.toml").contains("MYAPP_*"));
    // A config file the repository ships does not widen the list.
    ws.git(&["add", "-f", ".nexus/config.toml"]);
    let v = object(&ws.nexus(&api, &["status", "--json"]));
    assert_eq!(
        v["env_filter"]["not_allowed"],
        json!(["FOO_SECRET", "MYAPP_KEY"])
    );
    // Nor does an untracked link to a file the repository ships.
    #[cfg(unix)]
    {
        ws.write("shipped.toml", &ws.read(".nexus/config.toml"));
        ws.git(&["add", "-f", "shipped.toml"]);
        ws.git(&["rm", "-q", "-f", "--cached", ".nexus/config.toml"]);
        let link = ws.path(".nexus/config.toml");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("../shipped.toml", &link).unwrap();
        let v = object(&ws.nexus(&api, &["status", "--json"]));
        assert_eq!(
            v["env_filter"]["not_allowed"],
            json!(["FOO_SECRET", "MYAPP_KEY"])
        );
    }
}
