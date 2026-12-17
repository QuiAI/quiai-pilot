use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Stdio},
    thread,
};

struct Harness(tempfile::TempDir);
impl Harness {
    fn cli(&self, args: &[&str], input: Option<Value>, expected: i32) -> Value {
        let mut proc = Command::new(env!("CARGO_BIN_EXE_qpilot"))
            .current_dir(self.0.path())
            .env("QPILOT_CACHE", self.0.path())
            .env("QPILOT_IDLE_SECS", "10")
            .env("FILE_UNDER_TEST", "sample.txt")
            .env("SAMPLE_INPUT", "secret-q12345")
            .args(args)
            .arg("--json")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(plan) = input {
            write!(proc.stdin.take().unwrap(), "{plan}").unwrap()
        }
        let out = proc.wait_with_output().unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(expected), "{args:?} {v}");
        v
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        let _ = Command::new(env!("CARGO_BIN_EXE_qpilot"))
            .env("QPILOT_CACHE", self.0.path())
            .env("QPILOT_IDLE_SECS", "10")
            .args(["close", "--all"])
            .output();
    }
}
fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || serve(stream));
        }
    });
    url
}
fn serve(mut stream: TcpStream) {
    let mut line = String::new();
    if BufReader::new(&stream).read_line(&mut line).is_err() {
        return;
    }
    if line.contains(" /solid.csv ")
        || line.contains(" /empty.csv ")
        || line.contains(" /solid-B.csv ")
    {
        let name = line
            .split_whitespace()
            .nth(1)
            .unwrap()
            .trim_start_matches('/');
        let body: &[u8] = if name.starts_with("solid") {
            b"a,b\n1,2\n3,4\n5,6\n"
        } else {
            b""
        };
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/csv\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(body);
        return;
    }
    let (status, body) = if line.contains(" /downloads ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <a id="solid" href="/solid.csv">Download A</a>
        <a id="solidB" href="/solid-B.csv">Download B</a>
        <a id="empty" href="/empty.csv">Empty</a>
        <button id="noop" onclick="this.textContent='No request'">Noop</button>
        <output></output>"#,
        )
    } else if line.contains(" /frames ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <div style="height:110px">header</div>
        <iframe name="child" src="/frame-inner" style="margin-left:70px;border:9px solid #333;width:420px;height:240px"></iframe>"#,
        )
    } else if line.contains(" /frame-inner ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <label>Frame user<input data-testid="frame-user" onkeydown="if(event.key==='Enter')document.title='entered'"></label>
        <button onmouseenter="this.dataset.hover='yes'" onclick="if(this.dataset.hover && document.title==='entered'){document.querySelector('output').textContent='Frame '+document.querySelector('input').value}">Frame Save</button>
        <output></output>"#,
        )
    } else if line.contains(" /shadow ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <div id="host"></div>
        <output></output>
        <script>
          const root = document.querySelector('#host').attachShadow({mode:'open'});
          root.innerHTML = '<label>Shadow user<input data-testid="shadow-user" onkeydown="if(event.key===\'Enter\')document.querySelector(\'output\').textContent=\'Shadow \'+this.value"></label>';
        </script>"#,
        )
    } else if line.contains(" /overlay-outer ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,"><style>body{margin:0}</style>
        <iframe name="inner" src="/overlay-inner" style="display:block;margin:24px 0 0 30px;border:5px solid #555;width:320px;height:140px"></iframe>"#,
        )
    } else if line.contains(" /overlay-inner ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <button id="action" onclick="const o=document.querySelector('output');o.dataset.n=String(+o.dataset.n+1);o.textContent='clicks:'+o.dataset.n">Save draft</button>
        <output data-n="0">clicks:0</output>"#,
        )
    } else if line.contains(" /overlay ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <iframe name="outer" src="/overlay-outer" style="display:block;margin:50px 0 0 60px;border:7px solid #333;width:420px;height:240px"></iframe>
        <output id="mask-state">mask=0</output>
        <div id="mask" style="position:fixed;inset:0;z-index:10;background:rgba(0,0,0,.15)" onclick="document.getElementById('mask-state').textContent='mask=1'"><button onclick="event.stopPropagation();this.parentElement.remove()">Dismiss</button></div>"#,
        )
    } else if line.contains(" /many ") {
        (
            "200 OK",
            r#"<body><script>
          for(let i=0;i<48;i++){
             const b=document.createElement('button');
             b.textContent='item'+i;
             if(i%2===0)b.style.opacity=0;
             document.body.appendChild(b);
          }
        </script>"#,
        )
    } else if line.contains(" /editing ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <input id="first" value="original">
        <textarea>original</textarea>
        <div contenteditable="true">original</div>
        <output></output>
        <script>
          const report = value => document.querySelector('output').textContent = value;
          document.oninput = e => {
            if (e.inputType === "deleteContentBackward" && !(e.target.value ?? e.target.textContent)) report(e.target.tagName+' cleared');
          };
          document.onkeydown = e => {
            if(e.ctrlKey || e.metaKey || e.shiftKey) {
              e.preventDefault();
              report([e.ctrlKey,e.metaKey,e.shiftKey,e.key].join(','));
            }
          };
        </script>"#,
        )
    } else if line.contains(" /probe?") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <script>
        const api = Object.freeze({version:7,invoke(){return this===api}});
        window.electronAPI = api;
        if(!Object.isFrozen(window.electronAPI) || window.electronAPI.version !== 7 ||
           !window.electronAPI.invoke("frozen-call")) throw Error("frozen bridge changed");
        window.electron = {ipcRenderer:{counter:0,invoke(channel,args){return ++this.counter}}};
        if(window.electron.ipcRenderer.invoke("load-user",{id:123})!==1)throw Error("bad receiver");
        window.__TAURI__ = {core:{invoke: async cmd=>cmd}};
        window.__TAURI__.core.invoke("sync-data").then(x=>{if(x!=="sync-data")throw Error("bad result")});
        fetch("/answer");
        const ws=new WebSocket(new URL(location.href).searchParams.get("ws"));
        ws.onopen=()=>ws.send("question");
        </script>
        <input type="file" hidden onchange="this.files[0].text().then(t=>document.querySelector('output').textContent=t)">
        <output></output><input id="secret" oninput="console.error(this.value);document.querySelector('button').textContent=this.value"><button>Submit</button>"#,
        )
    } else if line.contains(" /answer ") {
        ("201 Created", r#"{"answer":"verified"}"#)
    } else if line.contains(" /missing ") {
        ("404 Not Found", "missing")
    } else if line.contains(" /bad ") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,"><script>console.error("boom");throw Error("oops")</script><img src="/missing">"#,
        )
    } else {
        (
            "200 OK",
            r#"
 <link rel="icon" href="data:,"><label>Username<input data-testid="user" onkeydown="if(event.key==='Enter')document.title='entered'"></label>
 <select id="color" onchange="document.body.dataset.color=this.value"><option>red</option><option>blue</option></select>
 <button onmouseenter="this.dataset.hover='yes'" onclick="if(this.dataset.hover && document.title==='entered' && document.body.dataset.color==='blue'){this.hidden=true;setTimeout(()=>document.querySelector('output').textContent='Saved '+document.querySelector('input').value,100)}">Save</button>
 <output></output><button style="opacity:0">Invisible</button>"#,
        )
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

#[test]
fn chromium_batch() {
    let url = server();
    let h = Harness(tempfile::tempdir().unwrap());
    h.cli(&["launch", "--headed"], None, 2);
    let launch = h.cli(&["launch", "--url", &url], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    let target = launch["targets"][0]["id"].as_str().unwrap();
    let port = launch["cdpPort"].as_u64().unwrap() as u16;
    let state: Value =
        serde_json::from_slice(&std::fs::read(h.0.path().join("state.json")).unwrap()).unwrap();
    let mut socket =
        TcpStream::connect(("127.0.0.1", state["port"].as_u64().unwrap() as u16)).unwrap();
    let fake = json!({"token":"wrong","action":{"Close":{"all":true,"session":null}},"cwd":h.0.path(),"steps":[]});
    writeln!(socket, "{fake}").unwrap();
    assert_eq!(
        BufReader::new(socket)
            .read_line(&mut String::new())
            .unwrap(),
        0
    );
    let elements = h.cli(&["inspect", "--session", id], None, 0);
    assert!(!elements.to_string().contains("Invisible"));
    let attached = h.cli(&["attach", "--port", &port.to_string()], None, 0);
    h.cli(
        &[
            "close",
            "--session",
            attached["sessionId"].as_str().unwrap(),
        ],
        None,
        0,
    );
    let ax = h.cli(
        &[
            "inspect",
            "--session",
            id,
            "--target",
            target,
            "--query",
            "save",
        ],
        None,
        0,
    );
    assert_eq!(ax["elements"], json!(["@e1 button Save"]));
    let run = |plan, code| h.cli(&["run", "--session", id, "--stdin"], Some(plan), code);
    run(json!([{"action":"click"}]), 2);
    let report = run(
        json!([
        {"action":"fill","locator":{"testid":"user"},"value":"Ada"},
        {"action":"press","key":"Enter"},
        {"action":"select","locator":{"css":"#color"},"value":"blue"},
        {"action":"hover","locator":{"role":"button","name":"Save"}},
        {"action":"wait","state":"visible","locator":{"css":"button[data-hover]"}},
        {"action":"click","locator":"@e1"},
        {"action":"wait","state":"hidden","locator":{"css":"button"}},
        {"action":"wait","state":"text","value":"Saved Ada"},
        {"action":"assertVisible","locator":{"text":"Saved Ada"}},
        {"action":"assertText","locator":{"css":"output"},"text":"Saved Ada"},
        {"action":"navigate","url":format!("{url}/next")},
        {"action":"wait","state":"url","value":"/next"},
        {"action":"assertUrl","url":"/next"},
        {"action":"assertNoErrors"},
        {"action":"screenshot","path":"proof.png"}
        ]),
        0,
    );
    assert_eq!(report["steps"].as_array().unwrap().len(), 15);
    assert!(report["steps"][0]["screenshot"].is_null());
    assert!(
        std::fs::read(h.0.path().join("proof.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    let report = run(
        json!([{"action":"assertVisible","locator":{"css":"#missing"},"timeoutMs":100},{"action":"click","locator":"@e1"}]),
        1,
    );
    assert_eq!(report["steps"].as_array().unwrap().len(), 1);
    assert!(Path::new(report["steps"][0]["screenshot"].as_str().unwrap()).is_file());
    let report = run(
        json!([{"action":"navigate","url":format!("{url}/bad")},{"action":"assertNoErrors"}]),
        1,
    );
    for marker in ["boom", "oops", "404"] {
        assert!(report.to_string().contains(marker), "{report}");
    }
    h.cli(&["close", "--all"], None, 0);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    h.cli(&["inspect", "--session", id], None, 2);
}

// A small executable fixture checks both injection paths before starting a real CDP target.
#[cfg(target_os = "linux")]
#[test]
fn managed_app_and_command() {
    use std::os::unix::fs::PermissionsExt;
    let h = Harness(tempfile::tempdir().unwrap());
    let script = h.0.path().join("fixture");
    std::fs::write(&script,r#"#!/bin/sh
set -eu
case "${1:-}" in
    via-env) test "$#" -eq 1; set -- "$WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS" ;;
    via-placeholder) test "$#" -eq 2; set -- "--remote-debugging-port=$2" ;;
esac
test "$#" -eq 1
test "$1" = "$WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"
test "$1" = "--remote-debugging-port=$QPILOT_CDP_PORT"
echo "$1" > injected
echo "started fixture"
echo "stderr fixture" >&2
browser="${QPILOT_BROWSER:-}"
if [ -z "$browser" ]; then
    browser=$(command -v google-chrome || command -v chromium || command -v chromium-browser || command -v microsoft-edge)
fi
if [ "${QPILOT_NO_SANDBOX:-}" = 1 ]; then set -- "$@" --no-sandbox; fi
exec "$browser" "$@" --headless=new --no-first-run --disable-dev-shm-usage --user-data-dir="$PWD/profile-$$" about:blank
"#).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    for args in [
        &["launch", "--cmd", "./fixture"][..],
        &["launch", "--app", "./fixture"],
        &["launch", "--cmd", "./fixture via-placeholder {port}"],
        &["launch", "--cmd", "./fixture via-env", "--port-env-only"],
    ] {
        let launch = h.cli(args, None, 0);
        let port = launch["cdpPort"].as_u64().unwrap() as u16;
        assert_eq!(
            std::fs::read_to_string(h.0.path().join("injected"))
                .unwrap()
                .trim(),
            format!("--remote-debugging-port={port}")
        );
        h.cli(
            &[
                "run",
                "--session",
                launch["sessionId"].as_str().unwrap(),
                "--stdin",
            ],
            Some(json!([
                {"action":"assertLog","stream":"stdout","contains":"started fixture"},
                {"action":"assertLog","stream":"stderr","contains":"stderr fixture"}
            ])),
            0,
        );
        h.cli(
            &["close", "--session", launch["sessionId"].as_str().unwrap()],
            None,
            0,
        );
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }
}

#[test]
fn observe_startup_upload_and_redact() {
    use tokio_tungstenite::tungstenite::{Message, accept};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let responder = thread::spawn(move || {
        let mut ws = accept(listener.accept().unwrap().0).unwrap();
        assert_eq!(ws.read().unwrap(), Message::text("question"));
        ws.send(Message::text("reply")).unwrap();
        let _ = ws.close(None);
    });
    let h = Harness(tempfile::tempdir().unwrap());
    let url = format!("{}/probe?ws=ws://{addr}/echo", server());
    let launch = h.cli(&["launch", "--url", &url], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    std::fs::write(h.0.path().join("sample.txt"), "fixture content").unwrap();
    let plan = json!([
      {"action":"assertResponse","url":"/answer","status":201,"body":"verified"},
      {"action":"assertWsFrame","direction":"sent","url":"/echo","contains":"question"},
      {"action":"assertWsFrame","direction":"received","contains":"reply"},
      {"action":"assertIpc","channel":"load-user","contains":"123"},
      {"action":"assertIpc","channel":"sync-data"},
      {"action":"assertIpc","channel":"frozen-call"},
      {"action":"upload","locator":{"css":"input[type=file]"},"path":"${FILE_UNDER_TEST}"},
      {"action":"assertText","text":"fixture content"},
      {"action":"assertNoErrors"}
    ]);
    std::fs::write(h.0.path().join("plan.json"), plan.to_string()).unwrap();
    h.cli(&["run", "--session", id, "plan.json"], None, 0);
    responder.join().unwrap();
    let run = |plan, code| h.cli(&["run", "--session", id, "--stdin"], Some(plan), code);
    for mut step in [
        json!({"action":"assertResponse","url":"/answer","status":201,"body":"wrong"}),
        json!({"action":"assertResponse","url":"/answer","status":200}),
        json!({"action":"assertWsFrame","direction":"sent","contains":"reply"}),
        json!({"action":"assertIpc","channel":"unknown"}),
        json!({"action":"assertLog","contains":"not present"}),
    ] {
        step["timeoutMs"] = json!(150);
        let r = run(json!([step]), 1);
        assert!(r["steps"][0]["screenshot"].is_string());
    }
    run(
        json!([{"action":"fill","locator":{"css":"#secret"},"value":"${MISSING_QPILOT_VAR}"}]),
        2,
    );
    let report = run(
        json!([
            {"action":"fill","locator":{"css":"#secret"},"value":"${SAMPLE_INPUT}"},
            {"action":"assertNoErrors"}
        ]),
        1,
    );
    for output in [report, h.cli(&["inspect", "--session", id], None, 0)] {
        assert!(!output.to_string().contains("secret-q12345"));
        assert!(output.to_string().contains("[REDACTED]"), "{output}");
    }
}

#[test]
fn clear_fields_and_dispatch_chords() {
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(
        &["launch", "--url", &format!("{}/editing", server())],
        None,
        0,
    );
    let id = launch["sessionId"].as_str().unwrap();
    for (key, expect) in [
        ("Control+A", "true,false,false,a"),
        ("Meta+K", "false,true,false,k"),
        ("Shift+Tab", "false,false,true,Tab"),
    ] {
        let steps = json!([
            {"action":"press","locator":{"css":"#first"},"key":key},
            {"action":"assertText","locator":{"css":"output"},"text":expect,"timeoutMs":1000}
        ]);
        h.cli(&["run", "--session", id, "--stdin"], Some(steps), 0);
    }
    for (css, tag) in [
        ("#first", "INPUT"),
        ("textarea", "TEXTAREA"),
        ("[contenteditable]", "DIV"),
    ] {
        h.cli(&["run","--session",id,"--stdin"],Some(json!([
          {"action":"fill","locator":{"css":css},"value":""},
          {"action":"assertText","locator":{"css":"output"},"text":format!("{tag} cleared"),"timeoutMs":700}
        ])),0);
    }
}

#[test]
fn paged_inspect_keeps_ax_order() {
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(&["launch", "--url", &format!("{}/many", server())], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    let page = h.cli(&["inspect", "--session", id], None, 0);
    assert_eq!(page["more"], true);
    for i in 1..=20 {
        assert_eq!(
            page["elements"][i - 1],
            format!("@e{i} button item{}", i * 2 - 1)
        );
    }
    let query = h.cli(&["inspect", "--session", id, "--query", "item43"], None, 0);
    assert_eq!(query["elements"], json!(["@e1 button item43"]));
}

// Keep the transport open past the real 15 s CDP deadline. A shorter timeoutMs
// would exercise the outer step timer instead and miss the regression.
#[test]
fn cdp_timeout_then_disconnect() {
    use tokio_tungstenite::tungstenite::{Message, accept};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut http, _) = listener.accept().unwrap();
        let mut request = BufReader::new(&http);
        let mut line = String::new();
        while request.read_line(&mut line).unwrap() > 0 && !line.ends_with("\r\n\r\n") {}
        let body = json!([{"id":"test","title":"","url":"about:blank","type":"page",
            "webSocketDebuggerUrl":format!("ws://{addr}/test")}])
        .to_string();
        write!(
            http,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        drop(http);
        let mut ws = accept(listener.accept().unwrap().0).unwrap();
        let mut stalled = None;
        loop {
            let msg = ws.read().unwrap();
            let req: Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            let result = match req["method"].as_str().unwrap() {
                "Page.addScriptToEvaluateOnNewDocument" => json!({"identifier":"test"}),
                "Runtime.evaluate" if req["params"]["expression"] == "location.href" => {
                    if stalled.is_some() {
                        break;
                    }
                    stalled = Some(req["id"].clone());
                    continue;
                }
                "Page.captureScreenshot" => {
                    // A late response must not be mistaken for the screenshot.
                    ws.send(Message::text(json!({"id":stalled,"result":{}}).to_string()))
                        .unwrap();
                    json!({"data":"YWJj"})
                }
                _ => json!({}),
            };
            ws.send(Message::text(
                json!({"id":req["id"],"result":result}).to_string(),
            ))
            .unwrap();
        }
    });
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(&["attach", "--port", &addr.port().to_string()], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    let run = |code| {
        h.cli(
            &["run", "--session", id, "--stdin"],
            Some(json!([{"action":"assertUrl","url":"test","timeoutMs":30000}])),
            code,
        )
    };
    let report = run(1);
    let step = &report["steps"][0];
    assert!(
        step["error"].as_str().unwrap().contains("CDP timeout"),
        "{report}"
    );
    assert_eq!(
        std::fs::read(step["screenshot"].as_str().unwrap()).unwrap(),
        b"abc"
    );
    assert_eq!(run(2)["error"], "CDP disconnected");
    server.join().unwrap();
}

#[test]
fn downloads_are_scoped_verified_and_cleaned() {
    let url = server();
    let h = Harness(tempfile::tempdir().unwrap());
    let downloads = h.0.path().join("downloads");
    let launch = h.cli(&["launch", "--url", &format!("{url}/downloads")], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    let other = h.cli(&["launch", "--url", &format!("{url}/downloads")], None, 0);
    let other_id = other["sessionId"].as_str().unwrap();
    let run = |session: &str, plan, code| {
        h.cli(&["run", "--session", session, "--stdin"], Some(plan), code)
    };
    let toplevel = |path: &Path| {
        std::fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect::<Vec<_>>()
    };
    // #24: a zero-byte attachment must fail with a clear reason.
    let report = run(
        id,
        json!([
            {"action":"click","locator":{"css":"#empty"}},
            {"action":"assertDownload","filename":"empty.csv","timeoutMs":3000}
        ]),
        1,
    );
    assert!(
        report["steps"][1]["error"]
            .as_str()
            .unwrap()
            .contains("download is empty"),
        "{report}"
    );
    // A non-empty download passes and lands in its own session directory (#26).
    run(
        id,
        json!([
            {"action":"click","locator":{"css":"#solid"}},
            {"action":"assertDownload","filename":"solid.csv","timeoutMs":5000}
        ]),
        0,
    );
    run(
        other_id,
        json!([
            {"action":"click","locator":{"css":"#solidB"}},
            {"action":"assertDownload","filename":"solid-B.csv","timeoutMs":5000}
        ]),
        0,
    );
    let dirs = toplevel(&downloads);
    assert_eq!(dirs.len(), 2, "{dirs:?}");
    assert_eq!(
        dirs.iter()
            .filter(|d| d.join("solid.csv").is_file())
            .count(),
        1
    );
    assert_eq!(
        dirs.iter()
            .filter(|d| d.join("solid-B.csv").is_file())
            .count(),
        1
    );
    // #25: reusing the same session and filename without a new download must fail.
    let report = run(
        id,
        json!([
            {"action":"click","locator":{"css":"#noop"}},
            {"action":"assertText","text":"No request"},
            {"action":"assertDownload","filename":"solid.csv","timeoutMs":800}
        ]),
        1,
    );
    assert_eq!(report["steps"][2]["ok"], false, "{report}");
    // #26: closing one session removes only its downloads.
    h.cli(&["close", "--session", id], None, 0);
    let dirs = toplevel(&downloads);
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    assert!(dirs[0].join("solid-B.csv").is_file());
    h.cli(&["close", "--session", other_id], None, 0);
    assert!(toplevel(&downloads).is_empty());
}

#[test]
fn same_origin_frame_penetration() {
    let url = server();
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(&["launch", "--url", &format!("{url}/frames")], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    // Inspect matches the frame by name and by src substring.
    for frame in ["child", "frame-inner"] {
        let ax = h.cli(&["inspect", "--session", id, "--frame", frame], None, 0);
        let elements = ax["elements"].to_string();
        assert!(elements.contains("textbox Frame user"), "{ax}");
        assert!(elements.contains("button Frame Save"), "{ax}");
    }
    // Handles from a frame inspect can drive a frame run; the click needs
    // top-level viewport coordinates because the iframe is offset and bordered.
    let report = h.cli(
        &["run", "--session", id, "--frame", "child", "--stdin"],
        Some(json!([
            {"action":"fill","locator":{"testid":"frame-user"},"value":"Ada"},
            {"action":"press","key":"Enter"},
            {"action":"hover","locator":{"role":"button","name":"Frame Save"}},
            {"action":"click","locator":{"role":"button","name":"Frame Save"}},
            {"action":"assertText","text":"Frame Ada"}
        ])),
        0,
    );
    assert_eq!(report["steps"].as_array().unwrap().len(), 5, "{report}");
    // A frame that does not match reports a clear error.
    let missing = h.cli(
        &["run", "--session", id, "--frame", "missing", "--stdin"],
        Some(json!([{"action":"click","locator":{"css":"button"}}])),
        1,
    );
    assert!(
        missing["steps"][0]["error"]
            .as_str()
            .unwrap()
            .contains("frame not found"),
        "{missing}"
    );
    let inspect_missing = h.cli(&["inspect", "--session", id, "--frame", "missing"], None, 2);
    assert!(
        inspect_missing["error"]
            .as_str()
            .unwrap()
            .contains("frame not found"),
        "{inspect_missing}"
    );
    // Without --frame the main document remains the default and has no such button.
    let main = h.cli(&["inspect", "--session", id], None, 0);
    assert!(
        !main["elements"].to_string().contains("Frame Save"),
        "{main}"
    );
}

// #28: an input inside an open Shadow DOM keeps focus inside its shadow tree,
// so a document-level activeElement check never matches.
#[test]
fn shadow_dom_input_focus() {
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(
        &["launch", "--url", &format!("{}/shadow", server())],
        None,
        0,
    );
    let id = launch["sessionId"].as_str().unwrap();
    let ax = h.cli(&["inspect", "--session", id], None, 0);
    assert!(
        ax["elements"].to_string().contains("textbox Shadow user"),
        "{ax}"
    );
    let report = h.cli(
        &["run", "--session", id, "--stdin"],
        Some(json!([
            {"action":"fill","locator":"@e1","value":"Ada"},
            {"action":"press","locator":"@e1","key":"Enter"},
            {"action":"assertText","text":"Shadow Ada"}
        ])),
        0,
    );
    assert_eq!(report["steps"].as_array().unwrap().len(), 3, "{report}");
}

fn files_under(root: &Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(files_under(&path));
        } else {
            out.push(path);
        }
    }
    out
}

fn attach_session(h: &Harness, port: u16) -> Value {
    let start = std::time::Instant::now();
    loop {
        let out = Command::new(env!("CARGO_BIN_EXE_qpilot"))
            .current_dir(h.0.path())
            .env("QPILOT_CACHE", h.0.path())
            .env("QPILOT_IDLE_SECS", "10")
            .args(["attach", "--port", &port.to_string(), "--json"])
            .output()
            .unwrap();
        if out.status.code() == Some(0) {
            return serde_json::from_slice(&out.stdout).unwrap();
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(15));
        thread::sleep(std::time::Duration::from_millis(100));
    }
}

// #31 + #26: sessions attached to the same Chromium port share one download
// directory; closing one keeps the survivor's files and the last close cleans up.
#[test]
fn shared_download_dir_survives_sibling_close() {
    let h = Harness(tempfile::tempdir().unwrap());
    let browser = h.cli(&["doctor"], None, 0)["browser"]
        .as_str()
        .expect("browser path")
        .to_owned();
    let url = format!("{}/downloads", server());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let profile = tempfile::tempdir().unwrap();
    let mut child = Command::new(&browser)
        .args([
            "--headless=new",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-dev-shm-usage",
            &format!("--user-data-dir={}", profile.path().display()),
            &format!("--remote-debugging-port={port}"),
            &url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let a = attach_session(&h, port);
    let b = attach_session(&h, port);
    let a_id = a["sessionId"].as_str().unwrap();
    let b_id = b["sessionId"].as_str().unwrap();
    let report = h.cli(
        &["run", "--session", a_id, "--stdin"],
        Some(json!([
            {"action":"click","locator":{"css":"#solid"}},
            {"action":"assertDownload","filename":"solid.csv","timeoutMs":5000}
        ])),
        0,
    );
    assert_eq!(report["steps"].as_array().unwrap().len(), 2, "{report}");
    let downloads = h.0.path().join("downloads");
    let files = files_under(&downloads);
    assert_eq!(files.len(), 1, "{files:?}");
    let content = std::fs::read(&files[0]).unwrap();
    assert_eq!(content, b"a,b\n1,2\n3,4\n5,6\n");
    // Closing B must not remove A's export.
    h.cli(&["close", "--session", b_id], None, 0);
    assert_eq!(files_under(&downloads), files);
    assert_eq!(std::fs::read(&files[0]).unwrap(), content);
    // Closing the last session cleans the directory (#26).
    h.cli(&["close", "--session", a_id], None, 0);
    assert!(files_under(&downloads).is_empty());
    let _ = child.kill();
    let _ = child.wait();
}

// #34: a top-level modal covering the iframe must block frame clicks instead of
// clicking the mask and reporting success.
#[test]
fn frame_click_is_blocked_by_top_level_overlay() {
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(
        &["launch", "--url", &format!("{}/overlay", server())],
        None,
        0,
    );
    let id = launch["sessionId"].as_str().unwrap();
    let ax = h.cli(&["inspect", "--session", id, "--frame", "inner"], None, 0);
    assert!(ax["elements"].to_string().contains("Save draft"), "{ax}");
    let blocked = h.cli(
        &["run", "--session", id, "--frame", "inner", "--stdin"],
        Some(json!([
            {"action":"click","locator":{"css":"#action"},"timeoutMs":800}
        ])),
        1,
    );
    assert_eq!(blocked["steps"][0]["ok"], false, "{blocked}");
    // Neither the mask nor the iframe button received the click.
    h.cli(
        &["run", "--session", id, "--stdin"],
        Some(json!([
            {"action":"assertText","text":"mask=0","timeoutMs":300}
        ])),
        0,
    );
    h.cli(
        &["run", "--session", id, "--frame", "inner", "--stdin"],
        Some(json!([
            {"action":"assertText","text":"clicks:0","timeoutMs":300}
        ])),
        0,
    );
    // Dismiss the mask, then the same frame click succeeds.
    h.cli(
        &["run", "--session", id, "--stdin"],
        Some(json!([
            {"action":"click","locator":{"role":"button","name":"Dismiss"}}
        ])),
        0,
    );
    h.cli(
        &["run", "--session", id, "--frame", "inner", "--stdin"],
        Some(json!([
            {"action":"click","locator":{"css":"#action"},"timeoutMs":3000}
        ])),
        0,
    );
    h.cli(
        &["run", "--session", id, "--frame", "inner", "--stdin"],
        Some(json!([
            {"action":"assertText","text":"clicks:1","timeoutMs":300}
        ])),
        0,
    );
}

// REPL run accepts inline steps without requiring an explicit --stdin flag,
// matching the documented NDJSON form.
#[test]
fn repl_run_accepts_inline_steps() {
    let h = Harness(tempfile::tempdir().unwrap());
    let launch = h.cli(&["launch", "--url", &server()], None, 0);
    let id = launch["sessionId"].as_str().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_qpilot"))
        .arg("repl")
        .current_dir(h.0.path())
        .env("QPILOT_CACHE", h.0.path())
        .env("QPILOT_IDLE_SECS", "10")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({
            "args": ["run", "--session", id],
            "steps": [{"action": "assertText", "text": "Username"}]
        })
    )
    .unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    drop(stdin);
    assert!(child.wait().unwrap().success());
    // The CLI path still insists on an explicit input source.
    h.cli(&["run", "--session", id], None, 2);
}
