use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct Bus(broadcast::Sender<String>);

impl Bus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self(tx)
    }
    pub fn start_sink(&self) {
        if let Ok(addr) = env::var("QPILOT_EVENT_SINK")
            && !addr.trim().is_empty()
        {
            self.spawn_sink(addr.trim().to_owned());
        }
    }
    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.0.subscribe()
    }
    pub fn emit(&self, kind: &str, session: Option<&str>, payload: Value) {
        if self.0.receiver_count() == 0 {
            return;
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let line = json!({
            "schema": "qpilot.event.v1",
            "tsMs": ts,
            "kind": kind,
            "sessionId": session,
            "payload": payload,
        })
        .to_string();
        let _ = self.0.send(line);
    }
    fn spawn_sink(&self, addr: String) {
        let mut rx = self.subscribe();
        tokio::spawn(async move {
            let mut conn: Option<tokio::net::TcpStream> = None;
            loop {
                let line = match rx.recv().await {
                    Ok(line) => line,
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                };
                if conn.is_none() {
                    conn = timeout(
                        Duration::from_millis(200),
                        tokio::net::TcpStream::connect(&addr),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok);
                    if let Some(s) = conn.as_ref() {
                        let _ = s.set_nodelay(true);
                    }
                }
                if let Some(stream) = conn.as_mut()
                    && stream
                        .write_all(format!("{line}\n").as_bytes())
                        .await
                        .is_err()
                {
                    conn = None;
                }
            }
        });
    }
}
#[test]
fn emits_versioned_envelope() {
    let bus = Bus::new();
    let mut rx = bus.subscribe();
    bus.emit("session.opened", Some("s1"), json!({"cdpPort":9222}));
    let raw = rx.try_recv().unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["schema"], "qpilot.event.v1");
    assert_eq!(v["kind"], "session.opened");
    assert_eq!(v["sessionId"], "s1");
    assert_eq!(v["payload"]["cdpPort"], 9222);
}
