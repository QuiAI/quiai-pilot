//! Exercise the bundled installer without contacting GitHub or touching the
//! developer's installation. Only the release API and downloads are fixtures.
#![cfg(any(target_os = "linux", target_os = "macos"))]
use serde_json::{Value, json};
use std::{env, fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn check_and_upgrade_in_place() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let bin = home.join("test bin");
    fs::create_dir(&bin).unwrap();
    let exe = bin.join("qpilot");
    fs::copy(env!("CARGO_BIN_EXE_qpilot"), &exe).unwrap();
    let skill = home.join(".agents/skills/quiteer-pilot/SKILL.md");
    script(
        &bin.join("curl"),
        r#"#!/bin/sh
set -eu
for arg in "$@"; do
    case "$arg" in
        https://api.github.com/repos/TaiAiAc/quiteer-pilot/releases/latest)
            printf '{"tag_name":"v%s"}' "$TAG"; exit 0 ;;
        https://github.com/TaiAiAc/quiteer-pilot/releases/download/v"$TAG"/*) file=${arg##*/} ;;
    esac
done
case "$file" in
    SHA256SUMS.txt) printf '%s  %s\n' "$DIGEST" "$ARCHIVE" > "$arg" ;;
    "$ARCHIVE") cp "$HOME/fixture.tar.gz" "$arg" ;;
    *) exit 1 ;;
esac
"#,
    );
    // Use an executable with a distinct Skill so the old binary cannot satisfy the test.
    script(
        &home.join("qpilot"),
        r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo "quiteer-pilot 999.0.0"; exit 0; fi
test "$*" = "install-skill --force"
echo 'new skill' > "$HOME/.agents/skills/quiteer-pilot/SKILL.md"
echo '{"ok":true,"changed":true}'
"#,
    );
    assert!(
        Command::new("tar")
            .current_dir(home)
            .args(["-czf", "fixture.tar.gz", "qpilot"])
            .status()
            .unwrap()
            .success()
    );
    let digest = Command::new(if cfg!(target_os = "linux") {
        "sha256sum"
    } else {
        "shasum"
    })
    .args(if cfg!(target_os = "linux") {
        &[][..]
    } else {
        &["-a", "256"][..]
    })
    .arg(home.join("fixture.tar.gz"))
    .output()
    .unwrap();
    let digest = String::from_utf8(digest.stdout).unwrap();
    let current = env!("CARGO_PKG_VERSION");
    let newer = "999.0.0";
    let target = match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => return,
    };
    let run = |args: &[&str], tag: &str, checksum: &str, code: i32| {
        let out = Command::new(&exe)
            .current_dir(home)
            .env("HOME", home)
            .env("QPILOT_CACHE", home.join("unused"))
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("TAG", tag)
            .env("QPILOT_RELEASE_TAG", "v0.0.1")
            .env("DIGEST", checksum)
            .env("ARCHIVE", format!("qpilot-{target}.tar.gz"))
            .args(["upgrade", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        assert!(!home.join("unused").exists());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(
        run(&["--check", "--with-skill"], newer, "", 0),
        json!({
            "ok":true,"current":current,"latest":newer,"upToDate":false,"upgraded":false,"skillUpdated":false
        })
    );
    assert_eq!(run(&[], current, "", 0)["upToDate"], true);
    assert!(!skill.exists());
    assert_eq!(run(&["--with-skill"], current, "", 0)["skillUpdated"], true);
    assert_eq!(
        fs::read_to_string(&skill).unwrap(),
        include_str!("../SKILL.md")
    );
    fs::write(&skill, "custom").unwrap();
    assert_eq!(run(&["--with-skill"], newer, "bad", 2)["ok"], false);
    // Even a valid checksum cannot authorize installing the wrong release.
    let checksum = digest.split_whitespace().next().unwrap();
    let mismatch = run(&["--with-skill"], "999.0.1", checksum, 2);
    assert!(mismatch.to_string().contains("version does not match"));
    assert_eq!(run(&["--check"], current, "", 0)["current"], current);
    assert_eq!(fs::read_to_string(&skill).unwrap(), "custom");
    let report = run(&["--with-skill"], newer, checksum, 0);
    assert_eq!(report["upgraded"], true);
    assert_eq!(report["skillUpdated"], true);
    assert_eq!(fs::read_to_string(skill).unwrap(), "new skill\n");
}

#[test]
fn upgrade_reports_installed_version_when_skill_refresh_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let bin = home.join("bin");
    fs::create_dir(&bin).unwrap();
    let exe = bin.join("qpilot");
    fs::copy(env!("CARGO_BIN_EXE_qpilot"), &exe).unwrap();
    let skill = home.join(".agents/skills/quiteer-pilot/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(&skill, "custom").unwrap();
    script(
        &bin.join("curl"),
        r#"#!/bin/sh
set -eu
for arg in "$@"; do
    case "$arg" in
        https://api.github.com/repos/TaiAiAc/quiteer-pilot/releases/latest)
            printf '{"tag_name":"v%s"}' "$TAG"; exit 0 ;;
        https://github.com/TaiAiAc/quiteer-pilot/releases/download/v"$TAG"/*) file=${arg##*/} ;;
    esac
done
case "$file" in
    SHA256SUMS.txt) printf '%s  %s\n' "$DIGEST" "$ARCHIVE" > "$arg" ;;
    "$ARCHIVE") cp "$HOME/fixture.tar.gz" "$arg" ;;
    *) exit 1 ;;
esac
"#,
    );
    // Replacement succeeds and reports the new version, but Skill refresh fails.
    script(
        &home.join("qpilot"),
        r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo "quiteer-pilot 999.0.0"; exit 0; fi
echo 'skill refresh failed' >&2
exit 1
"#,
    );
    assert!(
        Command::new("tar")
            .current_dir(home)
            .args(["-czf", "fixture.tar.gz", "qpilot"])
            .status()
            .unwrap()
            .success()
    );
    let target = match (env::consts::OS, env::consts::ARCH) {
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => return,
    };
    let digest = Command::new(if cfg!(target_os = "linux") {
        "sha256sum"
    } else {
        "shasum"
    })
    .args(if cfg!(target_os = "linux") {
        &[][..]
    } else {
        &["-a", "256"][..]
    })
    .arg(home.join("fixture.tar.gz"))
    .output()
    .unwrap();
    let digest = String::from_utf8(digest.stdout).unwrap();
    let checksum = digest.split_whitespace().next().unwrap();
    let out = Command::new(&exe)
        .current_dir(home)
        .env("HOME", home)
        .env("QPILOT_CACHE", home.join("unused"))
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("TAG", "999.0.0")
        .env("DIGEST", checksum)
        .env("ARCHIVE", format!("qpilot-{target}.tar.gz"))
        .args(["upgrade", "--json", "--with-skill"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert_eq!(report["upgraded"], true);
    assert_eq!(report["installedVersion"], "999.0.0");
    assert_eq!(report["skillUpdated"], false);
    assert_eq!(report["stage"], "skill");
    assert!(
        report["error"]
            .as_str()
            .unwrap()
            .contains("Skill refresh failed"),
        "{report}"
    );
    assert_eq!(fs::read_to_string(&skill).unwrap(), "custom");
    assert!(
        String::from_utf8_lossy(&Command::new(&exe).arg("--version").output().unwrap().stdout)
            .trim()
            == "quiteer-pilot 999.0.0"
    );
}
