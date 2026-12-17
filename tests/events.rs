use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn state(cache: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(cache.join("state.json")).ok()?).ok()
}

// #30: a subscriber that goes away must end its job so the idle daemon exits.
#[test]
fn events_subscriber_disconnect_restores_idle_exit() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    let mut events = Command::new(env!("CARGO_BIN_EXE_qpilot"))
        .arg("events")
        .env("QPILOT_CACHE", &cache)
        .env("QPILOT_IDLE_SECS", "2")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while state(&cache).is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "daemon did not start"
        );
        thread::sleep(Duration::from_millis(20));
    }
    // Let the subscriber register as an active job, which suspends idle exit.
    thread::sleep(Duration::from_millis(300));
    assert!(
        state(&cache).is_some(),
        "subscriber must keep the daemon alive"
    );
    events.kill().unwrap();
    let _ = events.wait();
    let start = Instant::now();
    while state(&cache).is_some() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "daemon did not exit after the subscriber disconnected"
        );
        thread::sleep(Duration::from_millis(50));
    }
}
