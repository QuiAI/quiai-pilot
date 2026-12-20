mod browser;
mod cdp;
mod events;
mod observe;
mod plan;
mod skill;
mod template;
mod upgrade;
use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    io::{self, BufRead, Write},
    net::{Ipv4Addr, TcpStream},
    path::PathBuf,
    process::{Command, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Mutex,
    time::timeout,
};
use uuid::Uuid;

#[derive(Parser)]
#[command(
    name = "quiteer-pilot",
    version,
    about = "Verify local browser and desktop UI sessions via CDP"
)]
struct Cli {
    /// Emit one JSON response (also the default)
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand, Serialize, Deserialize)]
enum Action {
    /// Print the embedded Harness skill without starting a daemon
    #[serde(skip)]
    Skill,
    /// Install SKILL.md (default: ~/.agents/skills/quiteer-pilot)
    #[serde(skip)]
    InstallSkill {
        /// Exact directory that will contain SKILL.md
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Replace a different SKILL.md in the destination directory
        #[arg(long)]
        force: bool,
    },
    /// Upgrade this executable from the latest GitHub release
    #[serde(skip)]
    Upgrade {
        /// Only check for updates, without changing the executable or Skill
        #[arg(long)]
        check: bool,
        /// Overwrite the default Skill with the installed version's copy
        #[arg(long)]
        with_skill: bool,
    },
    /// Keep one persistent connection to the daemon and process NDJSON commands
    #[serde(skip)]
    Repl,
    /// Check local browser, daemon, and environment readiness
    #[serde(skip)]
    Doctor,
    #[command(group=clap::ArgGroup::new("source").required(true).args(["url","cmd","app"]))]
    /// Start an isolated browser or a CDP-compatible executable
    Launch {
        #[arg(long)]
        url: Option<String>,
        /// Executable and arguments. Use {port} to place the port explicitly
        #[arg(long)]
        cmd: Option<String>,
        /// Pass the port via environment only, without appending a Chromium switch
        #[arg(long, requires = "cmd")]
        #[serde(default)]
        port_env_only: bool,
        #[arg(long)]
        app: Option<PathBuf>,
        #[arg(long, requires = "url", conflicts_with = "headed")]
        headless: bool,
        #[arg(long, requires = "url")]
        headed: bool,
    },
    /// Connect to an existing local debugging port without taking ownership
    Attach {
        #[arg(long,value_parser=clap::value_parser!(u16).range(1..))]
        port: u16,
    },
    /// List visible controls and refresh short handles for a target
    Inspect {
        #[arg(long)]
        session: String,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        scope: Option<String>,
        /// Match a same-origin iframe by frame name or src substring
        #[arg(long)]
        frame: Option<String>,
    },
    #[command(group=clap::ArgGroup::new("input").required(true).args(["file","stdin"]))]
    /// Execute a JSON array from a file or stdin, stopping at the first failure
    Run {
        #[arg(long)]
        session: String,
        #[arg(long)]
        target: Option<String>,
        /// Match a same-origin iframe by frame name or src substring
        #[arg(long)]
        frame: Option<String>,
        file: Option<PathBuf>,
        #[arg(long)]
        stdin: bool,
    },
    /// List active sessions held by the local daemon
    Sessions,
    /// Stream redacted NDJSON lifecycle events for external satellites
    Events,
    /// Refresh and list live CDP targets for an active session
    Targets {
        #[arg(long)]
        session: String,
    },
    /// Read redacted stdout/stderr logs captured for an active session
    Logs {
        #[arg(long)]
        session: String,
        #[arg(long, value_enum)]
        stream: Option<plan::Stream>,
        #[arg(long, default_value_t = 50)]
        tail: usize,
    },
    #[command(group=clap::ArgGroup::new("scope").required(true).args(["session","all"]))]
    /// Release sessions and stop only managed process trees
    Close {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        all: bool,
    },
}
#[derive(Serialize, Deserialize)]
struct Request {
    token: String,
    action: Action,
    cwd: PathBuf,
    steps: Vec<plan::Step>,
    #[serde(default)]
    secrets: template::Secrets,
}
#[derive(Serialize, Deserialize)]
struct State {
    port: u16,
    token: String,
    #[serde(default)]
    protocol: u8,
}
const PROTOCOL: u8 = 3;
fn cache() -> Result<PathBuf> {
    let path = env::var_os("QPILOT_CACHE")
        .map(PathBuf::from)
        .or_else(|| dirs::cache_dir().map(|p| p.join("quiteer-pilot")))
        .context("set QPILOT_CACHE")?;
    fs::create_dir_all(&path)?;
    Ok(path)
}
fn connect_state() -> Result<(TcpStream, State)> {
    let s: State = serde_json::from_slice(&fs::read(cache()?.join("state.json"))?)?;
    let stream = TcpStream::connect_timeout(
        &(Ipv4Addr::LOCALHOST, s.port).into(),
        Duration::from_millis(250),
    )?;
    let _ = stream.set_nodelay(true);
    Ok((stream, s))
}
fn connect() -> Result<(TcpStream, String)> {
    let (stream, s) = connect_state()?;
    Ok((stream, s.token))
}
// A caller capturing stdout waits for EOF. Windows can inherit the original
// pipe handles even if the child's standard streams are redirected to NUL.
#[cfg(windows)]
fn isolate_cli_pipes() -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation},
        Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType},
    };
    for handle in [
        io::stdin().as_raw_handle(),
        io::stdout().as_raw_handle(),
        io::stderr().as_raw_handle(),
    ] {
        // SAFETY: stdio owns these handles for this single-threaded CLI's lifetime.
        // Only the inheritance flag changes, leaving the handles open for the caller.
        unsafe {
            if GetFileType(handle) == FILE_TYPE_PIPE
                && SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) == 0
            {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}
fn ensure_daemon_state() -> Result<(TcpStream, State)> {
    match connect_state() {
        Ok(pair) => Ok(pair),
        Err(_) => {
            let mut cmd = Command::new(env::current_exe()?);
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                isolate_cli_pipes()?;
                cmd.creation_flags(0x08000200);
            }
            let mut child = cmd
                .arg("__daemon")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            let start = Instant::now();
            loop {
                if let Ok(pair) = connect_state() {
                    return Ok(pair);
                }
                if start.elapsed() > Duration::from_secs(3) {
                    bail!("daemon unavailable: {:?}", child.try_wait()?)
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }
}
fn ensure_daemon() -> Result<(TcpStream, String)> {
    let (stream, s) = ensure_daemon_state()?;
    Ok((stream, s.token))
}
fn exchange(
    stream: &mut TcpStream,
    reader: &mut io::BufReader<TcpStream>,
    req: &Request,
) -> Result<Value> {
    let mut data = serde_json::to_vec(req)?;
    ensure!(data.len() < LIMIT as usize, "request too large");
    data.push(b'\n');
    stream.write_all(&data)?;
    stream.flush()?;
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    ensure!(n > 0, "daemon closed connection (stream EOF)");
    Ok(serde_json::from_str(&line)?)
}
#[derive(Deserialize)]
struct ReplInput {
    args: Vec<String>,
    steps: Option<Value>,
}
type ReplConn = (TcpStream, io::BufReader<TcpStream>, String);
fn repl_line(line: &str, conn: &mut Option<ReplConn>) -> Result<Value> {
    let input: ReplInput = serde_json::from_str(line)?;
    let mut argv: Vec<String> = std::iter::once("qpilot".to_owned())
        .chain(input.args)
        .collect();
    // Inline `steps` act as the run input, so REPL run does not need --stdin.
    let cli = match Cli::try_parse_from(argv.clone()) {
        Ok(cli) => cli,
        Err(err)
            if input.steps.is_some()
                && err.kind() == clap::error::ErrorKind::MissingRequiredArgument =>
        {
            argv.push("--stdin".into());
            Cli::try_parse_from(argv)?
        }
        Err(err) => return Err(err.into()),
    };
    match cli.action {
        Action::Skill => Ok(json!({"ok":true,"skill":skill::TEXT})),
        Action::InstallSkill { dir, force } => skill::install(dir, force),
        Action::Upgrade { .. } => bail!("upgrade unsupported inside repl"),
        Action::Doctor => Ok(doctor()),
        Action::Repl => bail!("nested repl unsupported"),
        Action::Events => bail!("events stream unsupported inside repl"),
        action => {
            let mut secrets = template::Secrets::default();
            let steps = if let Action::Run { file, .. } = &action {
                let data = if let Some(raw) = input.steps {
                    serde_json::to_vec(&raw)?
                } else if let Some(path) = file {
                    fs::read(path)?
                } else {
                    bail!("missing steps array for repl run")
                };
                plan::parse(&data, &mut secrets)?
            } else {
                vec![]
            };
            if conn.is_none() {
                let (stream, state) = ensure_daemon_state()?;
                ensure!(
                    state.protocol >= PROTOCOL,
                    "daemon protocol {} is too old for repl; restart with close --all",
                    state.protocol
                );
                let reader = io::BufReader::new(stream.try_clone()?);
                *conn = Some((stream, reader, state.token));
            }
            let (stream, reader, token) = conn.as_mut().unwrap();
            let req = Request {
                token: token.clone(),
                action,
                cwd: env::current_dir()?,
                steps,
                secrets,
            };
            let res = exchange(stream, reader, &req);
            if res.is_err() {
                *conn = None;
            }
            res
        }
    }
}
fn events_stream() -> Result<()> {
    let (mut stream, token) = ensure_daemon()?;
    let req = Request {
        token,
        action: Action::Events,
        cwd: env::current_dir()?,
        steps: vec![],
        secrets: template::Secrets::default(),
    };
    let mut data = serde_json::to_vec(&req)?;
    data.push(b'\n');
    stream.write_all(&data)?;
    stream.flush()?;
    let mut out = io::stdout().lock();
    for line in io::BufReader::new(stream).lines() {
        let line = line?;
        if line.is_empty() {
            continue;
        }
        writeln!(out, "{line}")?;
        out.flush()?;
    }
    Ok(())
}
fn repl() -> Result<()> {
    let mut conn: Option<ReplConn> = None;
    let mut out = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = repl_line(&line, &mut conn).unwrap_or_else(failure);
        writeln!(out, "{reply}")?;
        out.flush()?;
    }
    Ok(())
}
fn client(action: Action) -> Result<Value> {
    let mut secrets = template::Secrets::default();
    let steps = if let Action::Run { file, .. } = &action {
        let data = if let Some(path) = file {
            fs::read(path)?
        } else {
            let mut data = vec![];
            std::io::Read::read_to_end(&mut io::stdin(), &mut data)?;
            data
        };
        plan::parse(&data, &mut secrets)?
    } else {
        vec![]
    };
    let (mut stream, state) = match connect_state() {
        Ok(pair) => pair,
        Err(_) if matches!(action, Action::Sessions) => {
            return Ok(json!({"ok":true,"sessions":[]}));
        }
        Err(_) if matches!(action, Action::Close { all: true, .. }) => {
            return Ok(json!({"ok":true,"closed":0}));
        }
        Err(_) => ensure_daemon_state()?,
    };
    if !matches!(action, Action::Close { .. } | Action::Sessions) {
        ensure!(
            state.protocol >= PROTOCOL,
            "daemon protocol {} is too old; restart with qpilot close --all",
            state.protocol
        );
    }
    let mut reader = io::BufReader::new(stream.try_clone()?);
    let req = Request {
        token: state.token,
        action,
        cwd: env::current_dir()?,
        steps,
        secrets,
    };
    exchange(&mut stream, &mut reader, &req)
}
fn doctor() -> Value {
    let (cache_dir, cache_error) = match cache() {
        Ok(dir) => (Some(dir), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let daemon_running = connect().is_ok();
    let skill_status = dirs::home_dir()
        .map(|h| h.join(".agents/skills/quiteer-pilot/SKILL.md"))
        .map(|p| match fs::read_to_string(p) {
            Ok(text) if text == skill::TEXT => "current",
            Ok(_) => "stale",
            Err(_) => "missing",
        })
        .unwrap_or("missing");
    browser::doctor(
        daemon_running,
        cache_dir.as_deref(),
        cache_error.as_deref(),
        skill_status,
    )
}
fn failure(e: anyhow::Error) -> Value {
    json!({"ok":false,"error":format!("{e:#}")})
}
fn code(v: &Value) -> i32 {
    if v["ok"] == true {
        0
    } else if v["steps"].is_array() {
        1
    } else {
        2
    }
}
fn main() {
    if env::args_os().nth(1).is_some_and(|s| s == "__daemon") {
        if let Err(e) = daemon() {
            eprintln!("{e:#}");
            std::process::exit(2)
        }
        return;
    }
    let result = match Cli::try_parse() {
        Ok(cli) => match cli.action {
            Action::Skill if !cli.json => {
                print!("{}", skill::TEXT);
                return;
            }
            Action::Skill => json!({"ok":true,"skill":skill::TEXT}),
            Action::InstallSkill { dir, force } => {
                skill::install(dir, force).unwrap_or_else(failure)
            }
            Action::Upgrade { check, with_skill } => {
                upgrade::run(check, with_skill).unwrap_or_else(failure)
            }
            Action::Doctor => doctor(),
            Action::Repl => {
                if let Err(e) = repl() {
                    println!("{}", failure(e));
                    std::process::exit(2);
                }
                return;
            }
            Action::Events => {
                if let Err(e) = events_stream() {
                    println!("{}", failure(e));
                    std::process::exit(2);
                }
                return;
            }
            other => client(other).unwrap_or_else(failure),
        },
        Err(e) if e.use_stderr() && env::args_os().any(|a| a == "--json") => failure(e.into()),
        Err(e) => e.exit(),
    };
    println!("{result}");
    std::process::exit(code(&result))
}
type Sessions = Arc<Mutex<HashMap<String, Arc<Mutex<Option<browser::Session>>>>>>;
async fn handle(req: Request, sessions: Sessions, bus: &events::Bus) -> Result<Value> {
    match req.action {
        Action::Skill
        | Action::InstallSkill { .. }
        | Action::Upgrade { .. }
        | Action::Repl
        | Action::Events
        | Action::Doctor => {
            bail!("local command")
        }
        a @ (Action::Launch { .. } | Action::Attach { .. }) => {
            let (session, targets) = browser::open(a, &req.cwd).await?;
            let id = Uuid::new_v4().simple().to_string();
            let mut targets = targets;
            session.context.redact(&mut targets);
            let out = json!({"ok":true,"sessionId":id,"cdpPort":session.port,"targets":targets});
            sessions
                .lock()
                .await
                .insert(id.clone(), Arc::new(Mutex::new(Some(session))));
            bus.emit("session.opened", Some(&id), out.clone());
            Ok(out)
        }
        Action::Sessions => {
            let entries: Vec<_> = sessions
                .lock()
                .await
                .iter()
                .map(|(id, item)| (id.clone(), item.clone()))
                .collect();
            let mut list = Vec::new();
            for (id, item) in entries {
                if let Some(session) = item.lock().await.as_ref() {
                    list.push(json!({"sessionId":id,"cdpPort":session.port}));
                }
            }
            list.sort_by(|a, b| a["sessionId"].as_str().cmp(&b["sessionId"].as_str()));
            Ok(json!({"ok":true,"sessions":list}))
        }
        Action::Close { session, .. } => {
            let mut map = sessions.lock().await;
            let items = if let Some(id) = session.as_deref() {
                vec![map.remove(id).context("unknown session")?]
            } else {
                map.drain().map(|(_, v)| v).collect()
            };
            drop(map);
            for item in &items {
                if let Some(mut session) = item.lock().await.take() {
                    session.shutdown().await;
                }
            }
            let out = json!({"ok":true,"closed":items.len()});
            bus.emit("session.closed", session.as_deref(), out.clone());
            Ok(out)
        }
        ref action @ (Action::Inspect { ref session, .. }
        | Action::Run { ref session, .. }
        | Action::Targets { ref session }
        | Action::Logs { ref session, .. }) => {
            let item = sessions
                .lock()
                .await
                .get(session)
                .context("unknown session")?
                .clone();
            let mut guard = item.lock().await;
            let active = guard.as_mut().context("closed")?;
            let context = active.context.clone();
            context.register(req.secrets);
            let result: Result<Value> = async {
                match action {
                    Action::Inspect {
                        target,
                        query,
                        scope,
                        frame,
                        ..
                    } => {
                        active
                            .page(target.clone())
                            .await?
                            .inspect(query.clone(), scope.clone(), frame.clone())
                            .await
                    }
                    Action::Run { target, frame, .. } => {
                        active
                            .page(target.clone())
                            .await?
                            .run(req.steps, &req.cwd, frame.clone())
                            .await
                    }
                    Action::Targets { .. } => {
                        let targets = active.targets().await?;
                        Ok(json!({"ok":true,"sessionId":session,"targets":targets}))
                    }
                    Action::Logs { stream, tail, .. } => {
                        let logs = context.dump(*stream, *tail);
                        Ok(json!({"ok":true,"sessionId":session,"logs":logs}))
                    }
                    _ => unreachable!(),
                }
            }
            .await;
            let mut reply = result.unwrap_or_else(failure);
            context.redact(&mut reply);
            let kind = match action {
                Action::Inspect { .. } => Some("inspect.finished"),
                Action::Run { .. } => Some("run.finished"),
                _ => None,
            };
            if let Some(kind) = kind {
                bus.emit(kind, Some(session), reply.clone());
            }
            Ok(reply)
        }
    }
}
const LIMIT: u64 = 8 << 20;
fn daemon_lock(path: &std::path::Path) -> Result<fs::File> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.try_lock()?;
    Ok(file)
}

#[test]
fn concurrent_daemon_lock_never_truncates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("daemon.lock");
    fs::write(&path, b"keep").unwrap();
    let first = daemon_lock(&path).unwrap();
    let err = daemon_lock(&path).unwrap_err();
    assert!(matches!(
        err.downcast_ref::<fs::TryLockError>(),
        Some(fs::TryLockError::WouldBlock)
    ));
    drop(first);
    assert_eq!(fs::read(&path).unwrap(), b"keep");
    daemon_lock(&path).unwrap();
}
#[tokio::main(worker_threads = 2)]
async fn daemon() -> Result<()> {
    let dir = cache()?;
    let _lock = daemon_lock(&dir.join("daemon.lock"))?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let state = State {
        port: listener.local_addr()?.port(),
        token: Uuid::new_v4().to_string(),
        protocol: PROTOCOL,
    };
    let path = dir.join("state.json");
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut tmp, &state)?;
    tmp.persist(&path)?;
    let sessions = Sessions::default();
    let bus = events::Bus::new();
    bus.start_sink();
    let mut jobs = tokio::task::JoinSet::new();
    let idle = Duration::from_secs(
        env::var("QPILOT_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|n| *n > 0)
            .unwrap_or(300),
    );
    let mut last = Instant::now();
    #[cfg(target_os = "linux")]
    {
        // Container PID 1 may not collect orphaned Chromium helpers.
        let _ = nix::sys::prctl::set_child_subreaper(true);
        tokio::spawn(async {
            use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
            let Ok(mut exits) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())
            else {
                return;
            };
            while exits.recv().await.is_some() {
                while let Ok(WaitStatus::Exited(..) | WaitStatus::Signaled(..)) =
                    waitpid(None, Some(WaitPidFlag::WNOHANG))
                {}
            }
        });
    }
    let shutdown = async {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut term = signal(SignalKind::terminate())?;
            tokio::select! { _=term.recv()=>{}, _=tokio::signal::ctrl_c()=>{} }
        }
        #[cfg(not(unix))]
        tokio::signal::ctrl_c().await?;
        Ok::<_, io::Error>(())
    };
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            result = listener.accept() => {
                let (socket, _) = result?;
                let _ = socket.set_nodelay(true);
                jobs.spawn(serve(socket, state.token.clone(), sessions.clone(), bus.clone()));
            }
            Some(result) = jobs.join_next() => {
                if matches!(result, Ok(Ok(()))) { last = Instant::now() }
            }
            _ = tokio::time::sleep(idle.saturating_sub(last.elapsed())), if jobs.is_empty() => break,
            _ = &mut shutdown => break
        }
    }
    jobs.shutdown().await;
    for (_, item) in sessions.lock().await.drain() {
        if let Some(mut session) = item.lock().await.take() {
            session.shutdown().await
        }
    }
    fs::remove_file(path)?;
    Ok(())
}
async fn serve(
    mut socket: tokio::net::TcpStream,
    token: String,
    map: Sessions,
    bus: events::Bus,
) -> Result<()> {
    let (read_half, mut write_half) = socket.split();
    let mut reader = tokio::io::BufReader::new(read_half);
    let mut first = true;
    loop {
        let mut line = String::new();
        let mut limited = (&mut reader).take(LIMIT);
        let n = if first {
            first = false;
            timeout(Duration::from_secs(5), limited.read_line(&mut line)).await??
        } else {
            limited.read_line(&mut line).await?
        };
        if n == 0 {
            return Ok(());
        }
        let req: Request = serde_json::from_str(&line)?;
        ensure!(req.token == token, "invalid token");
        if matches!(req.action, Action::Events) {
            let mut rx = bus.subscribe();
            let mut eof = [0u8; 1];
            loop {
                tokio::select! {
                    res = rx.recv() => {
                        let line = match res {
                            Ok(line) => line,
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => return Ok(()),
                        };
                        if write_half
                            .write_all(format!("{line}\n").as_bytes())
                            .await
                            .is_err()
                        {
                            return Ok(());
                        }
                    }
                    res = reader.read(&mut eof) => {
                        if matches!(res, Ok(0) | Err(_)) {
                            return Ok(());
                        }
                    }
                }
            }
        }
        let reply = handle(req, map.clone(), &bus).await.unwrap_or_else(failure);
        write_half
            .write_all(format!("{reply}\n").as_bytes())
            .await?;
    }
}
#[test]
fn exit_codes() {
    assert_eq!(code(&json!({"ok":true})), 0);
    assert_eq!(code(&json!({"ok":false,"steps":[]})), 1);
    assert_eq!(code(&failure(anyhow::anyhow!("connection"))), 2);
}
