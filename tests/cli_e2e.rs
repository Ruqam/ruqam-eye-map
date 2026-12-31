//! End-to-end tests: the real binary, a real project on disk and the real daemon.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn exe() -> &'static str {
    env!("CARGO_BIN_EXE_ruqam-eye-map")
}

fn temp_project(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join("ruqam-eye-map-e2e")
        .join(format!("{name}-{}", std::process::id()));
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(dir.join("src")).expect("mkdir");
    dir
}

fn run(root: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(exe())
        .arg("--root")
        .arg(root)
        .args(args)
        .env("RUQAM_EYE_IDLE_SECS", "5")
        .output()
        .expect("run binary");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

fn expect_ok(root: &Path, args: &[&str]) -> String {
    let (ok, stdout, stderr) = run(root, args);
    assert!(
        ok,
        "command {args:?} failed\nstdout: {stdout}\nstderr: {stderr}"
    );
    stdout
}

#[test]
fn ensure_queries_and_read_your_writes() {
    let root = temp_project("rw");
    fs::write(root.join("src/main.py"), "def alpha():\n    return 1\n").unwrap();

    let ensure = expect_ok(&root, &["ensure"]);
    assert!(ensure.contains("ready"), "ensure output: {ensure}");
    assert!(ensure.contains("files: 1"), "ensure output: {ensure}");
    assert!(root.join(".ruqam-eye-map/.gitignore").exists());
    assert_eq!(
        fs::read_to_string(root.join(".ruqam-eye-map/.gitignore")).unwrap(),
        "*\n"
    );

    // A second ensure is a cheap status line, not a rebuild.
    let again = expect_ok(&root, &["ensure"]);
    assert!(again.contains("already watching"), "second ensure: {again}");

    let map = expect_ok(&root, &["map"]);
    assert!(map.contains("Project:"), "map: {map}");
    assert!(map.contains("src/"), "map: {map}");
    assert!(map.contains("main.py"), "map: {map}");

    let found = expect_ok(&root, &["find", "alpha"]);
    assert!(
        found.contains("src/main.py:1") && found.contains("def alpha"),
        "find: {found}"
    );

    let outline = expect_ok(&root, &["outline", "src/main.py"]);
    assert!(
        outline.contains("1-2") && outline.contains("alpha"),
        "outline: {outline}"
    );

    let slice = expect_ok(&root, &["slice", "src/main.py", "--symbol", "alpha"]);
    assert!(
        slice.contains("def alpha():") && slice.contains("return 1"),
        "slice: {slice}"
    );

    // Read-your-writes barrier: no sleeps between the change and the query.
    fs::write(root.join("src/lib.py"), "def beta():\n    return alpha()\n").unwrap();
    let found = expect_ok(&root, &["find", "beta"]);
    assert!(
        found.contains("src/lib.py:1") && found.contains("def beta"),
        "new file not seen: {found}"
    );

    fs::write(root.join("src/main.py"), "def gamma():\n    return 2\n").unwrap();
    let found = expect_ok(&root, &["find", "gamma"]);
    assert!(found.contains("gamma"), "edited file not seen: {found}");
    let found = expect_ok(&root, &["find", "alpha"]);
    assert!(found.contains(": 0"), "stale symbol still listed: {found}");

    // The old symbol name still exists as a reference in lib.py; gamma must not.
    let refs = expect_ok(&root, &["refs", "alpha"]);
    assert!(refs.contains("src/lib.py:2"), "refs: {refs}");
    assert!(
        refs.contains("name-match"),
        "refs must label its precision: {refs}"
    );
    let impact = expect_ok(&root, &["impact", "alpha"]);
    assert!(impact.contains("src/lib.py: 1 refs"), "impact: {impact}");

    fs::remove_file(root.join("src/lib.py")).unwrap();
    let found = expect_ok(&root, &["find", "beta"]);
    assert!(found.contains(": 0"), "deleted file still listed: {found}");

    // JSON output is machine-readable.
    let status = expect_ok(&root, &["--json", "status"]);
    let v: serde_json::Value = serde_json::from_str(status.trim()).expect("status json");
    assert_eq!(v["ready"], true);
    assert_eq!(v["files"], 1);

    // Watcher keeps fresh without any query in between: change, wait, then status.
    fs::write(
        root.join("src/watched.ts"),
        "export function watched() { return 1; }\n",
    )
    .unwrap();
    let mut seen = false;
    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(100));
        let status = expect_ok(&root, &["--json", "status"]);
        let v: serde_json::Value = serde_json::from_str(status.trim()).unwrap();
        if v["files"] == 2 {
            seen = true;
            break;
        }
    }
    assert!(seen, "watcher did not pick up the new file");

    let cleaned = expect_ok(&root, &["clean"]);
    assert!(cleaned.contains("cache removed"), "clean: {cleaned}");
    assert!(
        !root.join(".ruqam-eye-map").exists(),
        "cache dir must be gone after clean"
    );
    // Cleaning reset the state: the next ensure indexes again from scratch.
    let ensure = expect_ok(&root, &["ensure"]);
    assert!(
        ensure.contains("files: 2"),
        "re-index after clean: {ensure}"
    );
    let _ = expect_ok(&root, &["clean"]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mcp_stdio_serves_the_eye_tool() {
    let root = temp_project("mcp");
    fs::write(
        root.join("src/main.py"),
        "class Store:\n    def load(self):\n        return 1\n",
    )
    .unwrap();

    let mut child = Command::new(exe())
        .arg("mcp")
        .current_dir(&root)
        .env("RUQAM_EYE_IDLE_SECS", "5")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn mcp");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut next_line = move || {
        let mut line = String::new();
        let n = stdout.read_line(&mut line).expect("read mcp line");
        assert!(n > 0, "mcp server closed stdout early");
        serde_json::from_str::<serde_json::Value>(&line).expect("json-rpc line")
    };

    writeln!(
        stdin,
        "{}",
        serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "0"}}
        })
    )
    .unwrap();
    stdin.flush().unwrap();
    let init = next_line();
    assert_eq!(init["result"]["serverInfo"]["name"], "ruqam-eye-map");
    assert!(init["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains("eye"));

    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    )
    .unwrap();
    stdin.flush().unwrap();
    let tools = next_line();
    assert_eq!(tools["result"]["tools"][0]["name"], "eye");
    assert_eq!(
        tools["result"]["tools"][0]["inputSchema"]["required"][0],
        "command"
    );

    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "eye", "arguments": {"command": "map"}}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let map = next_line();
    let text = map["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Project:"), "map text: {text}");
    assert_eq!(map["result"]["isError"], false);
    assert!(
        root.join(".ruqam-eye-map/eye.used").exists(),
        "eye call must mark the session"
    );

    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "eye", "arguments": {"command": "slice src/main.py --symbol load"}}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let slice = next_line();
    let text = slice["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("def load(self):"), "slice text: {text}");

    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "eye", "arguments": {"command": "find"}}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let bad = next_line();
    assert_eq!(
        bad["result"]["isError"], true,
        "bad command must be flagged: {bad}"
    );

    writeln!(
        stdin,
        "{}",
        serde_json::json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "nope", "arguments": {}}})
    )
    .unwrap();
    stdin.flush().unwrap();
    let unknown = next_line();
    assert_eq!(unknown["error"]["code"], -32602);

    drop(stdin);
    let _ = child.wait();
    let _ = expect_ok(&root, &["clean"]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn guard_blocks_twice_then_fails_open() {
    let root = temp_project("guard");
    fs::write(root.join("src/main.py"), "def alpha():\n    return 1\n").unwrap();
    let _ = expect_ok(&root, &["ensure"]);

    let sid = format!("guardtest{}", std::process::id());
    let input = serde_json::json!({"session_id": sid, "tool_name": "Read", "tool_input": {"file_path": "src/main.py"}, "cwd": root.to_string_lossy()}).to_string();
    let run_guard = || {
        let mut child = Command::new(exe())
            .args(["hook", "guard"])
            .current_dir(&root)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn guard");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait().unwrap().code().unwrap_or(0)
    };
    // No `eye` call yet in this session: first two attempts are blocked, the third passes.
    assert_eq!(run_guard(), 2);
    assert_eq!(run_guard(), 2);
    assert_eq!(run_guard(), 0);
    // Uninteresting tools are never blocked.
    let other =
        serde_json::json!({"session_id": sid, "tool_name": "Bash", "cwd": root.to_string_lossy()})
            .to_string();
    let mut child = Command::new(exe())
        .args(["hook", "guard"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(other.as_bytes())
        .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));

    // Once a session used `eye`, reads pass immediately.
    fs::write(root.join(".ruqam-eye-map/eye.used"), "1").unwrap();
    assert_eq!(run_guard(), 0);
    // Projects that never started the eye are left alone.
    let untouched = std::env::temp_dir().join("ruqam-eye-map-e2e/never-initialized");
    fs::create_dir_all(&untouched).unwrap();
    let input2 = serde_json::json!({"session_id": sid, "tool_name": "Read", "cwd": untouched.to_string_lossy()}).to_string();
    let mut child = Command::new(exe())
        .args(["hook", "guard"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input2.as_bytes())
        .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
    // Env kill switch.
    let mut child = Command::new(exe())
        .args(["hook", "guard"])
        .env("RUQAM_EYE_GUARD", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));

    let _ = expect_ok(&root, &["clean"]);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&untouched);
}

#[test]
fn setup_dry_run_writes_nothing_and_yes_applies() {
    let base = temp_project("setup-cli");
    let home = base.join("home");
    let project = base.join("proj");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::create_dir_all(&project).unwrap();
    fs::write(home.join(".codex/config.toml"), "model = \"x\"\n").unwrap();

    let out = Command::new(exe())
        .args([
            "--root",
            project.to_str().unwrap(),
            "setup",
            "--project",
            "--agents",
            "codex",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.contains("rules"), "{stdout}");
    assert!(stdout.contains("--yes"), "{stdout}");
    assert!(
        !project.join("AGENTS.md").exists(),
        "dry plan must not write"
    );

    let out = Command::new(exe())
        .args([
            "--root",
            project.to_str().unwrap(),
            "setup",
            "--project",
            "--agents",
            "codex",
            "--yes",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let rules = fs::read_to_string(project.join("AGENTS.md")).unwrap();
    assert!(rules.contains("ruqam-eye-map:start"));
    assert!(
        !project.join("AGENTS.md.ruqam-eye-map.bak").exists(),
        "new file needs no backup"
    );

    let out = Command::new(exe())
        .args([
            "--root",
            project.to_str().unwrap(),
            "unsetup",
            "--project",
            "--agents",
            "codex",
            "--yes",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        !project.join("AGENTS.md").exists(),
        "rules-only file is removed by unsetup"
    );
    let _ = fs::remove_dir_all(&base);
}
