use std::path::PathBuf;
use std::process::Command;

use deskdive_opencode_launcher::config::{
    self, DesktopSelection, GEMINI_LIVE_DEFAULT_ENDPOINT,
    LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT, LOCAL_REALTIME_DEFAULT_ENDPOINT,
    LOCAL_STT_DEFAULT_ENDPOINT, LiveSource, OPENAI_REALTIME_DEFAULT_ENDPOINT,
};

fn binary() -> PathBuf {
    std::env::var_os("DESKDIVE_BIN")
        .map(PathBuf::from)
        .expect("set DESKDIVE_BIN to a built DeskDive executable")
}

fn assert_accepted(dir: &std::path::Path, name: &str, toml: &str) {
    let path = dir.join(name);
    std::fs::write(&path, toml).unwrap();
    let output = Command::new(binary())
        .args([
            "--config",
            path.to_str().unwrap(),
            "config",
            "show",
            "--json",
        ])
        .output()
        .expect("run deskdive config show");
    assert!(
        output.status.success(),
        "DeskDive rejected {name}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("\"version\""));
}

#[test]
#[ignore = "requires DESKDIVE_BIN pointing to a built DeskDive executable"]
fn generated_supported_configs_are_accepted_by_deskdive() {
    let dir = tempfile::tempdir().unwrap();
    let go = DesktopSelection::new("opencode-go", "deepseek-v4.1-flash");
    let console = DesktopSelection::new("opencode", "deepseek-v4.1-flash");

    assert_accepted(
        dir.path(),
        "desktop-go.toml",
        &config::desktop_config_toml(&go, &LiveSource::None).unwrap(),
    );
    assert_accepted(
        dir.path(),
        "desktop-console.toml",
        &config::desktop_config_toml(&console, &LiveSource::None).unwrap(),
    );
    for (name, has_api_key) in [
        ("desktop-stt-keyless.toml", false),
        ("desktop-stt-keyed.toml", true),
    ] {
        let live = LiveSource::LocalStt {
            model: "whisper-1".into(),
            endpoint: LOCAL_STT_DEFAULT_ENDPOINT.into(),
            has_api_key,
        };
        assert_accepted(
            dir.path(),
            name,
            &config::desktop_config_toml(&go, &live).unwrap(),
        );
    }
    for (name, has_api_key) in [
        ("desktop-live-transcription-keyless.toml", false),
        ("desktop-live-transcription-keyed.toml", true),
    ] {
        let live = LiveSource::LocalLiveTranscription {
            model: "whisper-1".into(),
            endpoint: LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT.into(),
            has_api_key,
        };
        assert_accepted(
            dir.path(),
            name,
            &config::desktop_config_toml(&go, &live).unwrap(),
        );
    }

    let gemini = LiveSource::GeminiLive {
        model: "gemini-4-live".into(),
        endpoint: GEMINI_LIVE_DEFAULT_ENDPOINT.into(),
    };
    assert_accepted(
        dir.path(),
        "live-gemini.toml",
        &config::live_config_toml(&gemini).unwrap().unwrap().toml,
    );

    let openai = LiveSource::OpenAiRealtime {
        model: "gpt-realtime".into(),
        endpoint: OPENAI_REALTIME_DEFAULT_ENDPOINT.into(),
    };
    assert_accepted(
        dir.path(),
        "live-openai.toml",
        &config::live_config_toml(&openai).unwrap().unwrap().toml,
    );

    for (name, has_api_key) in [
        ("live-local-keyless.toml", false),
        ("live-local-keyed.toml", true),
    ] {
        let local = LiveSource::LocalRealtime {
            model: "local-realtime".into(),
            endpoint: LOCAL_REALTIME_DEFAULT_ENDPOINT.into(),
            has_api_key,
        };
        assert_accepted(
            dir.path(),
            name,
            &config::live_config_toml(&local).unwrap().unwrap().toml,
        );
    }
}
