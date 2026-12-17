//! Local self-update. Use the platform HTTPS client and the same checked
//! installers as a fresh install, even when no source checkout is present.
use crate::skill;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, process::Command};

const API: &str = "https://api.github.com/repos/TaiAiAc/quiteer-pilot/releases/latest";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

fn normalize_tag(tag: &str) -> &str {
    let tag = tag.trim();
    tag.strip_prefix('v').unwrap_or(tag)
}

// Compare stable release components numerically. Never downgrade a newer build.
fn version(s: &str) -> Result<[u64; 3]> {
    let mut parts = s.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        *number = parts
            .next()
            .and_then(|p| p.parse().ok())
            .context("expected a stable x.y.z release version")?;
    }
    ensure!(
        parts.next().is_none(),
        "expected a stable x.y.z release version"
    );
    Ok(numbers)
}

// Keep child progress and diagnostics out of the CLI's single JSON response.
fn output(cmd: &mut Command, operation: &str) -> Result<Vec<u8>> {
    let result = cmd
        .output()
        .with_context(|| format!("could not start {operation}"))?;
    ensure!(
        result.status.success(),
        "{operation} failed ({}): {}",
        result.status,
        String::from_utf8_lossy(&result.stderr)
            .trim()
            .chars()
            .take(500)
            .collect::<String>()
    );
    Ok(result.stdout)
}

#[cfg(windows)]
fn powershell() -> Command {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"]);
    cmd
}

fn fetch_latest_tag() -> Result<String> {
    #[cfg(windows)]
    let bytes = output(powershell().arg(format!(
        "$ErrorActionPreference='Stop'; Invoke-RestMethod -Uri '{API}' -TimeoutSec 30 | Select-Object tag_name | ConvertTo-Json -Compress"
    )), "GitHub release query")?;
    #[cfg(unix)]
    let bytes = output(
        Command::new("curl").args(["-fsSL", "--max-time", "30", API]),
        "GitHub release query",
    )?;

    let release: Value =
        serde_json::from_slice(&bytes).context("invalid GitHub release response")?;
    let tag = release["tag_name"]
        .as_str()
        .context("release missing tag_name")?;
    Ok(tag.trim().to_owned())
}

fn install(tag: &str, with_skill: bool) -> Result<bool> {
    let exe = env::current_exe()?;
    let dir = exe.parent().context("executable has no parent directory")?;
    let installed = dir.join(format!("qpilot{}", env::consts::EXE_SUFFIX));
    ensure!(
        exe == installed,
        "cannot upgrade a renamed executable in place: {}",
        exe.display()
    );

    #[cfg(windows)]
    let mut cmd = powershell();
    #[cfg(windows)]
    cmd.arg(include_str!("../scripts/install.ps1"));
    #[cfg(unix)]
    let mut cmd = Command::new("sh");
    #[cfg(unix)]
    cmd.args(["-c", include_str!("../scripts/install.sh")]);

    output(
        cmd.env("QPILOT_INSTALL_DIR", dir)
            .env("QPILOT_RELEASE_TAG", tag)
            .env_remove("QPILOT_RELEASE_DIR"),
        "qpilot installer",
    )?;
    let banner = output(
        Command::new(&installed).arg("--version"),
        "installed qpilot",
    )?;
    ensure!(
        String::from_utf8_lossy(&banner).split_whitespace().last() == Some(normalize_tag(tag)),
        "installed version does not match GitHub release {tag}"
    );
    if !with_skill {
        return Ok(false);
    }
    // This process still contains the old SKILL.md after the executable is replaced.
    let bytes = output(
        Command::new(&installed).args(["install-skill", "--force"]),
        "new qpilot install-skill",
    )
    .context("qpilot upgraded but Skill refresh failed")?;
    let report: Value = serde_json::from_slice(&bytes)?;
    report["changed"]
        .as_bool()
        .context("invalid install-skill response")
}

fn installed_exe(exe: &std::path::Path) -> Result<std::path::PathBuf> {
    let dir = exe.parent().context("executable has no parent directory")?;
    Ok(dir.join(format!("qpilot{}", env::consts::EXE_SUFFIX)))
}

// Running the current path after replacement executes the new binary.
fn installed_version(exe: &std::path::Path) -> Option<String> {
    let output = Command::new(exe).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .last()
        .map(str::to_owned)
}

fn partial_install(latest: &str, installed: Option<String>, error: String) -> Value {
    let upgraded = installed.as_deref() == Some(latest);
    json!({
        "ok": false,
        "current": CURRENT,
        "latest": latest,
        "installedVersion": installed,
        "upgraded": upgraded,
        "skillUpdated": false,
        "stage": if upgraded { "skill" } else { "install" },
        "error": error
    })
}

pub fn run(check: bool, with_skill: bool) -> Result<Value> {
    let tag = fetch_latest_tag()?;
    let latest = normalize_tag(&tag);
    let up_to_date = version(CURRENT)? >= version(latest)?;
    let upgraded = !check && !up_to_date;
    if upgraded {
        match install(&tag, with_skill) {
            Ok(skill_updated) => {
                return Ok(json!({
                    "ok": true,
                    "current": CURRENT,
                    "latest": latest,
                    "upToDate": true,
                    "upgraded": true,
                    "skillUpdated": skill_updated
                }));
            }
            Err(e) => {
                let installed = env::current_exe()
                    .ok()
                    .and_then(|exe| installed_exe(&exe).ok())
                    .and_then(|exe| installed_version(&exe));
                return Ok(partial_install(latest, installed, format!("{e:#}")));
            }
        }
    }
    let skill_updated = if !check && with_skill {
        skill::install(None, true)?["changed"] == true
    } else {
        false
    };
    Ok(json!({
        "ok": true,
        "current": CURRENT,
        "latest": latest,
        "upToDate": up_to_date,
        "upgraded": false,
        "skillUpdated": skill_updated
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_tag() {
        assert_eq!(super::normalize_tag(" v0.3.0\r\n"), "0.3.0");
        assert_eq!(super::normalize_tag("1.2.3"), "1.2.3");
        assert_eq!(super::normalize_tag("v1.2.3-rc.1"), "1.2.3-rc.1");
        assert_eq!(super::normalize_tag("release-v1"), "release-v1");
    }

    #[test]
    fn stable_versions_are_ordered_numerically() {
        assert!(version("0.10.0").unwrap() > version("0.9.9").unwrap());
        for invalid in ["", "1.2", "1.2.3.4", "not-a-tag"] {
            assert!(version(invalid).is_err());
        }
    }

    #[test]
    fn partial_install_reports_installed_version_and_stage() {
        let report = partial_install(
            "0.4.0",
            Some("0.4.0".into()),
            "qpilot upgraded but Skill refresh failed".into(),
        );
        assert_eq!(report["ok"], false);
        assert_eq!(report["upgraded"], true);
        assert_eq!(report["installedVersion"], "0.4.0");
        assert_eq!(report["skillUpdated"], false);
        assert_eq!(report["stage"], "skill");

        let unchanged = partial_install("0.4.0", Some("0.3.1".into()), "checksum".into());
        assert_eq!(unchanged["upgraded"], false);
        assert_eq!(unchanged["installedVersion"], "0.3.1");
        assert_eq!(unchanged["stage"], "install");

        let unknown = partial_install("0.4.0", None, "checksum".into());
        assert_eq!(unknown["upgraded"], false);
        assert!(unknown["installedVersion"].is_null());
    }
}
