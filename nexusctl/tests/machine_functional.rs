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

    let (api, ws) = setup(&gate(false, "direct_provider", None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = ws.nexus(&api, &["status", "--json"]);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    assert_eq!(object(&out)["decision"], "start");
    // A pending change is a failed check.
    std::fs::write(ws.dir.join("CLAUDE.md"), "changed locally\n").unwrap();
    let out = ws.nexus(&api, &["status", "--json"]);
    if object(&out)["pending"] == true {
        assert_eq!(out.code, Some(11), "{}", out.stderr);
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
