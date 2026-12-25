//! Functional tests for the dispatches pane (`nexus dispatch status --watch`).
#![cfg(unix)]

mod common;
use common::*;
use serde_json::json;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A pane that was opened before the registration starts to listen after it.
#[test]
fn the_pane_listens_once_a_runner_is_registered() {
    let (api, ws) = setup(&Backend::default());
    let mut child = Command::new(env!("CARGO_BIN_EXE_nexus"))
        .args(["dispatch", "status", "--watch", "--compact"])
        .args(["--interval", "10"])
        .current_dir(&ws.dir)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", &ws.home)
        .env("NEXUS_API_URL", &api.url)
        .env("NEXUS_PRIVATE_TOKEN", "test-token")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let wait_for = |what: &str, secs: u64| {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if api.requests().iter().any(|r| r.body.contains(what)) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    };
    let opened = wait_for("dispatch_", 20);
    let before = wait_for("runner_heartbeat", 1);

    let hub = api.url.replace("http://", "http_").replace(':', "_");
    let dir = ws.home.join(".config/nexus/dispatch-runners");
    std::fs::create_dir_all(&dir).unwrap();
    let registration = json!({
        "runner_id": "r1", "token": "runner-token", "token_prefix": null,
        "token_expires_at": null, "api_url": api.url, "name": "test",
        "registered_at": "2026-12-01T00:00:00Z", "project_names": {}, "runtimes": [],
        "projects": [{"project_id": PROJECT_ID, "mode": "notify",
                      "runtime": "claude_code", "repo_path_hash": null}],
    });
    std::fs::write(dir.join(format!("{hub}.json")), registration.to_string()).unwrap();
    let after = wait_for("runner_heartbeat", 25);
    let _ = child.kill();
    let _ = child.wait();
    assert!(opened, "the pane did not start");
    assert!(!before, "a heartbeat without a registration");
    assert!(after, "no heartbeat after the registration");
}
