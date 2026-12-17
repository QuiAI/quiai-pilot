use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn doctor(root: &Path, browser: Option<&str>) -> Value {
    let cache = root.join("cache");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_qpilot"));
    cmd.args(["doctor", "--json"])
        .current_dir(root)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("QPILOT_CACHE", &cache)
        .env_remove("QPILOT_BROWSER");
    if let Some(browser) = browser {
        cmd.env("QPILOT_BROWSER", browser);
    }
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["daemonRunning"], false);
    assert!(!cache.join("state.json").exists());
    report
}

#[test]
fn doctor_reports_invalid_browser_cache_and_skill() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // A missing QPILOT_BROWSER path is an error, not a probe result.
    let missing = root.join("no-browser");
    let report = doctor(root, Some(missing.to_str().unwrap()));
    assert!(report["browser"].is_null(), "{report}");
    assert!(
        report["browserError"]
            .as_str()
            .unwrap()
            .contains("does not exist"),
        "{report}"
    );
    assert_eq!(report["cacheDir"], root.join("cache").display().to_string());
    assert!(report["cacheError"].is_null(), "{report}");

    // An existing path is accepted as the browser binary.
    let fake = root.join("browser-bin");
    fs::write(&fake, b"fixture").unwrap();
    let report = doctor(root, Some(fake.to_str().unwrap()));
    assert_eq!(report["browser"], fake.display().to_string());
    assert!(report["browserError"].is_null(), "{report}");

    // A cache path that is a regular file reports the reason instead of failing silently.
    let blocked = root.join("cache-file");
    fs::write(&blocked, b"fixture").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_qpilot"))
        .args(["doctor", "--json"])
        .current_dir(root)
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("QPILOT_CACHE", &blocked)
        .env_remove("QPILOT_BROWSER")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(report["cacheDir"].is_null(), "{report}");
    assert!(
        report["cacheError"].as_str().is_some_and(|e| !e.is_empty()),
        "{report}"
    );

    // The Skill state is compared against the embedded copy on platforms where
    // HOME selects the user directory.
    let report = doctor(root, None);
    let status = report["skillStatus"].as_str().unwrap();
    assert!(
        ["current", "stale", "missing"].contains(&status),
        "{report}"
    );
    #[cfg(unix)]
    {
        assert_eq!(status, "missing");
        let skill = root.join(".agents/skills/quiteer-pilot/SKILL.md");
        fs::create_dir_all(skill.parent().unwrap()).unwrap();
        fs::write(&skill, "stale fixture\n").unwrap();
        assert_eq!(doctor(root, None)["skillStatus"], "stale");
        fs::write(&skill, include_str!("../SKILL.md")).unwrap();
        assert_eq!(doctor(root, None)["skillStatus"], "current");
    }
}
