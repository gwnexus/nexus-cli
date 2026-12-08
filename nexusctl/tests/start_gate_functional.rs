//! Functional tests for the backend's start gate: `nexus pull` warns about a
//! blocked gateway start, `nexus run` refuses it until a pull or a run sees
//! the gate open again.

mod common;
use common::*;
use serde_json::json;

const REFUSED: &str = "agent start refused";

fn gateway(blocked: bool, reason: Option<&str>) -> Backend {
    Backend {
        start_gate: Some(json!({"blocked": blocked, "path": "nexus_gateway", "reason": reason})),
        ..Default::default()
    }
}

fn run(ws: &Workspace, api: &MockApi, extra: &[&str]) -> Run {
    let mut args = vec!["run", "--dry-run", "--skip-checks"];
    args.extend_from_slice(extra);
    ws.nexus(api, &args)
}

/// An open binding: the pull succeeds and warns, the run fails with the
/// same reason, online and offline. Binding the key and pulling again
/// lifts the block.
#[test]
fn blocked_gateway_start_is_refused_until_the_binding_is_done() {
    let (api, ws) = setup(&gateway(true, Some("gateway_binding_open")));
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains("nexus run is blocked for this project")
        .assert_contains("Retry binding");

    for extra in [&[][..], &["--no-db"][..]] {
        let out = run(&ws, &api, extra);
        assert!(!out.ok, "run started although blocked:\n{}", out.all());
        out.assert_contains(REFUSED)
            .assert_contains("key binding of this project is still open");
    }

    gateway(false, None).install(&api);
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let out = run(&ws, &api, &["--no-db"]);
    out.assert_ok();
    assert!(!out.all().contains(REFUSED), "{}", out.all());
}

/// The run's own export is fresher than the last pull: a binding done
/// since then lifts the block without a pull.
#[test]
fn run_decides_on_its_own_fresher_export() {
    let (api, ws) = setup(&gateway(true, Some("setup_steps_unreadable")));
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains("could not read the project setup steps");
    gateway(false, None).install(&api);
    let out = run(&ws, &api, &[]);
    out.assert_ok();
    assert!(!out.all().contains(REFUSED), "{}", out.all());
    // The run refreshed the cache: offline starts are no longer refused.
    let out = run(&ws, &api, &["--no-db"]);
    out.assert_ok();
    assert!(!out.all().contains(REFUSED), "{}", out.all());
}

/// Other execution paths and older backends without the field never block.
#[test]
fn other_paths_and_older_backends_are_not_gated() {
    let direct = Backend {
        start_gate: Some(json!({"blocked": false, "path": "direct_provider", "reason": null})),
        ..Default::default()
    };
    for backend in [direct, Backend::default()] {
        let (api, ws) = setup(&backend);
        ws.nexus(&api, &["pull", "--trust"]).assert_ok();
        let pulled = ws.nexus(&api, &["pull", "--trust"]);
        assert!(
            !pulled.all().contains("nexus run is blocked"),
            "{}",
            pulled.all()
        );
        // Offline first, from what the pull recorded (an older backend's
        // answer counts as not blocked), so an online run cannot repair the
        // cache before; then online.
        for extra in [&["--no-db"][..], &[][..]] {
            let out = run(&ws, &api, extra);
            out.assert_ok();
            assert!(!out.all().contains(REFUSED), "{}", out.all());
        }
    }
}

/// A workspace last pulled by a nexus without the start gate has none
/// recorded: an offline start fails closed, an online one asks Nexus.
#[test]
fn unknown_gate_fails_closed_offline() {
    let (api, ws) = setup(&gateway(false, None));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let config = ws.read(".nexus/config.toml");
    let mut skipping = false;
    let stripped: Vec<&str> = config
        .lines()
        .filter(|line| {
            if line.starts_with('[') {
                skipping = line.trim() == "[project.start_gate]";
            }
            !skipping
        })
        .collect();
    assert_ne!(
        stripped.len(),
        config.lines().count(),
        "no gate recorded:\n{config}"
    );
    ws.write(".nexus/config.toml", &(stripped.join("\n") + "\n"));

    let out = run(&ws, &api, &["--no-db"]);
    assert!(!out.ok, "run started with an unknown gate:\n{}", out.all());
    out.assert_contains(REFUSED)
        .assert_contains("Run `nexus pull`");

    run(&ws, &api, &[]).assert_ok();
    // The online run recorded the answer.
    run(&ws, &api, &["--no-db"]).assert_ok();
}
