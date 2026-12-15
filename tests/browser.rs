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
    let (status, body) = if line.contains(" /probe?") {
        (
            "200 OK",
            r#"<link rel="icon" href="data:,">
        <script>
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
test "$1" = "$WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"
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
    for mode in ["--cmd", "--app"] {
        let launch = h.cli(&["launch", mode, "./fixture"], None, 0);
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
