use super::*;
use base64::prelude::*;
use futures_util::{SinkExt, StreamExt};
use observe::{ContextData, History, short};
use plan::{ActionKind::*, Condition, Direction, Locator, Step};
use std::{collections::HashSet, path::Path, sync::Mutex as Lock};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

type Socket = WebSocketStream<tokio::net::TcpStream>;
pub struct Page {
    writer: futures_util::stream::SplitSink<Socket, Message>,
    replies: tokio::sync::mpsc::Receiver<Value>,
    pump: tokio::task::JoinHandle<()>,
    history: Arc<Lock<History>>,
    context: ContextData,
    binding: String,
    script: String,
    seq: u64,
    handles: HashMap<String, u64>,
    inspected_loader: String,
}
impl Drop for Page {
    fn drop(&mut self) {
        self.pump.abort()
    }
}
#[derive(Debug)]
struct Disconnected;
impl std::fmt::Display for Disconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "CDP disconnected")
    }
}
impl std::error::Error for Disconnected {}
fn ax(tree: &Value) -> impl Iterator<Item = (u64, &str, &str)> {
    tree["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            if n["ignored"] == true {
                return None;
            }
            Some((
                n["backendDOMNodeId"].as_u64()?,
                n["role"]["value"].as_str()?,
                n["name"]["value"].as_str().unwrap_or(""),
            ))
        })
}
const VISIBLE: &str = "return this.isConnected && this.checkVisibility({checkOpacity:true,checkVisibilityCSS:true}) && this.getClientRects().length>0";
fn controls<'a>(tree: &'a Value, query: &'a str) -> impl Iterator<Item = (u64, &'a str, &'a str)> {
    ax(tree).filter(move |&(_, role, name)| {
        matches!(
            role,
            "button"
                | "link"
                | "searchbox"
                | "textbox"
                | "checkbox"
                | "radio"
                | "combobox"
                | "switch"
                | "menuitem"
                | "slider"
                | "option"
                | "tab"
                | "listbox"
                | "spinbutton"
                | "treeitem"
                | "menuitemcheckbox"
                | "menuitemradio"
                | "togglebutton"
                | "DisclosureTriangle"
        ) && format!("{role} {name}").to_lowercase().contains(query)
    })
}
fn compress<'a>(
    elements: impl IntoIterator<Item = (u64, &'a str, &'a str)>,
    handles: &mut HashMap<String, u64>,
) -> Value {
    handles.clear();
    let mut rows = vec![];
    let mut more = false;
    for (id, role, name) in elements {
        if rows.len() == 20 || rows.iter().map(String::len).sum::<usize>() >= 800 {
            more = true;
            break;
        }
        let key = format!("@e{}", rows.len() + 1);
        handles.insert(key.clone(), id);
        rows.push(format!("{key} {role} {}", short(name, 40)));
    }
    json!({"ok":true,"elements":rows,"more":more})
}
impl Page {
    pub async fn connect(port: u16, url: &str, context: ContextData) -> Result<Self> {
        let (_, path) = url
            .strip_prefix("ws://")
            .and_then(|s| s.split_once('/'))
            .context("invalid CDP URL")?;
        let tcp = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
        tcp.set_nodelay(true)?;
        let (socket, _) = timeout(
            Duration::from_secs(5),
            tokio_tungstenite::client_async(format!("ws://127.0.0.1:{port}/{path}"), tcp),
        )
        .await??;
        let (writer, mut input) = socket.split();
        let (tx, replies) = tokio::sync::mpsc::channel(16);
        let history = Arc::new(Lock::new(History::default()));
        let binding = format!("__qp_{}", Uuid::new_v4().simple());
        // Never block event ingestion while the CLI is idle between calls.
        let pump = tokio::spawn({
            let (trace, name, ctx) = (history.clone(), binding.clone(), context.clone());
            async move {
                while let Some(Ok(msg)) = input.next().await {
                    let Message::Text(s) = msg else { continue };
                    let Ok(v) = serde_json::from_str::<Value>(&s) else {
                        continue;
                    };
                    if v.get("id").is_some() {
                        if tx.send(v).await.is_err() {
                            break;
                        }
                    } else {
                        trace.lock().unwrap().record(&v, &name, &ctx);
                    }
                }
            }
        });
        let mut page = Self {
            writer,
            replies,
            pump,
            history,
            context,
            binding,
            script: String::new(),
            seq: 0,
            handles: HashMap::new(),
            inspected_loader: String::new(),
        };
        for domain in ["Page", "Runtime", "Network", "Accessibility"] {
            page.call(&format!("{domain}.enable"), json!({})).await?;
        }
        page.call("Runtime.addBinding", json!({"name":page.binding}))
            .await?;
        let source = include_str!("invoke.js").replace("__BINDING__", &page.binding);
        let result = page
            .call(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source":source,"runImmediately":true}),
            )
            .await?;
        page.script = result["identifier"]
            .as_str()
            .context("missing CDP script id")?
            .into();
        // Older WebViews ignore runImmediately. The hook is idempotent.
        let _ = page.eval(&source).await;
        Ok(page)
    }
    pub async fn detach(&mut self) {
        let _ = self
            .call(
                "Page.removeScriptToEvaluateOnNewDocument",
                json!({"identifier":self.script}),
            )
            .await;
        let _ = self
            .eval(&format!("globalThis.{}?.installed?.()", self.binding))
            .await;
        let _ = self
            .call("Runtime.removeBinding", json!({"name":self.binding}))
            .await;
    }
    // Each batch contains independent calls of one method. Send the whole batch
    // before waiting and restore request order even if CDP replies out of order.
    async fn batch(&mut self, method: &str, params: Vec<Value>) -> Result<Vec<Value>> {
        let first = self.seq + 1;
        let mut remaining = params.len();
        let mut replies = vec![Value::Null; remaining];
        timeout(Duration::from_secs(15), async {
            for param in params {
                self.seq += 1;
                let msg = json!({"id":self.seq,"method":method,"params":param});
                self.writer
                    .feed(Message::text(msg.to_string()))
                    .await
                    .map_err(|_| Disconnected)?;
            }
            self.writer.flush().await.map_err(|_| Disconnected)?;
            while remaining > 0 {
                let reply = self.replies.recv().await.ok_or(Disconnected)?;
                let Some(id) = reply["id"].as_u64() else {
                    continue;
                };
                // Skip late replies from a timed out step.
                if !(first..=self.seq).contains(&id) {
                    continue;
                }
                let slot = &mut replies[(id - first) as usize];
                if slot.is_null() {
                    *slot = reply;
                    remaining -= 1;
                }
            }
            Ok(replies)
        })
        .await
        .with_context(|| format!("CDP timeout: {method}"))?
    }
    fn result(method: &str, mut reply: Value) -> Result<Value> {
        ensure!(
            reply.get("error").is_none(),
            "{method}: {}",
            reply["error"]["message"]
        );
        Ok(reply["result"].take())
    }
    async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let mut replies = self.batch(method, vec![params]).await?;
        Self::result(method, replies.pop().unwrap())
    }
    async fn response(
        &mut self,
        url: &str,
        status: u16,
        body: Option<&str>,
        checked: &mut HashSet<String>,
    ) -> Result<bool> {
        let ids: Vec<_> = self
            .history
            .lock()
            .unwrap()
            .responses
            .iter()
            .rev()
            .filter(|r| {
                r.status == status
                    && r.url.contains(url)
                    && (body.is_none() || r.finished)
                    && !checked.contains(&r.id)
            })
            .map(|r| r.id.clone())
            .collect();
        let Some(needle) = body else {
            return Ok(!ids.is_empty());
        };
        for id in ids {
            let result = self
                .call("Network.getResponseBody", json!({"requestId":id}))
                .await;
            checked.insert(id);
            let v = match result {
                Ok(v) => v,
                Err(e) if e.is::<Disconnected>() => return Err(e),
                Err(_) => continue,
            };
            let raw = v["body"].as_str().unwrap_or_default();
            if v["base64Encoded"] == true {
                if let Ok(data) = BASE64_STANDARD.decode(raw)
                    && String::from_utf8_lossy(&data).contains(needle)
                {
                    return Ok(true);
                }
            } else if raw.contains(needle) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    async fn eval(&mut self, js: &str) -> Result<Value> {
        let v = self
            .call(
                "Runtime.evaluate",
                json!({"expression":js,"returnByValue":true}),
            )
            .await?;
        ensure!(v["exceptionDetails"].is_null(), "script evaluation failed");
        Ok(v["result"]["value"].clone())
    }
    pub async fn navigate(&mut self, url: &str) -> Result<()> {
        let r = self.call("Page.navigate", json!({"url":url})).await?;
        ensure!(r["errorText"].is_null(), "navigation: {}", r["errorText"]);
        let Some(loader) = r["loaderId"].as_str() else {
            return Ok(());
        };
        timeout(Duration::from_secs(15), async {
            loop {
                let ready = self.eval("document.readyState").await;
                if let Err(ref e) = ready
                    && e.is::<Disconnected>()
                {
                    return ready.map(|_| ());
                }
                if self.history.lock().unwrap().loader == loader
                    && ready.is_ok_and(|v| v == "complete")
                {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .context("navigation timeout")?
    }
    async fn tree(&mut self) -> Result<Value> {
        self.call("Accessibility.getFullAXTree", json!({})).await
    }
    pub async fn inspect(&mut self, query: Option<String>) -> Result<Value> {
        let tree = self.tree().await?;
        self.inspected_loader = self.history.lock().unwrap().loader.clone();
        let query = query.unwrap_or_default().to_lowercase();
        let mut candidates = controls(&tree, &query);
        let mut visible = Vec::new();
        while visible.len() <= 20 {
            let items: Vec<_> = candidates.by_ref().take(16).collect();
            if items.is_empty() {
                break;
            }
            let params = items
                .iter()
                .map(|(id, _, _)| Self::resolve_params(*id))
                .collect();
            let nodes = self.batch("DOM.resolveNode", params).await?;
            let mut checks = Vec::new();
            let mut resolved = Vec::new();
            for (item, node) in items.into_iter().zip(nodes) {
                let node = Self::resolved(Self::result("DOM.resolveNode", node))?;
                if let Some(id) = node["objectId"].as_str() {
                    checks.push(Self::element_params(id, VISIBLE));
                    resolved.push(item);
                }
            }
            if checks.is_empty() {
                continue;
            }
            let replies = self.batch("Runtime.callFunctionOn", checks).await?;
            for (item, reply) in resolved.into_iter().zip(replies) {
                let result = match Self::result("Runtime.callFunctionOn", reply) {
                    Ok(v) => v,
                    Err(e) if Self::stale_node(&e) => continue,
                    Err(e) => return Err(e),
                };
                if Self::element_value(result)? == true {
                    visible.push(item)
                }
            }
        }
        self.call("Runtime.releaseObjectGroup", json!({"objectGroup":"step"}))
            .await?;
        let names: Vec<_> = visible
            .iter()
            .map(|(_, _, name)| self.context.mask(name))
            .collect();
        Ok(compress(
            visible
                .iter()
                .zip(&names)
                .map(|((id, r, _), s)| (*id, *r, s.as_str())),
            &mut self.handles,
        ))
    }
    fn resolve_params(id: u64) -> Value {
        json!({"backendNodeId":id,"objectGroup":"step"})
    }
    async fn resolve(&mut self, id: u64) -> Result<Value> {
        Self::resolved(self.call("DOM.resolveNode", Self::resolve_params(id)).await)
    }
    fn resolved(result: Result<Value>) -> Result<Value> {
        match result {
            Ok(v) => Ok(v["object"].clone()),
            Err(e) if e.to_string().contains("No node with given id") => Ok(Value::Null),
            Err(e) => Err(e),
        }
    }
    fn stale_node(e: &anyhow::Error) -> bool {
        let s = e.to_string();
        s.contains("Execution context was destroyed")
            || s.contains("Cannot find context with specified id")
            || s.contains("Could not find object with given id")
    }
    async fn locate(&mut self, loc: &Locator) -> Result<Option<String>> {
        if matches!(loc, Locator::Handle(_)) {
            ensure!(
                self.history.lock().unwrap().loader == self.inspected_loader,
                "document changed; inspect again"
            );
        }
        let id = match loc {
            Locator::Handle(key) => Some(
                *self
                    .handles
                    .get(key)
                    .context("unknown handle; inspect again")?,
            ),
            Locator::Role { role, name } => ax(&self.tree().await?)
                .find(|(_, r, n)| r == role && n == name)
                .map(|t| t.0),
            _ => None,
        };
        let v = if let Some(id) = id {
            self.resolve(id).await?
        } else {
            let js = match loc {
                Locator::Role { .. } => return Ok(None),
                Locator::Css { css } => format!("document.querySelector({})", json!(css)),
                Locator::Test { testid } => format!(
                    "Array.from(document.querySelectorAll('[data-testid]')).find(e=>e.dataset.testid==={})",
                    json!(testid)
                ),
                Locator::Text { text } => format!(
                    "Array.from(document.querySelectorAll('body *')).reverse().find(e=>e.checkVisibility()&&e.innerText?.includes({}))",
                    json!(text)
                ),
                _ => unreachable!(),
            };
            let r = self
                .call(
                    "Runtime.evaluate",
                    json!({"expression":js,"objectGroup":"step"}),
                )
                .await?;
            ensure!(r["exceptionDetails"].is_null(), "invalid selector");
            r["result"].clone()
        };
        Ok(v["objectId"].as_str().map(String::from))
    }
    fn element_params(id: &str, body: &str) -> Value {
        json!({"objectId":id,"functionDeclaration":format!("function(){{{body}}}"),"returnByValue":true})
    }
    async fn element(&mut self, id: &str, body: &str) -> Result<Value> {
        let v = self
            .call("Runtime.callFunctionOn", Self::element_params(id, body))
            .await?;
        Self::element_value(v)
    }
    fn element_value(v: Value) -> Result<Value> {
        ensure!(v["exceptionDetails"].is_null(), "element operation failed");
        Ok(v["result"]["value"].clone())
    }
    async fn press(&mut self, chord: &str) -> Result<()> {
        let event = plan::key_event(chord).context("unsupported key")?;
        for kind in ["keyDown", "keyUp"] {
            self.call(
                "Input.dispatchKeyEvent",
                json!({
                    "type":kind,"key":event.key,"modifiers":event.modifiers,
                    "windowsVirtualKeyCode":event.vk,
                    "text":if kind=="keyDown"{event.text.as_str()}else{""}
                }),
            )
            .await?;
        }
        Ok(())
    }
    async fn attempt(
        &mut self,
        op: &plan::ActionKind,
        cwd: &Path,
        checked: &mut HashSet<String>,
    ) -> Result<bool> {
        let locator =
            match op {
                Navigate { url } => {
                    self.navigate(url).await?;
                    return Ok(true);
                }
                AssertUrl { url }
                | Wait {
                    state: Condition::Url,
                    value: Some(url),
                    ..
                } => {
                    return Ok(self
                        .eval("location.href")
                        .await?
                        .as_str()
                        .is_some_and(|s| s.contains(url)));
                }
                AssertNoErrors => {
                    self.eval("0").await?;
                    let trace = self.history.lock().unwrap();
                    ensure!(trace.errors.is_empty(), "{}", trace.errors.join(" | "));
                    return Ok(true);
                }
                Upload {
                    locator,
                    path,
                    paths,
                } => {
                    let Some(id) = self.locate(locator).await? else {
                        return Ok(false);
                    };
                    if self
                        .element(&id, "return this.matches('input[type=file]:enabled')")
                        .await?
                        != true
                    {
                        return Ok(false);
                    }
                    let files: Vec<PathBuf> = if let Some(list) = paths {
                        list.iter().map(|p| cwd.join(p)).collect()
                    } else {
                        vec![cwd.join(path.as_ref().unwrap())]
                    };
                    ensure!(
                        files.iter().all(|f| f.is_file()),
                        "upload file does not exist"
                    );
                    self.call(
                        "DOM.setFileInputFiles",
                        json!({"objectId":id,"files":files}),
                    )
                    .await?;
                    return Ok(true);
                }
                AssertResponse { url, status, body } => {
                    return self.response(url, *status, body.as_deref(), checked).await;
                }
                AssertWsFrame {
                    direction,
                    url,
                    contains,
                } => {
                    let sent = matches!(direction, Direction::Sent);
                    return Ok(self.history.lock().unwrap().frames.iter().any(
                        |(out, addr, data)| {
                            sent == *out
                                && url.as_ref().is_none_or(|u| addr.contains(u))
                                && data.contains(contains)
                        },
                    ));
                }
                AssertIpc { channel, contains } => {
                    return Ok(self.history.lock().unwrap().calls.iter().any(|(ch, args)| {
                        ch == channel && contains.as_ref().is_none_or(|s| args.contains(s))
                    }));
                }
                AssertLog { stream, contains } => {
                    return Ok(self.context.logged(*stream, contains));
                }
                Click { locator }
                | Hover { locator }
                | Fill { locator, .. }
                | Select { locator, .. }
                | AssertVisible { locator } => Some(locator),
                Wait { locator, .. } | AssertText { locator, .. } | Press { locator, .. } => {
                    locator.as_ref()
                }
                Screenshot { .. } => unreachable!(),
            };
        let hidden = matches!(
            op,
            Wait {
                state: Condition::Hidden,
                ..
            }
        );
        let mut id = String::new();
        if let Some(loc) = locator {
            let Some(object) = self.locate(loc).await? else {
                return Ok(hidden);
            };
            id = object;
            let visible = self.element(&id, VISIBLE).await? == true;
            if hidden {
                return Ok(!visible);
            }
            if !visible {
                return Ok(false);
            }
            if matches!(
                op,
                Click { .. } | Fill { .. } | Select { .. } | Press { .. }
            ) && self
                .element(&id, "return this.matches(':disabled,[aria-disabled=true]')")
                .await?
                == true
            {
                return Ok(false);
            }
        }
        match op {
            AssertText { text, .. }
            | Wait {
                state: Condition::Text,
                value: Some(text),
                ..
            } => {
                let v = if id.is_empty() {
                    self.eval("document.body?.innerText").await?
                } else {
                    self.element(&id, "return this.value ?? this.innerText")
                        .await?
                };
                return Ok(v.as_str().is_some_and(|s| s.contains(text)));
            }
            Click { .. } | Hover { .. } => {
                let p = self
                    .element(
                        &id,
                        r#"
                    this.scrollIntoView({block:'center',inline:'center',behavior:'instant'});
                    const r=this.getBoundingClientRect(), x=r.x+r.width/2, y=r.y+r.height/2;
                    let el=document.elementFromPoint(x,y);
                    while(el&&el.shadowRoot){const inner=el.shadowRoot.elementFromPoint(x,y);if(!inner||inner===el)break;el=inner;}
                    return this.contains(el) ? [x,y] : null;
                "#,
                    )
                    .await?;
                if p.is_null() {
                    return Ok(false);
                }
                self.call(
                    "Input.dispatchMouseEvent",
                    json!({"type":"mouseMoved","x":p[0],"y":p[1]}),
                )
                .await?;
                if matches!(op, Click { .. }) {
                    for kind in ["mousePressed", "mouseReleased"] {
                        self.call(
                            "Input.dispatchMouseEvent",
                            json!({
                                "type":kind,"x":p[0],"y":p[1],"button":"left","clickCount":1
                            }),
                        )
                        .await?;
                    }
                }
            }
            Fill { value, .. } => {
                let ready = self
                    .element(
                        &id,
                        r#"
                    if(this.readOnly)return false;
                    this.focus();
                    if(this.isContentEditable){
                        const r=document.createRange();
                        r.selectNodeContents(this);
                        getSelection().removeAllRanges();
                        getSelection().addRange(r);
                    }else this.select();
                    return document.activeElement===this;
                "#,
                    )
                    .await?;
                if ready != true {
                    return Ok(false);
                }
                if value.is_empty() {
                    self.press("Backspace").await?;
                } else {
                    self.call("Input.insertText", json!({"text":value})).await?;
                }
            }
            Press { key, .. } => {
                if !id.is_empty()
                    && self
                        .element(&id, "this.focus();return document.activeElement===this")
                        .await?
                        != true
                {
                    return Ok(false);
                }
                self.press(key).await?;
            }
            Select { value, .. } => {
                let js = format!(
                    r#"
                    const v={};
                    const opts=Array.from(this.options).filter(o=>!o.disabled);
                    const opt=opts.find(o=>o.value===v)||opts.find(o=>o.text.trim()===v||o.label.trim()===v);
                    if(!opt)return false;
                    this.value=opt.value;
                    for(const t of ['input','change'])this.dispatchEvent(new Event(t,{{bubbles:true}}));
                    return true;
                "#,
                    json!(value)
                );
                return Ok(self.element(&id, &js).await? == true);
            }
            _ => {}
        }
        Ok(true)
    }
    async fn capture(&mut self, cwd: &Path, path: Option<&Path>) -> Result<PathBuf> {
        let path = match path {
            Some(p) => cwd.join(p),
            None => cache()?.join(format!("{}.jpg", Uuid::new_v4())),
        };
        let format = if path.extension().is_some_and(|x| x == "png") {
            "png"
        } else {
            "jpeg"
        };
        let v = self
            .call("Page.captureScreenshot", json!({"format":format}))
            .await?;
        let bytes = BASE64_STANDARD.decode(v["data"].as_str().context("missing screenshot")?)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, bytes)?;
        Ok(path)
    }
    async fn execute(&mut self, step: &Step, cwd: &Path) -> Result<Option<PathBuf>> {
        if let Screenshot { path } = &step.op {
            return self.capture(cwd, path.as_deref()).await.map(Some);
        }
        let mut checked = HashSet::new();
        loop {
            ensure!(!self.replies.is_closed(), Disconnected);
            let attempt = self.attempt(&step.op, cwd, &mut checked).await;
            match attempt {
                Ok(true) => return Ok(None),
                Ok(false) => {}
                Err(e) if Self::stale_node(&e) => {}
                Err(e) => return Err(e),
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
    pub async fn run(&mut self, steps: Vec<Step>, cwd: &Path) -> Result<Value> {
        let mut reports = vec![];
        for step in steps {
            let start = Instant::now();
            let result = timeout(Duration::from_millis(step.ms), self.execute(&step, cwd))
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("timeout after {} ms", step.ms)));
            // Do not let a cleanup failure replace the original step failure.
            let cleanup = self
                .call("Runtime.releaseObjectGroup", json!({"objectGroup":"step"}))
                .await;
            let result = result.and_then(|path| cleanup.map(|_| path));
            let mut report = json!({"action":serde_json::to_value(&step.op)?["action"],"ms":start.elapsed().as_millis(),"ok":result.is_ok()});
            match result {
                Ok(Some(p)) => report["screenshot"] = json!(p),
                Ok(None) => {}
                Err(e) => {
                    if e.is::<Disconnected>() {
                        return Err(e);
                    }
                    report["error"] = json!(short(&self.context.mask(&e.to_string()), 600));
                    match self.capture(cwd, None).await {
                        Ok(p) => report["screenshot"] = json!(p),
                        Err(err) => report["screenshotError"] = json!(err.to_string()),
                    }
                }
            }
            let ok = report["ok"] == true;
            reports.push(report);
            if !ok {
                return Ok(json!({"ok":false,"steps":reports}));
            }
        }
        Ok(json!({"ok":true,"steps":reports}))
    }
}
#[test]
fn mapping() {
    let tree = json!({"nodes":[{"role":{"value":"generic"},"backendDOMNodeId":3},{"role":{"value":"button"},"ignored":true,"backendDOMNodeId":4},{"role":{"value":"link"},"backendDOMNodeId":5},{"role":{"value":"button"},"name":{"value":"Save"},"backendDOMNodeId":42}]});
    let mut map = HashMap::new();
    compress(controls(&tree, ""), &mut map);
    assert_eq!(map.len(), 2);
    assert_eq!(map["@e2"], 42);
    let out = compress(controls(&tree, "save"), &mut map);
    assert_eq!(map.len(), 1);
    assert_eq!(out["elements"][0], "@e1 button Save");
    assert_eq!(map["@e1"], 42);
}
