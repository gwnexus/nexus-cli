//! Machine-readable output for `nexus preflight`, `nexus status` and
//! `nexus run --dry-run`: one JSON object on stdout and fixed exit codes, so
//! a script or an acceptance runner can assert what the CLI decided.
//!
//! With `--json` the human text goes to stderr: stdout is pointed at stderr
//! for the whole command (child processes included) and only the final
//! object is written to the original stdout.
//!
//! Exit codes, the same for all three commands (the first that applies):
//!
//! | code | meaning |
//! |---|---|
//! | 20 | not linked to a project, or not logged in |
//! | 30 | Nexus could not be reached |
//! | 10 | the start gate refuses the start |
//! | 11 | a check failed |
//! | 0 | ready (`run --dry-run`: would start) |
//! | 1 | unexpected error |

use std::io::Write;
use std::sync::Mutex;

use nexus_core::api::StartGate;
use serde::Serialize;

use super::preflight::CheckResult;
use super::start_gate::Answer;

pub(crate) const EXIT_READY: i32 = 0;
pub(crate) const EXIT_UNEXPECTED: i32 = 1;
pub(crate) const EXIT_GATE_REFUSED: i32 = 10;
pub(crate) const EXIT_CHECK_FAILED: i32 = 11;
pub(crate) const EXIT_NOT_LINKED: i32 = 20;
pub(crate) const EXIT_UNREACHABLE: i32 = 30;

/// An error that ends the command with a fixed exit code instead of 1.
#[derive(Debug)]
pub(crate) struct ExitError {
    pub code: i32,
    pub message: String,
}

impl std::fmt::Display for ExitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ExitError {}

/// `bail!` with an exit code.
pub(crate) fn exit_error(code: i32, message: impl Into<String>) -> anyhow::Error {
    anyhow::Error::new(ExitError {
        code,
        message: message.into(),
    })
}

/// The exit code an error ends the command with.
pub(crate) fn code_of(e: &anyhow::Error) -> i32 {
    e.chain()
        .find_map(|c| c.downcast_ref::<ExitError>())
        .map(|x| x.code)
        .unwrap_or(EXIT_UNEXPECTED)
}

/// What the start gate says about a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Decision {
    Start,
    Refuse,
    Unknown,
}

/// The decision a fresh answer from Nexus implies, without a cached gate:
/// a blocked gateway gate refuses, any other gate starts, no gate or no
/// answer is unknown.
pub(crate) fn decision_of(answer: &Answer) -> Decision {
    match answer {
        Answer::Fresh(Some(g), _) if g.blocks_gateway_start() => Decision::Refuse,
        Answer::Fresh(Some(_), _) => Decision::Start,
        // `nexus run` refuses every start on an answer without a gate.
        Answer::Fresh(None, _) => Decision::Refuse,
        Answer::NotAsked => Decision::Unknown,
    }
}

/// One check row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct Check {
    pub id: String,
    /// `pass`, `warn` or `fail` (an info row counts as `pass`).
    pub status: &'static str,
    pub message: String,
}

impl Check {
    pub fn new(label: &str, result: &CheckResult) -> Self {
        Self {
            id: check_id(label),
            status: match result {
                CheckResult::Fail(_) => "fail",
                CheckResult::Warn(_) => "warn",
                _ => "pass",
            },
            message: result.message().to_string(),
        }
    }
}

/// `Dispatch manager` -> `dispatch-manager`.
pub(crate) fn check_id(label: &str) -> String {
    label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// The JSON object. `extra` carries a command's own fields (e.g. the files
/// of `nexus status`) next to the common ones.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Report {
    pub schema: &'static str,
    pub cli_version: &'static str,
    pub project_id: Option<String>,
    /// As the hub sent it in this run's export; `null` without an answer.
    pub start_gate: Option<StartGate>,
    pub decision: Decision,
    pub checks: Vec<Check>,
    pub exit_code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Report {
    pub fn new(schema: &'static str) -> Self {
        Self {
            schema,
            cli_version: env!("CARGO_PKG_VERSION"),
            project_id: None,
            start_gate: None,
            decision: Decision::Unknown,
            checks: Vec::new(),
            exit_code: EXIT_READY,
            error: None,
            extra: serde_json::Map::new(),
        }
    }

    pub fn gate(&mut self, answer: &Answer) {
        if let Answer::Fresh(gate, _) = answer {
            self.start_gate = gate.clone();
        }
        self.decision = decision_of(answer);
    }

    pub fn check(&mut self, label: &str, result: &CheckResult) {
        self.checks.push(Check::new(label, result));
    }

    pub fn failed(&self) -> bool {
        self.checks.iter().any(|c| c.status == "fail")
    }
}

/// The exit code from what a command found, in the order of the table.
pub(crate) fn exit_code(
    not_linked: bool,
    unreachable: bool,
    refused: bool,
    check_failed: bool,
) -> i32 {
    if not_linked {
        EXIT_NOT_LINKED
    } else if unreachable {
        EXIT_UNREACHABLE
    } else if refused {
        EXIT_GATE_REFUSED
    } else if check_failed {
        EXIT_CHECK_FAILED
    } else {
        EXIT_READY
    }
}

// ---------------------------------------------------------------------------
// Check rows shown while a command runs
// ---------------------------------------------------------------------------

/// Rows `print_check` showed since [`record_checks`] (for `run --dry-run`).
static SHOWN: Mutex<Option<Vec<Check>>> = Mutex::new(None);

/// Start recording the rows `print_check` shows.
pub(crate) fn record_checks() {
    if let Ok(mut s) = SHOWN.lock() {
        *s = Some(Vec::new());
    }
}

/// Called by `print_check`.
pub(crate) fn shown(label: &str, result: &CheckResult) {
    if let Ok(mut s) = SHOWN.lock() {
        if let Some(rows) = s.as_mut() {
            rows.push(Check::new(label, result));
        }
    }
}

/// The rows recorded so far.
pub(crate) fn recorded_checks() -> Vec<Check> {
    SHOWN
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// stdout
// ---------------------------------------------------------------------------

/// A capture in progress: the command's schema and the original stdout.
struct Armed {
    schema: &'static str,
    #[cfg(unix)]
    saved: Option<std::os::fd::OwnedFd>,
}

/// Set by [`JsonOut::capture`] until the object is written, so an error that
/// ends the command anywhere still gets one (see [`fail_unfinished`]).
static ARMED: Mutex<Option<Armed>> = Mutex::new(None);

/// Handle to the original stdout while human text goes to stderr.
pub(crate) struct JsonOut {
    _private: (),
}

impl JsonOut {
    /// Point stdout at stderr and keep the original for the JSON object of
    /// `schema`. A second call keeps the first capture.
    pub fn capture(schema: &'static str) -> Self {
        let Ok(mut armed) = ARMED.lock() else {
            return Self { _private: () };
        };
        if armed.is_none() {
            let _ = std::io::stdout().flush();
            #[cfg(unix)]
            {
                use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
                let out = std::io::stdout().as_raw_fd();
                let err = std::io::stderr().as_raw_fd();
                // SAFETY: dup/dup2 on the process's own standard descriptors;
                // the duplicate is owned by the stored handle.
                let saved = unsafe {
                    let fd = libc::dup(out);
                    (fd >= 0 && libc::dup2(err, out) >= 0).then(|| OwnedFd::from_raw_fd(fd))
                };
                *armed = Some(Armed { schema, saved });
            }
            #[cfg(not(unix))]
            {
                *armed = Some(Armed { schema });
            }
        }
        Self { _private: () }
    }

    /// Write the object and end the process with its exit code.
    pub fn finish(&self, report: &Report) -> ! {
        finish(report)
    }

    /// The object for an error that ended the command early.
    pub fn fail(&self, mut report: Report, e: &anyhow::Error) -> ! {
        eprintln!("Error: {e:#}");
        report.exit_code = code_of(e);
        report.error = Some(error_text(e));
        finish(&report)
    }
}

fn error_text(e: &anyhow::Error) -> String {
    e.chain()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join(": ")
}

/// Write `report` to the stdout saved by the capture (or stdout without one).
fn write_object(report: &Report) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(report)?;
    let _ = std::io::stdout().flush();
    #[cfg(unix)]
    if let Some(fd) = ARMED.lock().ok().and_then(|a| {
        a.as_ref()
            .and_then(|a| a.saved.as_ref().map(|f| f.try_clone()))
    }) {
        let mut f = std::fs::File::from(fd?);
        writeln!(f, "{text}")?;
        return f.flush();
    }
    println!("{text}");
    Ok(())
}

fn finish(report: &Report) -> ! {
    let _ = std::io::stderr().flush();
    if let Err(e) = write_object(report) {
        eprintln!("could not write the JSON report: {e}");
        std::process::exit(EXIT_UNEXPECTED);
    }
    if let Ok(mut a) = ARMED.lock() {
        *a = None;
    }
    std::process::exit(report.exit_code)
}

/// For an error that reached `main` while a capture is in progress: write
/// the object the command could not write (schema, error, exit code) and
/// end the process. Returns when nothing is captured.
pub(crate) fn fail_unfinished(e: &anyhow::Error) {
    let Some(schema) = ARMED.lock().ok().and_then(|a| a.as_ref().map(|a| a.schema)) else {
        return;
    };
    let mut report = Report::new(schema);
    if schema == "nexus.cli.run.v1" {
        report.extra.insert("tool".into(), serde_json::Value::Null);
    }
    report.project_id = std::env::current_dir()
        .ok()
        .and_then(|d| nexus_core::config::resolve_project_id(None, Some(&d)).ok())
        .filter(|id| !id.is_empty());
    report.exit_code = code_of(e);
    report.error = Some(error_text(e));
    finish(&report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate(blocked: bool, path: &str) -> StartGate {
        StartGate {
            blocked,
            path: Some(path.into()),
            reason: blocked.then(|| "gateway_binding_open".into()),
            decided_at: None,
        }
    }

    #[test]
    fn test_exit_code_follows_the_table_order() {
        assert_eq!(exit_code(true, true, true, true), EXIT_NOT_LINKED);
        assert_eq!(exit_code(false, true, true, true), EXIT_UNREACHABLE);
        assert_eq!(exit_code(false, false, true, true), EXIT_GATE_REFUSED);
        assert_eq!(exit_code(false, false, false, true), EXIT_CHECK_FAILED);
        assert_eq!(exit_code(false, false, false, false), EXIT_READY);
    }

    #[test]
    fn test_decision_from_the_answer() {
        let fresh = |g| Answer::Fresh(Some(g), vec![]);
        assert_eq!(
            decision_of(&fresh(gate(true, "nexus_gateway"))),
            Decision::Refuse
        );
        assert_eq!(
            decision_of(&fresh(gate(false, "nexus_gateway"))),
            Decision::Start
        );
        assert_eq!(
            decision_of(&fresh(gate(true, "direct_provider"))),
            Decision::Start
        );
        assert_eq!(decision_of(&Answer::Fresh(None, vec![])), Decision::Refuse);
        assert_eq!(decision_of(&Answer::NotAsked), Decision::Unknown);
    }

    #[test]
    fn test_exit_error_code_survives_context() {
        let e = exit_error(EXIT_GATE_REFUSED, "refused").context("nexus run");
        assert_eq!(code_of(&e), EXIT_GATE_REFUSED);
        assert_eq!(code_of(&anyhow::anyhow!("other")), EXIT_UNEXPECTED);
    }

    #[test]
    fn test_report_shape() {
        let mut r = Report::new("nexus.cli.preflight.v1");
        r.project_id = Some("p".into());
        r.gate(&Answer::Fresh(Some(gate(true, "nexus_gateway")), vec![]));
        r.check("Dispatch manager", &CheckResult::Info("ok".into()));
        r.check("api", &CheckResult::Fail("down".into()));
        r.extra.insert("pending".into(), serde_json::json!(true));
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["schema"], "nexus.cli.preflight.v1");
        assert_eq!(v["cli_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(v["decision"], "refuse");
        assert_eq!(v["start_gate"]["reason"], "gateway_binding_open");
        assert_eq!(v["checks"][0]["id"], "dispatch-manager");
        assert_eq!(v["checks"][0]["status"], "pass");
        assert_eq!(v["checks"][1]["status"], "fail");
        assert_eq!(v["pending"], true);
        assert!(v.get("error").is_none());
        assert!(r.failed());
        let none = serde_json::to_value(Report::new("x")).unwrap();
        assert!(none["start_gate"].is_null() && none["project_id"].is_null());
    }

    #[test]
    fn test_check_ids_are_kebab_case() {
        assert_eq!(check_id("Dispatch manager"), "dispatch-manager");
        assert_eq!(check_id("mcp-configs"), "mcp-configs");
        assert_eq!(check_id("Plugin program"), "plugin-program");
    }
}
