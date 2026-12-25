// nexusctl/src/cmd/git.rs
//
// `nexus git verify`: compare local git config with project git_config
// `nexus git apply`: set local git config from project git_config

use anyhow::{Context, Result};
use console::{measure_text_width, pad_str, style, Alignment};
use std::path::Path;
use std::process::Command;

use nexus_core::api::{GhEffective, GitConfig};
use nexus_core::config;

use super::display::status_line;
use super::gh_account;
use super::run::GH_TOKEN_ENV_VARS;

/// Apply git config from the platform to the local repository.
pub fn apply_git_config(dir: &Path, cfg: &GitConfig) -> Result<u32> {
    let mut applied = 0u32;

    if let Some(ref name) = cfg.user_name {
        run_git_config(dir, "user.name", name)?;
        applied += 1;
    }
    if let Some(ref email) = cfg.user_email {
        run_git_config(dir, "user.email", email)?;
        applied += 1;
    }
    if let Some(ref key) = cfg.signing_key {
        run_git_config(dir, "user.signingkey", key)?;
        applied += 1;
    }
    if let Some(sign) = cfg.commit_gpgsign {
        run_git_config(dir, "commit.gpgsign", if sign { "true" } else { "false" })?;
        applied += 1;
    }

    Ok(applied)
}

/// Run `nexus git verify`: show local vs expected git identity, plus the
/// effective `gh` CLI profile if one is configured.
pub fn run_verify(dir: &Path, cfg: Option<&GitConfig>, gh: Option<&GhEffective>) {
    println!("{}", style("Git Identity Verification").bold());
    println!();

    let mut all_ok = true;
    // (key, actual, status, expected): collected first so the actual and
    // status columns can be sized to the widest entry. The status sits
    // directly after the actual value so long values (signing keys) do not
    // push it out of sight.
    let mut rows: Vec<(&str, String, String, String)> = Vec::new();

    if let Some(cfg) = cfg {
        let checks: [(&str, &Option<String>); 3] = [
            ("user.name", &cfg.user_name),
            ("user.email", &cfg.user_email),
            ("user.signingkey", &cfg.signing_key),
        ];

        for (key, expected) in &checks {
            if let Some(exp) = expected {
                let local = get_git_config(dir, key).unwrap_or_default();
                let ok = local.trim() == exp.trim();
                let icon = if ok {
                    style("OK").green().to_string()
                } else {
                    style("MISMATCH").red().to_string()
                };
                let local_display = if local.is_empty() {
                    style("(not set)").dim().to_string()
                } else {
                    local
                };
                rows.push((
                    key,
                    format!("local={local_display}"),
                    icon,
                    format!("expected={exp}"),
                ));
                if !ok {
                    all_ok = false;
                }
            }
        }

        // Handle bool separately
        if let Some(sign) = cfg.commit_gpgsign {
            let key = "commit.gpgsign";
            let local = get_git_config(dir, key).unwrap_or_default();
            let exp = if sign { "true" } else { "false" };
            let ok = local.trim() == exp;
            let icon = if ok {
                style("OK").green().to_string()
            } else {
                style("MISMATCH").red().to_string()
            };
            let local_display = if local.is_empty() {
                style("(not set)").dim().to_string()
            } else {
                local
            };
            rows.push((
                key,
                format!("local={local_display}"),
                icon,
                format!("expected={exp}"),
            ));
            if !ok {
                all_ok = false;
            }
        }
    }

    // Effective per-project gh CLI profile.
    let mut gh_error = None;
    let mut github_line = None;
    if let Some(gh) = gh {
        match config::Config::dir() {
            Ok(config_dir) => {
                let profile_dir = gh_profile_dir(&config_dir, &gh.profile);
                let status = gh_verify_login(&profile_dir, &gh.host, gh.user.as_deref());
                let active = match &status {
                    GhVerifyStatus::Ok { active } => Some(active.clone()),
                    _ => None,
                };
                let (icon, detail) = match &status {
                    GhVerifyStatus::Ok { active } => {
                        (style("OK").green().to_string(), format!("active={active}"))
                    }
                    GhVerifyStatus::Mismatch { active, expected } => {
                        all_ok = false;
                        (
                            style("MISMATCH").red().to_string(),
                            format!("active={active} expected={expected}"),
                        )
                    }
                    GhVerifyStatus::NotLoggedIn => {
                        all_ok = false;
                        (
                            style("NOT LOGGED IN").red().to_string(),
                            format!("run: {}", gh_account::login_command(gh)),
                        )
                    }
                    GhVerifyStatus::GhNotFound => {
                        all_ok = false;
                        (
                            style("NOT FOUND").red().to_string(),
                            "gh binary not found -- install from https://cli.github.com".into(),
                        )
                    }
                };
                rows.push((
                    "gh",
                    format!("profile={} host={}", gh.profile, gh.host),
                    icon,
                    detail,
                ));
                for (key, actual, ok, detail) in
                    gh_account::verify_rows(dir, gh, cfg, &profile_dir, active.is_some())
                {
                    let icon = if ok {
                        style("OK").green().to_string()
                    } else {
                        all_ok = false;
                        style("CHECK").yellow().to_string()
                    };
                    rows.push((key, actual, icon, detail));
                }
                let file = gh_account::gh_env_file_state(dir, &profile_dir, &gh.host);
                let gh_env = match (&file, active.is_some()) {
                    (gh_account::GhEnvFile::Missing, false) => {
                        "gh.env not written (profile not logged in)".to_string()
                    }
                    _ => file.describe().to_string(),
                };
                github_line = Some(gh_account::status_line(
                    gh,
                    active.as_deref(),
                    &gh_env,
                    gh_account::account_commit_email(gh, cfg),
                ));
            }
            Err(e) => {
                all_ok = false;
                gh_error = Some(e);
            }
        }
    }

    for (key, value) in rows.iter().map(|r| r.0).zip(verify_values(&rows)) {
        status_line(key, value);
    }
    if let Some(e) = gh_error {
        status_line(
            "gh",
            style(format!("could not resolve gh profile directory: {e}")).red(),
        );
    }
    if let Some(line) = github_line {
        status_line("GitHub", line);
    }

    println!();
    if all_ok {
        println!("{}", style("All git identity settings match.").green());
    } else {
        println!(
            "{}",
            style("Run `nexus git apply` to fix mismatches.").yellow()
        );
    }
}

/// Value column of the `run_verify` rows: the actual value padded to the
/// widest one, then the status padded the same way, then the expected value,
/// so every `[status]` starts in the same column. Widths ignore ANSI styling.
fn verify_values(rows: &[(&str, String, String, String)]) -> Vec<String> {
    let actual_w = rows
        .iter()
        .map(|r| measure_text_width(&r.1))
        .max()
        .unwrap_or(0);
    let status_w = rows
        .iter()
        .map(|r| measure_text_width(&r.2) + 2)
        .max()
        .unwrap_or(0);
    rows.iter()
        .map(|(_, actual, status, expected)| {
            format!(
                "{}   {} {}",
                pad_str(actual, actual_w, Alignment::Left, None),
                pad_str(&format!("[{status}]"), status_w, Alignment::Left, None),
                expected
            )
        })
        .collect()
}

/// Run `nexus git apply`: set local git config from platform, then apply
/// the project's GitHub account (gh.env, transport and commit identity).
pub fn run_apply(
    dir: &Path,
    cfg: Option<&GitConfig>,
    gh: Option<&GhEffective>,
    opts: &gh_account::ApplyOptions,
) {
    match cfg.map(|cfg| apply_git_config(dir, cfg)) {
        None | Some(Ok(0)) => println!("{}", style("No git identity settings to apply.").dim()),
        Some(Ok(n)) => println!(
            "{}",
            style(format!("Applied {} git config setting(s).", n)).green()
        ),
        Some(Err(e)) => eprintln!("{} {}", style("Failed to apply git config:").red(), e),
    }
    // Logging a profile in stays interactive (`nexus git login`).
    if let Some(line) = gh_account::apply(dir, gh, cfg, opts) {
        println!("GitHub: {line}");
    }
}

// ── gh profile helpers ───

/// Directory holding the local `gh` CLI profile for `profile`:
/// `<config_dir>/gh-profiles/<profile>`. The GitHub token itself lives only
/// inside this directory (managed by `gh` itself); Nexus never sees it.
///
/// The profile name can come from the server, so it is reduced to one safe
/// path segment (`a-z`, `0-9`, `.`, `_`, `-`, no leading dot): an absolute
/// path or `..` can never move the directory out of `gh-profiles/`.
pub fn gh_profile_dir(config_dir: &Path, profile: &str) -> std::path::PathBuf {
    config_dir
        .join("gh-profiles")
        .join(profile_segment(profile))
}

/// `profile` as one safe directory name (see [`gh_profile_dir`]).
fn profile_segment(profile: &str) -> String {
    let kept: String = profile
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "._-".contains(*c))
        .collect();
    let kept = kept.trim_start_matches('.');
    if kept.is_empty() {
        "default".to_string()
    } else {
        kept.chars().take(64).collect()
    }
}

/// Ensure the gh profile directory exists with owner-only permissions
/// (`0700` on Unix, since `gh` stores an OAuth token under this directory
/// once the operator logs in).
pub fn ensure_gh_profile_dir(config_dir: &Path, profile: &str) -> Result<std::path::PathBuf> {
    let dir = gh_profile_dir(config_dir, profile);
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("could not create gh profile directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("could not set permissions on {}", dir.display()))?;
    }
    Ok(dir)
}

/// Whether `gh` is authenticated for `host` inside `profile_dir`.
///
/// Checked via `GH_CONFIG_DIR=<profile_dir> gh auth status --hostname
/// <host>`: lightweight (no network call needed for a cached login), used
/// by `nexus run`'s pre-launch check and to decide whether an empty
/// profile needs seeding. Only confirms *a* login exists, not which one
/// (see [`gh_verify_login`] for that, used by `nexus git verify`).
pub fn gh_is_authenticated(profile_dir: &Path, host: &str) -> bool {
    without_token_env(Command::new("gh"))
        .env("GH_CONFIG_DIR", profile_dir)
        .args(["auth", "status", "--hostname", host])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Outcome of checking a `gh` login against a project's expected identity,
/// used by both `nexus git verify` and the seeding-verification step in
/// `nexus run`.
#[derive(Debug, PartialEq, Eq)]
pub enum GhVerifyStatus {
    /// Logged in and the active login matches the expected user (or no
    /// expected user was configured to compare against).
    Ok { active: String },
    /// Logged in, but as a different user than configured.
    Mismatch { active: String, expected: String },
    /// Not logged in to `host` under this profile at all.
    NotLoggedIn,
    /// The `gh` binary itself is not installed / not on `PATH`.
    GhNotFound,
}

/// Resolve the active `gh` login for `profile_dir`/`host` via
/// `GH_CONFIG_DIR=<profile_dir> gh api user --jq .login --hostname
/// <host>` and compare it against `expected_user` if given.
pub fn gh_verify_login(
    profile_dir: &Path,
    host: &str,
    expected_user: Option<&str>,
) -> GhVerifyStatus {
    let output = without_token_env(Command::new("gh"))
        .env("GH_CONFIG_DIR", profile_dir)
        .args(["api", "user", "--jq", ".login", "--hostname", host])
        .output();

    match output {
        Ok(o) => classify_gh_verify_output(o.status.success(), &o.stdout, expected_user),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => GhVerifyStatus::GhNotFound,
        Err(_) => GhVerifyStatus::NotLoggedIn,
    }
}

/// [`gh_verify_login`] with a deadline: `None` when `gh` did not answer in
/// time (the child is killed). For checks that must not delay a launch.
pub fn gh_verify_login_within(
    profile_dir: &Path,
    host: &str,
    expected_user: Option<&str>,
    timeout: std::time::Duration,
) -> Option<GhVerifyStatus> {
    use std::io::Read as _;
    let spawned = without_token_env(Command::new("gh"))
        .env("GH_CONFIG_DIR", profile_dir)
        .args(["api", "user", "--jq", ".login", "--hostname", host])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some(GhVerifyStatus::GhNotFound)
        }
        Err(_) => return Some(GhVerifyStatus::NotLoggedIn),
    };
    let start = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(_) => return Some(GhVerifyStatus::NotLoggedIn),
        }
    };
    // Read on a helper thread: a descendant that keeps the pipe open must
    // not hold the caller past the deadline.
    let (tx, rx) = std::sync::mpsc::channel();
    let stdout = child.stdout.take();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.read_to_end(&mut out);
        }
        let _ = tx.send(out);
    });
    let out = rx
        .recv_timeout(timeout.saturating_sub(start.elapsed()))
        .ok()?;
    Some(classify_gh_verify_output(
        status.success(),
        &out,
        expected_user,
    ))
}

/// Pure core of [`gh_verify_login`]: classify a `gh api user` invocation's
/// result into a [`GhVerifyStatus`], given its exit success and raw stdout,
/// without shelling out. Split out so tests can exercise every branch
/// (ok / mismatch / not logged in) without mocking the `gh` binary or
/// touching `PATH`.
fn classify_gh_verify_output(
    success: bool,
    stdout: &[u8],
    expected_user: Option<&str>,
) -> GhVerifyStatus {
    if !success {
        return GhVerifyStatus::NotLoggedIn;
    }

    let active = String::from_utf8_lossy(stdout).trim().to_string();
    if active.is_empty() {
        return GhVerifyStatus::NotLoggedIn;
    }

    match expected_user {
        Some(expected) if !expected.eq_ignore_ascii_case(&active) => GhVerifyStatus::Mismatch {
            active,
            expected: expected.to_string(),
        },
        _ => GhVerifyStatus::Ok { active },
    }
}

/// Attempt to obtain a GitHub token to seed an empty gh profile,
/// per `GhEffective.source`:
/// - `"keyring"`: only the OS keyring, via the *default* (unmodified)
///   `gh` config -- i.e. without any `GH_CONFIG_DIR` override, since the
///   profile being seeded has no login yet.
/// - `"env:<VAR>"`: only that named environment variable.
/// - `"prompt"`: never; the profile is seeded only by `nexus git login`.
/// - `"auto"` (or anything else, defensively): keyring first, then the
///   variables `gh` reads for this host (see [`token_vars`]).
///
/// The token is returned to the caller for one-time use (verification,
/// then `gh auth login --with-token`); it is never logged, printed, or
/// otherwise surfaced by this function.
pub fn resolve_gh_seed_token(source: &str, host: &str, user: Option<&str>) -> Option<String> {
    resolve_gh_seed_token_with(
        source,
        host,
        || keyring_token(host, user),
        |var| std::env::var(var).ok().filter(|v| !v.is_empty()),
    )
}

/// Pure core of [`resolve_gh_seed_token`]: the source-selection priority
/// logic, with the keyring lookup and env-var lookup injected as closures
/// so tests can exercise every branch (`auto`/`keyring`/`env:VAR`,
/// fallthrough order) without a real `gh` binary or mutating real process
/// env vars.
fn resolve_gh_seed_token_with(
    source: &str,
    host: &str,
    try_keyring: impl Fn() -> Option<String>,
    try_env: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    match source {
        "prompt" => None,
        "keyring" => try_keyring(),
        s if s.starts_with("env:") => s.strip_prefix("env:").and_then(&try_env),
        _ => try_keyring().or_else(|| token_vars(host).iter().find_map(|v| try_env(v))),
    }
}

/// The token variables `gh` reads for `host`, in its order. An Enterprise
/// Server has its own pair, so a github.com token is never sent there.
fn token_vars(host: &str) -> [&'static str; 2] {
    let host = host.to_ascii_lowercase();
    if host == "github.com" || host.ends_with(".ghe.com") {
        ["GH_TOKEN", "GITHUB_TOKEN"]
    } else {
        ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
    }
}

/// Look up a cached token in the OS keyring via `gh auth token
/// --secure-storage`, run against the operator's *default* `gh` config (no
/// `GH_CONFIG_DIR` override) and without the token environment variables,
/// so neither an ambient `GH_TOKEN` nor a plaintext config token can stand
/// in for the keyring. A `gh` without that flag fails and yields `None`.
fn keyring_token(host: &str, user: Option<&str>) -> Option<String> {
    keyring_token_command(host, user)
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let token = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if token.is_empty() {
                    None
                } else {
                    Some(token)
                }
            } else {
                None
            }
        })
}

fn keyring_token_command(host: &str, user: Option<&str>) -> Command {
    let mut cmd = without_token_env(Command::new("gh"));
    cmd.env_remove("GH_CONFIG_DIR");
    cmd.args(["auth", "token", "--secure-storage", "--hostname", host]);
    if let Some(u) = user {
        cmd.args(["--user", u]);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

/// Verify a candidate seed token by asking `gh` who it belongs to, without
/// touching any profile directory (the token is passed only to this one
/// child process's environment, never our own). Returns the resolved
/// login, or `None` if the token is invalid or the call fails. The token
/// itself is never logged.
pub fn verify_gh_seed_token(token: &str, host: &str) -> Option<String> {
    verify_token_command(token, host)
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                let login = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if login.is_empty() {
                    None
                } else {
                    Some(login)
                }
            } else {
                None
            }
        })
}

fn verify_token_command(token: &str, host: &str) -> Command {
    let mut cmd = without_token_env(Command::new("gh"));
    cmd.env(token_vars(host)[0], token)
        .args(["api", "user", "--jq", ".login", "--hostname", host]);
    cmd
}

/// Write `token` into `profile_dir`'s own gh config via `gh auth login
/// --with-token`, scoped to that profile via `GH_CONFIG_DIR`. The token is
/// piped over stdin (never an argument, never logged) and is never
/// visible in the child's argv.
pub fn gh_auth_login_with_token(profile_dir: &Path, host: &str, token: &str) -> Result<bool> {
    use std::io::Write as _;

    let mut child = without_token_env(Command::new("gh"))
        .env("GH_CONFIG_DIR", profile_dir)
        .args(["auth", "login", "--with-token", "--hostname", host])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("failed to spawn 'gh auth login'")?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(token.as_bytes())
            .context("failed to write token to 'gh auth login' stdin")?;
    }

    let status = child
        .wait()
        .context("failed waiting for 'gh auth login' to exit")?;
    Ok(status.success())
}

// ── Helpers ──────────────────────────────────────────────────────────────────

/// Remove ambient token variables from a `gh` child, so the call checks
/// the profile (or the given token) and not a shell credential.
fn without_token_env(mut cmd: Command) -> Command {
    for var in GH_TOKEN_ENV_VARS {
        cmd.env_remove(var);
    }
    cmd
}

fn run_git_config(dir: &Path, key: &str, value: &str) -> Result<()> {
    let status = Command::new("git")
        .args(["config", "--local", key, value])
        .current_dir(dir)
        .status()
        .with_context(|| format!("Failed to run git config --local {} {}", key, value))?;

    if !status.success() {
        anyhow::bail!("git config --local {} {} failed", key, value);
    }
    Ok(())
}

fn get_git_config(dir: &Path, key: &str) -> Option<String> {
    Command::new("git")
        .args(["config", "--local", key])
        .current_dir(dir)
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                Some(String::from_utf8_lossy(&o.stdout).trim().to_string())
            } else {
                None
            }
        })
}

#[cfg(test)]
mod tests {

    #[test]
    fn test_gh_profile_dir_stays_inside_gh_profiles() {
        let base = std::path::Path::new("/cfg");
        assert_eq!(
            gh_profile_dir(base, "octocat"),
            base.join("gh-profiles/octocat")
        );
        for evil in [
            "../../etc",
            "/etc/passwd",
            "..",
            ".",
            "",
            "a/../../b",
            "C:\\x",
        ] {
            let dir = gh_profile_dir(base, evil);
            assert_eq!(
                dir.parent(),
                Some(base.join("gh-profiles").as_path()),
                "{evil}"
            );
            let name = dir.file_name().unwrap().to_str().unwrap().to_string();
            assert!(
                name != ".." && name != "." && !name.contains('/'),
                "{evil}: {name}"
            );
        }
    }

    use super::*;

    #[test]
    fn test_keyring_token_command_uses_secure_storage_only() {
        let cmd = keyring_token_command("github.com", Some("octocat"));
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "auth",
                "token",
                "--secure-storage",
                "--hostname",
                "github.com",
                "--user",
                "octocat"
            ]
        );
        let removed: Vec<_> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for var in GH_TOKEN_ENV_VARS.iter().chain(["GH_CONFIG_DIR"].iter()) {
            assert!(removed.iter().any(|r| r == var), "{var} not removed");
        }
    }

    fn tmp_dir(suffix: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nexus-git-test-{}-{}", std::process::id(), suffix));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn test_verify_values_align_status_before_expected() {
        // A long value (signing key fingerprint length).
        let long = "0123456789ABCDEF".repeat(3);
        let rows = vec![
            (
                "user.name",
                "local=dev".to_string(),
                style("OK").green().to_string(),
                "expected=dev".to_string(),
            ),
            (
                "user.signingkey",
                format!("local={long}"),
                style("MISMATCH").red().to_string(),
                format!("expected={long}"),
            ),
            (
                "commit.gpgsign",
                style("(not set)").dim().to_string(),
                "OK".to_string(),
                "expected=true".to_string(),
            ),
        ];
        let plain: Vec<String> = verify_values(&rows)
            .iter()
            .map(|v| console::strip_ansi_codes(v).into_owned())
            .collect();
        // The status comes before the expected value ...
        assert!(plain[0].find("[OK]").unwrap() < plain[0].find("expected=").unwrap());
        // ... and starts in the same column on every row, styled or not.
        let col = plain[0].find('[').unwrap();
        assert!(plain.iter().all(|v| v.find('[') == Some(col)));
        assert_eq!(col, format!("local={long}").len() + 3);
        // The expected values line up too.
        let exp = plain[0].find("expected=").unwrap();
        assert!(plain.iter().all(|v| v.find("expected=") == Some(exp)));
    }

    #[test]
    fn test_gh_profile_dir_is_scoped_under_config_dir() {
        let config_dir = Path::new("/home/user/.config/nexus");
        assert_eq!(
            gh_profile_dir(config_dir, "octocat"),
            Path::new("/home/user/.config/nexus/gh-profiles/octocat")
        );
    }

    #[test]
    fn test_ensure_gh_profile_dir_creates_with_owner_only_permissions() {
        let base = tmp_dir("ensure-profile");
        let dir = ensure_gh_profile_dir(&base, "octocat").unwrap();
        assert!(dir.exists());
        assert_eq!(dir, base.join("gh-profiles").join("octocat"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "expected owner-only permissions, got {mode:o}");
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn test_ensure_gh_profile_dir_is_idempotent() {
        let base = tmp_dir("ensure-profile-idempotent");
        let dir1 = ensure_gh_profile_dir(&base, "octocat").unwrap();
        let dir2 = ensure_gh_profile_dir(&base, "octocat").unwrap();
        assert_eq!(dir1, dir2);
        assert!(dir2.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    // ── classify_gh_verify_output (pure core of gh_verify_login) ───────────

    #[test]
    fn test_classify_gh_verify_ok_no_expected_user() {
        match classify_gh_verify_output(true, b"octocat\n", None) {
            GhVerifyStatus::Ok { active } => assert_eq!(active, "octocat"),
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[test]
    fn test_classify_gh_verify_ok_matches_expected_user() {
        match classify_gh_verify_output(true, b"octocat\n", Some("octocat")) {
            GhVerifyStatus::Ok { active } => assert_eq!(active, "octocat"),
            other => panic!("expected Ok, got {other:?}"),
        }
    }

    #[test]
    fn test_classify_gh_verify_ok_case_insensitive_match() {
        match classify_gh_verify_output(true, b"octocat\n", Some("OctoCat")) {
            GhVerifyStatus::Ok { .. } => {}
            other => panic!("expected Ok (case-insensitive match), got {other:?}"),
        }
    }

    #[test]
    fn test_classify_gh_verify_mismatch() {
        match classify_gh_verify_output(true, b"octocat\n", Some("someone-else")) {
            GhVerifyStatus::Mismatch { active, expected } => {
                assert_eq!(active, "octocat");
                assert_eq!(expected, "someone-else");
            }
            other => panic!("expected Mismatch, got {other:?}"),
        }
    }

    #[test]
    fn test_classify_gh_verify_not_logged_in_on_failure() {
        assert_eq!(
            classify_gh_verify_output(false, b"", None),
            GhVerifyStatus::NotLoggedIn
        );
    }

    #[test]
    fn test_classify_gh_verify_not_logged_in_on_empty_stdout() {
        // Success exit code but no login line is treated as not logged in,
        // not a false "Ok" with an empty active user.
        assert_eq!(
            classify_gh_verify_output(true, b"\n", None),
            GhVerifyStatus::NotLoggedIn
        );
    }

    // ── resolve_gh_seed_token_with (pure core of resolve_gh_seed_token) ────
    // Test requirement: "seeding per source".

    #[test]
    fn test_resolve_seed_token_keyring_source_uses_only_keyring() {
        let token = resolve_gh_seed_token_with(
            "keyring",
            "github.com",
            || Some("keyring-token".to_string()),
            |_| Some("env-token".to_string()),
        );
        assert_eq!(token, Some("keyring-token".to_string()));
    }

    #[test]
    fn test_resolve_seed_token_keyring_source_none_if_keyring_empty() {
        // Must not silently fall back to env vars when source is
        // explicitly "keyring".
        let token = resolve_gh_seed_token_with(
            "keyring",
            "github.com",
            || None,
            |_| Some("env-token".to_string()),
        );
        assert_eq!(token, None);
    }

    #[test]
    fn test_resolve_seed_token_env_source_reads_named_var_only() {
        let token = resolve_gh_seed_token_with(
            "env:MY_CUSTOM_TOKEN_VAR",
            "github.com",
            || Some("keyring-token".to_string()),
            |var| {
                assert_eq!(var, "MY_CUSTOM_TOKEN_VAR");
                Some("custom-var-token".to_string())
            },
        );
        assert_eq!(token, Some("custom-var-token".to_string()));
    }

    #[test]
    fn test_resolve_seed_token_env_source_none_if_var_unset() {
        let token = resolve_gh_seed_token_with(
            "env:MISSING_VAR",
            "github.com",
            || Some("keyring-token".to_string()),
            |_| None,
        );
        assert_eq!(token, None);
    }

    #[test]
    fn test_resolve_seed_token_auto_prefers_keyring() {
        let token = resolve_gh_seed_token_with(
            "auto",
            "github.com",
            || Some("keyring-token".to_string()),
            |_| Some("gh-token".to_string()),
        );
        assert_eq!(token, Some("keyring-token".to_string()));
    }

    #[test]
    fn test_resolve_seed_token_auto_falls_back_to_gh_token() {
        let token = resolve_gh_seed_token_with(
            "auto",
            "github.com",
            || None,
            |var| {
                if var == "GH_TOKEN" {
                    Some("gh-token".to_string())
                } else {
                    None
                }
            },
        );
        assert_eq!(token, Some("gh-token".to_string()));
    }

    #[test]
    fn test_resolve_seed_token_auto_falls_back_to_github_token_last() {
        let token = resolve_gh_seed_token_with(
            "auto",
            "github.com",
            || None,
            |var| {
                if var == "GITHUB_TOKEN" {
                    Some("github-token".to_string())
                } else {
                    None
                }
            },
        );
        assert_eq!(token, Some("github-token".to_string()));
    }

    #[test]
    fn test_enterprise_host_uses_its_own_token_variables() {
        let env = |var: &str| Some(var.to_string());
        for (host, var) in [
            ("github.com", "GH_TOKEN"),
            ("GitHub.com", "GH_TOKEN"),
            ("tenant.ghe.com", "GH_TOKEN"),
            ("ghe.example.com", "GH_ENTERPRISE_TOKEN"),
        ] {
            let seed = resolve_gh_seed_token_with("auto", host, || None, env);
            assert_eq!(seed.as_deref(), Some(var), "{host}");
            let cmd = verify_token_command("t", host);
            let set: Vec<_> = cmd.get_envs().filter(|(_, v)| v.is_some()).collect();
            assert_eq!(set, [(var.as_ref(), Some("t".as_ref()))], "{host}");
        }
        // A github.com token is not offered to another server.
        let only_public = |var: &str| (var == "GH_TOKEN").then(|| "t".to_string());
        let seed = resolve_gh_seed_token_with("auto", "ghe.example.com", || None, only_public);
        assert_eq!(seed, None);
    }

    #[test]
    fn test_resolve_seed_token_auto_none_when_all_sources_empty() {
        let token = resolve_gh_seed_token_with("auto", "github.com", || None, |_| None);
        assert_eq!(token, None);
    }

    #[test]
    fn test_resolve_seed_token_prompt_source_never_looks_up() {
        let token = resolve_gh_seed_token_with(
            "prompt",
            "github.com",
            || panic!("prompt must not read the keyring"),
            |_| panic!("prompt must not read env vars"),
        );
        assert_eq!(token, None);
    }

    #[test]
    fn test_resolve_seed_token_unknown_source_defaults_to_auto_behavior() {
        // Defensive default: an unrecognized source string still tries
        // keyring/GH_TOKEN/GITHUB_TOKEN rather than silently resolving no
        // token at all.
        let token = resolve_gh_seed_token_with(
            "some-future-source-value",
            "github.com",
            || Some("keyring-token".to_string()),
            |_| None,
        );
        assert_eq!(token, Some("keyring-token".to_string()));
    }
}
