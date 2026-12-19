//! Save credentials and generated configs, then optionally launch DeskDive.

use std::collections::BTreeMap;
use std::path::Path;

use crate::catalog;
use crate::config::{
    self, ConfigPaths, DesktopSelection, FileOutcome, LiveSource, OPENCODE_CREDENTIAL_NAME,
};
use crate::deskdive::{self, LaunchReport, LaunchTarget};

pub struct CredentialInput {
    pub name: String,
    pub value: String,
}

pub struct SavePlan {
    pub desktop: DesktopSelection,
    pub live: LiveSource,
    pub credentials: Vec<CredentialInput>,
    pub launch_target: LaunchTarget,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveFileReport {
    pub expected: bool,
    pub written: Option<FileOutcome>,
    pub removed_stale: Option<FileOutcome>,
    pub left_untouched: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveReport {
    pub stored_credentials: Vec<String>,
    pub desktop_write: FileOutcome,
    pub live: LiveFileReport,
    pub state_write: FileOutcome,
    pub launch: Option<Result<LaunchReport, String>>,
}

pub fn save_and_maybe_launch(
    binary: &Path,
    paths: &ConfigPaths,
    plan: &SavePlan,
) -> Result<SaveReport, String> {
    if !binary.is_file() {
        return Err(format!(
            "DeskDive binary does not exist at {}.",
            binary.display()
        ));
    }

    plan.desktop.validate()?;
    plan.live.validate()?;
    let desktop_toml = config::desktop_config_toml(&plan.desktop, &plan.live)?;
    let generated_live = config::live_config_toml(&plan.live)?;
    let live_expected = generated_live.is_some();

    if plan.launch_target == LaunchTarget::LiveTalk {
        match &generated_live {
            Some(generated) if generated.launch_supported => {}
            Some(_) => {
                return Err(
                    "Live talk launch is disabled for OpenCode live until the openai-live wire adapter exists. Choose another launch target or source."
                        .into(),
                );
            }
            None => {
                return Err(
                    "Live talk session requires a full-duplex realtime source (Gemini Live, OpenAI Realtime, or local compatible realtime). Local STT and local live transcription belong in the desktop config."
                        .into(),
                );
            }
        }
    }

    // Validate and de-duplicate credential names before any side effects.
    let mut credentials: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for credential in &plan.credentials {
        if !deskdive::is_valid_credential_name(&credential.name) {
            return Err(format!("Invalid credential name '{}'.", credential.name));
        }
        let value = catalog::validate_key_format(&credential.value).map_err(|_| {
            format!(
                "Credential '{}' is not a valid single-line key.",
                credential.name
            )
        })?;
        if let Some(existing) = seen.get(&credential.name) {
            if existing != &value {
                return Err(format!(
                    "Conflicting values were supplied for credential '{}'.",
                    credential.name
                ));
            }
            continue;
        }
        seen.insert(credential.name.clone(), value.clone());
        credentials.push((credential.name.clone(), value));
    }
    let required = |name: &str| -> Result<(), String> {
        if seen.contains_key(name) {
            Ok(())
        } else {
            Err(format!("Missing required credential '{name}'."))
        }
    };
    required(OPENCODE_CREDENTIAL_NAME)?;
    if let Some(name) = plan.live.extra_credential_name() {
        required(name)?;
    }

    let state_toml = config::state_toml(&plan.desktop, &plan.live, paths, live_expected)?;

    let mut stored_credentials = Vec::new();
    for (name, value) in &credentials {
        deskdive::set_credential(binary, name, value)
            .map_err(|error| format!("Credential storage failed: {error}"))?;
        stored_credentials.push(name.clone());
    }

    let desktop_write = config::write_generated_file(&paths.desktop_config, &desktop_toml)
        .map_err(|error| format!("Could not save desktop configuration: {error}"))?;

    let mut live_report = LiveFileReport {
        expected: live_expected,
        ..Default::default()
    };
    if let Some(generated) = &generated_live {
        let written = config::write_generated_file(&paths.live_config, &generated.toml)
            .map_err(|error| format!("Could not save live configuration: {error}"))?;
        live_report.written = Some(written);
    } else if paths.live_config.exists() {
        if config::is_generated_file(&paths.live_config) {
            live_report.removed_stale = config::remove_generated_file_if_ours(&paths.live_config)
                .map_err(|error| {
                format!("Could not remove stale generated live configuration: {error}")
            })?;
        } else {
            live_report.left_untouched = true;
        }
    }

    let state_write = config::write_generated_file(&paths.state_file, &state_toml)
        .map_err(|error| format!("Could not save launcher state: {error}"))?;

    let launch = if plan.launch_target == LaunchTarget::SaveOnly {
        None
    } else {
        let config_path = if plan.launch_target.uses_live_config() {
            &paths.live_config
        } else {
            &paths.desktop_config
        };
        Some(deskdive::launch(binary, plan.launch_target, config_path))
    };

    Ok(SaveReport {
        stored_credentials,
        desktop_write,
        live: live_report,
        state_write,
        launch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DesktopSelection;

    fn fake_binary(dir: &std::path::Path) -> std::path::PathBuf {
        let path = dir.join(format!("deskdive{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&path, b"").unwrap();
        path
    }

    fn plan(live: LiveSource, target: LaunchTarget, credentials: Vec<CredentialInput>) -> SavePlan {
        SavePlan {
            desktop: DesktopSelection::new("opencode-go", "deepseek-v4.1-flash"),
            live,
            credentials,
            launch_target: target,
        }
    }

    #[test]
    fn rejects_missing_opencode_credential_before_writing_files() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let plan = plan(LiveSource::None, LaunchTarget::SaveOnly, Vec::new());
        let error = save_and_maybe_launch(&binary, &paths, &plan).unwrap_err();
        assert!(error.contains("opencode_api_key"));
        assert!(!paths.desktop_config.exists());
        assert!(!paths.state_file.exists());
    }

    #[test]
    fn rejects_live_talk_launch_for_opencode_live_without_side_effects() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let plan = plan(
            LiveSource::OpenCodeLive {
                model: "gpt-live-1.1".into(),
            },
            LaunchTarget::LiveTalk,
            vec![CredentialInput {
                name: "opencode_api_key".into(),
                value: "test-key".into(),
            }],
        );
        let error = save_and_maybe_launch(&binary, &paths, &plan).unwrap_err();
        assert!(error.contains("openai-live"));
        assert!(!paths.desktop_config.exists());
        assert!(!paths.live_config.exists());
        assert!(!paths.state_file.exists());
    }

    #[test]
    fn rejects_missing_extra_live_credential() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let plan = plan(
            LiveSource::GeminiLive {
                model: "gemini-4-live".into(),
                endpoint: "wss://generativelanguage.googleapis.com".into(),
            },
            LaunchTarget::SaveOnly,
            vec![CredentialInput {
                name: "opencode_api_key".into(),
                value: "test-key".into(),
            }],
        );
        let error = save_and_maybe_launch(&binary, &paths, &plan).unwrap_err();
        assert!(error.contains("gemini_api_key"));
        assert!(!paths.desktop_config.exists());
    }
}
