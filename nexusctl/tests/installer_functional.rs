//! Functional tests for `install.sh` with stand-ins for `curl`, `cargo` and
//! `rustc`: the source build when a release has no binary for the platform.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

fn program(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run the installer against a release `v9.8.7` without assets. The
/// stand-in for cargo logs its arguments and installs a small script.
fn install(root: &Path, bin_dir: &Path, rust: &str) -> Output {
    let tools = root.join("tools");
    std::fs::create_dir_all(&tools).unwrap();
    program(
        &tools,
        "curl",
        r#"while [ $# -gt 0 ]; do [ "$1" = -o ] && out=$2; shift; done
printf '{"tag_name":"v9.8.7","assets":[]}' > "$out"; printf 200"#,
    );
    program(&tools, "gh", "exit 1");
    program(&tools, "rustc", &format!("echo 'rustc {rust} (test)'"));
    program(
        &tools,
        "cargo",
        r#"echo "$*" >> "$HOME/cargo.log"
while [ $# -gt 0 ]; do [ "$1" = --root ] && root=$2; shift; done
mkdir -p "$root/bin"; printf '#!/bin/sh\necho nexus 9.8.7\n' > "$root/bin/nexus""#,
    );
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../install.sh");
    Command::new("/bin/bash")
        .arg(script)
        .env_clear()
        .env(
            "PATH",
            format!("{}:{}", tools.display(), std::env::var("PATH").unwrap()),
        )
        .env("HOME", root)
        .env("NEXUS_BIN_DIR", bin_dir)
        .env("NEXUS_NO_MAN", "1")
        .output()
        .unwrap()
}

#[test]
fn the_source_build_uses_the_release_tag_and_the_chosen_directory() {
    let root = tempfile::tempdir().unwrap();
    let bin_dir = root.path().join("chosen");
    let out = install(root.path(), &bin_dir, "1.86.0");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("nexus 9.8.7"), "{text}");
    assert!(bin_dir.join("nexus").is_file());
    let log = std::fs::read_to_string(root.path().join("cargo.log")).unwrap();
    assert!(log.contains("--tag v9.8.7"), "{log}");
    assert!(log.contains("--locked"), "{log}");
    assert_eq!(log.lines().count(), 1, "{log}");
}

#[test]
fn the_source_build_needs_the_documented_rust_version() {
    let root = tempfile::tempdir().unwrap();
    let bin_dir = root.path().join("chosen");
    let out = install(root.path(), &bin_dir, "1.85.1");
    assert!(!out.status.success());
    assert!(!bin_dir.join("nexus").exists());
    // The installer and the manifest name the same version.
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.toml"))
            .unwrap();
    let minimum = manifest
        .lines()
        .find_map(|l| l.strip_prefix("rust-version = \""))
        .unwrap()
        .trim_end_matches('"');
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(&format!("Rust >= {minimum} required")),
        "{err}"
    );
}

#[test]
fn a_binary_that_cannot_be_placed_is_an_error() {
    let root = tempfile::tempdir().unwrap();
    let locked = root.path().join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let taken = root.path().join("taken");
    std::fs::create_dir_all(taken.join("nexus")).unwrap();
    for dir in [&locked, &taken] {
        let out = install(root.path(), dir, "1.86.0");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{}", dir.display());
        assert!(err.contains("nothing was installed"), "{err}");
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
}
