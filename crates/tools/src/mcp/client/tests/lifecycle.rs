use super::*;
use std::process::Command;
use std::time::Instant;

const PEER: &str = r#"
import fcntl
import json
import os
import subprocess
import sys
import time

mode = sys.argv[1]
lock = open('peer.lock', 'w')
fcntl.flock(lock, fcntl.LOCK_EX)
with open('peer.pid', 'w') as pid:
    pid.write(str(os.getpid()))
if mode == 'silent':
    time.sleep(30)
else:
    for line in sys.stdin:
        req = json.loads(line)
        if 'id' not in req:
            continue
        if mode == 'error':
            response = {'error': {'code': -32600, 'message': 'handshake rejected'}}
        elif req['method'] == 'initialize':
            response = {'result': {'protocolVersion': '2024-11-05', 'capabilities': {}}}
        else:
            if mode == 'inherited':
                subprocess.Popen([sys.executable, '-c',
                    'import time; time.sleep(2)'], stdin=subprocess.DEVNULL,
                    close_fds=True)
            response = {'result': {'tools': []}}
        print(json.dumps(dict(jsonrpc='2.0', id=req['id'], **response)), flush=True)
"#;

struct Peer {
    dir: tempfile::TempDir,
    child: Option<Arc<Mutex<Child>>>,
}

impl Peer {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("isolated peer directory");
        std::fs::write(dir.path().join("peer.py"), PEER).expect("write stdio peer");
        Self { dir, child: None }
    }

    async fn start(&mut self, mode: &str) -> blockcell_core::Result<McpClient> {
        let result = McpClient::start(
            "lifecycle",
            "python3",
            &["-I".into(), "peer.py".into(), mode.into()],
            &HashMap::new(),
            Some(self.dir.path().to_str().unwrap()),
            Duration::from_secs(1),
            Duration::from_secs(5),
        )
        .await;
        if let Ok(client) = &result {
            let Transport::Stdio { child, .. } = &client.transport else {
                panic!("expected stdio")
            };
            self.child = Some(child.clone());
        }
        result
    }

    fn pid(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("peer.pid"))
            .expect("peer must have started before checking cleanup")
    }

    fn assert_reaped_and_unlocked(&self) {
        let alive = Command::new("/bin/kill")
            .args(["-0", &self.pid()])
            .stderr(Stdio::null())
            .status()
            .expect("probe owned peer PID")
            .success();
        assert!(!alive, "owned peer PID must disappear after cleanup");
        let unlocked = Command::new("python3")
            .args([
                "-I",
                "-c",
                "import fcntl; f = open('peer.lock', 'a'); fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)",
            ])
            .current_dir(self.dir.path())
            .status()
            .expect("probe peer file lock")
            .success();
        assert!(unlocked, "peer file lock must be released");
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        if let Some(child) = &self.child {
            let mut child = child.lock().unwrap_or_else(|error| error.into_inner());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[tokio::test]
async fn normal_drop_confirms_reader_completion_and_reaps_peer() {
    let mut peer = Peer::new();
    let client = peer.start("normal").await.expect("successful handshake");
    let reader_state = Arc::downgrade(&client.pending);

    drop(client);

    assert!(
        reader_state.upgrade().is_none(),
        "Drop must confirm the reader released its pending map"
    );
    peer.assert_reaped_and_unlocked();
}

#[tokio::test]
async fn poisoned_child_lock_still_reaps_peer_and_confirms_reader_completion() {
    let mut peer = Peer::new();
    let client = peer.start("normal").await.expect("successful handshake");
    let reader_state = Arc::downgrade(&client.pending);
    let child = peer.child.clone().unwrap();
    assert!(std::thread::spawn(move || {
        let _guard = child.lock().unwrap();
        panic!("poison owned child lock");
    })
    .join()
    .is_err());

    drop(client);

    peer.assert_reaped_and_unlocked();
    assert!(reader_state.upgrade().is_none(), "reader must exit");
}

#[tokio::test]
async fn failed_handshake_reaps_peer_and_releases_lock() {
    let mut peer = Peer::new();
    let error = expect_start_error(peer.start("error").await);

    assert!(
        error.to_string().contains("JSON-RPC error -32600"),
        "{error}"
    );
    assert!(!error.to_string().contains("handshake rejected"));
    peer.assert_reaped_and_unlocked();
}

#[tokio::test]
async fn startup_timeout_reaps_peer_and_releases_lock() {
    let mut peer = Peer::new();
    let error = expect_start_error(peer.start("silent").await);

    assert!(error.to_string().contains("startup timed out"), "{error}");
    peer.assert_reaped_and_unlocked();
}

#[tokio::test]
async fn inherited_stdout_does_not_make_drop_wait_for_descendant() {
    let mut peer = Peer::new();
    let client = peer.start("inherited").await.expect("successful handshake");
    let reader_state = Arc::downgrade(&client.pending);
    let started = Instant::now();

    drop(client);

    assert!(started.elapsed() < Duration::from_secs(1), "bounded Drop");
    peer.assert_reaped_and_unlocked();
    let deadline = Instant::now() + Duration::from_secs(5);
    while reader_state.upgrade().is_some() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        reader_state.upgrade().is_none(),
        "descendant eventually closes stdout"
    );
}
