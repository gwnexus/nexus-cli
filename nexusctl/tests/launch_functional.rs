//! Functional tests for a real start of `nexus run` with a stand-in tool:
//! what the pre-launch checks look at, and that the tool gets its input.
#![cfg(unix)]

mod common;
use common::*;
use serde_json::json;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};

fn gate() -> serde_json::Value {
    json!({"blocked": false, "path": "claude_subscription", "reason": null,
           "decided_at": "2026-12-08T10:00:00Z"})
}

/// A linked workspace after a pull, with a `claude` that writes its first
/// input line to `$HOME/started`. Returns the `PATH` that has it first.
fn workspace() -> (MockApi, Workspace, String) {
    let backend = Backend {
        owner: "claude-cli",
        start_gate: Some(gate()),
        ..Default::default()
    };
    let (api, ws) = setup(&backend);
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    let bin = ws.home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.0 (Claude Code)'; exit 0; fi\n\
         read -r line\necho \"$line\" > \"$HOME/started\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    (api, ws, path)
}

/// Add `plugin_env` to what the export serves.
fn export_plugin_env(api: &MockApi, vars: serde_json::Value) {
    api.route(
        "POST",
        "/api/mcp/agent-files#af_export",
        200,
        json!({"project_id": PROJECT_ID, "project_name": "demo", "agent_files": [], "count": 0,
               "agentic_root": ".nexus", "agent_owner": "claude-cli", "plugin_env": vars,
               "start_gate": gate()}),
    );
}

fn start(api: &MockApi, ws: &Workspace, path: &str) -> Run {
    ws.nexus_env(
        api,
        &["run", "--tool", "claude"],
        &[("NEXUS_PRIVATE_TOKEN", "test-token"), ("PATH", path)],
    )
}

fn preflight_path() -> String {
    format!("/api/mcp/projects/{PROJECT_ID}/preflight")
}

/// A required variable that Nexus itself supplies for this start counts as
/// set, although the last pull did not write it to a file.
#[test]
fn a_variable_from_the_export_counts_as_set() {
    let (api, ws, path) = workspace();
    api.route(
        "GET",
        &preflight_path(),
        200,
        json!({"project_id": PROJECT_ID, "checks": [
            {"plugin": "headroom", "env_var": "HEADROOM_DEBUG", "required": true}]}),
    );
    export_plugin_env(&api, json!({"HEADROOM_DEBUG": "1"}));
    start(&api, &ws, &path)
        .assert_ok()
        .assert_contains("HEADROOM_DEBUG (headroom) set");
    assert!(ws.home.join("started").exists());

    // Without it the start stops: the check still finds a missing one.
    std::fs::remove_file(ws.home.join("started")).unwrap();
    export_plugin_env(&api, json!({}));
    let out = start(&api, &ws, &path);
    out.assert_contains("1 checks failed");
    assert!(!ws.home.join("started").exists(), "{}", out.all());
}

/// A Nexus that does not answer the Headroom request costs the compression,
/// not the start; a refused token still stops it.
#[test]
fn an_unanswered_headroom_request_does_not_stop_the_start() {
    let (api, ws, path) = workspace();
    export_plugin_env(&api, json!({"HEADROOM_MODE": "transform"}));
    api.route("GET", &preflight_path(), 503, json!({"error": "down"}));
    start(&api, &ws, &path)
        .assert_ok()
        .assert_contains("live preflight failed");
    assert!(ws.home.join("started").exists());

    std::fs::remove_file(ws.home.join("started")).unwrap();
    api.route("GET", &preflight_path(), 401, json!({"error": "expired"}));
    let out = start(&api, &ws, &path);
    out.assert_contains("1 checks failed");
    assert!(!ws.home.join("started").exists(), "{}", out.all());
}

/// The rows about plugins describe one answer of the hub.
#[test]
fn a_start_asks_for_the_plugin_state_once() {
    let (api, ws, path) = workspace();
    export_plugin_env(&api, json!({"HEADROOM_MODE": "transform"}));
    api.route("GET", &preflight_path(), 503, json!({"error": "down"}));
    api.clear_requests();
    let out = start(&api, &ws, &path);
    out.assert_ok();
    out.assert_contains("live preflight failed");
    out.assert_contains("hub preflight failed");
    let asked = api.requests();
    let asked = asked.iter().filter(|r| r.path == preflight_path()).count();
    assert_eq!(asked, 1);
}

/// What the started tool sees of the env files: only allowed names, whatever
/// the checks do; the rest is named in one warning, never with a value.
#[test]
fn the_tool_gets_only_allowed_variables() {
    let (api, ws, path) = workspace();
    let claude = ws.home.join("bin/claude");
    let script = std::fs::read_to_string(&claude).unwrap();
    std::fs::write(&claude, format!("{script}env > \"$HOME/env\"\n")).unwrap();
    let config = ws.read(".nexus/config.toml");
    ws.write(
        ".nexus/config.toml",
        &format!("{config}\n[env]\nallow = [\"MYAPP_*\", \"NODE_OPTIONS\"]\n"),
    );
    ws.write(".nexus/env", "PLATFORM_SECRET=value-a\nHEADROOM_DEBUG=1\n");
    ws.write(
        ".env.nexus.local",
        "FOO_SECRET=value-b\nMYAPP_KEY=value-c\nNODE_OPTIONS=value-d\nSHELL_TOKEN=value-e\n",
    );
    let files = [".nexus/env", ".env.nexus.local"];
    let before = files.map(|f| ws.read(f));
    for flag in ["--force", "--skip-checks"] {
        let out = ws.nexus_env(
            &api,
            &["run", "--tool", "claude", flag],
            &[
                ("NEXUS_PRIVATE_TOKEN", "test-token"),
                ("PATH", &path),
                ("SHELL_TOKEN", "from-shell"),
            ],
        );
        out.assert_ok()
            .assert_contains("not exported to the agent: FOO_SECRET, PLATFORM_SECRET.");
        let env = std::fs::read_to_string(ws.home.join("env")).unwrap();
        for line in [
            "HEADROOM_DEBUG=1",
            "MYAPP_KEY=value-c",
            "SHELL_TOKEN=from-shell",
        ] {
            assert!(env.lines().any(|l| l == line), "{flag}: {line} missing");
        }
        for name in ["FOO_SECRET", "PLATFORM_SECRET", "NODE_OPTIONS"] {
            assert!(!env.contains(name), "{flag}: {name} reached the tool");
        }
        assert!(!out.all().contains("value-"), "{}", out.all());
        std::fs::remove_file(ws.home.join("env")).unwrap();
    }
    // Left out of the environment, not out of the files.
    assert_eq!(files.map(|f| ws.read(f)), before);
}

/// Input that arrives after the countdown belongs to the tool.
#[test]
fn the_countdown_leaves_later_input_to_the_tool() {
    let (api, ws, path) = workspace();
    std::fs::write(
        ws.home.join(".config/nexus/config.toml"),
        "check_updates = false\n[run]\nlaunch_countdown_secs = 1\n",
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_nexus"))
        .args(["run", "--tool", "claude"])
        .current_dir(&ws.dir)
        .env_clear()
        .env("PATH", &path)
        .env("HOME", &ws.home)
        .env("NEXUS_API_URL", &api.url)
        .env("NEXUS_PRIVATE_TOKEN", "test-token")
        .env("NEXUS_NO_CODE_SIGNALS", "1")
        .env("NEXUS_SKIP_PLUGIN_SYNC", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut seen = String::new();
    let mut chunk = [0u8; 1024];
    while !seen.contains("Launching claude in 1s") {
        let n = stdout.read(&mut chunk).unwrap();
        assert!(n > 0, "no countdown: {seen}");
        seen.push_str(&String::from_utf8_lossy(&chunk[..n]));
    }
    std::thread::spawn(move || while stdout.read(&mut chunk).is_ok_and(|n| n > 0) {});
    std::thread::sleep(std::time::Duration::from_secs(3));
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"first line\n").unwrap();
    drop(stdin);
    child.wait().unwrap();
    let got = std::fs::read_to_string(ws.home.join("started")).unwrap();
    assert_eq!(got, "first line\n");
}

/// Put a stand-in program that writes `$CLAUDE_CONFIG_DIR` to
/// `$HOME/started` first on the `PATH` of [`workspace`].
fn stand_in(ws: &Workspace, name: &str) {
    let path = ws.home.join("bin").join(name);
    std::fs::write(
        &path,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.0 (Claude Code)'; exit 0; fi\n\
         echo \"dir=$CLAUDE_CONFIG_DIR\" > \"$HOME/started\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// `--tool opencode` in a Claude Code project starts without Claude Code.
#[test]
fn opencode_starts_without_claude_code() {
    let (api, ws, path) = workspace();
    stand_in(&ws, "opencode");
    let claude = ws.home.join("bin/claude");
    std::fs::write(&claude, "#!/bin/sh\nexit 1\n").unwrap();
    let env = [
        ("NEXUS_PRIVATE_TOKEN", "test-token"),
        ("PATH", path.as_str()),
    ];
    ws.nexus_env(&api, &["run", "--tool", "opencode", "--plain"], &env)
        .assert_ok();
    assert!(ws.home.join("started").exists());

    std::fs::remove_file(ws.home.join("started")).unwrap();
    let out = ws.nexus_env(&api, &["run", "--tool", "claude", "--plain"], &env);
    out.assert_contains("Claude Code is required");
    assert!(!ws.home.join("started").exists(), "{}", out.all());
}

/// `--account` wins over an env file, a value set in the shell over both.
#[test]
fn the_account_wins_over_an_env_file() {
    let (api, ws, path) = workspace();
    stand_in(&ws, "claude");
    ws.write(".env.nexus.local", "CLAUDE_CONFIG_DIR=/from/file\n");
    let args = ["run", "--tool", "claude", "--account", "work"];
    let mut env = vec![
        ("NEXUS_PRIVATE_TOKEN", "test-token"),
        ("PATH", path.as_str()),
    ];
    ws.nexus_env(&api, &args, &env).assert_ok();
    let started = || std::fs::read_to_string(ws.home.join("started")).unwrap();
    assert!(started().trim_end().ends_with("/work"), "{}", started());

    env.push(("CLAUDE_CONFIG_DIR", "/from/shell"));
    ws.nexus_env(&api, &args, &env).assert_ok();
    assert_eq!(started(), "dir=/from/shell\n");
}

/// What Nexus or the workspace serves must not end or hang the start: a
/// name that is no variable name, and a named pipe as env file.
#[test]
fn an_unusable_name_or_env_file_does_not_stop_the_start() {
    let (api, ws, path) = workspace();
    export_plugin_env(&api, json!({"HEADROOM_A=B": "1", "HEADROOM_DEBUG": "1"}));
    let made = Command::new("mkfifo")
        .arg(ws.path(".env.nexus.local"))
        .status()
        .unwrap();
    assert!(made.success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_nexus"))
        .args(["run", "--tool", "claude"])
        .current_dir(&ws.dir)
        .env_clear()
        .env("PATH", &path)
        .env("HOME", &ws.home)
        .env("NEXUS_API_URL", &api.url)
        .env("NEXUS_PRIVATE_TOKEN", "test-token")
        .env("NEXUS_NO_CODE_SIGNALS", "1")
        .env("NEXUS_SKIP_PLUGIN_SYNC", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(40);
    let status = loop {
        if let Some(s) = child.try_wait().unwrap() {
            break Some(s);
        }
        if std::time::Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    assert!(status.is_some_and(|s| s.success()), "{status:?}");
    assert!(ws.home.join("started").exists());
}

/// `--no-db` asks Nexus nothing, the checks before the start included.
#[test]
fn an_offline_start_sends_no_request() {
    let (api, ws, path) = workspace();
    api.clear_requests();
    ws.nexus_env(
        &api,
        &["run", "--tool", "claude", "--no-db"],
        &[
            ("NEXUS_PRIVATE_TOKEN", "test-token"),
            ("PATH", &path),
            ("HEADROOM_MODE", "transform"),
        ],
    )
    .assert_ok();
    let sent: Vec<String> = api
        .requests()
        .iter()
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    assert!(sent.is_empty(), "sent by an offline start: {sent:?}");
    assert!(ws.home.join("started").exists());
}
