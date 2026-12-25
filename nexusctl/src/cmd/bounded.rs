//! Run a helper program with a deadline that covers its output too.
//!
//! `wait` alone is not enough: a descendant that inherited stdout or stderr
//! can hold the pipe open long after the program itself is gone, and reading
//! to the end then blocks the caller.

use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// How long to wait for the rest of the output once the program has exited.
const DRAIN: Duration = Duration::from_secs(2);

const POLL: Duration = Duration::from_millis(25);

/// What a finished program returned.
#[derive(Debug)]
pub(crate) struct Finished {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Why a program did not finish.
#[derive(Debug)]
pub(crate) enum Failure {
    Start(std::io::Error),
    Wait(std::io::Error),
    /// Still running at the deadline; it was killed.
    TimedOut,
}

/// One pipe, read in the background into a shared buffer.
struct Pipe {
    buf: Arc<Mutex<Vec<u8>>>,
    done: mpsc::Receiver<()>,
}

impl Pipe {
    fn read(mut source: impl Read + Send + 'static) -> Self {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let (tx, done) = mpsc::channel();
        let shared = Arc::clone(&buf);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            loop {
                match source.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => match shared.lock() {
                        Ok(mut b) => b.extend_from_slice(&chunk[..n]),
                        Err(_) => break,
                    },
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = tx.send(());
        });
        Self { buf, done }
    }

    /// Everything read until the pipe closed, or until `deadline`.
    fn finish(self, deadline: Instant) -> String {
        let _ = self
            .done
            .recv_timeout(deadline.saturating_duration_since(Instant::now()));
        let bytes = self.buf.lock().map(|b| b.clone()).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

/// Run `command` with stdin closed and both outputs captured, for at most
/// `timeout`. Output that a descendant still holds open is cut off shortly
/// after the program itself has exited.
pub(crate) fn output(command: &mut Command, timeout: Duration) -> Result<Finished, Failure> {
    let start = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Failure::Start)?;
    let stdout = child.stdout.take().map(Pipe::read);
    let stderr = child.stderr.take().map(Pipe::read);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::TimedOut);
            }
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => return Err(Failure::Wait(e)),
        }
    };
    let deadline = Instant::now() + DRAIN;
    let text = |p: Option<Pipe>| p.map(|p| p.finish(deadline)).unwrap_or_default();
    Ok(Finished {
        status,
        stdout: text(stdout),
        stderr: text(stderr),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str, timeout: Duration) -> Result<Finished, Failure> {
        output(Command::new("sh").args(["-c", script]), timeout)
    }

    #[test]
    fn test_captures_both_outputs_and_the_status() {
        let out = sh("echo out; echo err >&2; exit 3", Duration::from_secs(20)).unwrap();
        assert_eq!(out.stdout, "out\n");
        assert_eq!(out.stderr, "err\n");
        assert_eq!(out.status.code(), Some(3));
    }

    #[test]
    fn test_a_descendant_holding_the_pipe_does_not_block() {
        let start = Instant::now();
        let out = sh("sleep 30 & echo 1.2.3", Duration::from_secs(20)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(15));
        assert!(out.status.success());
        assert_eq!(out.stdout, "1.2.3\n");
    }

    #[test]
    fn test_a_program_that_does_not_end_is_stopped() {
        let start = Instant::now();
        let out = sh("exec sleep 30", Duration::from_millis(200));
        assert!(matches!(out, Err(Failure::TimedOut)));
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn test_a_missing_program_is_a_start_failure() {
        let out = output(
            &mut Command::new("/nonexistent/program"),
            Duration::from_secs(1),
        );
        assert!(matches!(out, Err(Failure::Start(_))));
    }
}
