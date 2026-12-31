//! Background daemon: owns the index, watches the project, answers queries over loopback.

use crate::index::{
    cache_dir, daemon_json_path, ensure_cache_dir, load_snapshot, lock_path, log_path, now_ms,
    reconcile, save_snapshot,
};
use crate::model::{IndexState, SCHEMA_VERSION};
use crate::proto::{DaemonInfo, Query, Request, Response, TOOL_VERSION};
use crate::query::render;
use anyhow::{anyhow, bail, Context, Result};
use notify::{RecursiveMode, Watcher};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn canonical_root(project: &Path) -> Result<PathBuf> {
    let p = fs::canonicalize(project)
        .with_context(|| format!("project path not found: {}", project.display()))?;
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return Ok(PathBuf::from(rest));
            }
        }
    }
    Ok(p)
}

fn read_daemon_info(root: &Path) -> Option<DaemonInfo> {
    let text = fs::read_to_string(daemon_json_path(root)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_daemon_info(root: &Path, info: &DaemonInfo) -> Result<()> {
    let dir = ensure_cache_dir(root)?;
    let tmp = dir.join(format!("daemon.json.tmp-{}", std::process::id()));
    fs::write(&tmp, serde_json::to_string(info)?)?;
    fs::rename(&tmp, daemon_json_path(root))?;
    Ok(())
}

fn log_line(root: &Path, msg: &str) {
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path(root))
    {
        let _ = writeln!(f, "[{}] {}", now_ms(), msg);
    }
}

/// On Windows, mark this process's stdin/stdout/stderr handles as non-inheritable
/// so a child spawned afterwards (the daemon) cannot keep the caller's pipes open.
#[cfg(windows)]
fn disinherit_std_handles() {
    use std::os::windows::io::{AsRawHandle, RawHandle};
    const HANDLE_FLAG_INHERIT: u32 = 0x1;
    extern "system" {
        fn SetHandleInformation(hobject: RawHandle, dwmask: u32, dwflags: u32) -> i32;
    }
    let handles: [RawHandle; 3] = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for h in handles {
        if !h.is_null() {
            // SAFETY: plain Win32 call on handles owned by this process.
            unsafe {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Send one query to an already-running daemon. Fails fast when it is not reachable.
pub fn query_running(root: &Path, query: &Query, json: bool) -> Result<String> {
    let info = read_daemon_info(root).ok_or_else(|| anyhow!("daemon not running"))?;
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(400))
        .context("daemon not reachable")?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let req = Request {
        token: info.token,
        query: query.clone(),
        json,
    };
    let mut payload = serde_json::to_string(&req)?;
    payload.push('\n');
    stream.write_all(payload.as_bytes())?;
    stream.flush()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line)?;
    if n == 0 {
        bail!("daemon closed the connection");
    }
    let resp: Response = serde_json::from_str(line.trim())?;
    if !resp.ok {
        bail!(resp.text);
    }
    Ok(resp.text)
}

/// Try the running daemon first, otherwise start one and query it.
pub fn query_or_start(root: &Path, exe: &Path, query: &Query, json: bool) -> Result<String> {
    match query_running(root, query, json) {
        Ok(text) => Ok(text),
        Err(_) => {
            ensure_daemon(root, exe, true)?;
            query_running(root, query, json)
        }
    }
}

/// Start the daemon once for this project and wait until the first index is ready.
/// Returns a one-line status suitable for printing (about 20 tokens).
pub fn ensure_daemon(root_in: &Path, exe: &Path, quiet: bool) -> Result<String> {
    let root = canonical_root(root_in)?;
    ensure_cache_dir(&root)?;

    if let Ok(text) = query_running(&root, &Query::Status, false) {
        let line = format!("already watching · {}", text.trim_start_matches("ready · "));
        if !quiet {
            println!("{line}");
        }
        return Ok(line);
    }

    let lock = lock_path(&root);
    let mut got_lock = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock)
        .is_ok();
    if !got_lock {
        let stale = fs::metadata(&lock)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| d > Duration::from_secs(15))
            .unwrap_or(false);
        if stale {
            let _ = fs::remove_file(&lock);
            got_lock = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock)
                .is_ok();
        }
    }

    if got_lock {
        if let Ok(mut f) = OpenOptions::new().write(true).open(&lock) {
            let _ = write!(f, "{}", std::process::id());
        }
        // Clean oversized logs on a fresh daemon start.
        if fs::metadata(log_path(&root)).map(|m| m.len() > 1_500_000).unwrap_or(false) {
            let _ = fs::remove_file(log_path(&root));
        }
        let mut cmd = Command::new(exe);
        cmd.arg("__daemon")
            .arg("--root")
            .arg(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
            // Rust's std spawns with bInheritHandles = TRUE, so any inheritable
            // handle in this process would leak into the long-lived daemon. The
            // caller's stdout/stderr are often pipes (agent tool runners, test
            // harnesses); a daemon holding their write end would hang the caller
            // until the daemon exits. Clear the inherit flag on our own standard
            // handles first so the daemon cannot hold anyone's pipe open.
            disinherit_std_handles();
        }
        let spawned = cmd.spawn().with_context(|| {
            format!("failed to start daemon executable {}", exe.display())
        });
        if let Err(e) = spawned {
            let _ = fs::remove_file(&lock);
            return Err(e);
        }
    }

    let started = Instant::now();
    loop {
        if let Ok(text) = query_running(&root, &Query::Status, false) {
            let _ = fs::remove_file(&lock);
            let line = format!(
                "ready in {} ms · {}",
                started.elapsed().as_millis(),
                text.trim_start_matches("ready · ")
            );
            if !quiet {
                println!("{line}");
            }
            return Ok(line);
        }
        if started.elapsed() > Duration::from_secs(30) {
            let _ = fs::remove_file(&lock);
            bail!("timed out waiting for ruqam-eye-map daemon (see .ruqam-eye-map/daemon.log)");
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

pub fn stop_daemon(root_in: &Path) -> Result<String> {
    let root = canonical_root(root_in)?;
    query_running(&root, &Query::Stop, false)
}

struct DaemonCleanup {
    root: PathBuf,
    token: String,
}

impl Drop for DaemonCleanup {
    fn drop(&mut self) {
        if let Some(info) = read_daemon_info(&self.root) {
            if info.token == self.token {
                let _ = fs::remove_file(daemon_json_path(&self.root));
            }
        }
    }
}

enum ClientOutcome {
    Continue,
    Stop,
}

fn write_response(stream: &mut TcpStream, resp: &Response) -> std::io::Result<()> {
    let mut line = serde_json::to_string(resp)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()
}

fn handle_client(
    mut stream: TcpStream,
    root: &Path,
    state: &mut IndexState,
    token: &str,
    json_default: bool,
) -> ClientOutcome {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let mut line = String::new();
    {
        let mut reader = BufReader::new(&stream);
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            return ClientOutcome::Continue;
        }
    }
    let req: Request = match serde_json::from_str(line.trim()) {
        Ok(r) => r,
        Err(e) => {
            let _ = write_response(
                &mut stream,
                &Response {
                    ok: false,
                    text: format!("bad request: {e}"),
                },
            );
            return ClientOutcome::Continue;
        }
    };
    if !constant_time_eq(req.token.as_bytes(), token.as_bytes()) {
        let _ = write_response(
            &mut stream,
            &Response {
                ok: false,
                text: "unauthorized".into(),
            },
        );
        return ClientOutcome::Continue;
    }

    // Read-your-writes barrier: reconcile with disk before answering anything.
    let report = reconcile(root, state);
    if report.total() > 0 {
        if let Err(e) = save_snapshot(root, state) {
            log_line(root, &format!("snapshot save failed: {e}"));
        }
    }

    let is_stop = matches!(req.query, Query::Stop);
    let text = if is_stop {
        "daemon stopped".to_string()
    } else {
        render(root, state, &req.query, req.json || json_default)
    };
    if write_response(
        &mut stream,
        &Response {
            ok: true,
            text,
        },
    )
    .is_err()
    {
        // Client went away; nothing else to do.
    }
    if is_stop {
        ClientOutcome::Stop
    } else {
        ClientOutcome::Continue
    }
}

/// Entry point for the hidden `__daemon` subcommand.
pub fn run_daemon(root_in: PathBuf) -> Result<()> {
    let root = canonical_root(&root_in)?;
    ensure_cache_dir(&root).context("create cache dir")?;
    log_line(
        &root,
        &format!(
            "daemon start pid={} version={} root={}",
            std::process::id(),
            TOOL_VERSION,
            root.display()
        ),
    );

    let mut state = load_snapshot(&root).unwrap_or_else(|| {
        IndexState::new(root.to_string_lossy().to_string(), TOOL_VERSION.into())
    });
    state.schema = SCHEMA_VERSION;
    state.tool_version = TOOL_VERSION.into();
    state.root = root.to_string_lossy().to_string();

    let listener = TcpListener::bind(("127.0.0.1", 0)).context("bind loopback listener")?;
    let port = listener
        .local_addr()
        .context("read listener address")?
        .port();
    let token = blake3::hash(
        format!(
            "{}-{}-{}",
            std::process::id(),
            now_ms(),
            root.display()
        )
        .as_bytes(),
    )
    .to_hex()
    .to_string()[..32]
        .to_string();
    let info = DaemonInfo {
        port,
        token: token.clone(),
        pid: std::process::id(),
        version: TOOL_VERSION.into(),
        started_ms: now_ms(),
    };
    write_daemon_info(&root, &info).context("write daemon.json")?;
    let _cleanup = DaemonCleanup {
        root: root.clone(),
        token: token.clone(),
    };

    let dirty = Arc::new(AtomicBool::new(false));
    let dirty_cb = Arc::clone(&dirty);
    let cache = cache_dir(&root);
    let watcher_res = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        match res {
            Ok(event) => {
                if event.paths.iter().any(|p| !p.starts_with(&cache)) {
                    dirty_cb.store(true, Ordering::SeqCst);
                }
            }
            Err(_) => dirty_cb.store(true, Ordering::SeqCst),
        }
    });
    let mut watcher = match watcher_res {
        Ok(w) => Some(w),
        Err(e) => {
            log_line(&root, &format!("watcher unavailable (queries still sync): {e}"));
            None
        }
    };
    if let Some(w) = watcher.as_mut() {
        if let Err(e) = w.watch(&root, RecursiveMode::Recursive) {
            log_line(&root, &format!("watch failed (queries still sync): {e}"));
        }
    }

    let init_started = Instant::now();
    let first = reconcile(&root, &mut state);
    save_snapshot(&root, &state).context("save initial snapshot")?;
    log_line(
        &root,
        &format!(
            "initial index done in {} ms: files={} symbols={} touched={} (warm snapshot loaded: {})",
            init_started.elapsed().as_millis(),
            state.files.len(),
            state.symbol_count(),
            first.total(),
            first.total() == 0
        ),
    );
    listener.set_nonblocking(true).context("set listener nonblocking")?;

    let idle_secs: u64 = std::env::var("RUQAM_EYE_MAP_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1800)
        .max(3);
    let mut last_query = Instant::now();
    loop {
        if dirty.swap(false, Ordering::SeqCst) {
            // Debounce: wait for a quiet window before touching the disk.
            let burst_start = Instant::now();
            let mut quiet_since = Instant::now();
            loop {
                if dirty.swap(false, Ordering::SeqCst) {
                    quiet_since = Instant::now();
                }
                if quiet_since.elapsed() >= Duration::from_millis(120)
                    || burst_start.elapsed() >= Duration::from_secs(1)
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let report = reconcile(&root, &mut state);
            if report.total() > 0 {
                if let Err(e) = save_snapshot(&root, &state) {
                    log_line(&root, &format!("snapshot save failed: {e}"));
                }
                log_line(
                    &root,
                    &format!(
                        "watcher update: added={} changed={} removed={} gen={}",
                        report.added, report.changed, report.removed, state.generation
                    ),
                );
            }
        }

        match listener.accept() {
            Ok((stream, _)) => {
                let outcome = handle_client(stream, &root, &mut state, &token, false);
                last_query = Instant::now();
                if matches!(outcome, ClientOutcome::Stop) {
                    log_line(&root, "stop requested");
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                log_line(&root, &format!("accept error: {e}"));
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        if last_query.elapsed() > Duration::from_secs(idle_secs) {
            log_line(&root, "idle timeout, exiting");
            break;
        }
    }

    drop(watcher);
    if let Err(e) = save_snapshot(&root, &state) {
        log_line(&root, &format!("final snapshot save failed: {e}"));
    }
    log_line(&root, "daemon exit");
    Ok(())
}
