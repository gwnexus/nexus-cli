//! Functional tests for the backend's start gate. A start on the Nexus
//! Gateway path needs a current answer from Nexus that carries
//! `start_gate`; the cached gate only lets a project on another path start
//! without one. `nexus actors run` (a lane, always on the gateway) uses the
//! same check.

mod common;
use common::*;
use serde_json::json;

const REFUSED: &str = "agent start refused";
const AF_EXPORT: &str = "/api/mcp/agent-files#af_export";

fn with_gate(gate: serde_json::Value) -> Backend {
    Backend {
        start_gate: Some(gate),
        ..Default::default()
    }
}

fn gateway(blocked: bool, reason: Option<&str>) -> Backend {
    with_gate(
        json!({"blocked": blocked, "path": "nexus_gateway", "reason": reason,
                     "decided_at": "2026-12-08T10:00:00Z"}),
    )
}

fn direct() -> Backend {
    with_gate(
        json!({"blocked": false, "path": "direct_provider", "reason": null,
                     "decided_at": "2026-12-08T10:00:00Z"}),
    )
}

fn run(ws: &Workspace, api: &MockApi, extra: &[&str]) -> Run {
    let mut args = vec!["run", "--dry-run", "--skip-checks"];
    args.extend_from_slice(extra);
    ws.nexus(api, &args)
}

#[track_caller]
fn assert_refused(out: &Run, why: &str) {
    assert!(!out.ok, "started although refused:\n{}", out.all());
    out.assert_contains(REFUSED).assert_contains(why);
}

#[track_caller]
fn assert_started(out: &Run) {
    out.assert_ok();
    assert!(!out.all().contains(REFUSED), "{}", out.all());
}

/// The export now fails: Nexus cannot be asked.
fn export_fails(api: &MockApi) {
    api.route("POST", AF_EXPORT, 500, json!({"error": "down"}));
}

/// An open binding: the pull warns, run and actors run are refused. After
/// the binding, both pass the gate, but only with Nexus reachable.
#[test]
fn blocked_gateway_start_needs_a_current_answer_after_the_binding() {
    let (api, ws) = setup(&gateway(true, Some("gateway_binding_open")));
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains("nexus run is blocked for this project")
        .assert_contains("Retry binding");
    assert_refused(
        &run(&ws, &api, &[]),
        "key binding of this project is still open",
    );
    assert_refused(&run(&ws, &api, &["--no-db"]), "Nexus could not be asked");
    assert_refused(
        &ws.nexus(&api, &["actors", "run", "dev"]),
        "key binding of this project is still open",
    );

    gateway(false, None).install(&api);
    assert_started(&run(&ws, &api, &[]));
    // The lane passes the gate; it then stops on the unknown actor.
    let lane = ws.nexus(&api, &["actors", "run", "dev"]);
    assert!(!lane.all().contains(REFUSED), "{}", lane.all());
    // Offline, a gateway project never starts from the cache.
    assert_refused(&run(&ws, &api, &["--no-db"]), "Nexus could not be asked");
    export_fails(&api);
    assert_refused(&run(&ws, &api, &[]), "on the Nexus Gateway path");
    assert_refused(&ws.nexus(&api, &["actors", "run", "dev"]), "local lane");
}

/// The reason for setup steps Nexus could not read.
#[test]
fn unreadable_setup_steps_are_refused() {
    let (api, ws) = setup(&gateway(true, Some("setup_steps_unreadable")));
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    assert_refused(
        &run(&ws, &api, &[]),
        "could not read the project setup steps",
    );
}

/// A bound payer that can no longer pay: run and actors run are refused
/// with the specific reason, the pull warns.
#[test]
fn unusable_gateway_source_is_refused() {
    const WHY: &str = "the key that pays for this project on the Nexus Gateway can no longer pay";
    let (api, ws) = setup(&gateway(true, Some("gateway_source_unusable")));
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains("nexus run is blocked for this project")
        .assert_contains(WHY);
    assert_refused(&run(&ws, &api, &[]), WHY);
    assert_refused(&ws.nexus(&api, &["actors", "run", "dev"]), WHY);
}

/// A Nexus that does not report a start gate never allows a gateway start,
/// and clears what an earlier answer recorded.
#[test]
fn answer_without_a_gate_is_refused() {
    let (api, ws) = setup(&Backend::default());
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    assert_refused(&run(&ws, &api, &[]), "does not report a start gate yet");
    assert_refused(&run(&ws, &api, &["--no-db"]), "not known yet");
    assert_refused(&ws.nexus(&api, &["actors", "run", "dev"]), "local lane");
}

/// A project on a direct path starts without Nexus from the cache, and says
/// which path and how old the answer is; a lane never does.
#[test]
fn cached_direct_path_starts_offline_and_says_so() {
    let (api, ws) = setup(&direct());
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    assert_started(&run(&ws, &api, &[]));
    for out in [run(&ws, &api, &["--no-db"]), {
        export_fails(&api);
        run(&ws, &api, &[])
    }] {
        assert_started(&out);
        out.assert_contains(
            "starting on direct_provider as of the last answer from Nexus (2026-12-08T10:00:00Z)",
        );
    }
    assert_refused(&ws.nexus(&api, &["actors", "run", "dev"]), "local lane");
}

/// Without a recorded gate (nothing pulled yet, or pulled by an older
/// nexus) an offline start is refused.
#[test]
fn no_cache_is_refused_offline() {
    let (api, ws) = setup(&direct());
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
    assert_refused(&run(&ws, &api, &["--no-db"]), "not known yet");
    // An online run asks Nexus and records the answer.
    assert_started(&run(&ws, &api, &[]));
    assert_started(&run(&ws, &api, &["--no-db"]));
}

/// A Claude Code project never starts with an API key, wherever it comes
/// from and whatever is skipped; without one it starts.
#[cfg(unix)]
#[test]
fn api_key_from_the_env_file_stops_a_claude_start() {
    use std::os::unix::fs::PermissionsExt;
    let backend = Backend {
        owner: "claude-cli",
        ..with_gate(
            json!({"blocked": false, "path": "claude_subscription", "reason": null,
                         "decided_at": "2026-12-08T10:00:00Z"}),
        )
    };
    let (api, ws) = setup(&backend);
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let bin = ws.home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.0 (Claude Code)'; exit 0; fi\n: > \"$HOME/started\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let started = ws.home.join("started");
    let start = |flag: &str| {
        let _ = std::fs::remove_file(&started);
        ws.nexus_env(
            &api,
            &["run", "--tool", "claude", flag],
            &[("NEXUS_PRIVATE_TOKEN", "test-token"), ("PATH", &path)],
        )
    };
    for flag in ["--skip-checks", "--force"] {
        for name in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
            ws.write(".env.nexus.local", &format!("{name}=value-one\n"));
            let out = start(flag);
            assert!(!out.ok && !started.exists(), "{flag}: {}", out.all());
            out.assert_contains("billing check failed")
                .assert_contains(name);
            assert!(!out.all().contains("value-one"), "value printed");
        }
        ws.write(".env.nexus.local", "HEADROOM_DEBUG=1\n");
        let out = start(flag);
        assert!(started.exists(), "{flag}: {}", out.all());
    }
}
