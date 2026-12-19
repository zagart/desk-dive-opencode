//! Save credentials and generated configs, then optionally launch DeskDive.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::catalog;
use crate::config::{
    self, ConfigPaths, DesktopSelection, FileOutcome, LiveSource, OPENCODE_CREDENTIAL_NAME,
};
use crate::deskdive::{self, LaunchReport, LaunchTarget};
use crate::local_server::{self, LocalServerManager, LocalServerSettings, LocalServerState};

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

/// Settings and options for one save/launch run.
#[derive(Clone, Debug, Default)]
pub struct SaveOptions {
    /// Local WLK server settings persisted to launcher state when local live
    /// transcription is selected.
    pub local_server: Option<LocalServerSettings>,
    /// Named microphone passed to DeskDive launches via
    /// `DESKDIVE_INPUT_DEVICE`; `None` means System default (env removed).
    pub input_device: Option<String>,
}

/// How the launcher should treat the local WhisperLiveKit server for a launch target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalServerPlan {
    /// The selected voice source does not use the launcher-managed local server.
    NotRequired,
    /// Save only: persist settings without starting the server.
    SaveOnly,
    /// Interactive launch: ensure a healthy server; a launcher-managed server
    /// stops when the DeskDive process exits or the launcher closes.
    EnsureInteractive,
    /// Daemon start: ensure a healthy server, then leave a managed server
    /// running (detached) after the launcher exits.
    EnsureDaemonDetached,
}

impl LocalServerPlan {
    pub fn for_target(live: &LiveSource, target: LaunchTarget) -> Self {
        if !matches!(live, LiveSource::LocalLiveTranscription { .. }) {
            return Self::NotRequired;
        }
        match target {
            LaunchTarget::SaveOnly => Self::SaveOnly,
            LaunchTarget::ConsoleUi | LaunchTarget::AgentSession | LaunchTarget::LiveTalk => {
                Self::EnsureInteractive
            }
            LaunchTarget::DaemonStart => Self::EnsureDaemonDetached,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NotRequired => "Not required for this source",
            Self::SaveOnly => "Save settings only (server not started)",
            Self::EnsureInteractive => "Ensure healthy server before interactive launch",
            Self::EnsureDaemonDetached => {
                "Ensure healthy server and leave it running after daemon start"
            }
        }
    }
}

/// Ownership/lifecycle result for a healthy server that was ensured for launch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerLifecycle {
    /// Already running before the launcher started; the launcher never stops it.
    External,
    /// Launcher-managed; stops when the launched interactive process exits or
    /// when the launcher closes.
    StopWhenInteractiveExits,
    /// Launcher-managed; stops when the launcher closes (or via Stop while open).
    StopWhenLauncherCloses,
    /// Launcher-managed; left running after the launcher exits (daemon start).
    Detached,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerOutcome {
    NotRequired,
    NotStarted,
    Ready {
        state: LocalServerState,
        lifecycle: ServerLifecycle,
    },
    Stopped {
        reason: String,
    },
    Failed {
        message: String,
        log_path: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerReport {
    pub plan: LocalServerPlan,
    pub outcome: ServerOutcome,
    pub log_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerEnsureResult {
    pub result: Result<LocalServerState, String>,
    pub state: LocalServerState,
}

/// Server lifecycle operations used by the save/launch orchestrator.
pub trait ServerControl: Send + Sync {
    fn ensure_running(&self, settings: &LocalServerSettings) -> ServerEnsureResult;
    fn stop_managed(&self) -> Result<LocalServerState, String>;
    fn detach_managed(&self) -> Result<(), String>;
    fn log_path(&self) -> Option<PathBuf>;
}

/// A launched interactive DeskDive process that can be waited on.
pub trait InteractiveChild: Send {
    fn wait_for_exit(self: Box<Self>);
}

impl InteractiveChild for deskdive::SpawnedInteractive {
    fn wait_for_exit(self: Box<Self>) {
        let _ = deskdive::SpawnedInteractive::wait(*self);
    }
}

pub struct MonitoredLaunch {
    pub report: LaunchReport,
    pub child: Box<dyn InteractiveChild>,
}

/// Process and server operations used by `save_and_maybe_launch_with`.
pub trait SaveRuntime {
    fn set_credential(&mut self, binary: &Path, name: &str, value: &str) -> Result<(), String>;
    fn server(&self) -> Arc<dyn ServerControl>;
    fn launch(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
    ) -> Result<LaunchReport, String>;
    fn launch_monitored(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
    ) -> Result<MonitoredLaunch, String>;

    /// Launch with the selected input device (`None` = System default).
    ///
    /// Runtimes that do not care about the microphone can keep implementing
    /// `launch`/`launch_monitored`; the production runtime overrides these to
    /// apply `DESKDIVE_INPUT_DEVICE`.
    fn launch_with_input_device(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
        _input_device: Option<&str>,
    ) -> Result<LaunchReport, String> {
        self.launch(binary, target, config_path)
    }

    fn launch_monitored_with_input_device(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
        _input_device: Option<&str>,
    ) -> Result<MonitoredLaunch, String> {
        self.launch_monitored(binary, target, config_path)
    }
}

/// Production runtime using the deskdive CLI and an injected server controller.
pub struct DeskDiveRuntime {
    server: Arc<dyn ServerControl>,
}

impl DeskDiveRuntime {
    pub fn new(server: Arc<dyn ServerControl>) -> Self {
        Self { server }
    }
}

impl SaveRuntime for DeskDiveRuntime {
    fn set_credential(&mut self, binary: &Path, name: &str, value: &str) -> Result<(), String> {
        deskdive::set_credential(binary, name, value)
    }

    fn server(&self) -> Arc<dyn ServerControl> {
        Arc::clone(&self.server)
    }

    fn launch(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
    ) -> Result<LaunchReport, String> {
        deskdive::launch(binary, target, config_path)
    }

    fn launch_monitored(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
    ) -> Result<MonitoredLaunch, String> {
        let spawned = deskdive::spawn_interactive(binary, target, config_path)?;
        let report = spawned.report().clone();
        Ok(MonitoredLaunch {
            report,
            child: Box::new(spawned),
        })
    }

    fn launch_with_input_device(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
        input_device: Option<&str>,
    ) -> Result<LaunchReport, String> {
        deskdive::launch_with_input_device(binary, target, config_path, input_device)
    }

    fn launch_monitored_with_input_device(
        &mut self,
        binary: &Path,
        target: LaunchTarget,
        config_path: &Path,
        input_device: Option<&str>,
    ) -> Result<MonitoredLaunch, String> {
        let spawned = deskdive::spawn_interactive_with_input_device(
            binary,
            target,
            config_path,
            input_device,
        )?;
        let report = spawned.report().clone();
        Ok(MonitoredLaunch {
            report,
            child: Box::new(spawned),
        })
    }
}

/// Direct local-server controller used by the default synchronous save API.
struct DirectServerControl {
    manager: Mutex<Option<LocalServerManager>>,
}

impl DirectServerControl {
    fn new() -> Self {
        Self {
            manager: Mutex::new(None),
        }
    }

    fn fallback_log_path(&self) -> PathBuf {
        self.manager
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref().map(LocalServerManager::log_path))
            .unwrap_or_else(|| {
                local_server::default_log_dir().join(local_server::LOCAL_SERVER_LOG_FILE)
            })
    }
}

impl ServerControl for DirectServerControl {
    fn ensure_running(&self, settings: &LocalServerSettings) -> ServerEnsureResult {
        let mut guard = match self.manager.lock() {
            Ok(guard) => guard,
            Err(_) => {
                let message = "Local server manager lock is poisoned.".to_owned();
                return ServerEnsureResult {
                    state: LocalServerState::Failed {
                        message: message.clone(),
                        log_path: Some(
                            local_server::default_log_dir()
                                .join(local_server::LOCAL_SERVER_LOG_FILE),
                        ),
                    },
                    result: Err(message),
                };
            }
        };
        let manager = guard.get_or_insert_with(|| LocalServerManager::new(settings.clone()));
        let result = if manager.settings() == settings {
            manager.start()
        } else {
            if manager.state().is_managed() {
                let _ = manager.stop();
            }
            match manager.set_settings(settings.clone()) {
                Ok(()) => manager.start(),
                Err(error) => Err(error),
            }
        };
        ServerEnsureResult {
            result,
            state: manager.state().clone(),
        }
    }

    fn stop_managed(&self) -> Result<LocalServerState, String> {
        let mut guard = self
            .manager
            .lock()
            .map_err(|_| "Local server manager lock is poisoned.".to_owned())?;
        match guard.as_mut() {
            Some(manager) => manager.stop(),
            None => Ok(LocalServerState::Stopped),
        }
    }

    fn detach_managed(&self) -> Result<(), String> {
        let mut guard = self
            .manager
            .lock()
            .map_err(|_| "Local server manager lock is poisoned.".to_owned())?;
        if let Some(manager) = guard.take()
            && manager.state().is_managed()
        {
            // Avoid `LocalServerManager::drop` stopping the child tree.
            std::mem::forget(manager);
        }
        Ok(())
    }

    fn log_path(&self) -> Option<PathBuf> {
        Some(self.fallback_log_path())
    }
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
    pub server: ServerReport,
    pub launch: Option<Result<LaunchReport, String>>,
}

pub fn save_and_maybe_launch(
    binary: &Path,
    paths: &ConfigPaths,
    plan: &SavePlan,
) -> Result<SaveReport, String> {
    let saved_local_server = local_server::load_local_server_settings(&paths.state_file)
        .ok()
        .flatten();
    let saved_input_device = config::load_saved_launcher_state(&paths.state_file).input_device;
    let options = SaveOptions {
        local_server: saved_local_server.or_else(|| {
            matches!(plan.live, LiveSource::LocalLiveTranscription { .. })
                .then(LocalServerSettings::default)
        }),
        input_device: saved_input_device,
    };
    let server: Arc<dyn ServerControl> = Arc::new(DirectServerControl::new());
    let mut runtime = DeskDiveRuntime::new(server);
    save_and_maybe_launch_with(binary, paths, plan, &options, &mut runtime)
}

pub fn save_and_maybe_launch_with(
    binary: &Path,
    paths: &ConfigPaths,
    plan: &SavePlan,
    options: &SaveOptions,
    runtime: &mut dyn SaveRuntime,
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

    let state_toml = config::state_toml_with_settings(
        &plan.desktop,
        &plan.live,
        paths,
        live_expected,
        options.local_server.as_ref(),
        options.input_device.as_deref(),
    )?;

    let mut stored_credentials = Vec::new();
    for (name, value) in &credentials {
        runtime
            .set_credential(binary, name, value)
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

    let server_plan = LocalServerPlan::for_target(&plan.live, plan.launch_target);
    let (server, launch) = match server_plan {
        LocalServerPlan::NotRequired => {
            let launch = if plan.launch_target == LaunchTarget::SaveOnly {
                None
            } else {
                let config_path = if plan.launch_target.uses_live_config() {
                    &paths.live_config
                } else {
                    &paths.desktop_config
                };
                Some(runtime.launch_with_input_device(
                    binary,
                    plan.launch_target,
                    config_path,
                    options.input_device.as_deref(),
                ))
            };
            (
                ServerReport {
                    plan: server_plan,
                    outcome: ServerOutcome::NotRequired,
                    log_path: None,
                },
                launch,
            )
        }
        LocalServerPlan::SaveOnly => {
            let log_path = runtime.server().log_path();
            (
                ServerReport {
                    plan: server_plan,
                    outcome: ServerOutcome::NotStarted,
                    log_path,
                },
                None,
            )
        }
        LocalServerPlan::EnsureInteractive | LocalServerPlan::EnsureDaemonDetached => {
            run_server_launch(binary, paths, plan, options, runtime, server_plan)
        }
    };

    Ok(SaveReport {
        stored_credentials,
        desktop_write,
        live: live_report,
        state_write,
        server,
        launch,
    })
}

fn run_server_launch(
    binary: &Path,
    paths: &ConfigPaths,
    plan: &SavePlan,
    options: &SaveOptions,
    runtime: &mut dyn SaveRuntime,
    server_plan: LocalServerPlan,
) -> (ServerReport, Option<Result<LaunchReport, String>>) {
    let server_control = runtime.server();
    let control_log_path = server_control.log_path();
    let Some(settings) = options.local_server.as_ref() else {
        let message =
            "Local server settings are missing; local live transcription cannot be managed."
                .to_owned();
        return (
            ServerReport {
                plan: server_plan,
                outcome: ServerOutcome::Failed {
                    message,
                    log_path: control_log_path.clone(),
                },
                log_path: control_log_path,
            },
            None,
        );
    };

    let ServerEnsureResult {
        result,
        state: reported_state,
    } = server_control.ensure_running(settings);
    let state = match result {
        Ok(state) => state,
        Err(message) => {
            let log_path = reported_state
                .log_path()
                .map(Path::to_path_buf)
                .or_else(|| control_log_path.clone());
            return (
                ServerReport {
                    plan: server_plan,
                    outcome: ServerOutcome::Failed {
                        message,
                        log_path: log_path.clone(),
                    },
                    log_path,
                },
                None,
            );
        }
    };
    if !state.is_healthy() {
        let message = format!(
            "Local server was reported ready but is not healthy: {}",
            state.detail()
        );
        let log_path = state.log_path().map(Path::to_path_buf).or(control_log_path);
        return (
            ServerReport {
                plan: server_plan,
                outcome: ServerOutcome::Failed {
                    message,
                    log_path: log_path.clone(),
                },
                log_path,
            },
            None,
        );
    }

    let log_path = state.log_path().map(Path::to_path_buf).or(control_log_path);
    let config_path = if plan.launch_target.uses_live_config() {
        &paths.live_config
    } else {
        &paths.desktop_config
    };

    match plan.launch_target {
        LaunchTarget::DaemonStart => {
            let launch = runtime.launch_with_input_device(
                binary,
                plan.launch_target,
                config_path,
                options.input_device.as_deref(),
            );
            let lifecycle = if state.is_managed() {
                if launch.is_ok() {
                    match server_control.detach_managed() {
                        Ok(()) => ServerLifecycle::Detached,
                        Err(_) => ServerLifecycle::StopWhenLauncherCloses,
                    }
                } else {
                    ServerLifecycle::StopWhenLauncherCloses
                }
            } else {
                ServerLifecycle::External
            };
            (
                ServerReport {
                    plan: server_plan,
                    outcome: ServerOutcome::Ready { state, lifecycle },
                    log_path,
                },
                Some(launch),
            )
        }
        target if target.interactive() => {
            match runtime.launch_monitored_with_input_device(
                binary,
                target,
                config_path,
                options.input_device.as_deref(),
            ) {
                Ok(monitored) => {
                    let MonitoredLaunch { report, child } = monitored;
                    let lifecycle = if state.is_managed() {
                        let monitor_control = runtime.server();
                        std::thread::spawn(move || {
                            child.wait_for_exit();
                            let _ = monitor_control.stop_managed();
                        });
                        ServerLifecycle::StopWhenInteractiveExits
                    } else {
                        drop(child);
                        ServerLifecycle::External
                    };
                    (
                        ServerReport {
                            plan: server_plan,
                            outcome: ServerOutcome::Ready { state, lifecycle },
                            log_path,
                        },
                        Some(Ok(report)),
                    )
                }
                Err(error) => {
                    if state.is_managed() {
                        let _ = server_control.stop_managed();
                        (
                            ServerReport {
                                plan: server_plan,
                                outcome: ServerOutcome::Stopped {
                                    reason: format!("DeskDive failed to launch: {error}"),
                                },
                                log_path,
                            },
                            Some(Err(error)),
                        )
                    } else {
                        (
                            ServerReport {
                                plan: server_plan,
                                outcome: ServerOutcome::Ready {
                                    state,
                                    lifecycle: ServerLifecycle::External,
                                },
                                log_path,
                            },
                            Some(Err(error)),
                        )
                    }
                }
            }
        }
        _ => {
            let launch = runtime.launch_with_input_device(
                binary,
                plan.launch_target,
                config_path,
                options.input_device.as_deref(),
            );
            let lifecycle = if state.is_managed() {
                ServerLifecycle::StopWhenLauncherCloses
            } else {
                ServerLifecycle::External
            };
            (
                ServerReport {
                    plan: server_plan,
                    outcome: ServerOutcome::Ready { state, lifecycle },
                    log_path,
                },
                Some(launch),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DesktopSelection;
    use crate::local_server::HealthReport;
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::time::Duration;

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

    // -- Orchestration tests with fake server/child/launch operations ---------

    #[derive(Clone, Default)]
    struct FakeEvents(Arc<Mutex<Vec<String>>>);

    impl FakeEvents {
        fn push(&self, event: impl Into<String>) {
            self.0.lock().unwrap().push(event.into());
        }

        fn snapshot(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    #[derive(Clone)]
    struct FakeServer {
        events: FakeEvents,
        ensure: Arc<Mutex<ServerEnsureResult>>,
        stop_result: Arc<Mutex<Result<LocalServerState, String>>>,
        detach_result: Arc<Mutex<Result<(), String>>>,
        stop_tx: Option<Sender<()>>,
        log_path: Option<PathBuf>,
    }

    impl FakeServer {
        fn new(events: FakeEvents, ensure: ServerEnsureResult) -> Self {
            Self {
                events,
                ensure: Arc::new(Mutex::new(ensure)),
                stop_result: Arc::new(Mutex::new(Ok(LocalServerState::Stopped))),
                detach_result: Arc::new(Mutex::new(Ok(()))),
                stop_tx: None,
                log_path: None,
            }
        }

        fn with_stop_signal(mut self, tx: Sender<()>) -> Self {
            self.stop_tx = Some(tx);
            self
        }

        fn with_log_path(mut self, path: PathBuf) -> Self {
            self.log_path = Some(path);
            self
        }
    }

    impl ServerControl for FakeServer {
        fn ensure_running(&self, settings: &LocalServerSettings) -> ServerEnsureResult {
            self.events.push(format!("ensure:{}", settings.port));
            self.ensure.lock().unwrap().clone()
        }

        fn stop_managed(&self) -> Result<LocalServerState, String> {
            self.events.push("stop");
            if let Some(tx) = &self.stop_tx {
                let _ = tx.send(());
            }
            self.stop_result.lock().unwrap().clone()
        }

        fn detach_managed(&self) -> Result<(), String> {
            self.events.push("detach");
            self.detach_result.lock().unwrap().clone()
        }

        fn log_path(&self) -> Option<PathBuf> {
            self.log_path.clone()
        }
    }

    struct FakeChild {
        release: Option<Receiver<()>>,
    }

    impl InteractiveChild for FakeChild {
        fn wait_for_exit(self: Box<Self>) {
            if let Some(release) = self.release {
                let _ = release.recv();
            }
        }
    }

    struct FakeRuntime {
        events: FakeEvents,
        server: FakeServer,
        launch_result: Result<LaunchReport, String>,
        monitored_result: Option<Result<(LaunchReport, Receiver<()>), String>>,
    }

    impl SaveRuntime for FakeRuntime {
        fn set_credential(
            &mut self,
            _binary: &Path,
            name: &str,
            _value: &str,
        ) -> Result<(), String> {
            self.events.push(format!("credential:{name}"));
            Ok(())
        }

        fn server(&self) -> Arc<dyn ServerControl> {
            Arc::new(self.server.clone())
        }

        fn launch(
            &mut self,
            _binary: &Path,
            target: LaunchTarget,
            _config_path: &Path,
        ) -> Result<LaunchReport, String> {
            self.events.push(format!("launch:{}", target.key()));
            self.launch_result.clone()
        }

        fn launch_monitored(
            &mut self,
            _binary: &Path,
            target: LaunchTarget,
            _config_path: &Path,
        ) -> Result<MonitoredLaunch, String> {
            self.events.push(format!("monitored:{}", target.key()));
            match self.monitored_result.take() {
                Some(Ok((report, release))) => Ok(MonitoredLaunch {
                    report,
                    child: Box::new(FakeChild {
                        release: Some(release),
                    }),
                }),
                Some(Err(error)) => Err(error),
                None => Err("no fake monitored launch configured".into()),
            }
        }

        fn launch_with_input_device(
            &mut self,
            binary: &Path,
            target: LaunchTarget,
            config_path: &Path,
            input_device: Option<&str>,
        ) -> Result<LaunchReport, String> {
            self.events.push(format!(
                "device:{}:{}",
                target.key(),
                input_device.unwrap_or("system_default")
            ));
            self.launch(binary, target, config_path)
        }

        fn launch_monitored_with_input_device(
            &mut self,
            binary: &Path,
            target: LaunchTarget,
            config_path: &Path,
            input_device: Option<&str>,
        ) -> Result<MonitoredLaunch, String> {
            self.events.push(format!(
                "device:{}:{}",
                target.key(),
                input_device.unwrap_or("system_default")
            ));
            self.launch_monitored(binary, target, config_path)
        }
    }

    fn healthy_report() -> HealthReport {
        HealthReport {
            http_status: 200,
            status: Some("ok".into()),
            ready: Some(true),
            backend: Some("faster-whisper".into()),
            detail: None,
        }
    }

    fn managed_state(pid: u32, log_path: &Path) -> LocalServerState {
        LocalServerState::Running {
            ownership: local_server::ServerOwnership::Managed,
            pid: Some(pid),
            log_path: Some(log_path.to_path_buf()),
            health: Some(healthy_report()),
        }
    }

    fn external_state() -> LocalServerState {
        LocalServerState::Running {
            ownership: local_server::ServerOwnership::External,
            pid: None,
            log_path: None,
            health: Some(healthy_report()),
        }
    }

    fn ensure_ok(state: LocalServerState) -> ServerEnsureResult {
        ServerEnsureResult {
            result: Ok(state.clone()),
            state,
        }
    }

    fn ensure_err(message: &str, log_path: Option<PathBuf>) -> ServerEnsureResult {
        ServerEnsureResult {
            result: Err(message.to_owned()),
            state: LocalServerState::Failed {
                message: message.to_owned(),
                log_path,
            },
        }
    }

    fn local_live_plan(target: LaunchTarget) -> SavePlan {
        plan(
            LiveSource::LocalLiveTranscription {
                model: "whisper-1".into(),
                endpoint: "ws://127.0.0.1:8123/v1".into(),
                has_api_key: false,
            },
            target,
            vec![CredentialInput {
                name: "opencode_api_key".into(),
                value: "test-key".into(),
            }],
        )
    }

    fn local_server_settings() -> LocalServerSettings {
        LocalServerSettings {
            port: 8123,
            env: BTreeMap::from([("CUDA_VISIBLE_DEVICES".into(), "-1".into())]),
            ..LocalServerSettings::default()
        }
        .validated()
        .unwrap()
    }

    fn launch_report(pid: Option<u32>, stdout: Option<&str>) -> LaunchReport {
        LaunchReport {
            program: PathBuf::from("deskdive"),
            args: vec!["--config".into(), "deskdive.toml".into()],
            pid,
            stdout: stdout.map(str::to_owned),
        }
    }

    #[test]
    fn save_only_persists_local_server_settings_without_starting_server() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(events.clone(), ensure_ok(managed_state(123, &log_path)))
            .with_log_path(log_path.clone());
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(99), None)),
            monitored_result: None,
        };
        let options = SaveOptions {
            local_server: Some(settings.clone()),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::SaveOnly),
            &options,
            &mut runtime,
        )
        .unwrap();

        assert_eq!(report.server.plan, LocalServerPlan::SaveOnly);
        assert_eq!(report.server.outcome, ServerOutcome::NotStarted);
        assert_eq!(report.server.log_path.as_deref(), Some(log_path.as_path()));
        assert!(report.launch.is_none());
        assert_eq!(
            local_server::load_local_server_settings(&paths.state_file).unwrap(),
            Some(settings)
        );
        assert!(paths.desktop_config.is_file());
        let events = events.snapshot();
        assert!(events.contains(&"credential:opencode_api_key".to_owned()));
        assert!(
            !events.iter().any(|event| {
                event.starts_with("ensure")
                    || event.starts_with("monitored")
                    || event.starts_with("launch")
                    || event == "stop"
                    || event == "detach"
            }),
            "Save only must not touch the server or launch: {events:?}"
        );
    }

    #[test]
    fn interactive_reuses_external_server_and_never_stops_it() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(events.clone(), ensure_ok(external_state()))
            .with_log_path(log_path.clone());
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(99), None)),
            monitored_result: Some(Ok((launch_report(Some(777), None), mpsc::channel().1))),
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::ConsoleUi),
            &options,
            &mut runtime,
        )
        .unwrap();

        assert_eq!(report.server.plan, LocalServerPlan::EnsureInteractive);
        match &report.server.outcome {
            ServerOutcome::Ready { state, lifecycle } => {
                assert_eq!(state.label(), "Running (external)");
                assert_eq!(*lifecycle, ServerLifecycle::External);
            }
            other => panic!("unexpected server outcome: {other:?}"),
        }
        assert!(matches!(report.launch, Some(Ok(_))));
        let events = events.snapshot();
        assert!(events.contains(&"ensure:8123".to_owned()));
        assert!(events.contains(&"monitored:console_ui".to_owned()));
        assert!(
            !events
                .iter()
                .any(|event| event == "stop" || event == "detach")
        );
        assert!(paths.desktop_config.is_file());
        assert!(paths.state_file.is_file());
    }

    #[test]
    fn interactive_starts_managed_server_and_stops_it_when_deskdive_exits() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let (stop_tx, stop_rx) = mpsc::channel();
        let server = FakeServer::new(events.clone(), ensure_ok(managed_state(4242, &log_path)))
            .with_stop_signal(stop_tx)
            .with_log_path(log_path.clone());
        let (release_tx, release_rx) = mpsc::channel();
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(99), None)),
            monitored_result: Some(Ok((launch_report(Some(777), None), release_rx))),
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::AgentSession),
            &options,
            &mut runtime,
        )
        .unwrap();

        assert_eq!(report.server.plan, LocalServerPlan::EnsureInteractive);
        match &report.server.outcome {
            ServerOutcome::Ready { state, lifecycle } => {
                assert!(state.is_managed());
                assert_eq!(state.pid(), Some(4242));
                assert_eq!(*lifecycle, ServerLifecycle::StopWhenInteractiveExits);
            }
            other => panic!("unexpected server outcome: {other:?}"),
        }
        assert_eq!(report.server.log_path.as_deref(), Some(log_path.as_path()));
        assert!(matches!(&report.launch, Some(Ok(launch)) if launch.pid == Some(777)));

        let events_before_exit = events.snapshot();
        assert!(events_before_exit.contains(&"ensure:8123".to_owned()));
        assert!(events_before_exit.contains(&"monitored:agent_session".to_owned()));
        assert!(
            !events_before_exit.iter().any(|event| event == "stop"),
            "server must stay running while DeskDive is alive: {events_before_exit:?}"
        );

        release_tx.send(()).unwrap();
        stop_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("managed server should stop after the DeskDive child exits");
        let events_after_exit = events.snapshot();
        let ensure_index = events_after_exit
            .iter()
            .position(|event| event == "ensure:8123")
            .unwrap();
        let monitored_index = events_after_exit
            .iter()
            .position(|event| event == "monitored:agent_session")
            .unwrap();
        let stop_index = events_after_exit
            .iter()
            .position(|event| event == "stop")
            .unwrap();
        assert!(ensure_index < monitored_index && monitored_index < stop_index);
    }

    #[test]
    fn interactive_server_failure_skips_launch_and_keeps_saved_files() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(
            events.clone(),
            ensure_err(
                "local server exited before becoming healthy",
                Some(log_path.clone()),
            ),
        )
        .with_log_path(log_path.clone());
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(99), None)),
            monitored_result: Some(Ok((launch_report(Some(777), None), mpsc::channel().1))),
        };
        let options = SaveOptions {
            local_server: Some(settings.clone()),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::ConsoleUi),
            &options,
            &mut runtime,
        )
        .unwrap();

        assert_eq!(report.server.plan, LocalServerPlan::EnsureInteractive);
        match &report.server.outcome {
            ServerOutcome::Failed { message, log_path } => {
                assert!(message.contains("exited before becoming healthy"));
                assert_eq!(log_path.as_deref(), Some(local_log_path(&dir).as_path()));
            }
            other => panic!("unexpected server outcome: {other:?}"),
        }
        assert!(
            report.launch.is_none(),
            "DeskDive must not launch on server failure"
        );
        assert!(paths.desktop_config.is_file());
        assert!(paths.state_file.is_file());
        assert_eq!(
            local_server::load_local_server_settings(&paths.state_file).unwrap(),
            Some(settings)
        );
        let events = events.snapshot();
        assert!(events.contains(&"ensure:8123".to_owned()));
        assert!(
            !events.iter().any(|event| {
                event.starts_with("monitored")
                    || event.starts_with("launch")
                    || event == "stop"
                    || event == "detach"
            }),
            "no launch or stop should happen after server failure: {events:?}"
        );
    }

    fn local_log_path(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("logs").join("wlk.log")
    }

    #[test]
    fn daemon_start_ensures_server_detaches_it_and_reports_note() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(events.clone(), ensure_ok(managed_state(555, &log_path)))
            .with_log_path(log_path.clone());
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(None, Some("daemon ready"))),
            monitored_result: None,
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::DaemonStart),
            &options,
            &mut runtime,
        )
        .unwrap();

        assert_eq!(report.server.plan, LocalServerPlan::EnsureDaemonDetached);
        match &report.server.outcome {
            ServerOutcome::Ready { state, lifecycle } => {
                assert!(state.is_managed());
                assert_eq!(state.pid(), Some(555));
                assert_eq!(*lifecycle, ServerLifecycle::Detached);
            }
            other => panic!("unexpected server outcome: {other:?}"),
        }
        assert_eq!(report.server.log_path.as_deref(), Some(log_path.as_path()));
        match &report.launch {
            Some(Ok(launch)) => assert_eq!(launch.stdout.as_deref(), Some("daemon ready")),
            other => panic!("unexpected launch result: {other:?}"),
        }
        let events = events.snapshot();
        let ensure_index = events.iter().position(|e| e == "ensure:8123").unwrap();
        let launch_index = events
            .iter()
            .position(|e| e == "launch:daemon_start")
            .unwrap();
        let detach_index = events.iter().position(|e| e == "detach").unwrap();
        assert!(ensure_index < launch_index && launch_index < detach_index);
        assert!(
            !events
                .iter()
                .any(|event| event == "stop" || event == "monitored:daemon_start")
        );
    }

    #[test]
    fn daemon_start_with_external_server_does_not_detach_or_stop_it() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server =
            FakeServer::new(events.clone(), ensure_ok(external_state())).with_log_path(log_path);
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(None, Some("daemon ready"))),
            monitored_result: None,
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::DaemonStart),
            &options,
            &mut runtime,
        )
        .unwrap();

        match &report.server.outcome {
            ServerOutcome::Ready { lifecycle, .. } => {
                assert_eq!(*lifecycle, ServerLifecycle::External);
            }
            other => panic!("unexpected server outcome: {other:?}"),
        }
        let events = events.snapshot();
        assert!(
            !events
                .iter()
                .any(|event| event == "detach" || event == "stop")
        );
    }

    #[test]
    fn daemon_launch_failure_does_not_detach_managed_server() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(events.clone(), ensure_ok(managed_state(555, &log_path)))
            .with_log_path(log_path);
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Err("daemon start failed".into()),
            monitored_result: None,
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: None,
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::DaemonStart),
            &options,
            &mut runtime,
        )
        .unwrap();

        match &report.server.outcome {
            ServerOutcome::Ready { lifecycle, .. } => {
                assert_eq!(*lifecycle, ServerLifecycle::StopWhenLauncherCloses);
            }
            other => panic!("unexpected server outcome: {other:?}"),
        }
        assert!(
            matches!(&report.launch, Some(Err(error)) if error.contains("daemon start failed"))
        );
        assert!(!events.snapshot().iter().any(|event| event == "detach"));
    }

    #[test]
    fn non_local_source_keeps_existing_launch_path_and_does_not_use_server() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server =
            FakeServer::new(events.clone(), ensure_ok(external_state())).with_log_path(log_path);
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(321), None)),
            monitored_result: None,
        };
        let plan = plan(
            LiveSource::None,
            LaunchTarget::ConsoleUi,
            vec![CredentialInput {
                name: "opencode_api_key".into(),
                value: "test-key".into(),
            }],
        );
        let options = SaveOptions {
            local_server: None,
            input_device: None,
        };

        let report =
            save_and_maybe_launch_with(&binary, &paths, &plan, &options, &mut runtime).unwrap();

        assert_eq!(report.server.plan, LocalServerPlan::NotRequired);
        assert_eq!(report.server.outcome, ServerOutcome::NotRequired);
        assert!(matches!(&report.launch, Some(Ok(launch)) if launch.pid == Some(321)));
        let events = events.snapshot();
        assert!(events.contains(&"launch:console_ui".to_owned()));
        assert!(!events.iter().any(|event| {
            event.starts_with("ensure")
                || event.starts_with("monitored")
                || event == "stop"
                || event == "detach"
        }));
        assert_eq!(
            local_server::load_local_server_settings(&paths.state_file).unwrap(),
            None
        );
    }

    #[test]
    fn save_only_persists_named_input_device_without_launching() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(events.clone(), ensure_ok(managed_state(123, &log_path)))
            .with_log_path(log_path);
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(99), None)),
            monitored_result: None,
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: Some("USB Headset".into()),
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::SaveOnly),
            &options,
            &mut runtime,
        )
        .unwrap();

        assert!(report.launch.is_none());
        assert_eq!(report.server.outcome, ServerOutcome::NotStarted);
        let saved = config::load_saved_launcher_state(&paths.state_file);
        assert_eq!(saved.input_device.as_deref(), Some("USB Headset"));
        let source = std::fs::read_to_string(&paths.state_file).unwrap();
        assert!(source.contains("[audio]"));
        assert!(source.contains("input_device = \"USB Headset\""));
        assert!(!source.contains("api_key ="));
        let events = events.snapshot();
        assert!(!events.iter().any(|event| {
            event.starts_with("launch")
                || event.starts_with("monitored")
                || event.starts_with("device:")
                || event.starts_with("ensure")
                || event == "stop"
                || event == "detach"
        }));
    }

    #[test]
    fn named_input_device_reaches_launch_runtime_and_system_default_removes_it() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server =
            FakeServer::new(events.clone(), ensure_ok(external_state())).with_log_path(log_path);
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(77), None)),
            monitored_result: None,
        };
        let plan = plan(
            LiveSource::None,
            LaunchTarget::ConsoleUi,
            vec![CredentialInput {
                name: "opencode_api_key".into(),
                value: "test-key".into(),
            }],
        );
        let options = SaveOptions {
            local_server: None,
            input_device: Some("USB Headset".into()),
        };

        let report =
            save_and_maybe_launch_with(&binary, &paths, &plan, &options, &mut runtime).unwrap();
        assert!(matches!(report.launch, Some(Ok(_))));
        let snapshot = events.snapshot();
        let device_index = snapshot
            .iter()
            .position(|event| event == "device:console_ui:USB Headset")
            .unwrap();
        let launch_index = snapshot
            .iter()
            .position(|event| event == "launch:console_ui")
            .unwrap();
        assert!(device_index < launch_index);
        assert_eq!(
            config::load_saved_launcher_state(&paths.state_file)
                .input_device
                .as_deref(),
            Some("USB Headset")
        );

        let default_options = SaveOptions {
            local_server: None,
            input_device: None,
        };
        let report =
            save_and_maybe_launch_with(&binary, &paths, &plan, &default_options, &mut runtime)
                .unwrap();
        assert!(matches!(report.launch, Some(Ok(_))));
        let snapshot = events.snapshot();
        assert!(
            snapshot.contains(&"device:console_ui:system_default".to_owned()),
            "expected system default propagation: {snapshot:?}"
        );
        assert_eq!(
            config::load_saved_launcher_state(&paths.state_file).input_device,
            None
        );
    }

    #[test]
    fn input_device_propagates_to_monitored_and_daemon_launches() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_binary(dir.path());
        let paths = ConfigPaths::for_home(dir.path());
        let settings = local_server_settings();
        let events = FakeEvents::default();
        let log_path = dir.path().join("logs").join("wlk.log");
        let server = FakeServer::new(events.clone(), ensure_ok(managed_state(4242, &log_path)))
            .with_log_path(log_path.clone());
        let (release_tx, release_rx) = mpsc::channel();
        let mut runtime = FakeRuntime {
            events: events.clone(),
            server,
            launch_result: Ok(launch_report(Some(99), None)),
            monitored_result: Some(Ok((launch_report(Some(777), None), release_rx))),
        };
        let options = SaveOptions {
            local_server: Some(settings),
            input_device: Some("USB Headset".into()),
        };

        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::ConsoleUi),
            &options,
            &mut runtime,
        )
        .unwrap();
        assert!(matches!(report.launch, Some(Ok(_))));
        let snapshot = events.snapshot();
        let device_index = snapshot
            .iter()
            .position(|event| event == "device:console_ui:USB Headset")
            .unwrap();
        let monitored_index = snapshot
            .iter()
            .position(|event| event == "monitored:console_ui")
            .unwrap();
        assert!(device_index < monitored_index);
        release_tx.send(()).unwrap();

        let daemon_events = FakeEvents::default();
        let server = FakeServer::new(
            daemon_events.clone(),
            ensure_ok(managed_state(555, &log_path)),
        )
        .with_log_path(log_path);
        let mut runtime = FakeRuntime {
            events: daemon_events.clone(),
            server,
            launch_result: Ok(launch_report(None, Some("daemon ready"))),
            monitored_result: None,
        };
        let report = save_and_maybe_launch_with(
            &binary,
            &paths,
            &local_live_plan(LaunchTarget::DaemonStart),
            &options,
            &mut runtime,
        )
        .unwrap();
        assert!(matches!(report.launch, Some(Ok(_))));
        let snapshot = daemon_events.snapshot();
        let device_index = snapshot
            .iter()
            .position(|event| event == "device:daemon_start:USB Headset")
            .unwrap();
        let launch_index = snapshot
            .iter()
            .position(|event| event == "launch:daemon_start")
            .unwrap();
        let detach_index = snapshot.iter().position(|event| event == "detach").unwrap();
        assert!(device_index < launch_index && launch_index < detach_index);
    }
}
