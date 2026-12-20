//! The encrypted env file `secrets/nexus.enc.env` (sops, dotenv format).
//!
//! Only a project set to `policy.env_secrets = sops` in Nexus uses it, and
//! such a project uses nothing else: the file replaces `.env.nexus.local`.
//! `nexus run` decrypts it with `sops` in memory, right before the tool
//! starts, and nothing else decrypts it. Key names are readable without a
//! key, so every other check works on the names.
//!
//! The file is tracked by git and its recipients are public keys, so anyone
//! who can push can write one that decrypts: it is trusted like a platform
//! default, not like the operator's own file. Before `sops` runs, the file
//! must name age recipients and no other key source, which could make `sops`
//! contact a server of the author's choice.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context};
use nexus_core::api::NexusClient;
use nexus_core::auth::PROJECT_TOKEN_ENV;
use nexus_core::config;

use super::env_filter::{EnvFilter, Mode, Verdict};
use super::preflight::CheckResult;

pub(crate) const FILE: &str = "secrets/nexus.enc.env";

/// The allow-list is enforced for this file from the start.
pub(crate) const MODE: Mode = Mode::Enforce;

const MIN_SOPS: (u64, u64, u64) = (3, 13, 3);

/// Metadata keys besides `sops_age__*` that name no key source.
const METADATA: &[&str] = &[
    "sops_version",
    "sops_lastmodified",
    "sops_mac",
    "sops_mac_only_encrypted",
    "sops_shamir_threshold",
    "sops_unencrypted_suffix",
    "sops_encrypted_suffix",
    "sops_unencrypted_regex",
    "sops_encrypted_regex",
    "sops_unencrypted_comment_regex",
    "sops_encrypted_comment_regex",
];

const SETTING: &str = "policy.env_secrets";

/// The project's `policy.env_secrets`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Setting {
    /// `.env.nexus.local`; also what a backend without the setting means.
    Plain,
    Sops,
    /// A value this version does not know: nothing may be assumed.
    Unknown,
}

impl Setting {
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            None | Some("plain") => Setting::Plain,
            Some("sops") => Setting::Sops,
            Some(_) => Setting::Unknown,
        }
    }

    /// What the last pull or online run recorded for `project_id`.
    pub fn recorded(workspace: &Path, project_id: &str) -> Self {
        let project = config::load_linked_project(Some(workspace)).ok().flatten();
        Self::parse(
            project
                .filter(|p| p.id == project_id)
                .and_then(|p| p.env_secrets)
                .as_deref(),
        )
    }

    /// Ask Nexus, else take the recorded value.
    pub async fn fetch(client: &NexusClient, project_id: &str, workspace: &Path) -> Self {
        match client.get_project_settings(project_id).await {
            Ok(s) => Self::parse(s.settings.get(SETTING).and_then(|v| v.as_str())),
            Err(_) => Self::recorded(workspace, project_id),
        }
    }

    /// Whether `.env.nexus.local` is out of use.
    pub fn encrypted(self) -> bool {
        self != Setting::Plain
    }
}

/// What the file shows without a key.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Encrypted {
    pub names: BTreeSet<String>,
    /// A recipient that needs the YubiKey plugin.
    yubikey: bool,
}

/// Whether there is such a file, whatever the project's setting.
pub(crate) fn exists(workspace: &Path) -> bool {
    std::fs::symlink_metadata(workspace.join(FILE)).is_ok()
}

/// The readable part of the file, `None` for a project that does not use
/// one. An error means there is no usable file, and nothing else may take
/// its place.
pub(crate) fn inspect(workspace: &Path, setting: Setting) -> anyhow::Result<Option<Encrypted>> {
    match setting {
        Setting::Plain => return Ok(None),
        Setting::Unknown => bail!(
            "this version does not know the project's {SETTING} setting; update the Nexus CLI"
        ),
        Setting::Sops if !exists(workspace) => bail!(
            "the project is set to {SETTING} = sops, but there is no {FILE}; .env.nexus.local \
             is not used instead"
        ),
        Setting::Sops => {}
    }
    let path = workspace.join(FILE);
    if !std::fs::symlink_metadata(&path)?.is_file() {
        bail!("{FILE} is not a regular file");
    }
    let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {FILE}"))?;
    parse(&text)
        .map(Some)
        .with_context(|| format!("{FILE} is not used"))
}

fn parse(text: &str) -> anyhow::Result<Encrypted> {
    let mut names = BTreeSet::new();
    let (mut recipients, mut mac, mut yubikey) = (false, false, false);
    // Split like sops: at line feeds, without trimming, so that no line
    // means one thing here and another there.
    for (i, line) in text.split('\n').enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let key = line.split_once('=').map_or("", |(k, _)| k);
        let value = &line[(key.len() + 1).min(line.len())..];
        let plain = key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !plain {
            bail!("line {} is not NAME=value", i + 1);
        }
        if !key.to_ascii_lowercase().starts_with("sops_") {
            names.insert(key.to_string());
        } else if key.starts_with("sops_age__") {
            if key.ends_with("recipient") {
                recipients = true;
                yubikey |= value.starts_with("age1tag") || value.starts_with("age1yubikey");
            }
        } else if METADATA.contains(&key) {
            mac |= key == "sops_mac";
        } else {
            bail!("its sops metadata has {key}; only age recipients are accepted");
        }
    }
    if !recipients || !mac {
        bail!("it is not encrypted with sops for an age recipient");
    }
    Ok(Encrypted { names, yubikey })
}

/// [`EnvFilter::verdict`] for a variable of the encrypted file.
pub(crate) fn verdict(filter: &EnvFilter, key: &str, value: &str) -> Verdict {
    let upper = key.to_ascii_uppercase();
    if upper == PROJECT_TOKEN_ENV {
        return Verdict::Refused("the project token comes from the CLI's own store");
    }
    if upper.starts_with("ANTHROPIC_") || upper.ends_with("_BASE_URL") {
        return Verdict::Refused(
            "model endpoint and credential variables are only taken from the shell here",
        );
    }
    filter.verdict(key, value, false)
}

/// The row for a file the project does not use.
pub(crate) fn unused_note(workspace: &Path, setting: Setting) -> Option<String> {
    (setting == Setting::Plain && exists(workspace))
        .then(|| format!("{FILE} is not used: the project is not set to {SETTING} = sops in Nexus"))
}

/// The variables of the file that the allow-list keeps from the agent. The
/// repository chose them, so there is no transition as for the other files.
pub(crate) fn not_allowed(filter: &EnvFilter, enc: &Encrypted) -> Option<CheckResult> {
    let names: Vec<&str> = enc
        .names
        .iter()
        .filter(|k| verdict(filter, k, "") == Verdict::NotAllowed)
        .map(String::as_str)
        .collect();
    (!names.is_empty()).then(|| {
        CheckResult::Warn(format!(
            "not on the allow-list, not exported to the agent from {FILE}: {}. Allow a name with \
             [env] allow = [\"NAME\"] in .nexus/config.toml",
            names.join(", ")
        ))
    })
}

/// `sops 3.13.3 (latest)` and similar.
fn sops_version(text: &str) -> Option<(u64, u64, u64)> {
    super::dispatch_runner::parse_version(text.trim().strip_prefix("sops ")?)
}

/// Whether a usable `sops` is on PATH; the error says what to do.
pub(crate) fn check_sops() -> anyhow::Result<()> {
    let (a, b, c) = MIN_SOPS;
    let need = format!("{FILE} needs sops {a}.{b}.{c} or later on PATH");
    let out = Command::new("sops")
        .arg("--version")
        .env("SOPS_DISABLE_VERSION_CHECK", "1")
        .stdin(Stdio::null())
        .output();
    let out = match out {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
            "{need}, and there is none; add sops to the project's devbox and start from there"
        ),
        Err(e) => bail!("{need}; it could not be started: {e}"),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    match sops_version(text.lines().next().unwrap_or_default()) {
        Some(v) if v >= MIN_SOPS => Ok(()),
        Some((x, y, z)) => bail!("{need}; found {x}.{y}.{z}"),
        None => bail!("{need}; its version could not be read"),
    }
}

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|dir| dir.join(program).is_file()))
}

/// Decrypt the file in memory. `sops` keeps the terminal for the PIN and
/// touch prompts and for its own error message; only the values go through
/// a pipe, and no value is printed or written.
pub(crate) fn decrypt(
    workspace: &Path,
    enc: &Encrypted,
) -> anyhow::Result<HashMap<String, String>> {
    check_sops()?;
    let mut cmd = Command::new("sops");
    cmd.args(["decrypt", "--input-type", "dotenv"])
        .args(["--output-type", "dotenv", FILE])
        .current_dir(workspace)
        .env("SOPS_DISABLE_VERSION_CHECK", "1")
        .stdin(Stdio::inherit())
        .stderr(Stdio::inherit());
    // On macOS sops looks in ~/Library/Application Support by default.
    let mut no_identity = None;
    if std::env::var_os("SOPS_AGE_KEY_FILE").is_none() {
        let keys = std::env::var_os("HOME")
            .map(|h| Path::new(&h).join(".config/sops/age/keys.txt"))
            .unwrap_or_default();
        if keys.is_file() {
            cmd.env("SOPS_AGE_KEY_FILE", &keys);
        } else {
            no_identity = Some(keys);
        }
    }
    let out = cmd.output().context("sops could not be started")?;
    if !out.status.success() {
        let mut hint = String::new();
        if let Some(keys) = no_identity {
            hint += &format!(" There is no age identity file at {}.", keys.display());
        }
        if enc.yubikey && !on_path("age-plugin-yubikey") {
            hint += " age-plugin-yubikey is not on PATH.";
        }
        if hint.is_empty() && enc.yubikey {
            hint += " Check that the YubiKey is plugged in, then enter the PIN and touch it.";
        }
        bail!(
            "could not decrypt {FILE}; the message of sops is above.{hint} Nothing was started, \
             and .env.nexus.local is not used instead"
        );
    }
    let text = String::from_utf8(out.stdout)
        .map_err(|_| anyhow::anyhow!("{FILE} does not decrypt to text"))?;
    Ok(super::run::parse_env_text(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = "sops_age__list_0__map_enc=x\n\
        sops_age__list_0__map_recipient=age1tagpq1abc\n\
        sops_lastmodified=2026-12-20T00:00:00Z\nsops_mac=ENC[x]\nsops_version=3.13.3\n";

    #[test]
    fn test_names_are_read_without_a_key() {
        let e = parse(&format!("#ENC[c]\nB_KEY=ENC[x]\nA_KEY=ENC[a=b]\n\n{META}")).unwrap();
        assert_eq!(e.names.iter().collect::<Vec<_>>(), ["A_KEY", "B_KEY"]);
        assert!(e.yubikey);
        let soft = META.replace("age1tagpq1", "age1");
        assert!(!parse(&soft).unwrap().yubikey);
    }

    #[test]
    fn test_only_age_metadata_is_accepted() {
        for key in [
            "sops_kms__list_0__map_arn",
            "sops_gcp_kms__list_0__map_resource_id",
            "sops_azure_kv__list_0__map_vault_url",
            "sops_hc_vault__list_0__map_vault_address",
            "sops_pgp__list_0__map_fp",
            "sops_key_groups__list_0__map_hc_vault__list_0__map_vault_address",
            "SOPS_KMS__list_0__map_arn",
            "sops_new_source",
        ] {
            let e = parse(&format!("A=ENC[x]\n{META}{key}=x\n")).unwrap_err();
            assert!(e.to_string().contains("only age"), "{key}: {e}");
        }
    }

    #[test]
    fn test_unencrypted_or_odd_files_are_refused() {
        for text in ["", "A=plain\n", "A=x\nsops_mac=x\n"] {
            let e = parse(text).unwrap_err().to_string();
            assert!(e.contains("not encrypted"), "{e}");
        }
        for line in [" sops_kms=x", "export A=x", "no value", "=x", "A\r=x"] {
            let e = parse(&format!("{META}{line}\n")).unwrap_err().to_string();
            assert!(e.contains("line 6"), "{line:?}: {e}");
        }
    }

    #[test]
    fn test_verdicts() {
        let f = EnvFilter::new(vec!["MYAPP_*".into(), "ANTHROPIC_API_KEY".into()]);
        for key in [
            "NEXUS_PROJECT_TOKEN",
            "ANTHROPIC_API_KEY",
            "OPENAI_BASE_URL",
            "NEXUS_API_URL",
            "NODE_OPTIONS",
            "NEXUS_TRUSTED_SENTRY_HOSTS",
        ] {
            assert!(matches!(verdict(&f, key, ""), Verdict::Refused(_)), "{key}");
        }
        assert_eq!(verdict(&f, "SENTRY_ACCESS_TOKEN", ""), Verdict::Allowed);
        assert_eq!(verdict(&f, "MYAPP_KEY", ""), Verdict::Allowed);
        assert_eq!(verdict(&f, "OTHER_KEY", ""), Verdict::NotAllowed);
    }

    #[test]
    fn test_setting_decides_not_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        assert_eq!(Setting::parse(None), Setting::Plain);
        assert_eq!(Setting::parse(Some("plain")), Setting::Plain);
        assert_eq!(Setting::parse(Some("vault")), Setting::Unknown);
        assert_eq!(Setting::parse(Some("")), Setting::Unknown);
        assert!(inspect(ws, Setting::Plain).unwrap().is_none());
        assert!(unused_note(ws, Setting::Plain).is_none());
        assert!(inspect(ws, Setting::Sops).is_err());
        std::fs::create_dir(ws.join("secrets")).unwrap();
        std::fs::write(ws.join(FILE), META).unwrap();
        assert!(inspect(ws, Setting::Plain).unwrap().is_none());
        assert!(unused_note(ws, Setting::Plain).is_some());
        assert!(inspect(ws, Setting::Sops).unwrap().is_some());
        assert!(inspect(ws, Setting::Unknown).is_err());
    }

    #[test]
    fn test_sops_version() {
        assert_eq!(sops_version("sops 3.13.3 (latest)\n"), Some((3, 13, 3)));
        assert_eq!(sops_version("sops 3.14.0"), Some((3, 14, 0)));
        assert!(sops_version("sops 3.9.10").unwrap() < MIN_SOPS);
        assert_eq!(sops_version("other 3.13.3"), None);
    }
}
