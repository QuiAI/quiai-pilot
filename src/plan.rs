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
#[derive(Serialize, Deserialize, Debug, Clone, Copy)]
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
        path: PathBuf,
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
pub fn key_event(key: &str) -> Option<(u32, &str)> {
    Some(match key {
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
        k if k.chars().count() == 1 => (k.to_ascii_uppercase().chars().next()? as u32, k),
        _ => return None,
    })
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
            Upload { path, .. } => !path.as_os_str().is_empty(),
            AssertResponse { url, status, body } => {
                !url.is_empty()
                    && (100..600).contains(status)
                    && body.as_ref().is_none_or(|s| !s.is_empty())
            }
            AssertWsFrame { contains, .. } | AssertLog { contains, .. } => !contains.is_empty(),
            AssertIpc { channel, .. } => !channel.is_empty(),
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
    ] {
        assert!(parse(bad.as_bytes()).is_err(), "{bad}");
    }
    assert!(parse(br#"[{"action":"click","locator":{"role":"button","name":"Go"}},{"action":"wait","state":"url","value":"ok"}]"#).is_ok())
}
