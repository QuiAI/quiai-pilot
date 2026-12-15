use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn embedded_skill_is_local_idempotent_and_protects_edits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = |args: &[&str], code: i32| {
        let out = Command::new(env!("CARGO_BIN_EXE_qpilot"))
            .args(args)
            .current_dir(root)
            .env("QPILOT_CACHE", root.join("unused"))
            .env("HOME", root)
            .env("USERPROFILE", root)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let text = include_str!("../SKILL.md");
    assert_eq!(run(&["skill"], 0), text);
    assert_eq!(
        serde_json::from_str::<Value>(&run(&["skill", "--json"], 0)).unwrap()["skill"],
        text
    );
    #[cfg(unix)]
    {
        run(&["install-skill"], 0);
        assert_eq!(
            fs::read_to_string(root.join(".agents/skills/quiteer-pilot/SKILL.md")).unwrap(),
            text
        );
    }
    let args = ["install-skill", "--dir", "my skill", "--json"];
    let file = root.join("my skill/SKILL.md");
    for changed in [true, false] {
        assert_eq!(
            serde_json::from_str::<Value>(&run(&args, 0)).unwrap()["changed"],
            changed
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
    }
    fs::write(&file, "custom").unwrap();
    run(&args, 2);
    assert_eq!(fs::read_to_string(&file).unwrap(), "custom");
    run(&["install-skill", "--dir", "my skill", "--force"], 0);
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    assert!(!root.join("unused").exists());
}
