use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

use deskdive_opencode_launcher::catalog;
use deskdive_opencode_launcher::config::{
    self, DesktopSelection, LiveSource, OPENCODE_CREDENTIAL_NAME,
};
use deskdive_opencode_launcher::deskdive::LaunchTarget;
use deskdive_opencode_launcher::paths;
use deskdive_opencode_launcher::save::{self, CredentialInput, SavePlan};

#[test]
#[ignore = "requires DESKDIVE_VERIFY_HOME equal to an isolated HOME/USERPROFILE with a copied auth.json and DESKDIVE_BIN"]
fn isolated_real_key_end_to_end() {
    let verify_home = PathBuf::from(
        std::env::var_os("DESKDIVE_VERIFY_HOME")
            .expect("set DESKDIVE_VERIFY_HOME to the isolated home directory"),
    );
    let home = paths::home_dir().expect("home directory");
    assert_eq!(
        home, verify_home,
        "refusing to run outside the isolated verification home"
    );
    let binary = PathBuf::from(
        std::env::var_os("DESKDIVE_BIN").expect("set DESKDIVE_BIN to the built deskdive"),
    );
    let key = catalog::load_key_from_auth_file().expect("real OpenCode key in isolated auth.json");
    let catalog = catalog::fetch_catalog(&key).expect("fetch real catalog");
    let go = catalog
        .desktop
        .iter()
        .find(|candidate| candidate.recommended)
        .expect("recommended opencode-go/deepseek-v4.1-flash");
    assert!(catalog.live.iter().any(|c| c.model_id == "gpt-live-1.1"));
    let config_paths = paths::default_paths().expect("default paths");

    let make_plan = |target: LaunchTarget| SavePlan {
        desktop: DesktopSelection::new(go.provider_id.clone(), go.model_id.clone()),
        live: LiveSource::None,
        credentials: vec![CredentialInput {
            name: OPENCODE_CREDENTIAL_NAME.into(),
            value: key.clone(),
        }],
        launch_target: target,
    };

    let report =
        save::save_and_maybe_launch(&binary, &config_paths, &make_plan(LaunchTarget::SaveOnly))
            .expect("save configuration and credential");
    assert_eq!(report.stored_credentials, vec!["opencode_api_key"]);
    assert!(report.launch.is_none());
    assert!(config_paths.desktop_config.is_file());
    assert!(config_paths.state_file.is_file());
    let desktop_source = std::fs::read_to_string(&config_paths.desktop_config).unwrap();
    let state_source = std::fs::read_to_string(&config_paths.state_file).unwrap();
    assert!(!desktop_source.contains(&key));
    assert!(!state_source.contains(&key));

    let shown = Command::new(&binary)
        .args([
            "--config",
            config_paths.desktop_config.to_str().unwrap(),
            "config",
            "show",
            "--json",
        ])
        .output()
        .expect("run deskdive config show");
    assert!(
        shown.status.success(),
        "DeskDive rejected generated config: {}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let listed = Command::new(&binary)
        .args(["credential", "list", "--json"])
        .output()
        .expect("run deskdive credential list");
    assert!(listed.status.success());
    let listed_stdout = String::from_utf8_lossy(&listed.stdout);
    assert!(listed_stdout.contains("opencode_api_key"));
    assert!(!listed_stdout.contains(&key));

    let report = save::save_and_maybe_launch(
        &binary,
        &config_paths,
        &make_plan(LaunchTarget::DaemonStart),
    )
    .expect("save and launch daemon");
    assert!(!report.desktop_write.changed);
    let launch = report
        .launch
        .expect("launch result")
        .expect("daemon start should succeed");
    assert!(launch.summary().contains("daemon start"));

    let status = Command::new(&binary)
        .args(["daemon", "status", "--json"])
        .output()
        .expect("run deskdive daemon status");
    assert!(
        status.status.success(),
        "daemon should be ready: {}",
        String::from_utf8_lossy(&status.stderr)
    );

    let stop = Command::new(&binary)
        .args(["daemon", "stop", "--json"])
        .output()
        .expect("run deskdive daemon stop");
    assert!(
        stop.status.success(),
        "daemon stop should succeed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    // Give the shutdown signal a moment to release the IPC listener.
    for _ in 0..40 {
        let status = Command::new(&binary)
            .args(["daemon", "status", "--json"])
            .output()
            .expect("run deskdive daemon status");
        if !status.status.success() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    assert!(
        config::desktop_config_toml(
            &DesktopSelection::new(go.provider_id.clone(), go.model_id.clone()),
            &LiveSource::None
        )
        .unwrap()
        .contains(&go.model_id)
    );
}
