use std::path::PathBuf;
use std::process::Command;

use deskdive_opencode_launcher::catalog;
use deskdive_opencode_launcher::config::{
    self, DesktopSelection, LiveSource, OPENCODE_CREDENTIAL_NAME,
};
use deskdive_opencode_launcher::deskdive::LaunchTarget;
use deskdive_opencode_launcher::paths;
use deskdive_opencode_launcher::save::{self, CredentialInput, SavePlan};

#[test]
#[ignore = "requires the real OpenCode key in ~/.local/share/opencode/auth.json and DESKDIVE_BIN"]
fn real_key_fetches_catalog_saves_temp_config_and_stores_credential() {
    let key = catalog::load_key_from_auth_file().expect("real OpenCode key in auth.json");
    let catalog = catalog::fetch_catalog(&key).expect("fetch catalog");
    let go = catalog
        .desktop
        .iter()
        .find(|candidate| candidate.recommended)
        .expect("recommended opencode-go/deepseek-v4.1-flash");
    let realtime = catalog
        .live
        .iter()
        .find(|candidate| candidate.model_id == "gpt-live-1.1")
        .expect("gpt-live-1.1 realtime model");

    let dir = tempfile::tempdir().unwrap();
    let config_paths = paths::ConfigPaths::for_home(dir.path());
    let binary = PathBuf::from(
        std::env::var_os("DESKDIVE_BIN").expect("DESKDIVE_BIN pointing to built deskdive"),
    );
    let plan = SavePlan {
        desktop: DesktopSelection::new(go.provider_id.clone(), go.model_id.clone()),
        live: LiveSource::None,
        credentials: vec![CredentialInput {
            name: OPENCODE_CREDENTIAL_NAME.into(),
            value: key.clone(),
        }],
        launch_target: LaunchTarget::SaveOnly,
    };
    let report = save::save_and_maybe_launch(&binary, &config_paths, &plan).expect("save");
    assert!(report.desktop_write.changed);
    assert_eq!(report.stored_credentials, vec!["opencode_api_key"]);
    assert!(config_paths.desktop_config.exists());
    assert!(!config_paths.live_config.exists());
    assert!(config_paths.state_file.exists());

    let source = std::fs::read_to_string(&config_paths.desktop_config).unwrap();
    let state = std::fs::read_to_string(&config_paths.state_file).unwrap();
    assert!(!source.contains(&key));
    assert!(!state.contains(&key));
    assert!(source.contains("https://opencode.ai/inference/go/openai/v1"));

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
    let list = Command::new(&binary)
        .args(["credential", "list", "--json"])
        .output()
        .expect("run deskdive credential list");
    assert!(list.status.success());
    let list_stdout = String::from_utf8_lossy(&list.stdout);
    assert!(list_stdout.contains("opencode_api_key"));
    assert!(!list_stdout.contains(&key));

    let opencode_live = config::live_config_toml(&LiveSource::OpenCodeLive {
        model: realtime.model_id.clone(),
    })
    .unwrap()
    .unwrap();
    assert!(!opencode_live.launch_supported);
    assert!(opencode_live.toml.contains("kind = \"openai-live\""));
    assert!(opencode_live.toml.contains("gpt-live-1.1"));
}
