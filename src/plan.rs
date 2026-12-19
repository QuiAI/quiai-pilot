use super::*;
#[derive(Serialize, Deserialize, Debug)]
#[serde(untagged, deny_unknown_fields)]
pub enum Locator {
    Handle(String),
    Test { testid: String },
    Role { role: String, name: String },
    Text { text: String },
    Css { css: String },
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Sent,
    Received,
}
#[derive(Serialize, Deserialize, Debug, Clone, Copy, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Stream {
    Stdout,
    Stderr,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Condition {
    Visible,
    Hidden,
    Text,
    Url,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum ActionKind {
    Navigate {
        url: String,
    },
    Click {
        locator: Locator,
    },
    Hover {
        locator: Locator,
    },
    Fill {
        locator: Locator,
        value: String,
    },
    Select {
        locator: Locator,
        value: String,
    },
    Press {
        locator: Option<Locator>,
        key: String,
    },
    Wait {
        state: Condition,
        locator: Option<Locator>,
        value: Option<String>,
    },
    AssertVisible {
        locator: Locator,
    },
    AssertText {
        locator: Option<Locator>,
        text: String,
    },
    AssertUrl {
        url: String,
    },
    Upload {
        locator: Locator,
        path: Option<PathBuf>,
        paths: Option<Vec<PathBuf>>,
    },
    AssertResponse {
        url: String,
        status: u16,
        body: Option<String>,
    },
    AssertWsFrame {
        direction: Direction,
        url: Option<String>,
        contains: String,
    },
    AssertIpc {
        channel: String,
        contains: Option<String>,
    },
    AssertLog {
        stream: Option<Stream>,
        contains: String,
    },
    AssertNoErrors,
    HandleDialog {
        #[serde(default = "default_true")]
        accept: bool,
        #[serde(rename = "promptText")]
        prompt_text: Option<String>,
    },
    AssertDownload {
        filename: Option<String>,
        url: Option<String>,
        #[serde(default = "default_true")]
        completed: bool,
    },
    SetViewport {
        width: u32,
        height: u32,
        #[serde(rename = "deviceScaleFactor")]
        device_scale_factor: Option<f64>,
        #[serde(default)]
        mobile: bool,
    },
    Screenshot {
        path: Option<PathBuf>,
    },
}
#[derive(Serialize, Deserialize, Debug)]
pub struct Step {
    #[serde(flatten)]
    pub op: ActionKind,
    #[serde(rename = "timeoutMs", default = "default_timeout")]
    pub ms: u64,
}
fn default_timeout() -> u64 {
    5000
}
fn default_true() -> bool {
    true
}
pub struct KeyEvent {
    pub key: String,
    pub vk: u32,
    pub text: String,
    pub modifiers: u8,
}
fn char_vk(ch: char) -> u32 {
    match ch.to_ascii_uppercase() {
        c @ ('0'..='9' | 'A'..='Z') => c as u32,
        ';' | ':' => 186,
        '=' | '+' => 187,
        ',' | '<' => 188,
        '-' | '_' => 189,
        '.' | '>' => 190,
        '/' | '?' => 191,
        '`' | '~' => 192,
        '[' | '{' => 219,
        '\\' | '|' => 220,
        ']' | '}' => 221,
        '\'' | '"' => 222,
        _ => 0,
    }
}

pub fn key_event(chord: &str) -> Option<KeyEvent> {
    // CDP Input.dispatchKeyEvent modifier bits: Alt=1, Control=2, Meta=4, Shift=8.
    let mut modifiers = 0;
    let mut key = chord;
    while key != "+"
        && let Some((prefix, rest)) = key.split_once('+')
    {
        let bit = match prefix {
            "Alt" => 1,
            "Control" => 2,
            "Meta" => 4,
            "Shift" => 8,
            _ => return None,
        };
        if modifiers & bit != 0 {
            return None;
        }
        modifiers |= bit;
        key = rest;
    }
    let (vk, text) = match key {
        "Enter" => (13, "\r"),
        "Tab" => (9, ""),
        "Escape" => (27, ""),
        "Backspace" => (8, ""),
        "Delete" => (46, ""),
        "ArrowLeft" => (37, ""),
        "ArrowUp" => (38, ""),
        "ArrowRight" => (39, ""),
        "ArrowDown" => (40, ""),
        "Space" => (32, " "),
        k if k.chars().count() == 1 => (char_vk(k.chars().next()?), k),
        _ => return None,
    };
    let mut key = if key == "Space" { " " } else { key }.to_owned();
    if modifiers != 0 && key.len() == 1 {
        if modifiers & 8 != 0 {
            key.make_ascii_uppercase()
        } else {
            key.make_ascii_lowercase()
        }
    }
    let text = if modifiers & 7 != 0 {
        String::new()
    } else if modifiers & 8 != 0 {
        text.to_ascii_uppercase()
    } else {
        text.to_owned()
    };
    Some(KeyEvent {
        key,
        vk,
        text,
        modifiers,
    })
}
#[test]
fn keyboard_chords() {
    for invalid in ["Control+", "Ctrl+Q", "Shift+Shift+A", "Meta+AB", "Alt++K"] {
        assert!(key_event(invalid).is_none())
    }
    let event = key_event("Control+Shift+A").unwrap();
    assert_eq!(
        (
            event.vk,
            event.modifiers,
            event.key.as_str(),
            event.text.as_str()
        ),
        (65, 10, "A", "")
    );
    assert_eq!(key_event("+").unwrap().text, "+");
    assert_eq!(key_event("Alt++").unwrap().modifiers, 1);
    assert_eq!(key_event(".").unwrap().vk, 190);
    assert_eq!(key_event("-").unwrap().vk, 189);
    assert_eq!(key_event("+").unwrap().vk, 187);
    assert_eq!(key_event("(").unwrap().vk, 0);
}
pub fn parse(data: &[u8], secrets: &mut template::Secrets) -> Result<Vec<Step>> {
    let mut value: Value = serde_json::from_slice(data)?;
    secrets.expand(&mut value, &|key| env::var(key).ok())?;
    let steps: Vec<Step> = serde_json::from_value(value)
        .map_err(|e| anyhow::anyhow!("{}", secrets.mask(&e.to_string())))?;
    ensure!(!steps.is_empty(), "empty plan");
    for (idx, step) in steps.iter().enumerate() {
        use ActionKind::*;
        let valid = match &step.op {
            Navigate { url } => url.starts_with("http://") || url.starts_with("https://"),
            Upload { path, paths, .. } => match (path, paths) {
                (Some(p), None) => !p.as_os_str().is_empty(),
                (None, Some(list)) => {
                    !list.is_empty() && list.iter().all(|p| !p.as_os_str().is_empty())
                }
                _ => false,
            },
            AssertResponse { url, status, body } => {
                !url.is_empty()
                    && (100..600).contains(status)
                    && body.as_ref().is_none_or(|s| !s.is_empty())
            }
            AssertWsFrame { contains, .. } | AssertLog { contains, .. } => !contains.is_empty(),
            AssertIpc { channel, .. } => !channel.is_empty(),
            AssertDownload { filename, url, .. } => {
                filename.as_ref().is_none_or(|s| !s.is_empty())
                    && url.as_ref().is_none_or(|s| !s.is_empty())
            }
            Press { key, .. } => key_event(key).is_some(),
            AssertUrl { url } => !url.is_empty(),
            AssertText { text, .. } => !text.is_empty(),
            Wait {
                state,
                locator,
                value,
            } => match state {
                Condition::Visible | Condition::Hidden => locator.is_some() && value.is_none(),
                Condition::Url => {
                    value.as_ref().is_some_and(|v| !v.is_empty()) && locator.is_none()
                }
                Condition::Text => value.as_ref().is_some_and(|v| !v.is_empty()),
            },
            SetViewport {
                width,
                height,
                device_scale_factor,
                ..
            } => {
                (100..=7680).contains(width)
                    && (100..=4320).contains(height)
                    && device_scale_factor
                        .is_none_or(|d| d.is_finite() && d > 0.0 && d <= 4.0)
            }
            Screenshot { path: Some(p) } => matches!(
                p.extension().and_then(|x| x.to_str()),
                Some("png" | "jpg" | "jpeg")
            ),
            _ => true,
        };
        ensure!(
            valid && (1..=120000).contains(&step.ms),
            "invalid parameters at step {}",
            idx + 1
        );
        if let Some(loc) = serde_json::to_value(&step.op)?
            .get("locator")
            .filter(|v| !v.is_null())
        {
            if let Some(s) = loc.as_str() {
                ensure!(
                    s.strip_prefix("@e")
                        .and_then(|n| n.parse::<u32>().ok())
                        .is_some_and(|n| n > 0),
                    "invalid handle"
                )
            } else {
                ensure!(
                    loc.as_object()
                        .unwrap()
                        .iter()
                        .all(|(k, v)| k == "name" || !v.as_str().unwrap().trim().is_empty()),
                    "empty locator"
                )
            }
        }
    }
    Ok(steps)
}
#[test]
fn validation() {
    let parse = |bytes: &[u8]| parse(bytes, &mut template::Secrets::default());
    for bad in [
        r#"[{"action":"upload","locator":"@e1","path":""}]"#,
        r#"[{"action":"assertResponse","url":"/api","status":600}]"#,
        r#"[{"action":"assertWsFrame","direction":"x","contains":"ok"}]"#,
        r#"[{"action":"assertIpc","channel":""}]"#,
        r#"[{"action":"assertLog","stream":"x","contains":"ok"}]"#,
        r#"[]"#,
        r#"[{"action":"click"}]"#,
        r#"[{"action":"click","locator":"@e0"}]"#,
        r#"[{"action":"wait","state":"visible"}]"#,
        r#"[{"action":"fill","locator":{"css":"a","text":"b"},"value":"x"}]"#,
        r#"[{"action":"assertVisible","locator":"@e1","timeoutMs":0}]"#,
        r#"[{"action":"bad"}]"#,
        r#"[{"action":"upload","locator":"@e1","paths":[]}]"#,
        r#"[{"action":"upload","locator":"@e1","path":"a.txt","paths":["b.txt"]}]"#,
    ] {
        assert!(parse(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(parse(br#"[{"action":"click","locator":{"role":"button","name":"Go"}},{"action":"wait","state":"url","value":"ok"}]"#).is_ok());
    assert!(parse(br#"[{"action":"upload","locator":"@e1","paths":["a.txt","b.txt"]}]"#).is_ok());
    assert!(
        parse(br#"[{"action":"handleDialog"},{"action":"assertDownload","filename":".pdf"}]"#)
            .is_ok()
    );
    assert!(parse(br#"[{"action":"setViewport","width":1440,"height":900}]"#).is_ok());
    assert!(
        parse(br#"[{"action":"setViewport","width":1280,"height":720,"deviceScaleFactor":2,"mobile":false}]"#)
            .is_ok()
    );
    for bad_vp in [
        r#"[{"action":"setViewport","width":0,"height":900}]"#,
        r#"[{"action":"setViewport","width":1440,"height":9999}]"#,
        r#"[{"action":"setViewport","width":1440,"height":900,"deviceScaleFactor":0}]"#,
    ] {
        assert!(parse(bad_vp.as_bytes()).is_err(), "{bad_vp}");
    }
}
