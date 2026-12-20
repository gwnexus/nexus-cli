//! `secrets/nexus.enc.env`: decrypted by `nexus run` only, in memory, and
//! never replaced by `.env.nexus.local`. `sops` is a stand-in here.
#![cfg(unix)]

mod common;
use common::*;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;

const ENC: &str =
    "SENTRY_ACCESS_TOKEN=ENC[a]\nEDITOR_HOOK=ENC[e]\nMYAPP_KEY=ENC[b]\nANTHROPIC_BASE_URL=ENC[c]\n\
    NEXUS_PROJECT_TOKEN=ENC[d]\nsops_age__list_0__map_enc=x\n\
    sops_age__list_0__map_recipient=age1tagpq1abc\nsops_mac=ENC[m]\nsops_version=3.13.3\n";

struct Case {
    api: MockApi,
    ws: Workspace,
    path: String,
}

impl Case {
    fn new() -> Self {
        Self::with(Some("sops"))
    }

    fn backend(env_secrets: Option<&'static str>) -> Backend {
        Backend {
            env_secrets,
            start_gate: Some(
                json!({"blocked": false, "path": "direct_provider", "reason": null,
                "decided_at": "2026-12-20T00:00:00Z"}),
            ),
            ..Backend::default()
        }
    }

    fn with(env_secrets: Option<&'static str>) -> Self {
        let (api, ws) = setup(&Self::backend(env_secrets));
        ws.nexus(&api, &["pull", "--trust"]).assert_ok();
        let config = ws.read(".nexus/config.toml");
        ws.write(
            ".nexus/config.toml",
            &format!("{config}\n[env]\nallow = [\"MYAPP_*\"]\n"),
        );
        ws.write("secrets/nexus.enc.env", ENC);
        ws.write(
            ".env.nexus.local",
            "MYAPP_KEY=stale-value\nMYAPP_OLD=stale-value\n",
        );
        ws.git(&["add", "secrets/nexus.enc.env"]);
        let path = format!(
            "{}:{}",
            ws.home.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        let case = Self { api, ws, path };
        case.program("agent", "env > \"$HOME/agent.env\"");
        case.sops("3.13.3", "printf 'SENTRY_ACCESS_TOKEN=clear-one\\nMYAPP_KEY=clear-two\\nANTHROPIC_BASE_URL=https://clear-three\\nNEXUS_PROJECT_TOKEN=clear-four\\n'");
        case
    }

    fn program(&self, name: &str, body: &str) {
        let dir = self.ws.home.join("bin");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn sops(&self, version: &str, decrypt: &str) {
        self.program(
            "sops",
            &format!(
                "if [ \"$1\" = --version ]; then echo 'sops {version}'; exit 0; fi\n\
                 echo \"$* key=$SOPS_AGE_KEY_FILE\" >> \"$HOME/sops.calls\"\n{decrypt}"
            ),
        );
    }

    fn nexus(&self, args: &[&str]) -> Run {
        self.ws.nexus_env(
            &self.api,
            args,
            &[("PATH", &self.path), ("NEXUS_PRIVATE_TOKEN", "test-token")],
        )
    }

    fn start(&self) -> Run {
        self.nexus(&["run", "--tool", "agent", "--skip-checks"])
    }

    fn home(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.ws.home.join(name)).ok()
    }

    fn assert_refused(&self, why: &str) {
        let out = self.start();
        assert!(!out.ok, "{}", out.all());
        out.assert_contains(why);
        assert!(!out.all().contains("clear-"), "{}", out.all());
        assert!(self.home("agent.env").is_none(), "started: {}", out.all());
    }
}

fn store(ws: &Workspace) -> String {
    let token = format!("nxs_proj_{}", "a".repeat(24));
    let dir = ws.home.join(".config/nexus");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("project-tokens.toml"),
        format!(
            "[projects.{PROJECT_ID}]\ntoken = \"{token}\"\ntoken_id = \"t1\"\nruntime_id = \"r\"\n"
        ),
    )
    .unwrap();
    token
}

#[test]
fn run_decrypts_once_and_exports_the_allowed_values() {
    let c = Case::new();
    let token = store(&c.ws);
    let keys = c.ws.home.join(".config/sops/age/keys.txt");
    std::fs::create_dir_all(keys.parent().unwrap()).unwrap();
    std::fs::write(&keys, "x").unwrap();

    let out = c.start();
    let env = c
        .home("agent.env")
        .unwrap_or_else(|| panic!("{}", out.all()));
    let has = |line: &str| env.lines().any(|l| l == line);
    assert!(has("SENTRY_ACCESS_TOKEN=clear-one"), "{env}");
    assert!(has("MYAPP_KEY=clear-two"), "{env}");
    // The token comes from the store, the model endpoint from neither file.
    assert!(has(&format!("NEXUS_PROJECT_TOKEN={token}")), "{env}");
    assert!(!env.contains("ANTHROPIC_BASE_URL"), "{env}");
    assert!(!env.contains("stale-value"), "{env}");
    assert!(!env.contains("SOPS_AGE_KEY_FILE"), "{env}");
    // The allow-list is enforced for this file.
    out.assert_contains("EDITOR_HOOK");
    assert!(!env.contains("EDITOR_HOOK"), "{env}");
    for hidden in ["clear-", &token] {
        assert!(!out.all().contains(hidden), "{}", out.all());
    }
    let calls = c.home("sops.calls").unwrap();
    assert_eq!(calls.lines().count(), 1, "{calls}");
    assert!(
        calls.contains(&format!("key={}", keys.display())),
        "{calls}"
    );
    for file in [walk(&c.ws.dir), walk(&c.ws.home.join(".config"))].concat() {
        let text = std::fs::read(&file).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&text).contains("clear-"),
            "{}",
            file.display()
        );
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.file_type().unwrap().is_dir() {
            out.extend(walk(&e.path()));
        } else {
            out.push(e.path());
        }
    }
    out
}

#[test]
fn run_stops_when_the_file_cannot_be_used() {
    let c = Case::new();
    c.sops("3.13.3", "echo 'no key' >&2; exit 128");
    c.assert_refused("could not decrypt");
    // Half an answer of sops is not used either.
    c.sops("3.13.3", "echo SENTRY_ACCESS_TOKEN=clear-one");
    c.assert_refused("has no MYAPP_KEY");
    c.sops("3.9.0", "echo SENTRY_ACCESS_TOKEN=clear-one");
    c.assert_refused("found 3.9.0");

    std::fs::remove_file(c.ws.home.join("sops.calls")).unwrap();
    c.sops("3.13.3", "echo SENTRY_ACCESS_TOKEN=clear-one");
    c.ws.write(
        "secrets/nexus.enc.env",
        &format!("{ENC}sops_hc_vault__list_0__map_vault_address=https://x\n"),
    );
    c.assert_refused("only age recipients");
    c.ws.write("secrets/nexus.enc.env", "SENTRY_ACCESS_TOKEN=plain\n");
    c.assert_refused("not encrypted");
    let file = c.ws.path("secrets/nexus.enc.env");
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("gone", &file).unwrap();
    c.assert_refused("not a regular file");
    std::fs::remove_file(&file).unwrap();
    c.assert_refused("there is no secrets/nexus.enc.env");
    assert!(c.home("sops.calls").is_none(), "sops saw a refused file");
}

#[test]
fn other_commands_only_read_the_names() {
    let c = Case::new();
    for args in [&["run", "--dry-run", "--json"][..], &["status", "--json"]] {
        let out = c.nexus(args);
        let v: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(out.code, Some(0), "{}", out.all());
        assert_eq!(v["encrypted_env"]["file"], "secrets/nexus.enc.env");
        assert_eq!(v["encrypted_env"]["names"].as_array().unwrap().len(), 5);
        assert!(!out.all().contains("stale-value"));
    }
    c.nexus(&["status"]).assert_contains("values not checked");
    c.nexus(&["preflight", "--no-live"]);
    assert!(c.home("sops.calls").is_none(), "decrypted");
    // A file that run would refuse is a failed check.
    c.ws.write("secrets/nexus.enc.env", "A=plain\n");
    let out = c.nexus(&["run", "--dry-run", "--json"]);
    assert_eq!(out.code, Some(11), "{}", out.all());
}

/// A pushed file alone changes nothing: the project setting decides.
#[test]
fn other_projects_ignore_the_file() {
    for setting in [None, Some("plain")] {
        let c = Case::with(setting);
        let out = c.start();
        out.assert_contains("secrets/nexus.enc.env is not used");
        let env = c.home("agent.env").unwrap();
        assert!(env.contains("MYAPP_KEY=stale-value"), "{env}");
        assert!(!env.contains("clear-"), "{env}");
        c.nexus(&["status"]).assert_contains("is not used");
        // Without the file there is nothing to say about it.
        std::fs::remove_file(c.ws.path("secrets/nexus.enc.env")).unwrap();
        let out = c.start();
        assert!(!out.all().contains("nexus.enc.env"), "{}", out.all());
        assert!(c.home("sops.calls").is_none());
    }
    // A value of a later Nexus is not guessed.
    Case::with(Some("vault")).assert_refused("update the Nexus CLI");
}

/// Offline the last answer counts; a new answer replaces it.
#[test]
fn the_setting_is_recorded_for_offline_starts() {
    let c = Case::new();
    let offline = ["run", "--tool", "agent", "--skip-checks", "--no-db"];
    c.nexus(&offline);
    assert!(c.home("agent.env").unwrap().contains("clear-one"));
    // Relinking the same project keeps it.
    c.nexus(&["link", PROJECT_ID]);
    assert!(c
        .ws
        .read(".nexus/config.toml")
        .contains("env_secrets = \"sops\""));

    Case::backend(Some("plain")).install(&c.api);
    c.start();
    c.nexus(&offline);
    assert!(c.home("agent.env").unwrap().contains("stale-value"));
}

#[test]
fn project_link_keeps_the_token_in_the_store() {
    let c = Case::new();
    let token = format!("nxs_proj_{}", "b".repeat(24));
    c.api.route(
        "POST",
        &format!("/api/projects/{PROJECT_ID}/inference-tokens"),
        200,
        json!({"token": token, "token_id": "t2"}),
    );
    let before = c.ws.read(".env.nexus.local");
    c.nexus(&["project", "link"])
        .assert_ok()
        .assert_contains("stays in the token store");
    assert_eq!(c.ws.read(".env.nexus.local"), before);
    c.start();
    let env = c.home("agent.env").unwrap();
    assert!(
        env.contains(&format!("NEXUS_PROJECT_TOKEN={token}")),
        "{env}"
    );
}
