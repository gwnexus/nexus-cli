//! Functional tests for the review bot config: `nexus pull` keeps
//! `reviews.auto_review` of `.coderabbit.yaml` in step with the project's
//! review mode when the project manages the file, and leaves it alone
//! otherwise.

mod common;
use common::*;
use serde_json::json;

const EXISTING: &str = "\
# repository settings
reviews:
  profile: assertive
  auto_review:
    enabled: false
    drafts: false
    base_branches:
      - main
";

fn review(mode: &str, manage: Option<bool>) -> Backend {
    let mut pr = json!({"provider": "coderabbit", "mode": mode});
    if let Some(m) = manage {
        pr["manage_config"] = json!(m);
    }
    Backend {
        git_config: Some(json!({"pr_review": pr})),
        ..Default::default()
    }
}

#[test]
fn pull_sets_the_mode_and_keeps_other_keys() {
    let (api, ws) = setup(&review("release_merges", Some(true)));
    ws.write(".coderabbit.yaml", EXISTING);
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains(".coderabbit.yaml: reviews.auto_review updated");
    assert_eq!(
        ws.read(".coderabbit.yaml"),
        "\
# repository settings
reviews:
  profile: assertive
  auto_review:
    enabled: true
    labels: [\"review\"]
    drafts: false
    base_branches:
      - main
"
    );
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains(".coderabbit.yaml: unchanged");

    // The mode switches to on_request: disabled, labels dropped.
    review("on_request", Some(true)).install(&api);
    ws.nexus(&api, &["pull", "--trust"]).assert_ok();
    assert_eq!(ws.read(".coderabbit.yaml"), EXISTING);
}

#[test]
fn unmanaged_config_is_never_touched() {
    for backend in [
        review("all_prs", None),
        review("all_prs", Some(false)),
        Backend {
            git_config: Some(json!({"pr_review": {"provider": "none", "mode": "off",
                                                  "manage_config": true}})),
            ..Default::default()
        },
        Backend::default(),
    ] {
        let (api, ws) = setup(&backend);
        ws.write(".coderabbit.yaml", EXISTING);
        let out = ws.nexus(&api, &["pull", "--trust"]);
        out.assert_ok();
        assert!(!out.all().contains("auto_review"), "{}", out.all());
        assert_eq!(ws.read(".coderabbit.yaml"), EXISTING);
    }
}

#[test]
fn missing_config_is_created() {
    let (api, ws) = setup(&review("all_prs", Some(true)));
    ws.nexus(&api, &["pull", "--trust"])
        .assert_ok()
        .assert_contains(".coderabbit.yaml: created");
    let text = ws.read(".coderabbit.yaml");
    assert!(
        text.starts_with("# yaml-language-server: $schema="),
        "{text}"
    );
    assert!(text.ends_with(
        "reviews:\n  auto_review:\n    enabled: true\n    labels: [\"!skip-review\"]\n"
    ));
}
