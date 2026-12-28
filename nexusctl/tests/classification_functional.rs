//! Functional tests for `nexus classification`.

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

fn path() -> String {
    format!("/api/mcp/projects/{PROJECT_ID}/classification")
}

/// The answer of a hub to a read, for a project at `vs-nfd`.
fn vs_nfd() -> serde_json::Value {
    json!({"project_id": PROJECT_ID, "project_slug": "demo", "project_level": "vs-nfd",
           "effective_level": "vs-nfd", "effective_source": "project",
           "gateway_classification": "restricted", "can_write": true, "revision": "r1",
           "levels": [{"value": "internal"}, {"value": "vs-nfd"}]})
}

/// The plan for lowering that project, with the hub's warnings.
fn lowering(warnings: serde_json::Value) -> serde_json::Value {
    json!({"applied": false,
           "before": {"project_level": "vs-nfd", "effective_level": "vs-nfd",
                      "gateway_classification": "restricted"},
           "after": {"project_level": "internal", "effective_level": "internal",
                     "gateway_classification": "internal"},
           "impact": {"project_level_changed": true, "downgrade": true},
           "warnings": warnings, "revision": "r1"})
}

/// When the plan says that only the platform owner can do it, `set` says so
/// and never sends the change itself, whatever flags are given.
#[test]
fn an_owner_only_change_stops_after_the_plan() {
    let (api, ws) = setup(&Backend::default());
    api.route("GET", &path(), 200, vs_nfd());
    api.route(
        "PATCH",
        &path(),
        200,
        lowering(json!([
            "requires_platform_owner_in_app",
            "customer_dominates"
        ])),
    );
    let set = ["classification", "set", "internal"];
    for (flags, ok) in [
        (&["--dry-run"][..], true),
        (&["--dry-run", "--output", "json"][..], true),
        (&[][..], false),
        (&["--force", "--reason", "test", "-y"][..], false),
    ] {
        api.clear_requests();
        let out = ws.nexus(&api, &[&set[..], flags].concat());
        assert_eq!(out.code == Some(0), ok, "{flags:?}: {}", out.all());
        assert!(
            out.all().contains("only the platform owner"),
            "{flags:?}: {}",
            out.all()
        );
        assert!(!out.all().contains("--force"), "{flags:?}: {}", out.all());
        let sent = api.writes();
        assert_eq!(sent.len(), 1, "{flags:?}: only the plan");
        assert!(sent[0].body.contains("\"dry_run\":true"), "{flags:?}");
    }
}

/// A refusal without a warning beforehand is explained the same way, wherever
/// the hub puts the code, and is not tried again.
#[test]
fn an_owner_only_refusal_is_explained_and_not_retried() {
    let (api, ws) = setup(&Backend::default());
    api.route("GET", &path(), 200, vs_nfd());
    for body in [
        json!({"error": "platform_owner_required"}),
        json!({"error": "Not allowed", "code": "platform_owner_required"}),
    ] {
        api.clear_requests();
        api.route("PATCH", &path(), 403, body);
        let out = ws.nexus(
            &api,
            &["classification", "set", "internal", "--reason", "test"],
        );
        assert_ne!(out.code, Some(0), "{}", out.all());
        assert!(
            out.all().contains("only the platform owner"),
            "{}",
            out.all()
        );
        assert!(!out.all().contains("project admin rights"), "{}", out.all());
        assert_eq!(api.writes().len(), 1);
    }
}

/// An active release for cloud models is shown with its end, "none" when there
/// is none, and nothing at all for a hub that does not know releases.
#[test]
fn a_cloud_release_is_shown_with_its_end() {
    let (api, ws) = setup(&Backend::default());
    let show = |release: Option<serde_json::Value>| {
        let mut doc = vs_nfd();
        if let Some(r) = release {
            // As the hub answers it: the gateway class follows the release.
            if !r.is_null() {
                doc["gateway_classification"] = json!("confidential");
            }
            doc["cloud_release"] = r;
        }
        api.route("GET", &path(), 200, doc);
        let text = ws.nexus(&api, &["classification"]);
        text.assert_ok();
        let out = ws.nexus(&api, &["classification", "--output", "json"]);
        out.assert_ok();
        let doc: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        (text.all(), doc)
    };

    let (text, doc) = show(Some(json!({"expires_at": "2027-01-27T06:00:00+00:00"})));
    assert!(
        text.contains("Cloud release:    active until 2027-01-27 06:00 UTC"),
        "{text}"
    );
    assert!(text.contains("Lane delegates:     suppressed"), "{text}");
    assert_eq!(
        doc["cloud_release"]["expires_at"],
        "2027-01-27T06:00:00+00:00"
    );
    assert_eq!(doc["consequences"]["delegates"], "suppressed");

    let (text, doc) = show(Some(serde_json::Value::Null));
    assert!(text.contains("Cloud release:    none"), "{text}");
    assert_eq!(doc.get("cloud_release"), Some(&serde_json::Value::Null));

    let (text, doc) = show(None);
    assert!(!text.contains("Cloud release"), "{text}");
    assert_eq!(doc.get("cloud_release"), None);
}

/// Any change ends an active release, so the plan says so.
#[test]
fn a_change_warns_that_it_ends_the_cloud_release() {
    let (api, ws) = setup(&Backend::default());
    let mut doc = vs_nfd();
    api.route("PATCH", &path(), 200, lowering(json!([])));
    for (release, warned) in [
        (json!({"expires_at": "2027-01-27T06:00:00+00:00"}), true),
        (serde_json::Value::Null, false),
    ] {
        doc["cloud_release"] = release;
        api.route("GET", &path(), 200, doc.clone());
        for extra in [&[][..], &["--output", "json"][..]] {
            let args = [
                &["classification", "set", "internal", "--dry-run"][..],
                extra,
            ]
            .concat();
            let out = ws.nexus(&api, &args);
            out.assert_ok();
            assert_eq!(
                out.all().contains("ends that release"),
                warned,
                "{}",
                out.all()
            );
        }
    }
}
