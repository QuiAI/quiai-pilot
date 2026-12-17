//! Bounded session logs and per-target CDP event histories. No disk logging.
use super::*;
use plan::Stream;
use std::{collections::VecDeque, io::Read, sync::Mutex as Lock};
use template::Secrets;

#[derive(Clone, Default)]
pub struct ContextData(Arc<Lock<SessionData>>);
#[derive(Default)]
struct SessionData {
    secrets: Secrets,
    // Keep different secret values distinct when matching redacted log lines.
    aliases: Vec<(String, String)>,
    logs: [VecDeque<String>; 2],
}
impl SessionData {
    fn anonymize(&self, line: &str) -> String {
        self.aliases
            .iter()
            .fold(line.to_owned(), |s, (value, alias)| s.replace(value, alias))
    }
}
impl ContextData {
    pub fn register(&self, secrets: Secrets) {
        let mut data = self.0.lock().unwrap();
        for value in secrets.values() {
            if data.secrets.values().any(|v| v == value) {
                continue;
            }
            let alias = format!("[{}]", Uuid::new_v4().simple());
            for line in data.logs.iter_mut().flatten() {
                *line = line.replace(value, &alias)
            }
            data.aliases.push((value.clone(), alias));
            data.secrets.remember(value.clone());
        }
    }
    pub fn mask(&self, s: &str) -> String {
        self.0.lock().unwrap().secrets.mask(s)
    }
    pub fn redact(&self, v: &mut Value) {
        self.0.lock().unwrap().secrets.redact(v)
    }
    pub fn capture(&self, stream: Stream, mut input: impl Read + Send + 'static) {
        let context = self.clone();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            let mut pending = Vec::new();
            let mut overflow = false;
            // Drain both pipes even for very long, unterminated lines.
            loop {
                let n = input.read(&mut bytes).unwrap_or(0);
                for &byte in &bytes[..n] {
                    if byte == b'\n' {
                        if !overflow {
                            context.line(stream, &pending)
                        }
                        pending.clear();
                        overflow = false;
                    } else if pending.len() < 16384 {
                        pending.push(byte)
                    } else {
                        overflow = true
                    }
                }
                if n == 0 {
                    if !pending.is_empty() && !overflow {
                        context.line(stream, &pending)
                    }
                    break;
                }
            }
        });
    }
    fn line(&self, stream: Stream, bytes: &[u8]) {
        let mut data = self.0.lock().unwrap();
        let line = data.anonymize(&String::from_utf8_lossy(bytes));
        push(&mut data.logs[stream as usize], line);
    }
    pub fn logged(&self, stream: Option<Stream>, needle: &str) -> bool {
        let data = self.0.lock().unwrap();
        let needle = data.anonymize(needle);
        data.logs.iter().enumerate().any(|(i, lines)| {
            stream.is_none_or(|s| s as usize == i)
                && lines.iter().any(|line| line.contains(&needle))
        })
    }
    pub fn dump(&self, stream: Option<Stream>, tail: usize) -> Value {
        let data = self.0.lock().unwrap();
        let clean = |lines: &VecDeque<String>| -> Vec<String> {
            let skip = lines.len().saturating_sub(tail);
            lines
                .iter()
                .skip(skip)
                .map(|line| {
                    let masked = data
                        .aliases
                        .iter()
                        .fold(line.clone(), |s, (_, alias)| s.replace(alias, "[REDACTED]"));
                    data.secrets.mask(&masked)
                })
                .collect()
        };
        match stream {
            Some(Stream::Stdout) => json!({"stdout": clean(&data.logs[0])}),
            Some(Stream::Stderr) => json!({"stderr": clean(&data.logs[1])}),
            None => json!({
                "stdout": clean(&data.logs[0]),
                "stderr": clean(&data.logs[1]),
            }),
        }
    }
}
fn push<T>(q: &mut VecDeque<T>, item: T) {
    if q.len() == 256 {
        q.pop_front();
    }
    q.push_back(item)
}
pub struct Response {
    pub id: String,
    pub url: String,
    pub status: u16,
    pub finished: bool,
}
pub struct Download {
    pub seq: u64,
    pub guid: String,
    pub url: String,
    pub filename: String,
    pub completed: bool,
    pub bytes: u64,
}
#[derive(Default)]
pub struct History {
    pub responses: VecDeque<Response>,
    pub frames: VecDeque<(bool, String, String)>,
    pub calls: VecDeque<(String, String)>,
    pub downloads: VecDeque<Download>,
    pub download_seq: u64,
    pub errors: Vec<String>,
    sockets: HashMap<String, String>,
    pub dialog_open: bool,
    pub url: String,
    pub loader: String,
}
impl History {
    // Only downloads begun after the current plan started count, so a repeated
    // filename from an earlier run cannot satisfy a fresh assertion.
    pub fn download(
        &self,
        since: u64,
        filename: Option<&str>,
        url: Option<&str>,
        completed: bool,
    ) -> Result<bool> {
        let matching: Vec<_> = self
            .downloads
            .iter()
            .filter(|d| {
                d.seq > since
                    && filename.is_none_or(|f| d.filename.contains(f))
                    && url.is_none_or(|u| d.url.contains(u))
            })
            .collect();
        if !completed {
            return Ok(!matching.is_empty());
        }
        if matching.iter().any(|d| d.completed && d.bytes > 0) {
            return Ok(true);
        }
        // A finished zero-byte export cannot satisfy the assertion; report it
        // instead of waiting for the step timeout.
        if let Some(empty) = matching.iter().find(|d| d.completed && d.bytes == 0)
            && !matching.iter().any(|d| !d.completed)
        {
            bail!("download is empty: {}", empty.filename);
        }
        Ok(false)
    }
    pub fn record(&mut self, event: &Value, binding: &str, ctx: &ContextData) {
        let p = &event["params"];
        let id = p["requestId"].as_str().unwrap_or("");
        let method = event["method"].as_str().unwrap_or("");
        match method {
            "Page.frameNavigated" if p["frame"]["parentId"].is_null() => {
                self.loader = p["frame"]["loaderId"].as_str().unwrap_or("").into();
                self.url = short(p["frame"]["url"].as_str().unwrap_or(""), 512);
            }
            "Page.navigatedWithinDocument" => {
                if let Some(u) = p["url"].as_str() {
                    self.url = short(u, 512);
                }
            }
            "Page.javascriptDialogOpening" => {
                self.dialog_open = true;
            }
            "Page.javascriptDialogClosed" => {
                self.dialog_open = false;
            }
            "Page.downloadWillBegin" => {
                self.download_seq += 1;
                let guid = p["guid"].as_str().unwrap_or("").into();
                let url = short(p["url"].as_str().unwrap_or(""), 4096);
                let filename = short(p["suggestedFilename"].as_str().unwrap_or(""), 512);
                push(
                    &mut self.downloads,
                    Download {
                        seq: self.download_seq,
                        guid,
                        url,
                        filename,
                        completed: false,
                        bytes: 0,
                    },
                );
            }
            "Page.downloadProgress" => {
                let guid = p["guid"].as_str().unwrap_or("");
                if let Some(d) = self.downloads.iter_mut().rev().find(|d| d.guid == guid) {
                    if let Some(n) = p["receivedBytes"].as_f64() {
                        d.bytes = d.bytes.max(n.max(0.0) as u64);
                    }
                    if p["state"] == "completed" {
                        d.completed = true;
                    }
                }
            }
            "Network.responseReceived" => {
                let r = &p["response"];
                push(
                    &mut self.responses,
                    Response {
                        id: id.into(),
                        url: short(r["url"].as_str().unwrap_or(""), 4096),
                        status: r["status"].as_f64().unwrap_or_default() as u16,
                        finished: false,
                    },
                );
            }
            "Network.loadingFinished" => {
                if let Some(r) = self.responses.iter_mut().rev().find(|r| r.id == id) {
                    r.finished = true
                }
            }
            "Network.webSocketCreated" => {
                if self.sockets.len() >= 256 {
                    self.sockets.clear()
                }
                self.sockets
                    .insert(id.into(), short(p["url"].as_str().unwrap_or(""), 4096));
            }
            "Network.webSocketClosed" => {
                self.sockets.remove(id);
            }
            "Network.webSocketFrameReceived" | "Network.webSocketFrameSent" => {
                let url = self.sockets.get(id).cloned().unwrap_or_default();
                if let Some(data) = p["response"]["payloadData"].as_str() {
                    push(
                        &mut self.frames,
                        (method.ends_with("Sent"), url, short(data, 16384)),
                    );
                }
            }
            "Runtime.bindingCalled" if p["name"] == binding => {
                if let Some(raw) = p["payload"].as_str()
                    && let Ok((channel, args)) = serde_json::from_str::<(String, String)>(raw)
                {
                    push(&mut self.calls, (short(&channel, 512), short(&args, 8192)))
                }
            }
            _ => {}
        }
        if self.errors.len() < 10
            && let Some(err) = error_summary(event)
        {
            self.errors.push(short(&ctx.mask(&err), 200))
        }
    }
}
pub fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
fn error_summary(v: &Value) -> Option<String> {
    let p = &v["params"];
    match v["method"].as_str()? {
        "Runtime.consoleAPICalled" if p["type"] == "error" => Some(format!(
            "console: {}",
            p["args"]
                .as_array()?
                .iter()
                .map(|a| a["value"]
                    .as_str()
                    .or(a["description"].as_str())
                    .unwrap_or("?"))
                .collect::<Vec<_>>()
                .join(" ")
        )),
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            Some(format!(
                "exception: {}",
                d["exception"]["description"]
                    .as_str()
                    .or(d["text"].as_str())
                    .unwrap_or("unknown")
            ))
        }
        "Network.responseReceived" if p["response"]["status"].as_f64()? >= 400.0 => Some(format!(
            "HTTP {} {}",
            p["response"]["status"],
            p["response"]["url"].as_str()?
        )),
        _ => None,
    }
}
#[test]
fn both_streams_are_redacted() {
    let ctx = ContextData::default();
    ctx.line(Stream::Stdout, b"start my-secret");
    let mut secrets = Secrets::default();
    secrets.remember("my-secret".into());
    secrets.remember("unrelated".into());
    ctx.register(secrets);
    ctx.line(Stream::Stderr, b"end my-secret");
    assert!(ctx.logged(Some(Stream::Stdout), "start my-secret"));
    assert!(ctx.logged(Some(Stream::Stderr), "end my-secret"));
    assert!(!ctx.logged(Some(Stream::Stdout), "end"));
    assert!(!ctx.logged(None, "start unrelated"));
    assert!(
        !ctx.0
            .lock()
            .unwrap()
            .logs
            .iter()
            .flatten()
            .any(|s| s.contains("my-secret"))
    );
    let dumped = ctx.dump(None, 10);
    assert_eq!(dumped["stdout"], json!(["start [REDACTED]"]));
    assert_eq!(dumped["stderr"], json!(["end [REDACTED]"]));
    assert_eq!(
        ctx.dump(Some(Stream::Stderr), 1)["stderr"],
        json!(["end [REDACTED]"])
    );
}
#[test]
fn downloads_track_bytes_and_scope_assertions_to_the_current_run() {
    let ctx = ContextData::default();
    let mut history = History::default();
    let begin = |guid: &str, name: &str| json!({"method":"Page.downloadWillBegin","params":{"guid":guid,"url":format!("http://127.0.0.1/{name}"),"suggestedFilename":name}});
    let progress = |guid: &str, bytes: u64, state: &str| json!({"method":"Page.downloadProgress","params":{"guid":guid,"receivedBytes":bytes,"state":state}});
    history.record(&begin("a", "solid.csv"), "b", &ctx);
    assert_eq!(history.download_seq, 1);
    assert_eq!(history.downloads[0].seq, 1);
    // In-progress bytes alone do not satisfy a completed assertion.
    history.record(&progress("a", 16, "inProgress"), "b", &ctx);
    assert_eq!(history.downloads[0].bytes, 16);
    assert!(!history.download(0, Some("solid.csv"), None, true).unwrap());
    history.record(&progress("a", 16, "completed"), "b", &ctx);
    assert!(history.download(0, Some("solid.csv"), None, true).unwrap());
    // A canceled trailing event must not erase observed bytes.
    history.record(&progress("a", 0, "canceled"), "b", &ctx);
    assert_eq!(history.downloads[0].bytes, 16);

    // A later run starts after the existing download sequence and must not see it.
    history.record(&begin("b", "empty.csv"), "b", &ctx);
    assert_eq!(history.downloads[1].seq, 2);
    assert!(!history.download(1, Some("solid.csv"), None, true).unwrap());
    history.record(&progress("b", 0, "completed"), "b", &ctx);
    let err = history
        .download(1, Some("empty.csv"), None, true)
        .unwrap_err();
    assert!(err.to_string().contains("download is empty"), "{err}");
    assert!(history.download(1, Some("empty.csv"), None, false).unwrap());
    assert!(history.download(1, None, Some("empty.csv"), false).unwrap());
    assert!(
        !history
            .download(1, Some("missing.csv"), None, true)
            .unwrap()
    );
}
