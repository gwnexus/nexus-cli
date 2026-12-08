//! The backend's start gate (`af_export.start_gate`): an agent start on the
//! Nexus Gateway path is refused while the project has no confirmed payer.

use std::path::Path;

use nexus_core::api::{ExportWarning, StartGate};
use nexus_core::config;

/// Export warning codes the backend sends with a blocked gateway start.
const GATE_WARNING_CODES: &[&str] = &["gateway_binding_open", "gateway_start_unverified"];

/// Where an operator lifts the block.
const FIX: &str = "Finish the gateway key binding in the project setup guide (Retry binding), \
or choose another execution path in the project settings; then run `nexus pull`.";

/// Why the backend blocks the start, for the operator.
fn reason_text(reason: Option<&str>) -> &'static str {
    match reason {
        Some("gateway_binding_open") => {
            "the Nexus Gateway key binding of this project is still open, so no payer is confirmed"
        }
        Some("setup_steps_unreadable") => {
            "Nexus could not read the project setup steps, so the gateway key binding is not confirmed"
        }
        _ => "Nexus blocks agent starts on the Nexus Gateway path for this project",
    }
}

/// The message for a gate that blocks a gateway start, `None` otherwise.
pub(crate) fn blocked_message(gate: &StartGate) -> Option<String> {
    gate.blocks_gateway_start()
        .then(|| format!("{}. {FIX}", reason_text(gate.reason.as_deref())))
}

/// The gate an export that answered stands for: one without the field (an
/// older backend) blocks nothing, and is recorded as such.
pub(crate) fn answered(gate: Option<StartGate>) -> StartGate {
    gate.unwrap_or_default()
}

/// The gate the last pull or online run recorded. `Some(default)` when no
/// project is linked (nothing to gate); `None` when the linked project has
/// none recorded (last pulled by an older nexus) or the config cannot be
/// read: unknown, which refuses the start.
pub(crate) fn cached(workspace: &Path) -> Option<StartGate> {
    match config::load_linked_project(Some(workspace)) {
        Ok(None) => Some(StartGate::default()),
        Ok(Some(project)) => project.start_gate,
        Err(_) => None,
    }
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

/// Refuse an agent start while `gate` blocks the gateway path, or while the
/// gate is unknown (`None`): the start then fails closed until a pull or an
/// online run asks the backend. `warnings` are the export's warnings, whose
/// gate entries are quoted. A gate on another path does not block.
pub(crate) fn refuse_blocked_start(
    gate: Option<&StartGate>,
    warnings: &[ExportWarning],
) -> anyhow::Result<()> {
    let Some(gate) = gate else {
        anyhow::bail!(
            "agent start refused: Nexus has not reported whether this project may start yet \
             (the last pull predates it, and Nexus was not asked). Run `nexus pull`, or \
             `nexus run` with Nexus reachable and without --no-db."
        );
    };
    match blocked_message(gate) {
        Some(message) => anyhow::bail!("agent start refused: {message}{}", hub_lines(warnings)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(blocked: bool, path: &str, reason: Option<&str>) -> StartGate {
        StartGate {
            blocked,
            path: Some(path.into()),
            reason: reason.map(str::to_string),
        }
    }

    #[test]
    fn test_blocked_gateway_start_is_refused_with_the_fix() {
        let open = gate(true, "nexus_gateway", Some("gateway_binding_open"));
        let err = refuse_blocked_start(Some(&open), &[])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("key binding of this project is still open"),
            "{err}"
        );
        assert!(err.contains("Retry binding"), "{err}");
        assert!(
            err.contains("execution path in the project settings"),
            "{err}"
        );

        let unreadable = gate(true, "nexus_gateway", Some("setup_steps_unreadable"));
        let err = refuse_blocked_start(Some(&unreadable), &[])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("could not read the project setup steps"),
            "{err}"
        );
    }

    #[test]
    fn test_open_or_other_path_or_absent_gate_does_not_block() {
        assert!(refuse_blocked_start(Some(&gate(false, "nexus_gateway", None)), &[]).is_ok());
        assert!(refuse_blocked_start(Some(&gate(false, "direct_provider", None)), &[]).is_ok());
        assert!(refuse_blocked_start(Some(&gate(true, "claude_subscription", None)), &[]).is_ok());
        assert!(refuse_blocked_start(Some(&StartGate::default()), &[]).is_ok());
    }

    #[test]
    fn test_unknown_gate_fails_closed() {
        let err = refuse_blocked_start(None, &[]).unwrap_err().to_string();
        assert!(err.contains("Run `nexus pull`"), "{err}");
        // An answer without the field is recorded as not blocked.
        assert!(refuse_blocked_start(Some(&answered(None)), &[]).is_ok());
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
        let warnings = [
            warning("gateway_binding_open", "Binding is open."),
            warning("unverifiable_provider", "Other topic."),
        ];
        let open = gate(true, "nexus_gateway", Some("gateway_binding_open"));
        let err = refuse_blocked_start(Some(&open), &warnings)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("\n  Binding is open.\n  hint: fix gateway_binding_open"),
            "{err}"
        );
        assert!(!err.contains("Other topic."), "{err}");
    }
}
