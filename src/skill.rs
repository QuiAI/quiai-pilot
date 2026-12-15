use super::*;

pub const TEXT: &str = include_str!("../SKILL.md");

pub fn install(dir: Option<PathBuf>, force: bool) -> Result<Value> {
    let dir = match dir {
        Some(dir) => env::current_dir()?.join(dir),
        None => dirs::home_dir()
            .context("home directory unavailable; use --dir")?
            .join(".agents/skills/quiteer-pilot"),
    };
    let path = dir.join("SKILL.md");
    fs::create_dir_all(&dir)?;
    if path.try_exists()? {
        if fs::read(&path)? == TEXT.as_bytes() {
            return Ok(json!({"ok":true,"path":path,"changed":false}));
        }
        ensure!(
            force,
            "{} already exists; use --force to replace it",
            path.display()
        );
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    tmp.write_all(TEXT.as_bytes())?;
    if force {
        tmp.persist(&path)?;
    } else {
        tmp.persist_noclobber(&path)?;
    }
    Ok(json!({"ok":true,"path":path,"changed":true}))
}
