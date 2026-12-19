use super::*;
use base64::prelude::*;
use futures_util::{SinkExt, StreamExt};
use observe::{ContextData, History, short};
use plan::{ActionKind::*, Condition, Direction, Locator, Step};
use std::{
    collections::HashSet,
    io,
    path::Path,
    sync::{Mutex as Lock, OnceLock, Weak},
};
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
    handles: HashMap<String, usize>,
    inspected_loader: String,
    _downloads: Option<Arc<DownloadDir>>,
}
struct DownloadDir(PathBuf);
impl Drop for DownloadDir {
    fn drop(&mut self) {
        remove_downloads(&self.0);
    }
}
fn shared_download_dir(port: u16) -> Option<Arc<DownloadDir>> {
    static DIRS: OnceLock<Lock<HashMap<u16, Weak<DownloadDir>>>> = OnceLock::new();
    let mut map = DIRS.get_or_init(Default::default).lock().unwrap();
    if let Some(existing) = map.get(&port).and_then(Weak::upgrade) {
        return Some(existing);
    }
    let root = cache().ok()?.join("downloads");
    let _ = fs::create_dir_all(&root);
    let path = tempfile::tempdir_in(&root).ok()?.keep();
    let dir = Arc::new(DownloadDir(path));
    map.insert(port, Arc::downgrade(&dir));
    Some(dir)
}
impl Drop for Page {
    fn drop(&mut self) {
        self.pump.abort();
    }
}
// Windows keeps downloaded files open until the browser exits, so a removal
// that fails right after teardown is retried instead of being dropped.
fn remove_downloads(path: &Path) {
    let mut delay = Duration::from_millis(10);
    for attempt in 0..8 {
        match fs::remove_dir_all(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(_) if attempt < 7 => {
                std::thread::sleep(delay);
                delay *= 2;
            }
            _ => return,
        }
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
const VISIBLE: &str = "return this.isConnected && this.checkVisibility({checkOpacity:true,checkVisibilityCSS:true}) && this.getClientRects().length>0";
// Same-origin frame resolution and viewport coordinate translation (Issue #8).
const FRAME_HELPERS: &str = r#"
const findFrameDoc = (frameMatch) => {
  if (!frameMatch) return document;
  const q = String(frameMatch).toLowerCase();
  const walk = (root) => {
    for (const f of root.querySelectorAll('iframe,frame')) {
      const hit = (f.name || '').toLowerCase().includes(q) || (f.src || '').toLowerCase().includes(q);
      try {
        const doc = f.contentDocument;
        if (!doc) continue;
        if (hit) return doc;
        const inner = walk(doc);
        if (inner) return inner;
      } catch (_) {}
    }
    return null;
  };
  return walk(document);
};
const frameDoc = (frameMatch) => {
  const doc = findFrameDoc(frameMatch);
  if (!doc) throw new Error('frame not found');
  return doc;
};
const hitTestInFrames = (el) => {
  el.scrollIntoView({ block: 'center', inline: 'center', behavior: 'instant' });
  const r = el.getBoundingClientRect();
  let x = r.x + r.width / 2;
  let y = r.y + r.height / 2;
  const doc = el.ownerDocument;
  let hit = doc.elementFromPoint(x, y);
  while (hit && hit.shadowRoot) {
    const inner = hit.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === hit) break;
    hit = inner;
  }
  if (!el.contains(hit)) return null;
  let win = doc.defaultView;
  while (win && win.frameElement) {
    const fe = win.frameElement;
    fe.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
    const fr = fe.getBoundingClientRect();
    const cs = fe.ownerDocument.defaultView.getComputedStyle(fe);
    x += fr.x + (parseFloat(cs.borderLeftWidth) || 0) + (parseFloat(cs.paddingLeft) || 0);
    y += fr.y + (parseFloat(cs.borderTopWidth) || 0) + (parseFloat(cs.paddingTop) || 0);
    let topHit = fe.ownerDocument.elementFromPoint(x, y);
    while (topHit && topHit.shadowRoot) {
      const inner = topHit.shadowRoot.elementFromPoint(x, y);
      if (!inner || inner === topHit) break;
      topHit = inner;
    }
    if (topHit !== fe) return null;
    win = win.parent;
  }
  return [x, y];
};
"#;
const DOM_HELPERS: &str = r#"
const ROLES=new Set(["button","link","searchbox","textbox","checkbox","radio","combobox","switch","menuitem","slider","option","tab","listbox","spinbutton","treeitem","menuitemcheckbox","menuitemradio","togglebutton","DisclosureTriangle"]);
const roleOf=el=>{
  const r=el.getAttribute?.("role");
  if(r)return r;
  const tag=el.tagName;
  if(tag==="BUTTON")return "button";
  if(tag==="A"&&el.hasAttribute("href"))return "link";
  if(tag==="TEXTAREA")return "textbox";
  if(tag==="SELECT")return(el.multiple||el.size>1)?"listbox":"combobox";
  if(tag==="OPTION")return "option";
  if(tag==="SUMMARY")return "DisclosureTriangle";
  if(/^H[1-6]$/.test(tag))return "heading";
  if(tag==="DIALOG")return "dialog";
  if(tag==="INPUT"){
    const t=(el.type||"text").toLowerCase();
    if(t==="hidden")return "";
    if(t==="button"||t==="submit"||t==="reset"||t==="image")return "button";
    if(t==="checkbox")return "checkbox";
    if(t==="radio")return "radio";
    if(t==="range")return "slider";
    if(t==="number")return "spinbutton";
    if(t==="search")return "searchbox";
    return "textbox";
  }
  return "";
};
const clean=s=>(s||"").replace(/\s+/g," ").trim();
const labelText=el=>{
  if(!el.labels?.length)return "";
  const parts=[];
  for(const lb of el.labels){
    const c=lb.cloneNode(true);
    c.querySelectorAll("input,textarea,select,button").forEach(n=>n.remove());
    const t=clean(c.textContent);
    if(t)parts.push(t);
  }
  return parts.join(" ");
};
const nameOf=el=>{
  const ids=el.getAttribute?.("aria-labelledby");
  if(ids){
    const t=clean(ids.split(/\s+/).map(id=>el.ownerDocument.getElementById(id)?.textContent||"").join(" "));
    if(t)return t;
  }
  const al=clean(el.getAttribute?.("aria-label"));
  if(al)return al;
  const lb=labelText(el);
  if(lb)return lb;
  if(el.tagName==="INPUT"){
    const t=(el.type||"text").toLowerCase();
    if(t==="button"||t==="submit"||t==="reset"){
      const v=clean(el.value);
      if(v)return v;
    }
    if(t==="image"){
      const a=clean(el.alt);
      if(a)return a;
    }
  }
  const txt=clean(el.tagName==="OPTION"?el.textContent:el.innerText);
  if(txt)return txt;
  return clean(el.getAttribute?.("placeholder")||el.getAttribute?.("title"));
};
const isVisible=el=>el.isConnected&&el.checkVisibility({checkOpacity:true,checkVisibilityCSS:true})&&el.getClientRects().length>0;
"#;
fn compress<'a>(
    elements: impl IntoIterator<Item = (usize, &'a str, &'a str, bool, bool)>,
    has_more: bool,
    handles: &mut HashMap<String, usize>,
) -> Value {
    handles.clear();
    let mut rows = vec![];
    let mut more = has_more;
    for (idx, role, name, disabled, checked) in elements {
        if rows.len() == 20 || rows.iter().map(String::len).sum::<usize>() >= 800 {
            more = true;
            break;
        }
        let key = format!("@e{}", rows.len() + 1);
        handles.insert(key.clone(), idx);
        let mut row = format!("{key} {role} {}", short(name, 40));
        if disabled {
            row.push_str(" [disabled]");
        }
        if checked {
            row.push_str(" [checked]");
        }
        rows.push(row);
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
            _downloads: None,
        };
        for domain in ["Page", "Runtime", "Network"] {
            page.call(&format!("{domain}.enable"), json!({})).await?;
        }
        if let Some(dir) = shared_download_dir(port) {
            let _ = page
                .call(
                    "Page.setDownloadBehavior",
                    json!({"behavior":"allow","downloadPath":&dir.0}),
                )
                .await;
            page._downloads = Some(dir);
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
    async fn eval_in(&mut self, frame: Option<&str>, body: &str) -> Result<Value> {
        let js = format!(
            "(()=>{{{FRAME_HELPERS}const doc=frameDoc({});{body}}})()",
            json!(frame)
        );
        let v = self
            .call(
                "Runtime.evaluate",
                json!({"expression":js,"returnByValue":true}),
            )
            .await?;
        if let Some(err) = Self::eval_exception(&v) {
            if err.contains("frame not found") {
                bail!("frame not found");
            }
            bail!("script evaluation failed");
        }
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
    pub async fn inspect(
        &mut self,
        query: Option<String>,
        scope: Option<String>,
        frame: Option<String>,
    ) -> Result<Value> {
        let query = query.unwrap_or_default().to_lowercase();
        let js = format!(
            "(()=>{{{DOM_HELPERS}{FRAME_HELPERS}const q={q},sc={sc};const doc=findFrameDoc({fr});if(!doc)return{{error:'frame not found'}};const root=sc?doc.querySelector(sc):(doc.body||doc.documentElement);if(!root)return{{error:'scope not found'}};const kept=[],items=[];let more=false;const walk=n=>{{for(let el=n.firstElementChild;el;el=el.nextElementSibling){{const role=roleOf(el);if(ROLES.has(role)&&isVisible(el)){{const name=nameOf(el);if(!q||(role+' '+name).toLowerCase().includes(q)){{if(items.length>=20){{more=true;return true}}kept.push(el);items.push([role,name,Boolean(el.disabled||el.getAttribute('aria-disabled')==='true'),Boolean(el.checked||el.getAttribute('aria-checked')==='true')])}}}}if(el.shadowRoot&&walk(el.shadowRoot))return true;if(walk(el))return true}}return false}};walk(root);globalThis[Symbol.for('qpilot.handles')]=kept;return{{items,more}}}})()",
            q = json!(query),
            sc = json!(scope),
            fr = json!(frame),
        );
        let r = self
            .call(
                "Runtime.evaluate",
                json!({"expression":js,"returnByValue":true}),
            )
            .await?;
        ensure!(r["exceptionDetails"].is_null(), "invalid scope selector");
        let val = &r["result"]["value"];
        if let Some(err) = val["error"].as_str() {
            bail!("{err}");
        }
        self.inspected_loader = self.history.lock().unwrap().loader.clone();
        let has_more = val["more"] == true;
        let parsed: Vec<(usize, String, String, bool, bool)> = val["items"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(idx, row)| {
                let arr = row.as_array()?;
                Some((
                    idx,
                    arr.first()?.as_str()?.to_owned(),
                    self.context.mask(arr.get(1)?.as_str().unwrap_or("")),
                    arr.get(2).and_then(Value::as_bool).unwrap_or(false),
                    arr.get(3).and_then(Value::as_bool).unwrap_or(false),
                ))
            })
            .collect();
        Ok(compress(
            parsed.iter().map(|(idx, role, name, dis, chk)| {
                (*idx, role.as_str(), name.as_str(), *dis, *chk)
            }),
            has_more,
            &mut self.handles,
        ))
    }
    fn stale_node(e: &anyhow::Error) -> bool {
        let s = e.to_string();
        s.contains("Execution context was destroyed")
            || s.contains("Cannot find context with specified id")
            || s.contains("Could not find object with given id")
    }
    fn eval_exception(v: &Value) -> Option<String> {
        let details = &v["exceptionDetails"];
        if details.is_null() {
            return None;
        }
        let text = details["exception"]["description"]
            .as_str()
            .or_else(|| details["text"].as_str())
            .unwrap_or("script error");
        Some(text.lines().next().unwrap_or(text).to_owned())
    }
    async fn locate(&mut self, loc: &Locator, frame: Option<&str>) -> Result<Option<String>> {
        if matches!(loc, Locator::Handle(_)) {
            ensure!(
                self.history.lock().unwrap().loader == self.inspected_loader,
                "document changed; inspect again"
            );
        }
        let doc = format!("const doc=frameDoc({});", json!(frame));
        let js = match loc {
            Locator::Handle(key) => {
                let idx = *self
                    .handles
                    .get(key)
                    .context("unknown handle; inspect again")?;
                format!("globalThis[Symbol.for('qpilot.handles')]?.[{idx}]??null")
            }
            Locator::Role { role, name } => format!(
                "(()=>{{{DOM_HELPERS}{FRAME_HELPERS}{doc}const r={r},nm={nm};const walk=n=>{{for(let el=n.firstElementChild;el;el=el.nextElementSibling){{if(roleOf(el)===r&&nameOf(el)===nm)return el;if(el.shadowRoot){{const s=walk(el.shadowRoot);if(s)return s}}const c=walk(el);if(c)return c}}return null}};return walk(doc.body||doc.documentElement)}})()",
                r = json!(role),
                nm = json!(name),
            ),
            Locator::Css { css } => {
                format!(
                    "(()=>{{{FRAME_HELPERS}{doc}return doc.querySelector({})}})()",
                    json!(css)
                )
            }
            Locator::Test { testid } => format!(
                "(()=>{{{FRAME_HELPERS}{doc}return Array.from(doc.querySelectorAll('[data-testid]')).find(e=>e.dataset.testid==={})}})()",
                json!(testid)
            ),
            Locator::Text { text } => format!(
                "(()=>{{{FRAME_HELPERS}{doc}return Array.from(doc.querySelectorAll('body *')).reverse().find(e=>e.checkVisibility()&&e.innerText?.includes({}))}})()",
                json!(text)
            ),
        };
        let r = self
            .call(
                "Runtime.evaluate",
                json!({"expression":js,"objectGroup":"step"}),
            )
            .await?;
        if let Some(err) = Self::eval_exception(&r) {
            if err.contains("frame not found") {
                bail!("frame not found");
            }
            bail!("invalid selector");
        }
        Ok(r["result"]["objectId"].as_str().map(String::from))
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
        download_since: u64,
        frame: Option<&str>,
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
                HandleDialog {
                    accept,
                    prompt_text,
                } => {
                    if !self.history.lock().unwrap().dialog_open {
                        return Ok(false);
                    }
                    let mut params = json!({"accept":accept});
                    if let Some(text) = prompt_text {
                        params["promptText"] = json!(text);
                    }
                    self.call("Page.handleJavaScriptDialog", params).await?;
                    self.history.lock().unwrap().dialog_open = false;
                    return Ok(true);
                }
                AssertDownload {
                    filename,
                    url,
                    completed,
                } => {
                    return self.history.lock().unwrap().download(
                        download_since,
                        filename.as_deref(),
                        url.as_deref(),
                        *completed,
                    );
                }
                Upload {
                    locator,
                    path,
                    paths,
                } => {
                    let Some(id) = self.locate(locator, frame).await? else {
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
                SetViewport {
                    width,
                    height,
                    device_scale_factor,
                    mobile,
                } => {
                    self.call(
                        "Emulation.setDeviceMetricsOverride",
                        json!({
                            "width": width,
                            "height": height,
                            "deviceScaleFactor": device_scale_factor.unwrap_or(1.0),
                            "mobile": mobile,
                        }),
                    )
                    .await?;
                    return Ok(true);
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
            let Some(object) = self.locate(loc, frame).await? else {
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
                    self.eval_in(frame, "return doc.body?.innerText??null")
                        .await?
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
                        &format!("{FRAME_HELPERS}\nreturn hitTestInFrames(this);"),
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
                    const doc=this.ownerDocument;
                    if(this.isContentEditable){
                        const r=doc.createRange();
                        r.selectNodeContents(this);
                        doc.getSelection().removeAllRanges();
                        doc.getSelection().addRange(r);
                    }else this.select();
                    return (this.getRootNode().activeElement ?? doc.activeElement)===this;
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
                        .element(
                            &id,
                            "this.focus();return (this.getRootNode().activeElement ?? this.ownerDocument.activeElement)===this",
                        )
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
    async fn execute(
        &mut self,
        step: &Step,
        cwd: &Path,
        download_since: u64,
        frame: Option<&str>,
    ) -> Result<Option<PathBuf>> {
        if let Screenshot { path } = &step.op {
            return self.capture(cwd, path.as_deref()).await.map(Some);
        }
        let mut checked = HashSet::new();
        loop {
            ensure!(!self.replies.is_closed(), Disconnected);
            let attempt = self
                .attempt(&step.op, cwd, &mut checked, download_since, frame)
                .await;
            match attempt {
                Ok(true) => return Ok(None),
                Ok(false) => {}
                Err(e) if Self::stale_node(&e) => {}
                Err(e) => return Err(e),
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }
    pub async fn run(
        &mut self,
        steps: Vec<Step>,
        cwd: &Path,
        frame: Option<String>,
    ) -> Result<Value> {
        let mut reports = vec![];
        let download_since = self.history.lock().unwrap().download_seq;
        for step in steps {
            let start = Instant::now();
            let result = timeout(
                Duration::from_millis(step.ms),
                self.execute(&step, cwd, download_since, frame.as_deref()),
            )
            .await
            .unwrap_or_else(|_| Err(anyhow::anyhow!("timeout after {} ms", step.ms)));
            let mut report = json!({"action":serde_json::to_value(&step.op)?["action"],"ms":start.elapsed().as_millis(),"ok":result.is_ok()});
            match result {
                Ok(Some(p)) => report["screenshot"] = json!(p),
                Ok(None) => {}
                Err(e) => {
                    if e.is::<Disconnected>() {
                        return Err(e);
                    }
                    report["error"] = json!(short(&self.context.mask(&e.to_string()), 600));
                    let (url, recent) = {
                        let trace = self.history.lock().unwrap();
                        let recent: Vec<String> =
                            trace.errors.iter().rev().take(3).rev().cloned().collect();
                        (trace.url.clone(), recent)
                    };
                    if !url.is_empty() {
                        report["url"] = json!(self.context.mask(&url));
                    }
                    if !recent.is_empty() {
                        report["recentErrors"] = json!(recent);
                    }
                    match self.capture(cwd, None).await {
                        Ok(p) => report["screenshot"] = json!(p),
                        Err(err) => report["screenshotError"] = json!(err.to_string()),
                    }
                }
            }
            let ok = report["ok"] == true;
            reports.push(report);
            if !ok {
                let _ = self
                    .call("Runtime.releaseObjectGroup", json!({"objectGroup":"step"}))
                    .await;
                return Ok(json!({"ok":false,"steps":reports}));
            }
        }
        self.call("Runtime.releaseObjectGroup", json!({"objectGroup":"step"}))
            .await?;
        Ok(json!({"ok":true,"steps":reports}))
    }
}
#[test]
fn mapping() {
    let mut map = HashMap::new();
    let out = compress(
        [
            (0, "link", "Docs", false, false),
            (1, "button", "Save", true, false),
            (2, "checkbox", "Agree", false, true),
        ],
        false,
        &mut map,
    );
    assert_eq!(map.len(), 3);
    assert_eq!(map["@e2"], 1);
    assert_eq!(out["elements"][0], "@e1 link Docs");
    assert_eq!(out["elements"][1], "@e2 button Save [disabled]");
    assert_eq!(out["elements"][2], "@e3 checkbox Agree [checked]");
    assert_eq!(out["more"], false);
}
