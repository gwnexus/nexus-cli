//! Functional test for the JSON output of `nexus classification set`.

mod common;
use common::*;
use serde_json::json;

/// Setting the level a project already has changes nothing, and `--output json`
/// still prints one JSON document.
#[test]
fn an_unchanged_level_prints_json() {
    let (api, ws) = setup(&Backend::default());
    let path = format!("/api/mcp/projects/{PROJECT_ID}/classification");
    let state = json!({"project_level": "internal", "effective_level": "internal"});
    api.route(
        "GET",
        &path,
        200,
        json!({"project_id": PROJECT_ID, "project_level": "internal",
               "effective_level": "internal",
               "gateway_classification": "internal", "can_write": true, "revision": "r1",
               "levels": [{"value": "internal", "label": "Internal"}]}),
    );
    api.route(
        "PATCH",
        &path,
        200,
        json!({"applied": false, "before": state, "after": state,
               "impact": {"project_level_changed": false}, "revision": "r1"}),
    );
    let out = ws.nexus(
        &api,
        &[
            "classification",
            "set",
            "internal",
            "--output",
            "json",
            "-y",
        ],
    );
    out.assert_ok();
    let doc: serde_json::Value =
        serde_json::from_str(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", out.all()));
    assert_eq!(doc["applied"], false);
    assert!(out.stderr.contains("already internal"), "{}", out.all());
}
