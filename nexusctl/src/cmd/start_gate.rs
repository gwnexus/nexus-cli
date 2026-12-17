//! The backend's start gate (`af_export.start_gate`): an agent start on the
//! Nexus Gateway path needs a current, explicit answer from Nexus that the
//! project may start (a confirmed payer).
//!
//! Only an export answered in this run that carries `start_gate` can allow
//! a gateway start. The gate cached by the last pull or online run only
//! tells that a project is on another path (local or direct), which may
//! still start without Nexus.

use std::path::Path;

use nexus_core::api::{ExportWarning, NexusClient, StartGate};
use nexus_core::config;

/// Export warning codes the backend sends with a blocked gateway start.
const GATE_WARNING_CODES: &[&str] = &[
    "gateway_binding_open",
    "gateway_source_unusable",
    "gateway_start_unverified",
];

/// Where an operator lifts a block.
const FIX: &str = "Finish the gateway key binding in the project setup guide (Retry binding), \
or choose another execution path in the project settings; then run `nexus pull`.";

/// Where an operator lifts a block when the bound payer can no longer pay.
const FIX_SOURCE: &str = "Check the key that pays for this project in the project setup guide \
(verify it again or bind another key), or choose another execution path in the project \
settings; then run `nexus pull`.";

/// What this start learned from Nexus.
#[derive(Debug, Clone)]
pub(crate) enum Answer {
    /// The export answered in this run; `None`: it carries no start gate
    /// (a Nexus that does not report one yet).
    Fresh(Option<StartGate>, Vec<ExportWarning>),
    /// Nexus was not asked or did not answer (`--no-db`, offline, an error).
    NotAsked,
}

/// What starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    /// `nexus run`: the project's execution path decides.
    Session,
    /// `nexus actors run`: a local lane always runs on the gateway.
    Lane,
}

/// Why the backend blocks the start, for the operator.
fn reason_text(reason: Option<&str>) -> &'static str {
    match reason {
        Some("gateway_binding_open") => {
            "the Nexus Gateway key binding of this project is still open, so no payer is confirmed"
        }
        Some("setup_steps_unreadable") => {
            "Nexus could not read the project setup steps, so the gateway key binding is not confirmed"
        }
        Some("gateway_source_unusable") => {
            "the key that pays for this project on the Nexus Gateway can no longer pay, so no payer is confirmed"
        }
        _ => "Nexus blocks agent starts on the Nexus Gateway path for this project",
    }
}

/// How to lift the block for `reason`.
fn fix_text(reason: Option<&str>) -> &'static str {
    match reason {
        Some("gateway_source_unusable") => FIX_SOURCE,
        _ => FIX,
    }
}

/// The message for a gate that blocks a gateway start, `None` otherwise.
pub(crate) fn blocked_message(gate: &StartGate) -> Option<String> {
    let reason = gate.reason.as_deref();
    gate.blocks_gateway_start()
        .then(|| format!("{}. {}", reason_text(reason), fix_text(reason)))
}

/// The start gate as a check row: a block fails, an allowed start passes,
/// a missing gate or answer warns.
pub(crate) fn gate_check(answer: &Answer) -> super::preflight::CheckResult {
    use super::preflight::CheckResult;
    match answer {
        Answer::Fresh(Some(g), _) => match blocked_message(g) {
            Some(message) => CheckResult::Fail(format!("blocked: {message}")),
            None => CheckResult::Pass(format!(
                "allows a start on {}",
                g.path.as_deref().unwrap_or("an unknown path")
            )),
        },
        // `nexus run` clears the recorded gate on such an answer and then
        // refuses any start, so this is a refusal on every path.
        Answer::Fresh(None, _) => CheckResult::Fail(
            "this Nexus does not report a start gate, so nexus run refuses the start; update Nexus"
                .into(),
        ),
        Answer::NotAsked => CheckResult::Warn("Nexus was not asked".into()),
    }
}

/// The gate the last pull or online run recorded for the linked project
/// `project_id`; `None` when none is recorded, another project is linked, or
/// the config cannot be read.
pub(crate) fn cached(workspace: &Path, project_id: &str) -> Option<StartGate> {
    config::load_linked_project(Some(workspace))
        .ok()
        .flatten()
        .filter(|p| p.id == project_id)
        .and_then(|p| p.start_gate)
}

/// Ask Nexus through the agent-files export (`nexus actors run`; `nexus run`
/// reuses the export it fetches anyway).
pub(crate) async fn ask(client: Option<&NexusClient>, project_id: &str) -> Answer {
    let Some(client) = client else {
        return Answer::NotAsked;
    };
    match client.export_agent_files(project_id).await {
        Ok(export) => Answer::Fresh(
            export.start_gate,
            export.export_warnings.unwrap_or_default(),
        ),
        Err(_) => Answer::NotAsked,
    }
}

/// Record a fresh answer for the linked project: a gate is cached, an answer
/// without one clears the cache (it says nothing about the path).
///
/// A failed write refuses the start: the cache would keep a gate the answer
/// replaced. Until `.nexus/config.toml` can be written again, an offline
/// start still reads the last gate that could be recorded, and only a
/// project on another path can start from it.
pub(crate) fn record(workspace: &Path, project_id: &str, answer: &Answer) -> anyhow::Result<()> {
    if let Answer::Fresh(gate, _) = answer {
        if let Err(e) = config::update_start_gate(Some(workspace), project_id, gate.as_ref()) {
            anyhow::bail!(
                "agent start refused: the answer from Nexus could not be recorded in \
                 .nexus/config.toml ({e}), so a later start could use an older one; make the \
                 file writable and start again"
            );
        }
    }
    Ok(())
}

/// The backend's own message and hint for a blocked start, one line each.
fn hub_lines(warnings: &[ExportWarning]) -> String {
    let mut out = String::new();
    for w in warnings
        .iter()
        .filter(|w| GATE_WARNING_CODES.contains(&w.code.as_str()))
    {
        out.push_str(&format!("\n  {}", w.message));
        if let Some(hint) = &w.hint {
            out.push_str(&format!("\n  hint: {hint}"));
        }
    }
    out
}

/// The note for a start on another path taken from the cache.
fn cached_path_note(gate: &StartGate) -> String {
    let path = gate.path.as_deref().unwrap_or("unknown");
    let when = gate.decided_at.as_deref().unwrap_or("time not reported");
    format!("starting on {path} as of the last answer from Nexus ({when})")
}

/// Decide the start. `Ok(Some(note))`: it may start, and `note` says on
/// which recorded path; `Ok(None)`: it may start (a current answer, or no
/// Nexus project); `Err`: refused, with the reason.
///
/// - No project (`project_id` empty): nothing to gate.
/// - A current gate that blocks the gateway path refuses; one that allows
///   it, or names another path, starts. A lane needs a current gate that
///   does not block.
/// - Without a current gate (Nexus not asked, or it reports none), only a
///   cached gate on another path lets a session start; a gateway start, a
///   project without a recorded path and every lane are refused.
pub(crate) fn decide(
    start: Start,
    project_id: &str,
    answer: &Answer,
    cached: Option<&StartGate>,
) -> anyhow::Result<Option<String>> {
    if project_id.is_empty() {
        return Ok(None);
    }
    let missing = match answer {
        Answer::Fresh(Some(gate), warnings) => {
            if let Some(message) = blocked_message(gate) {
                anyhow::bail!("agent start refused: {message}{}", hub_lines(warnings));
            }
            return Ok(None);
        }
        Answer::Fresh(None, _) => {
            "this Nexus does not report a start gate yet, and a start on the Nexus Gateway path \
             needs one; update Nexus, or choose another execution path in the project settings \
             and run `nexus pull`"
        }
        Answer::NotAsked => {
            "Nexus could not be asked whether this project may start, and a start on the Nexus \
             Gateway path needs a current answer; start again with Nexus reachable (not with \
             --no-db)"
        }
    };
    match (start, cached) {
        (Start::Session, Some(gate)) if !gate.on_gateway_path() => Ok(Some(cached_path_note(gate))),
        (Start::Lane, _) => anyhow::bail!(
            "agent start refused: a local lane runs on the Nexus Gateway, and {missing}."
        ),
        (Start::Session, Some(_)) => anyhow::bail!(
            "agent start refused: the last answer put this project on the Nexus Gateway path, \
             and {missing}."
        ),
        (Start::Session, None) => anyhow::bail!(
            "agent start refused: the execution path of this project is not known yet, and \
             {missing}."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "p-1";

    fn gate(blocked: bool, path: &str, reason: Option<&str>) -> StartGate {
        StartGate {
            blocked,
            path: Some(path.into()),
            reason: reason.map(str::to_string),
            decided_at: Some("2026-12-08T10:00:00Z".into()),
        }
    }

    fn fresh(g: StartGate) -> Answer {
        Answer::Fresh(Some(g), Vec::new())
    }

    fn refused(start: Start, answer: &Answer, cached: Option<&StartGate>) -> String {
        decide(start, ID, answer, cached).unwrap_err().to_string()
    }

    #[test]
    fn test_fresh_blocked_gateway_gate_is_refused_with_the_fix() {
        for start in [Start::Session, Start::Lane] {
            let open = fresh(gate(true, "nexus_gateway", Some("gateway_binding_open")));
            let err = refused(start, &open, None);
            assert!(
                err.contains("key binding of this project is still open"),
                "{err}"
            );
            assert!(err.contains("Retry binding"), "{err}");
            let unreadable = fresh(gate(true, "nexus_gateway", Some("setup_steps_unreadable")));
            let err = refused(start, &unreadable, None);
            assert!(
                err.contains("could not read the project setup steps"),
                "{err}"
            );
            let unusable = fresh(gate(true, "nexus_gateway", Some("gateway_source_unusable")));
            let err = refused(start, &unusable, None);
            assert!(
                err.contains("the key that pays for this project on the Nexus Gateway can no longer pay, so no payer is confirmed"),
                "{err}"
            );
            assert!(err.contains("bind another key"), "{err}");
            assert!(!err.contains("Retry binding"), "{err}");
        }
    }

    #[test]
    fn test_fresh_allowed_gate_starts() {
        let direct = gate(false, "direct_provider", None);
        for start in [Start::Session, Start::Lane] {
            let allowed = fresh(gate(false, "nexus_gateway", None));
            assert_eq!(decide(start, ID, &allowed, Some(&direct)).unwrap(), None);
        }
        let other = fresh(direct.clone());
        assert_eq!(decide(Start::Session, ID, &other, None).unwrap(), None);
    }

    #[test]
    fn test_fresh_answer_without_a_gate_never_allows_a_gateway_start() {
        let none = Answer::Fresh(None, Vec::new());
        let err = refused(Start::Session, &none, None);
        assert!(err.contains("does not report a start gate yet"), "{err}");
        let gateway = gate(false, "nexus_gateway", None);
        let err = refused(Start::Session, &none, Some(&gateway));
        assert!(err.contains("on the Nexus Gateway path"), "{err}");
        assert!(refused(
            Start::Lane,
            &none,
            Some(&gate(false, "direct_provider", None))
        )
        .contains("local lane"));
        // A recorded direct path still starts, and says so.
        let note = decide(
            Start::Session,
            ID,
            &none,
            Some(&gate(false, "direct_provider", None)),
        )
        .unwrap()
        .unwrap();
        assert!(note.contains("direct_provider"), "{note}");
    }

    #[test]
    fn test_not_asked_starts_only_on_a_cached_other_path() {
        let gateway = gate(false, "nexus_gateway", None);
        let err = refused(Start::Session, &Answer::NotAsked, Some(&gateway));
        assert!(err.contains("Nexus could not be asked"), "{err}");
        let err = refused(Start::Session, &Answer::NotAsked, None);
        assert!(err.contains("not known yet"), "{err}");
        let pathless = StartGate::default();
        assert!(decide(Start::Session, ID, &Answer::NotAsked, Some(&pathless)).is_err());
        let direct = gate(false, "direct_provider", None);
        let note = decide(Start::Session, ID, &Answer::NotAsked, Some(&direct))
            .unwrap()
            .unwrap();
        assert_eq!(
            note,
            "starting on direct_provider as of the last answer from Nexus (2026-12-08T10:00:00Z)"
        );
        let err = refused(Start::Lane, &Answer::NotAsked, Some(&direct));
        assert!(err.contains("local lane"), "{err}");
    }

    #[test]
    fn test_blocked_gate_without_a_path_is_refused() {
        for path in [None, Some(String::new())] {
            let g = StartGate {
                blocked: true,
                path,
                reason: Some("gateway_binding_open".into()),
                decided_at: None,
            };
            for start in [Start::Session, Start::Lane] {
                assert!(refused(start, &fresh(g.clone()), None).contains("still open"));
            }
        }
        // A blocked gate on another path does not gate a session.
        let other = fresh(gate(true, "direct_provider", None));
        assert_eq!(decide(Start::Session, ID, &other, None).unwrap(), None);
    }

    #[test]
    fn test_failed_record_refuses_the_start() {
        let dir = std::env::temp_dir().join(format!("nexus-gate-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".nexus/config.toml")).unwrap();
        let answer = fresh(gate(false, "nexus_gateway", None));
        let err = record(&dir, ID, &answer).unwrap_err().to_string();
        assert!(err.contains("could not be recorded"), "{err}");
        assert!(record(&dir, ID, &Answer::NotAsked).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_no_project_is_not_gated() {
        assert_eq!(
            decide(Start::Session, "", &Answer::NotAsked, None).unwrap(),
            None
        );
    }

    #[test]
    fn test_refusal_quotes_the_hub_message_and_hint() {
        let warning = |code: &str, message: &str| ExportWarning {
            code: code.into(),
            message: message.into(),
            agent: None,
            model: None,
            hint: Some(format!("fix {code}")),
            runtime: None,
        };
        let answer = Answer::Fresh(
            Some(gate(true, "nexus_gateway", Some("gateway_binding_open"))),
            vec![
                warning("gateway_binding_open", "Binding is open."),
                warning("unverifiable_provider", "Other topic."),
            ],
        );
        let err = refused(Start::Session, &answer, None);
        assert!(
            err.contains("\n  Binding is open.\n  hint: fix gateway_binding_open"),
            "{err}"
        );
        assert!(!err.contains("Other topic."), "{err}");
        let answer = Answer::Fresh(
            Some(gate(true, "nexus_gateway", Some("gateway_source_unusable"))),
            vec![warning(
                "gateway_source_unusable",
                "The bound key was revoked.",
            )],
        );
        let err = refused(Start::Lane, &answer, None);
        assert!(
            err.contains("\n  The bound key was revoked.\n  hint: fix gateway_source_unusable"),
            "{err}"
        );
    }
}
