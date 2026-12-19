//! Ignored real-environment smoke test for the launcher-managed WhisperLiveKit lifecycle.
//!
//! Run from `opencode/launcher`:
//!
//! ```sh
//! WLK_BIN=/path/to/wlk cargo test --test real_wlk_managed_lifecycle -- --ignored --nocapture
//! ```
//!
//! Without `WLK_BIN` the test uses the launcher's normal discovery order
//! (`WLK_BIN`, `WLK_PYTHON`, `PATH`, `VIRTUAL_ENV`, common venv roots such as
//! `%TEMP%\opencode\wlk-venv`). It starts WLK on a free loopback port with
//! `CUDA_VISIBLE_DEVICES=-1` (set `WLK_ALLOW_CUDA=1` to keep the default GPU
//! selection), waits for health, asserts the managed `Running` state, stops the
//! server, and verifies the process and port are gone. If the selected port is
//! already in use, the test skips cleanly instead of touching that server.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use deskdive_opencode_launcher::local_server::{
    self, LocalServerManager, LocalServerSettings, LocalServerState, ServerOwnership,
};

fn process_is_alive(pid: u32) -> Option<bool> {
    #[cfg(windows)]
    {
        let filter = format!("PID eq {pid}");
        let output = Command::new("tasklist")
            .args(["/FI", &filter, "/FO", "CSV", "/NH"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Some(stdout.contains(&format!("\"{pid}\"")))
    }
    #[cfg(unix)]
    {
        let status = Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .ok()?;
        Some(status.success())
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = pid;
        None
    }
}

#[test]
#[ignore = "requires WhisperLiveKit (set WLK_BIN or have WLK auto-detectable)"]
fn real_wlk_managed_lifecycle() {
    let report = local_server::discover_local_server(None);
    let candidate = match report.select() {
        Ok(Some(candidate)) => candidate.clone(),
        Ok(None) => panic!(
            "no WhisperLiveKit installation found; set WLK_BIN to a wlk executable or WLK_PYTHON to a Python with whisperlivekit installed"
        ),
        Err(error) => panic!("{error}"),
    };
    eprintln!(
        "WLK candidate: {} (source: {})",
        candidate.resolved_executable.display(),
        candidate.source.label()
    );

    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .expect("reserve a free loopback port");
    let port = listener.local_addr().expect("reserved local addr").port();
    drop(listener);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let probe_url = format!("http://{addr}/health");
    if local_server::check_health(&probe_url, Duration::from_millis(500)).is_ok()
        || TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
    {
        eprintln!("SKIP: something is already listening on {addr}; refusing to start or stop it");
        return;
    }

    let mut settings = LocalServerSettings {
        program: candidate.program.clone(),
        port,
        ..LocalServerSettings::default()
    };
    let allow_cuda = std::env::var("WLK_ALLOW_CUDA").is_ok_and(|value| value == "1");
    if !allow_cuda {
        settings
            .env
            .insert("CUDA_VISIBLE_DEVICES".into(), "-1".into());
    }
    let settings = settings.validated().expect("valid local server settings");

    let log_dir = tempfile::tempdir().expect("temp log dir");
    let mut manager = LocalServerManager::new(settings.clone()).with_log_dir(log_dir.path());

    let started_at = Instant::now();
    let state = manager
        .start()
        .unwrap_or_else(|error| panic!("managed WLK failed to start: {error}"));
    eprintln!(
        "WLK started in {:?}: {}",
        started_at.elapsed(),
        state.detail()
    );

    match &state {
        LocalServerState::Running {
            ownership,
            pid,
            log_path,
            health,
        } => {
            assert_eq!(*ownership, ServerOwnership::Managed);
            assert!(pid.is_some(), "managed state should include the WLK PID");
            let path = log_path
                .as_ref()
                .expect("managed state should record the log path");
            assert_eq!(path, &manager.log_path());
            assert!(
                path.is_file(),
                "WLK log file should exist at {}",
                path.display()
            );
            let health = health
                .as_ref()
                .expect("managed state should include the health report");
            assert!(
                health.is_healthy(),
                "unexpected health: {}",
                health.describe()
            );
            assert_eq!(health.status.as_deref(), Some("ok"));
            assert_eq!(health.ready, Some(true));
            assert_eq!(health.backend.as_deref(), Some("faster-whisper"));
        }
        other => panic!("expected Running (managed), got {other:?}"),
    }
    assert_eq!(state.label(), "Running (managed)");
    assert!(state.is_managed());
    assert!(state.is_healthy());
    let pid = state.pid().expect("managed state PID");

    let health_url = settings.health_url().expect("derived health URL");
    assert_eq!(health_url, probe_url);
    assert_eq!(
        settings.endpoint().expect("derived endpoint"),
        format!("ws://127.0.0.1:{port}/v1")
    );
    let health = local_server::check_health(&health_url, Duration::from_secs(2))
        .expect("independent health probe after start");
    assert!(
        health.is_healthy(),
        "independent health probe was not healthy: {}",
        health.describe()
    );
    eprintln!("Health: {}", health.describe());

    let stopped = manager.stop().expect("stop managed WLK");
    assert_eq!(stopped, LocalServerState::Stopped);
    assert_eq!(manager.state(), &LocalServerState::Stopped);
    eprintln!("Stopped managed WLK (pid {pid})");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let alive = process_is_alive(pid);
        let health = local_server::check_health(&health_url, Duration::from_millis(500));
        let port_open = TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok();
        if alive != Some(true) && !port_open && health.is_err() {
            break;
        }
        if Instant::now() >= deadline {
            let health_detail = match &health {
                Ok(report) => report.describe(),
                Err(error) => error.clone(),
            };
            panic!(
                "WLK pid {pid} was not fully stopped within 10s (process alive: {alive:?}, port {port} open: {port_open}, health probe: {health_detail})"
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    eprintln!("Verified WLK process {pid} and port {port} are gone");
}
