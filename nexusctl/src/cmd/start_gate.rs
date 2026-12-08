//! The backend's start gate (`af_export.start_gate`): an agent start on the
//! Nexus Gateway path is refused while the project has no confirmed payer.

use nexus_core::api::StartGate;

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

/// Refuse an agent start while `gate` blocks the gateway path. An absent gate
/// (an older backend, or nothing pulled yet) does not block.
pub(crate) fn refuse_blocked_start(gate: Option<&StartGate>) -> anyhow::Result<()> {
    match gate.and_then(blocked_message) {
        Some(message) => anyhow::bail!("agent start refused: {message}"),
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
        let err = refuse_blocked_start(Some(&open)).unwrap_err().to_string();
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
        let err = refuse_blocked_start(Some(&unreadable))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("could not read the project setup steps"),
            "{err}"
        );
    }

    #[test]
    fn test_open_or_other_path_or_absent_gate_does_not_block() {
        assert!(refuse_blocked_start(None).is_ok());
        assert!(refuse_blocked_start(Some(&gate(false, "nexus_gateway", None))).is_ok());
        assert!(refuse_blocked_start(Some(&gate(false, "direct_provider", None))).is_ok());
        assert!(refuse_blocked_start(Some(&gate(true, "claude_subscription", None))).is_ok());
        assert!(refuse_blocked_start(Some(&StartGate::default())).is_ok());
    }
}
