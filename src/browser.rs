use super::*;
use cdp::Page;
use command_group::{CommandGroup, GroupChild};
use observe::ContextData;
use std::path::Path;

struct Owned {
    child: GroupChild,
    _profile: Option<tempfile::TempDir>,
}
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
pub struct Session {
    pub port: u16,
    default: String,
    pub context: ContextData,
    pages: HashMap<String, Page>,
    _owned: Option<Owned>,
}
#[derive(Deserialize, Serialize)]
struct Target {
    id: String,
    title: String,
    url: String,
    #[serde(rename = "type", skip_serializing)]
    kind: String,
    #[serde(rename = "webSocketDebuggerUrl", skip_serializing, default)]
    ws: String,
}
async fn list(port: u16) -> Result<Vec<Target>> {
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_millis(150)))
            .timeout_global(Some(Duration::from_millis(500)))
            .build()
            .into();
        let bytes = agent
            .get(format!("http://127.0.0.1:{port}/json/list"))
            .call()?
            .body_mut()
            .read_to_vec()?;
        let mut targets: Vec<Target> = serde_json::from_slice(&bytes)?;
        targets.retain(|t| {
            matches!(t.kind.as_str(), "page" | "webview")
                && !t.ws.is_empty()
                && !t.url.starts_with("devtools://")
        });
        ensure!(!targets.is_empty(), "no page targets");
        Ok(targets)
    })
    .await?
}
impl Session {
    pub async fn shutdown(&mut self) {
        // Stop a managed browser before dropping pages: Windows keeps download
        // files open until the process exits, which would block their removal.
        let managed = self._owned.take().is_some();
        if !managed {
            for page in self.pages.values_mut() {
                let _ = timeout(Duration::from_secs(1), page.detach()).await;
            }
        }
        self.pages.clear();
    }
    pub async fn targets(&self) -> Result<Value> {
        Ok(serde_json::to_value(list(self.port).await?)?)
    }
    pub async fn page(&mut self, target: Option<String>) -> Result<&mut Page> {
        let id = target.unwrap_or_else(|| self.default.clone());
        if !self.pages.contains_key(&id) {
            let target = list(self.port)
                .await?
                .into_iter()
                .find(|t| t.id == id)
                .context("unknown target")?;
            self.pages.insert(
                id.clone(),
                Page::connect(self.port, &target.ws, self.context.clone()).await?,
            );
        }
        Ok(self.pages.get_mut(&id).unwrap())
    }
}
fn browser() -> Result<PathBuf> {
    if let Some(p) = env::var_os("QPILOT_BROWSER").filter(|p| !p.is_empty()) {
        let path = PathBuf::from(p);
        ensure!(
            path.is_file(),
            "QPILOT_BROWSER does not exist: {}",
            path.display()
        );
        return Ok(path);
    }
    for dir in env::split_paths(&env::var_os("PATH").unwrap_or_default()) {
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
            "chrome",
            "msedge",
        ] {
            let path = dir.join(format!("{name}{}", env::consts::EXE_SUFFIX));
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    for name in ["Google Chrome", "Microsoft Edge", "Chromium"] {
        let path = PathBuf::from(format!("/Applications/{name}.app/Contents/MacOS/{name}"));
        if path.is_file() {
            return Ok(path);
        }
    }
    for root in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(env::var_os)
    {
        for exe in [
            "Google/Chrome/Application/chrome.exe",
            "Microsoft/Edge/Application/msedge.exe",
            "Chromium/Application/chrome.exe",
        ] {
            let p = Path::new(&root).join(exe);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    bail!("Chrome/Edge/Chromium unavailable; set QPILOT_BROWSER")
}
pub fn doctor(
    daemon_running: bool,
    cache_dir: Option<&Path>,
    cache_error: Option<&str>,
    skill_status: &str,
) -> Value {
    let (browser_path, browser_error) = match browser() {
        Ok(p) => (Some(p.display().to_string()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let webview2_env = env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS")
        .ok()
        .filter(|s| !s.trim().is_empty());
    json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "os": env::consts::OS,
        "arch": env::consts::ARCH,
        "browser": browser_path,
        "browserError": browser_error,
        "daemonRunning": daemon_running,
        "cacheDir": cache_dir.map(|p| p.display().to_string()),
        "cacheError": cache_error,
        "skillStatus": skill_status,
        "webview2Env": webview2_env,
    })
}
pub async fn open(action: Action, cwd: &Path) -> Result<(Session, Value)> {
    let context = ContextData::default();
    context.register(template::Secrets::process());
    let (port, mut owned, url) = match action {
        Action::Attach { port } => (port, None, None),
        Action::Launch {
            url,
            app,
            cmd,
            port_env_only,
            headed,
            ..
        } => {
            let port = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
                .local_addr()?
                .port();
            let mut profile = None;
            let placeholder = cmd.as_ref().is_some_and(|s| s.contains("{port}"));
            ensure!(
                !(port_env_only && placeholder),
                "--port-env-only conflicts with {{port}}"
            );
            let mut command = if let Some(url) = &url {
                ensure!(
                    url.starts_with("http://") || url.starts_with("https://"),
                    "expected HTTP(S) URL"
                );
                let dir = tempfile::tempdir()?;
                let mut cmd = Command::new(browser()?);
                cmd.arg(format!("--user-data-dir={}", dir.path().display()))
                    .args([
                        "--no-first-run",
                        "--no-default-browser-check",
                        "--disable-dev-shm-usage",
                    ]);
                if !headed {
                    cmd.arg("--headless=new");
                }
                if env::var_os("QPILOT_NO_SANDBOX").as_deref() == Some("1".as_ref()) {
                    cmd.arg("--no-sandbox");
                }
                profile = Some(dir);
                cmd
            } else if let Some(app) = app {
                Command::new(cwd.join(app))
            } else {
                let source = cmd.context("missing command")?;
                let args = shell_words::split(&source.replace("{port}", &port.to_string()))?;
                let mut cmd = Command::new(args.first().context("empty command")?);
                cmd.args(&args[1..]);
                cmd
            };
            let arg = format!("--remote-debugging-port={port}");
            if !port_env_only && !placeholder {
                command.arg(&arg);
            }
            let webview2 = match env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS") {
                Ok(existing) if !existing.trim().is_empty() => format!("{existing} {arg}"),
                _ => arg.clone(),
            };
            command
                .current_dir(cwd)
                .env("QPILOT_CDP_PORT", port.to_string())
                .env("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", &webview2);
            if url.is_some() {
                command.arg("about:blank");
            }
            let mut child = command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .group_spawn()
                .context("launch failed")?;
            if let Some(pipe) = child.inner().stdout.take() {
                context.capture(plan::Stream::Stdout, pipe)
            }
            if let Some(pipe) = child.inner().stderr.take() {
                context.capture(plan::Stream::Stderr, pipe)
            }
            (
                port,
                Some(Owned {
                    child,
                    _profile: profile,
                }),
                url,
            )
        }
        _ => unreachable!(),
    };
    let start = Instant::now();
    let mut targets = loop {
        match list(port).await {
            Ok(t) => break t,
            Err(e)
                if start.elapsed() > Duration::from_secs(if owned.is_some() { 15 } else { 3 }) =>
            {
                return Err(e.context(format!("CDP unavailable on port {port}")));
            }
            Err(_) => {
                if let Some(owned) = owned.as_mut()
                    && let Ok(Some(status)) = owned.child.try_wait()
                {
                    bail!("process exited before CDP became ready ({status})");
                }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        }
    };
    let first = &targets[0];
    let mut page = Page::connect(port, &first.ws, context.clone()).await?;
    let default = first.id.clone();
    if let Some(url) = url {
        page.navigate(&url).await?;
        targets = list(port).await?;
    }
    Ok((
        Session {
            port,
            context,
            default: default.clone(),
            pages: HashMap::from([(default, page)]),
            _owned: owned,
        },
        serde_json::to_value(targets)?,
    ))
}
