//! Functional tests for the commands that work on a pulled workspace:
//! `push`, `status`, `reset`, `stash` and `deinit`. The real binary runs
//! against a fake backend in a temporary git workspace.

mod common;
use common::*;

const SETUP: &str = "scripts/devbox/setup.sh";
const CHECK: &str = "scripts/devbox/check.sh";

fn pulled() -> (MockApi, Workspace) {
    let (api, ws) = setup(&full_backend());
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    api.clear_requests();
    (api, ws)
}

/// Nothing changed locally: push sends nothing.
#[test]
fn push_without_changes_sends_nothing() {
    let (api, ws) = pulled();
    ws.nexus(&api, &["push"]).assert_ok();
    assert!(api.pushes().is_empty(), "pushed without local changes");
}

/// A local edit is pushed as a new fork that carries the edit and keeps
/// the untouched fork files.
#[test]
fn push_sends_the_edit_and_keeps_the_rest() {
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    ws.nexus(&api, &["push"]).assert_ok();
    let pushes = api.pushes();
    assert_eq!(pushes.len(), 1, "expected one push");
    // Script paths are relative to `scripts/devbox/`.
    let files = &pushes[0]["script_files"];
    assert_eq!(files["setup.sh"], "#!/bin/sh\necho mine\n");
    assert_eq!(
        files["check.sh"], "#!/bin/sh\necho check\n",
        "untouched file missing"
    );
    assert!(pushes[0]["devbox_json"].is_object(), "devbox.json missing");
}

/// `--dry-run` shows the plan and sends nothing.
#[test]
fn push_dry_run_sends_nothing() {
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    ws.nexus(&api, &["push", "--dry-run"]).assert_ok();
    assert!(api.pushes().is_empty());
}

/// A workspace file that cannot be read stops the push before anything is
/// sent, instead of publishing a fork without it.
#[cfg(unix)]
#[test]
fn push_stops_on_an_unreadable_file() {
    use std::os::unix::fs::PermissionsExt;
    if is_root() {
        return;
    }
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    std::fs::set_permissions(ws.path(CHECK), std::fs::Permissions::from_mode(0o000)).unwrap();
    let run = ws.nexus(&api, &["push"]);
    std::fs::set_permissions(ws.path(CHECK), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!run.ok, "push went on:\n{}", run.all());
    assert!(api.pushes().is_empty(), "an incomplete fork was pushed");
}

/// A sync manifest that cannot be parsed never leads to a push (without
/// records nothing is known to be a local edit) and is never reset.
#[test]
fn push_never_pushes_past_a_broken_sync_manifest() {
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    ws.write(".nexus/sync-manifest.json", "{ broken");
    let _ = ws.nexus(&api, &["push"]);
    assert!(api.pushes().is_empty());
    assert_eq!(ws.read(".nexus/sync-manifest.json"), "{ broken");
}

/// `status` tells a clean workspace (exit 0) from pending changes (exit
/// non-zero, the file listed) and does not write.
#[test]
fn status_reports_local_edits_without_writing() {
    // A start gate that allows the start, so only the files decide.
    let (api, ws) = setup(&Backend {
        start_gate: Some(serde_json::json!({"blocked": false, "path": "direct_provider"})),
        ..full_backend()
    });
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    ws.nexus(&api, &["status"])
        .assert_ok()
        .assert_contains("Workspace is clean");
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    let before = snapshot(&ws);
    let run = ws.nexus(&api, &["status"]);
    assert_eq!(
        run.code,
        Some(11),
        "pending change not signalled by the exit code"
    );
    run.assert_contains(SETUP).assert_contains("MODIFIED");
    assert_eq!(snapshot(&ws), before, "status changed the workspace");
}

/// `reset` brings a locally edited file back to the backend version.
#[test]
fn reset_restores_the_backend_version() {
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    ws.nexus(&api, &["reset", SETUP, "-y"]).assert_ok();
    assert_eq!(ws.read(SETUP), "#!/bin/sh\necho setup\n");
    assert!(api.pushes().is_empty());
}

/// The documented flow: `stash` saves a local edit, `pull --force` takes
/// the backend version, `stash pop` brings the edit back.
#[test]
fn stash_round_trip() {
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    ws.nexus(&api, &["stash", "-y"]).assert_ok();
    let mut next = full_backend();
    next.scripts[0].1 = "#!/bin/sh\necho v2\n".into();
    next.install(&api);
    ws.nexus(&api, &["pull", "--trust", "--force"]).assert_ok();
    assert_eq!(ws.read(SETUP), "#!/bin/sh\necho v2\n");
    ws.nexus(&api, &["stash", "pop", "-y"]).assert_ok();
    assert_eq!(ws.read(SETUP), "#!/bin/sh\necho mine\n");
}

/// `deinit` removes what Nexus wrote and keeps what the operator wrote or
/// edited.
#[test]
fn deinit_removes_only_what_nexus_owns() {
    let (api, ws) = pulled();
    ws.write("README.md", "# my project\n");
    ws.write(".nexus/AGENTS.md", "# my edited agents\n");
    ws.write(".nexus/notes.md", "my notes\n");
    let mut doc: serde_json::Value = serde_json::from_str(&ws.read("opencode.json")).unwrap();
    doc["mcp"]["mine"] = serde_json::json!({"type": "local", "command": ["x"]});
    ws.write(
        "opencode.json",
        &serde_json::to_string_pretty(&doc).unwrap(),
    );

    ws.nexus(&api, &["deinit", "--force"]).assert_ok();

    assert_eq!(ws.read("README.md"), "# my project\n");
    assert_eq!(ws.read(".nexus/AGENTS.md"), "# my edited agents\n");
    let doc: serde_json::Value = serde_json::from_str(&ws.read("opencode.json")).unwrap();
    assert!(doc["mcp"]["mine"].is_object(), "operator server removed");
    assert!(doc["mcp"].get("nexus").is_none(), "Nexus server stayed");
    for gone in [
        ".nexus/skills/s0/SKILL.md",
        ".nexus/directives.md",
        ".nexus/TASKS.md",
        ".nexus/generated",
        ".nexus/sync-manifest.json",
    ] {
        assert!(!ws.exists(gone), "{gone} stayed");
    }
    assert!(ws.exists(".nexus/config.toml"), "project binding removed");
    assert!(ws.exists(".nexus/notes.md"), "operator file removed");
    // Nothing left to do: a second run changes nothing.
    let before = snapshot(&ws);
    ws.nexus(&api, &["deinit", "--force"]).assert_ok();
    assert_eq!(snapshot(&ws), before);
}

/// Files of the operator next to Nexus files stay with their directory, and
/// a directory without any Nexus file is no error.
#[test]
fn deinit_keeps_operator_files_and_accepts_an_empty_directory() {
    let (api, ws) = pulled();
    ws.write(".opencode/custom.txt", "mine\n");
    ws.write(".env.local", "MODE=mine\n");
    ws.nexus(&api, &["deinit", "--force"]).assert_ok();
    assert_eq!(ws.read(".opencode/custom.txt"), "mine\n");
    assert_eq!(ws.read(".env.local"), "MODE=mine\n");
    assert!(ws.exists(".git"));

    let empty = tempfile::tempdir().unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_nexus"))
        .args(["deinit", "--force"])
        .current_dir(empty.path())
        .env("HOME", &ws.home)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(unix)]
fn is_root() -> bool {
    extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: geteuid has no preconditions.
    unsafe { geteuid() == 0 }
}

/// While another command holds the workspace lock, the commands that
/// change files or records stop without writing; a dry run still runs.
#[cfg(unix)]
#[test]
fn workspace_writers_wait_for_the_workspace_lock() {
    use std::os::unix::io::AsRawFd;
    let (api, ws) = pulled();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    ws.write(".nexus/AGENTS.md", "# my edited agents\n");
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(ws.path(".nexus/pull.lock"))
        .unwrap();
    // SAFETY: the descriptor belongs to `lock`, which outlives the calls.
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let before = snapshot(&ws);
    for args in [
        &["reset", SETUP][..],
        &["push"][..],
        // Only an agent file: no workspace push follows.
        &["push", ".nexus/AGENTS.md"][..],
        &["stash", "save"][..],
        &["pull", "--trust"][..],
    ] {
        let run = ws.nexus(&api, args);
        assert!(!run.ok, "{args:?} ran under the lock:\n{}", run.all());
        assert!(
            run.all().contains("is changing this workspace"),
            "{args:?}:\n{}",
            run.all()
        );
    }
    assert_eq!(snapshot(&ws), before, "a locked command wrote");
    // Exports may be read before the lock; nothing is pushed.
    assert!(api.pushes().is_empty(), "a locked push was sent");
    assert!(
        !api.writes().iter().any(|r| r.body.contains("\"af_sync\"")),
        "a locked agent file push was sent"
    );
    ws.nexus(&api, &["push", "--dry-run"]).assert_ok();

    drop(lock);
    ws.nexus(&api, &["reset", SETUP, "-y"]).assert_ok();
    assert_eq!(ws.read(SETUP), "#!/bin/sh\necho setup\n");
}

// -- Fork base: a push is checked against the fork of the last pull ---------

const BASE: &str = ".nexus/workspace-base.json";

/// A backend with the push check, pulled.
fn pulled_with_revision() -> (MockApi, Workspace, Backend) {
    let backend = Backend {
        fork: Some(("fork-1", "rev-1")),
        ..full_backend()
    };
    let (api, ws) = setup(&backend);
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    api.clear_requests();
    (api, ws, backend)
}

fn pushed_answer(fork_id: &str, revision: &str, upstream_changed: bool) -> serde_json::Value {
    serde_json::json!({"action": "ws_push", "project_id": PROJECT_ID, "fork_id": fork_id,
        "fork_name": "pushed", "version": 2, "previous_fork_id": "fork-1",
        "previous_fork_name": "first", "files_pushed": [],
        "content_revision": revision, "upstream_changed": upstream_changed})
}

/// Push after pull: the pulled fork is sent as base, the new fork becomes
/// the base, so a second push without a pull sends that one.
#[test]
fn push_sends_the_pulled_base_and_records_the_new_one() {
    let (api, ws, mut backend) = pulled_with_revision();
    assert!(ws.read(BASE).contains("rev-1"));
    // Kept out of git.
    assert!(ws.read(".git/info/exclude").contains(BASE));

    api.route(
        "POST",
        "/api/mcp/agent-files#ws_push",
        200,
        pushed_answer("fork-2", "rev-2", true),
    );
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    let run = ws.nexus(&api, &["push"]);
    run.assert_ok();
    let pushes = api.pushes();
    assert_eq!(pushes[0]["base_fork_id"], "fork-1");
    assert_eq!(pushes[0]["base_revision"], "rev-1");
    assert!(pushes[0].get("force").is_none());
    assert!(run.all().contains("review it in the hub"), "{}", run.all());

    // The hub now serves the pushed fork; a second push without a pull.
    backend.fork = Some(("fork-2", "rev-2"));
    backend.scripts[0].1 = "#!/bin/sh\necho mine\n".into();
    backend.install(&api);
    api.route(
        "POST",
        "/api/mcp/agent-files#ws_push",
        200,
        pushed_answer("fork-3", "rev-3", false),
    );
    api.clear_requests();
    ws.write(SETUP, "#!/bin/sh\necho again\n");
    ws.nexus(&api, &["push"]).assert_ok();
    let pushes = api.pushes();
    assert_eq!(pushes[0]["base_fork_id"], "fork-2");
    assert_eq!(pushes[0]["base_revision"], "rev-2");
    assert!(ws.read(BASE).contains("rev-3"));
}

/// The fork changed since the pull (here: pushed from another machine):
/// the refusal names the active fork and how it changed, nothing is
/// retried and the base stays; `--force` replaces it.
#[test]
fn push_refused_when_the_fork_changed_and_forced_through() {
    let (api, ws, _) = pulled_with_revision();
    api.route(
        "POST",
        "/api/mcp/agent-files#ws_push",
        409,
        serde_json::json!({"error": "The workspace fork changed since your last nexus pull",
            "code": "workspace_fork_changed",
            "active": {"fork_id": "fork-b", "fork_name": "from-b",
                       "updated_at": "2026-12-04T09:00:00Z",
                       "pushed_at": "2026-12-04T09:00:00Z"}}),
    );
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    let run = ws.nexus(&api, &["push"]);
    assert!(!run.ok, "push went on:\n{}", run.all());
    let out = run.all();
    assert!(out.contains("from-b"), "{out}");
    assert!(out.contains("pushed from another machine"), "{out}");
    assert!(out.contains("nexus push --force"), "{out}");
    assert_eq!(api.pushes().len(), 1, "retried");
    assert!(ws.read(BASE).contains("rev-1"));

    // `--force` (non-interactive here: no prompt) sends the override.
    api.route(
        "POST",
        "/api/mcp/agent-files#ws_push",
        200,
        pushed_answer("fork-2", "rev-2", false),
    );
    api.clear_requests();
    ws.nexus(&api, &["push", "--force"]).assert_ok();
    assert_eq!(api.pushes()[0]["force"], true);
    assert!(ws.read(BASE).contains("rev-2"));
}

/// A hub edit after the pull: the refusal says so (no `pushed_at`).
#[test]
fn push_refused_after_a_hub_edit_names_the_hub() {
    let (api, ws, _) = pulled_with_revision();
    api.route(
        "POST",
        "/api/mcp/agent-files#ws_push",
        409,
        serde_json::json!({"error": "changed", "code": "workspace_fork_changed",
            "active": {"fork_id": "fork-1", "fork_name": "first",
                       "updated_at": "2026-12-04T09:00:00Z", "pushed_at": null}}),
    );
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    let run = ws.nexus(&api, &["push"]);
    assert!(!run.ok);
    assert!(
        run.all()
            .contains("changed in the hub at 2026-12-04T09:00:00Z"),
        "{}",
        run.all()
    );
}

/// A backend without revisions (older hub): no base is recorded or sent,
/// and the push works as before.
#[test]
fn push_without_revisions_sends_no_base() {
    let (api, ws) = pulled();
    assert!(!ws.exists(BASE));
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    let run = ws.nexus(&api, &["push"]);
    run.assert_ok();
    let pushes = api.pushes();
    assert!(pushes[0].get("base_fork_id").is_none());
    assert!(
        !run.all().contains("No pulled fork recorded"),
        "{}",
        run.all()
    );
}

/// Pulled by an older nexus (no base recorded) against a hub with the
/// check: the push goes without a base and says so in one line.
#[test]
fn push_without_a_recorded_base_says_so() {
    let (api, ws, _) = pulled_with_revision();
    std::fs::remove_file(ws.path(BASE)).unwrap();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    let run = ws.nexus(&api, &["push"]);
    run.assert_ok();
    assert!(api.pushes()[0].get("base_fork_id").is_none());
    assert!(
        run.all().contains("No pulled fork recorded"),
        "{}",
        run.all()
    );
}

/// A pull that keeps a local edit of a file the fork changed does not
/// advance the base: the next push is still refused by the hub, and
/// `--force` does not settle the local conflict.
#[test]
fn pull_keeping_a_changed_file_keeps_the_base() {
    let (api, ws, mut backend) = pulled_with_revision();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    backend.fork = Some(("fork-1", "rev-2"));
    backend.scripts[0].1 = "#!/bin/sh\necho hub\n".into();
    // A file the fork changed and nobody edited locally is still taken.
    backend.scripts[1].1 = "#!/bin/sh\necho check2\n".into();
    backend.install(&api);
    let run = ws.nexus(&api, &["pull", "--trust"]);
    run.assert_ok();
    assert!(run.all().contains("kept a local version"), "{}", run.all());
    assert!(ws.read(BASE).contains("rev-1"));
    assert_eq!(ws.read(SETUP), "#!/bin/sh\necho mine\n");

    let run = ws.nexus(&api, &["push", "--force"]);
    assert!(!run.ok, "{}", run.all());
    assert!(
        run.all().contains("--force does not apply"),
        "{}",
        run.all()
    );
    assert!(api.pushes().is_empty());
    // Also next to another local change.
    ws.write(CHECK, "#!/bin/sh\necho local check\n");
    let run = ws.nexus(&api, &["push", "--force"]);
    assert!(!run.ok, "{}", run.all());
    assert!(
        run.all().contains("--force does not apply"),
        "{}",
        run.all()
    );
    assert!(api.pushes().is_empty());
}

/// Without a hub-side change of the edited file, the pull advances the base.
#[test]
fn pull_with_only_local_edits_advances_the_base() {
    let (api, ws, mut backend) = pulled_with_revision();
    ws.write(SETUP, "#!/bin/sh\necho mine\n");
    backend.fork = Some(("fork-1", "rev-2"));
    backend.scripts[1].1 = "#!/bin/sh\necho check2\n".into();
    backend.install(&api);
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    assert!(ws.read(BASE).contains("rev-2"));
}

/// Linking the workspace to another project removes the old project's token
/// from `.env.nexus.local`; a token the store does not know stays.
#[test]
fn relinking_drops_the_old_project_token() {
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    let old = format!("nxs_proj_{}", "a".repeat(24));
    let manual = format!("nxs_proj_{}", "b".repeat(24));
    let (api, ws) = setup(&Backend::default());
    api.route(
        "GET",
        &format!("/api/mcp/projects/{OTHER}"),
        200,
        serde_json::json!({"project": {"id": OTHER, "name": "other", "slug": "other",
            "status": "active", "created_at": "2026-01-01T00:00:00Z"}}),
    );
    std::fs::write(
        ws.home.join(".config/nexus/project-tokens.toml"),
        format!(
            "[projects.{PROJECT_ID}]\ntoken = \"{old}\"\ntoken_id = \"t1\"\nruntime_id = \"rt\"\n"
        ),
    )
    .unwrap();
    let linked = ws.read(".nexus/config.toml");
    for cmd in [
        &["link", "--project-id", OTHER][..],
        &["init", "--force", "--project-id", OTHER],
    ] {
        for (token, kept) in [(&old, false), (&manual, true)] {
            ws.write(".nexus/config.toml", &linked);
            ws.write(
                ".env.nexus.local",
                &format!("KEEP=1\nexport NEXUS_PROJECT_TOKEN=\"{token}\"\n"),
            );
            let out = ws.nexus(&api, cmd);
            assert!(
                ws.read(".nexus/config.toml").contains(OTHER),
                "{}",
                out.all()
            );
            let env = ws.read(".env.nexus.local");
            assert!(env.contains("KEEP=1"), "{cmd:?}");
            assert_eq!(env.contains(token.as_str()), kept, "{cmd:?}: {}", out.all());
            out.assert_contains("nexus project link");
            assert!(!out.all().contains(token.as_str()), "token printed");
        }
    }
}

/// `nexus project link` to another project changes the workspace only when
/// the new token exists; a failure keeps the old link and its token.
#[test]
fn failed_project_link_keeps_the_old_link_and_token() {
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    let old = format!("nxs_proj_{}", "a".repeat(24));
    let new = format!("nxs_proj_{}", "b".repeat(24));
    let (api, ws) = setup(&Backend::default());
    api.route(
        "GET",
        &format!("/api/mcp/projects/{OTHER}"),
        200,
        serde_json::json!({"project": {"id": OTHER, "name": "other", "slug": "other",
            "status": "active", "created_at": "2026-01-01T00:00:00Z"}}),
    );
    let issue = format!("/api/projects/{OTHER}/inference-tokens");
    api.route("POST", &issue, 500, serde_json::json!({"error": "down"}));
    let env = format!("KEEP=1\nNEXUS_PROJECT_TOKEN={old}\n");
    ws.write(".env.nexus.local", &env);
    let linked = ws.read(".nexus/config.toml");
    let link = ["project", "link", "--project-id", OTHER];

    let unchanged = |out: &Run| {
        assert!(!out.ok, "{}", out.all());
        assert_eq!(ws.read(".nexus/config.toml"), linked, "{}", out.all());
        assert_eq!(ws.read(".env.nexus.local"), env);
    };
    unchanged(&ws.nexus(&api, &link));
    api.clear_requests();
    unchanged(&ws.nexus(&api, &[&link[..], &["--expires", "30y"]].concat()));
    assert!(
        api.writes().is_empty(),
        "token issued for a wrong --expires"
    );

    api.route(
        "POST",
        &issue,
        200,
        serde_json::json!({"token": new, "token_id": "t2"}),
    );
    ws.nexus(&api, &link).assert_ok();
    assert!(ws.read(".nexus/config.toml").contains(OTHER));
    assert_eq!(
        ws.read(".env.nexus.local"),
        format!("KEEP=1\nNEXUS_PROJECT_TOKEN={new}\n")
    );
}
