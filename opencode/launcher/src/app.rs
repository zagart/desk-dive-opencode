//! Three-step egui onboarding wizard.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::audio_input::{self, DeviceCatalog, InputLevel, LevelStatus, Monitor, MonitorEvent};
use crate::catalog::{self, Catalog};
use crate::config::{
    self, ConfigPaths, DesktopSelection, GEMINI_LIVE_DEFAULT_ENDPOINT,
    LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT, LOCAL_REALTIME_DEFAULT_ENDPOINT,
    LOCAL_STT_DEFAULT_ENDPOINT, LiveKind, LiveSource, OPENAI_REALTIME_DEFAULT_ENDPOINT,
    SavedLauncherState,
};
use crate::deskdive::{self, LaunchTarget};
use crate::local_server::{
    self, CandidateSource, DiscoveryReport, HealthReport, LocalServerManager, LocalServerProgram,
    LocalServerSettings, LocalServerState, LocalServerTiming, ServerOwnership,
};
use crate::paths;
use crate::save::{
    self, CredentialInput, DeskDiveRuntime, LocalServerPlan, SaveOptions, SavePlan, SaveReport,
    ServerControl, ServerEnsureResult, ServerLifecycle, ServerOutcome, ServerReport,
};

const LOCAL_SERVER_STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(3);
const LOCAL_SERVER_LOG_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
const LOG_TAIL_MAX_BYTES: u64 = 8 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Key,
    Models,
    Review,
}

impl Step {
    fn number(self) -> usize {
        match self {
            Self::Key => 1,
            Self::Models => 2,
            Self::Review => 3,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Key => "OpenCode API key",
            Self::Models => "Desktop model and live talk",
            Self::Review => "Review, save and launch",
        }
    }
}

enum ValidationState {
    Idle,
    Pending { generation: u64 },
    Valid,
    Failed(String),
}

struct ValidationMessage {
    generation: u64,
    result: Result<Catalog, String>,
}

struct SaveMessage(Result<SaveReport, String>);

enum SaveState {
    Idle,
    Running,
    Done(Box<SaveReport>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProgramKind {
    Wlk,
    Python,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServerStatus {
    NotConfigured,
    Stopped,
    Starting,
    Running,
    Failed,
}

impl ServerStatus {
    fn label(self) -> &'static str {
        match self {
            Self::NotConfigured => "Not configured",
            Self::Stopped => "Stopped",
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Failed => "Failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ServerOperation {
    Detect,
    Test,
    Start,
    Stop,
}

impl ServerOperation {
    fn label(self) -> &'static str {
        match self {
            Self::Detect => "Detecting WLK…",
            Self::Test => "Testing health…",
            Self::Start => "Starting server…",
            Self::Stop => "Stopping server…",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PanelAction {
    Detect,
    Test,
    Start,
    Stop,
    RefreshLog,
}

struct LocalServerPanel {
    program_kind: ProgramKind,
    program: String,
    python_args: String,
    backend: String,
    backend_policy: String,
    model: String,
    language: String,
    host: String,
    port: String,
    extra_args: String,
    env: String,
    status: ServerStatus,
    detail: Option<String>,
    last_error: Option<String>,
    log_tail: Option<String>,
    detect_notice: Option<String>,
    detect_error: Option<String>,
    load_error: Option<String>,
    detached_note: Option<String>,
    pending: Option<ServerOperation>,
    status_refresh_in_flight: bool,
    log_refresh_in_flight: bool,
    log_refresh_pending: bool,
    next_status_refresh_at: Instant,
    next_log_refresh_at: Instant,
}

#[derive(Clone, Debug, Default)]
struct MicrophonePanel {
    input_device: Option<String>,
    devices: Vec<String>,
    default_device: Option<String>,
    devices_loaded: bool,
    devices_requested: bool,
    devices_refresh_in_flight: bool,
    devices_error: Option<String>,
    next_generation: u64,
    active_generation: Option<u64>,
    starting: bool,
    resolved_test_device: Option<String>,
    level: Option<InputLevel>,
    test_error: Option<String>,
}

impl MicrophonePanel {
    fn new(input_device: Option<String>) -> Self {
        Self {
            input_device,
            ..Self::default()
        }
    }

    fn is_testing(&self) -> bool {
        self.active_generation.is_some()
    }

    fn begin_start(&mut self) -> u64 {
        self.next_generation += 1;
        let generation = self.next_generation;
        self.active_generation = Some(generation);
        self.starting = true;
        self.resolved_test_device = None;
        self.level = None;
        self.test_error = None;
        generation
    }

    fn cancel_test(&mut self) -> bool {
        let was_active = self.active_generation.take().is_some();
        self.starting = false;
        self.resolved_test_device = None;
        self.level = None;
        self.test_error = None;
        was_active
    }

    fn apply_monitor_event(&mut self, event: MonitorEvent) {
        match event {
            MonitorEvent::Started {
                generation,
                resolved_device,
            } => {
                if self.active_generation == Some(generation) {
                    self.starting = false;
                    self.resolved_test_device = Some(resolved_device);
                }
            }
            MonitorEvent::Level { generation, level } => {
                if self.active_generation == Some(generation) {
                    self.level = Some(level);
                }
            }
            MonitorEvent::Failed {
                generation,
                message,
            } => {
                if self.active_generation == Some(generation) {
                    self.active_generation = None;
                    self.starting = false;
                    self.resolved_test_device = None;
                    self.level = None;
                    self.test_error = Some(message);
                }
            }
            MonitorEvent::Stopped { generation } => {
                if self.active_generation == Some(generation) {
                    self.active_generation = None;
                    self.starting = false;
                    self.resolved_test_device = None;
                    self.level = None;
                }
            }
        }
    }

    fn apply_devices(&mut self, result: Result<DeviceCatalog, String>) {
        self.devices_requested = true;
        self.devices_refresh_in_flight = false;
        match result {
            Ok(catalog) => {
                self.default_device = catalog.default_device;
                self.devices = catalog.devices;
                self.devices_loaded = true;
                self.devices_error = None;
            }
            Err(error) => {
                self.devices_error = Some(error);
            }
        }
    }

    fn selected_label(&self) -> String {
        match &self.input_device {
            Some(name) => name.clone(),
            None => audio_input::system_default_label(self.default_device.as_deref()),
        }
    }

    fn selected_device_missing(&self) -> Option<&str> {
        let selected = self.input_device.as_deref()?;
        if !self.devices_loaded || self.devices_error.is_some() {
            return None;
        }
        (!audio_input::input_device_available(selected, &self.devices)).then_some(selected)
    }
}

enum ServerMessage {
    Discovered(DiscoveryReport),
    Tested {
        result: Result<HealthReport, String>,
    },
    StartFinished {
        result: Result<LocalServerState, String>,
        state: LocalServerState,
    },
    StopFinished {
        result: Result<LocalServerState, String>,
        state: LocalServerState,
    },
    Refreshed {
        state: LocalServerState,
        detached: bool,
    },
    Detached {
        state: LocalServerState,
    },
    LogTail {
        tail: Option<String>,
    },
}

enum ServerCommand {
    Detect {
        saved: Option<LocalServerProgram>,
        ctx: egui::Context,
    },
    Test {
        settings: LocalServerSettings,
        ctx: egui::Context,
    },
    Start {
        settings: LocalServerSettings,
        ctx: egui::Context,
    },
    Stop {
        ctx: egui::Context,
    },
    Refresh {
        settings: Option<LocalServerSettings>,
        ctx: egui::Context,
    },
    EnsureRunning {
        settings: LocalServerSettings,
        reply: Sender<ServerEnsureResult>,
        ctx: egui::Context,
    },
    StopManaged {
        reply: Option<Sender<Result<LocalServerState, String>>>,
        ctx: egui::Context,
    },
    DetachManaged {
        reply: Sender<Result<(), String>>,
        ctx: egui::Context,
    },
    Shutdown,
}

struct AppServerControl {
    tx: Sender<ServerCommand>,
    ctx: egui::Context,
    log_path: PathBuf,
}

fn worker_unavailable_result(log_path: &Path, message: &str) -> ServerEnsureResult {
    let message = message.to_owned();
    ServerEnsureResult {
        state: LocalServerState::Failed {
            message: message.clone(),
            log_path: Some(log_path.to_path_buf()),
        },
        result: Err(message),
    }
}

impl ServerControl for AppServerControl {
    fn ensure_running(&self, settings: &LocalServerSettings) -> ServerEnsureResult {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(ServerCommand::EnsureRunning {
                settings: settings.clone(),
                reply: reply_tx,
                ctx: self.ctx.clone(),
            })
            .is_err()
        {
            return worker_unavailable_result(
                &self.log_path,
                "Local server worker is unavailable.",
            );
        }
        match reply_rx.recv() {
            Ok(result) => result,
            Err(_) => worker_unavailable_result(
                &self.log_path,
                "Local server worker stopped before answering.",
            ),
        }
    }

    fn stop_managed(&self) -> Result<LocalServerState, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(ServerCommand::StopManaged {
                reply: Some(reply_tx),
                ctx: self.ctx.clone(),
            })
            .is_err()
        {
            return Err("Local server worker is unavailable.".into());
        }
        reply_rx
            .recv()
            .map_err(|_| "Local server worker stopped before answering.".to_owned())?
    }

    fn detach_managed(&self) -> Result<(), String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .tx
            .send(ServerCommand::DetachManaged {
                reply: reply_tx,
                ctx: self.ctx.clone(),
            })
            .is_err()
        {
            return Err("Local server worker is unavailable.".into());
        }
        reply_rx
            .recv()
            .map_err(|_| "Local server worker stopped before answering.".to_owned())?
    }

    fn log_path(&self) -> Option<PathBuf> {
        Some(self.log_path.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RestoredLiveSelection {
    live_kind: Option<LiveKind>,
    opencode_live_model: Option<String>,
    gemini_model: String,
    gemini_endpoint: String,
    openai_model: String,
    openai_endpoint: String,
    local_realtime_model: String,
    local_realtime_endpoint: String,
    local_stt_model: String,
    local_stt_endpoint: String,
    local_live_model: String,
    local_live_endpoint: String,
}

impl RestoredLiveSelection {
    fn from_saved(saved: &SavedLauncherState, local_server_endpoint: Option<&str>) -> Self {
        let mut restored = Self {
            live_kind: saved.live_kind,
            opencode_live_model: None,
            gemini_model: String::new(),
            gemini_endpoint: GEMINI_LIVE_DEFAULT_ENDPOINT.to_owned(),
            openai_model: String::new(),
            openai_endpoint: OPENAI_REALTIME_DEFAULT_ENDPOINT.to_owned(),
            local_realtime_model: String::new(),
            local_realtime_endpoint: LOCAL_REALTIME_DEFAULT_ENDPOINT.to_owned(),
            local_stt_model: String::new(),
            local_stt_endpoint: LOCAL_STT_DEFAULT_ENDPOINT.to_owned(),
            local_live_model: String::new(),
            local_live_endpoint: local_server_endpoint
                .unwrap_or(LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT)
                .to_owned(),
        };
        let model = saved.live_model.clone().unwrap_or_default();
        let endpoint = saved.live_endpoint.clone();
        match saved.live_kind {
            None | Some(LiveKind::None) => {}
            Some(LiveKind::OpenCodeLive) => {
                restored.opencode_live_model = saved.live_model.clone();
            }
            Some(LiveKind::GeminiLive) => {
                restored.gemini_model = model;
                if let Some(endpoint) = endpoint {
                    restored.gemini_endpoint = endpoint;
                }
            }
            Some(LiveKind::OpenAiRealtime) => {
                restored.openai_model = model;
                if let Some(endpoint) = endpoint {
                    restored.openai_endpoint = endpoint;
                }
            }
            Some(LiveKind::LocalRealtime) => {
                restored.local_realtime_model = model;
                if let Some(endpoint) = endpoint {
                    restored.local_realtime_endpoint = endpoint;
                }
            }
            Some(LiveKind::LocalStt) => {
                restored.local_stt_model = model;
                if let Some(endpoint) = endpoint {
                    restored.local_stt_endpoint = endpoint;
                }
            }
            Some(LiveKind::LocalLiveTranscription) => {
                restored.local_live_model = model;
                if local_server_endpoint.is_none()
                    && let Some(endpoint) = endpoint
                {
                    restored.local_live_endpoint = endpoint;
                }
            }
        }
        restored
    }
}

pub struct App {
    step: Step,
    api_key: String,
    show_key: bool,
    auth_available: bool,
    auth_error: Option<String>,
    validation: ValidationState,
    validation_generation: u64,
    validation_tx: Sender<ValidationMessage>,
    validation_rx: Receiver<ValidationMessage>,
    debounce_deadline: Option<Instant>,
    catalog: Option<Catalog>,
    desktop_selected: Option<usize>,
    saved_desktop: Option<DesktopSelection>,
    live_kind: Option<LiveKind>,
    opencode_live_model: Option<String>,
    saved_opencode_live_model: Option<String>,
    show_live_keys: bool,
    gemini_model: String,
    gemini_endpoint: String,
    gemini_key: String,
    openai_model: String,
    openai_endpoint: String,
    openai_key: String,
    local_realtime_model: String,
    local_realtime_endpoint: String,
    local_realtime_key: String,
    local_stt_model: String,
    local_stt_endpoint: String,
    local_stt_key: String,
    local_live_model: String,
    local_live_endpoint: String,
    local_live_key: String,
    launch_target: LaunchTarget,
    binary: Result<PathBuf, String>,
    paths: Result<ConfigPaths, String>,
    save_state: SaveState,
    save_tx: Sender<SaveMessage>,
    save_rx: Receiver<SaveMessage>,
    local_server: LocalServerPanel,
    local_server_log_path: PathBuf,
    server_tx: Sender<ServerMessage>,
    server_rx: Receiver<ServerMessage>,
    server_cmd_tx: Sender<ServerCommand>,
    server_worker: Option<std::thread::JoinHandle<()>>,
    server_cancel: Arc<AtomicBool>,
    microphone: MicrophonePanel,
    audio_monitor: Monitor,
    audio_devices_tx: Sender<Result<DeviceCatalog, String>>,
    audio_devices_rx: Receiver<Result<DeviceCatalog, String>>,
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

impl App {
    pub fn new() -> Self {
        let (validation_tx, validation_rx) = mpsc::channel();
        let (save_tx, save_rx) = mpsc::channel();
        let (server_tx, server_rx) = mpsc::channel();
        let (audio_devices_tx, audio_devices_rx) = mpsc::channel();
        let audio_monitor = Monitor::new();
        let auth_available = paths::opencode_auth_path()
            .map(|path| path.is_file())
            .unwrap_or(false);
        let paths_result = paths::default_paths();
        let mut load_error = None;
        let loaded_settings = match &paths_result {
            Ok(config_paths) => {
                match local_server::load_local_server_settings(&config_paths.state_file) {
                    Ok(settings) => settings,
                    Err(error) => {
                        load_error = Some(format!(
                            "Could not load saved local server settings: {error}"
                        ));
                        None
                    }
                }
            }
            Err(_) => None,
        };
        let mut local_server = loaded_settings
            .as_ref()
            .map(LocalServerPanel::from_settings)
            .unwrap_or_default();
        local_server.load_error = load_error;
        let initial_settings = loaded_settings.unwrap_or_default();
        let saved_launcher_state = match &paths_result {
            Ok(config_paths) => config::load_saved_launcher_state(&config_paths.state_file),
            Err(_) => SavedLauncherState::default(),
        };
        let local_server_endpoint = local_server.derived_endpoint().ok();
        let restored_live = RestoredLiveSelection::from_saved(
            &saved_launcher_state,
            local_server_endpoint.as_deref(),
        );
        let saved_input_device = saved_launcher_state.input_device.clone();
        let saved_desktop = saved_launcher_state.desktop;
        let saved_opencode_live_model =
            if saved_launcher_state.live_kind == Some(LiveKind::OpenCodeLive) {
                saved_launcher_state.live_model.clone()
            } else {
                None
            };
        let local_server_log_path =
            local_server::default_log_dir().join(local_server::LOCAL_SERVER_LOG_FILE);
        let server_cancel = Arc::new(AtomicBool::new(false));
        let (server_cmd_tx, server_worker) = spawn_local_server_worker(
            Some(initial_settings),
            server_tx.clone(),
            Arc::clone(&server_cancel),
        );
        Self {
            step: Step::Key,
            api_key: String::new(),
            show_key: false,
            auth_available,
            auth_error: None,
            validation: ValidationState::Idle,
            validation_generation: 0,
            validation_tx,
            validation_rx,
            debounce_deadline: None,
            catalog: None,
            desktop_selected: None,
            saved_desktop,
            live_kind: restored_live.live_kind,
            opencode_live_model: restored_live.opencode_live_model,
            saved_opencode_live_model,
            show_live_keys: false,
            gemini_model: restored_live.gemini_model,
            gemini_endpoint: restored_live.gemini_endpoint,
            gemini_key: String::new(),
            openai_model: restored_live.openai_model,
            openai_endpoint: restored_live.openai_endpoint,
            openai_key: String::new(),
            local_realtime_model: restored_live.local_realtime_model,
            local_realtime_endpoint: restored_live.local_realtime_endpoint,
            local_realtime_key: String::new(),
            local_stt_model: restored_live.local_stt_model,
            local_stt_endpoint: restored_live.local_stt_endpoint,
            local_stt_key: String::new(),
            local_live_model: restored_live.local_live_model,
            local_live_endpoint: restored_live.local_live_endpoint,
            local_live_key: String::new(),
            launch_target: LaunchTarget::ConsoleUi,
            binary: deskdive::locate_binary(),
            paths: paths_result,
            save_state: SaveState::Idle,
            save_tx,
            save_rx,
            local_server,
            local_server_log_path,
            server_tx,
            server_rx,
            server_cmd_tx,
            server_worker: Some(server_worker),
            server_cancel,
            microphone: MicrophonePanel::new(saved_input_device),
            audio_monitor,
            audio_devices_tx,
            audio_devices_rx,
        }
    }

    fn poll_workers(&mut self) {
        while let Ok(message) = self.validation_rx.try_recv() {
            let current_generation = match self.validation {
                ValidationState::Pending { generation } => Some(generation),
                _ => None,
            };
            if current_generation != Some(message.generation) {
                continue;
            }
            match message.result {
                Ok(catalog) => {
                    let previous_live_model = self.opencode_live_model.take();
                    let saved_live_model = self.saved_opencode_live_model.take();
                    let saved_desktop = self.saved_desktop.take();
                    let candidates: Vec<(&str, &str, bool)> = catalog
                        .desktop
                        .iter()
                        .map(|candidate| {
                            (
                                candidate.provider_id.as_str(),
                                candidate.model_id.as_str(),
                                candidate.recommended,
                            )
                        })
                        .collect();
                    self.desktop_selected =
                        resolve_desktop_index(saved_desktop.as_ref(), &candidates);
                    self.opencode_live_model =
                        previous_live_model.or(saved_live_model).filter(|model| {
                            catalog
                                .live
                                .iter()
                                .any(|candidate| &candidate.model_id == model)
                        });
                    self.catalog = Some(catalog);
                    self.validation = ValidationState::Valid;
                }
                Err(error) => {
                    self.catalog = None;
                    self.desktop_selected = None;
                    self.opencode_live_model = None;
                    self.validation = ValidationState::Failed(error);
                }
            }
        }
        while let Ok(message) = self.save_rx.try_recv() {
            if matches!(self.save_state, SaveState::Running) {
                self.save_state = match message.0 {
                    Ok(report) => SaveState::Done(Box::new(report)),
                    Err(error) => SaveState::Failed(error),
                };
            }
        }
        while let Ok(message) = self.server_rx.try_recv() {
            self.local_server.apply_message(message);
        }
        while let Ok(result) = self.audio_devices_rx.try_recv() {
            self.microphone.apply_devices(result);
        }
        while let Ok(event) = self.audio_monitor.try_recv() {
            self.microphone.apply_monitor_event(event);
        }
    }

    fn maybe_auto_validate(&mut self, ctx: &egui::Context) {
        if let Some(deadline) = self.debounce_deadline {
            let now = Instant::now();
            if now >= deadline {
                self.debounce_deadline = None;
                if matches!(self.validation, ValidationState::Idle)
                    && !self.api_key.trim().is_empty()
                {
                    self.spawn_validation(ctx);
                }
            } else {
                ctx.request_repaint_after(deadline.saturating_duration_since(now));
            }
        }
        if matches!(self.validation, ValidationState::Pending { .. })
            || matches!(self.save_state, SaveState::Running)
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn spawn_validation(&mut self, ctx: &egui::Context) {
        match catalog::validate_key_format(&self.api_key) {
            Err(error) => {
                self.validation = ValidationState::Failed(error);
                self.catalog = None;
                self.desktop_selected = None;
            }
            Ok(key) => {
                self.validation_generation += 1;
                let generation = self.validation_generation;
                self.validation = ValidationState::Pending { generation };
                self.debounce_deadline = None;
                let tx = self.validation_tx.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = catalog::fetch_catalog(&key);
                    drop(key);
                    let _ = tx.send(ValidationMessage { generation, result });
                    ctx.request_repaint();
                });
            }
        }
    }

    fn on_key_edited(&mut self) {
        self.validation = ValidationState::Idle;
        self.catalog = None;
        self.desktop_selected = None;
        self.opencode_live_model = None;
        self.auth_error = None;
        self.debounce_deadline = if self.api_key.trim().is_empty() {
            None
        } else {
            Some(Instant::now() + Duration::from_millis(500))
        };
    }

    fn desktop_selection(&self) -> Option<DesktopSelection> {
        let catalog = self.catalog.as_ref()?;
        let candidate = catalog.desktop.get(self.desktop_selected?)?;
        Some(DesktopSelection::new(
            candidate.provider_id.clone(),
            candidate.model_id.clone(),
        ))
    }

    fn live_kind_is_launchable(&self) -> bool {
        matches!(
            self.live_kind,
            Some(LiveKind::GeminiLive | LiveKind::OpenAiRealtime | LiveKind::LocalRealtime)
        )
    }

    fn build_live_source(&self) -> Result<LiveSource, Vec<String>> {
        let Some(kind) = self.live_kind else {
            return Err(vec![
                "Choose a live-talk source (including None) to continue.".into(),
            ]);
        };
        let mut errors = Vec::new();
        let source = match kind {
            LiveKind::None => LiveSource::None,
            LiveKind::OpenCodeLive => {
                let has_candidates = self
                    .catalog
                    .as_ref()
                    .is_some_and(|catalog| !catalog.live.is_empty());
                if !has_candidates {
                    errors.push(
                        "This key has no OpenCode hosted realtime models in the catalog.".into(),
                    );
                }
                match &self.opencode_live_model {
                    Some(model)
                        if self.catalog.as_ref().is_some_and(|catalog| {
                            catalog
                                .live
                                .iter()
                                .any(|candidate| &candidate.model_id == model)
                        }) =>
                    {
                        LiveSource::OpenCodeLive {
                            model: model.clone(),
                        }
                    }
                    _ => {
                        errors.push("Select an OpenCode live model.".into());
                        LiveSource::OpenCodeLive {
                            model: String::new(),
                        }
                    }
                }
            }
            LiveKind::GeminiLive => {
                let model = validate_or_push(
                    &mut errors,
                    "Gemini model",
                    config::validate_model_id(&self.gemini_model),
                );
                let endpoint = validate_or_push(
                    &mut errors,
                    "Gemini endpoint",
                    config::validate_endpoint(&self.gemini_endpoint, &["ws", "wss"]),
                );
                validate_key_or_push(&mut errors, "Gemini API key", &self.gemini_key);
                LiveSource::GeminiLive {
                    model: model.unwrap_or_default(),
                    endpoint: endpoint.unwrap_or_default(),
                }
            }
            LiveKind::OpenAiRealtime => {
                let model = validate_or_push(
                    &mut errors,
                    "OpenAI Realtime model",
                    config::validate_model_id(&self.openai_model),
                );
                let endpoint = validate_or_push(
                    &mut errors,
                    "OpenAI Realtime endpoint",
                    config::validate_endpoint(&self.openai_endpoint, &["ws", "wss"]),
                );
                validate_key_or_push(&mut errors, "OpenAI API key", &self.openai_key);
                LiveSource::OpenAiRealtime {
                    model: model.unwrap_or_default(),
                    endpoint: endpoint.unwrap_or_default(),
                }
            }
            LiveKind::LocalRealtime => {
                let model = validate_or_push(
                    &mut errors,
                    "Local realtime model",
                    config::validate_model_id(&self.local_realtime_model),
                );
                let endpoint = validate_or_push(
                    &mut errors,
                    "Local realtime endpoint",
                    config::validate_endpoint(&self.local_realtime_endpoint, &["ws", "wss"]),
                );
                let key = validate_optional_key_or_push(
                    &mut errors,
                    "Local realtime API key (optional)",
                    &self.local_realtime_key,
                );
                LiveSource::LocalRealtime {
                    model: model.unwrap_or_default(),
                    endpoint: endpoint.unwrap_or_default(),
                    has_api_key: key.is_some(),
                }
            }
            LiveKind::LocalStt => {
                let model = validate_or_push(
                    &mut errors,
                    "Local STT model",
                    config::validate_model_id(&self.local_stt_model),
                );
                let endpoint = validate_or_push(
                    &mut errors,
                    "Local STT endpoint",
                    config::validate_endpoint(&self.local_stt_endpoint, &["http", "https"]),
                );
                let key = validate_optional_key_or_push(
                    &mut errors,
                    "Local STT API key (optional)",
                    &self.local_stt_key,
                );
                LiveSource::LocalStt {
                    model: model.unwrap_or_default(),
                    endpoint: endpoint.unwrap_or_default(),
                    has_api_key: key.is_some(),
                }
            }
            LiveKind::LocalLiveTranscription => {
                let model = validate_or_push(
                    &mut errors,
                    "Local live transcription model",
                    config::validate_model_id(&self.local_live_model),
                );
                let endpoint = validate_or_push(
                    &mut errors,
                    "Local live transcription endpoint",
                    config::validate_endpoint(&self.local_live_endpoint, &["ws", "wss"]),
                );
                let key = validate_optional_key_or_push(
                    &mut errors,
                    "Local live transcription API key (optional)",
                    &self.local_live_key,
                );
                match self.local_server.build_settings() {
                    Ok(settings) => {
                        if let (Some(endpoint), Ok(server_endpoint)) =
                            (&endpoint, settings.endpoint())
                            && endpoint != &server_endpoint
                        {
                            errors.push(format!(
                                "Local live transcription endpoint must match the local server endpoint ({server_endpoint}) so DeskDive and the managed server use the same address."
                            ));
                        }
                    }
                    Err(error) => errors.push(format!("Local server: {error}")),
                }
                LiveSource::LocalLiveTranscription {
                    model: model.unwrap_or_default(),
                    endpoint: endpoint.unwrap_or_default(),
                    has_api_key: key.is_some(),
                }
            }
        };
        if errors.is_empty() {
            Ok(source)
        } else {
            Err(errors)
        }
    }

    fn collect_credentials(&self, live: &LiveSource) -> Result<Vec<CredentialInput>, String> {
        let mut credentials = vec![CredentialInput {
            name: config::OPENCODE_CREDENTIAL_NAME.into(),
            value: catalog::validate_key_format(&self.api_key)?,
        }];
        match live {
            LiveSource::None | LiveSource::OpenCodeLive { .. } => {}
            LiveSource::GeminiLive { .. } => credentials.push(CredentialInput {
                name: config::GEMINI_CREDENTIAL_NAME.into(),
                value: catalog::validate_key_format(&self.gemini_key)?,
            }),
            LiveSource::OpenAiRealtime { .. } => credentials.push(CredentialInput {
                name: config::OPENAI_REALTIME_CREDENTIAL_NAME.into(),
                value: catalog::validate_key_format(&self.openai_key)?,
            }),
            LiveSource::LocalRealtime { has_api_key, .. } => {
                if *has_api_key {
                    let key = catalog::normalize_optional_key(&self.local_realtime_key)?
                        .ok_or_else(|| "Enter the local realtime API key.".to_string())?;
                    credentials.push(CredentialInput {
                        name: config::LIVE_CREDENTIAL_NAME.into(),
                        value: key,
                    });
                }
            }
            LiveSource::LocalStt { has_api_key, .. } => {
                if *has_api_key {
                    let key = catalog::normalize_optional_key(&self.local_stt_key)?
                        .ok_or_else(|| "Enter the local STT API key.".to_string())?;
                    credentials.push(CredentialInput {
                        name: config::SPEECH_CREDENTIAL_NAME.into(),
                        value: key,
                    });
                }
            }
            LiveSource::LocalLiveTranscription { has_api_key, .. } => {
                if *has_api_key {
                    let key = catalog::normalize_optional_key(&self.local_live_key)?
                        .ok_or_else(|| "Enter the local live transcription API key.".to_string())?;
                    credentials.push(CredentialInput {
                        name: config::SPEECH_CREDENTIAL_NAME.into(),
                        value: key,
                    });
                }
            }
        }
        Ok(credentials)
    }

    fn start_save(&mut self, ctx: &egui::Context) {
        let paths = match &self.paths {
            Ok(paths) => paths.clone(),
            Err(error) => {
                self.save_state = SaveState::Failed(error.clone());
                return;
            }
        };
        let binary = match &self.binary {
            Ok(binary) => binary.clone(),
            Err(error) => {
                self.save_state = SaveState::Failed(error.clone());
                return;
            }
        };
        let desktop = match self.desktop_selection() {
            Some(desktop) if desktop.validate().is_ok() => desktop,
            _ => {
                self.save_state =
                    SaveState::Failed("Select a valid OpenCode desktop model.".into());
                return;
            }
        };
        let live = match self.build_live_source() {
            Ok(live) => live,
            Err(errors) => {
                self.save_state = SaveState::Failed(errors.join(" "));
                return;
            }
        };
        let credentials = match self.collect_credentials(&live) {
            Ok(credentials) => credentials,
            Err(error) => {
                self.save_state =
                    SaveState::Failed(format!("Could not prepare credentials: {error}"));
                return;
            }
        };
        let mut launch_target = self.launch_target;
        if launch_target == LaunchTarget::LiveTalk && !live.launch_supported() {
            launch_target = LaunchTarget::ConsoleUi;
        }
        let local_server = if matches!(live, LiveSource::LocalLiveTranscription { .. }) {
            match self.local_server.build_settings() {
                Ok(settings) => Some(settings),
                Err(error) => {
                    self.save_state = SaveState::Failed(format!("Local server: {error}"));
                    return;
                }
            }
        } else {
            None
        };
        let plan = SavePlan {
            desktop,
            live,
            credentials,
            launch_target,
        };
        let options = SaveOptions {
            local_server,
            input_device: self.microphone.input_device.clone(),
        };
        let runtime_server: Arc<dyn ServerControl> = Arc::new(AppServerControl {
            tx: self.server_cmd_tx.clone(),
            ctx: ctx.clone(),
            log_path: self.local_server_log_path.clone(),
        });
        let mut runtime = DeskDiveRuntime::new(runtime_server);
        self.save_state = SaveState::Running;
        let tx = self.save_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result =
                save::save_and_maybe_launch_with(&binary, &paths, &plan, &options, &mut runtime);
            let _ = tx.send(SaveMessage(result));
            ctx.request_repaint();
        });
    }

    fn render_key(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut request_validate = false;
        let mut load_auth = false;
        ui.label(
            egui::RichText::new("Step 1 — OpenCode API key")
                .strong()
                .size(18.0),
        );
        ui.add_space(4.0);
        ui.label(
            "Validate your OpenCode API key against the OpenCode Console catalog. \
             The key is never written into deskdive.toml; it is stored later through \
             DeskDive's private credential command.",
        );
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label("OpenCode API key");
            ui.checkbox(&mut self.show_key, "Show key");
            if self.auth_available && ui.button("Load from OpenCode login").clicked() {
                load_auth = true;
            }
        });
        let response = ui.add(
            egui::TextEdit::singleline(&mut self.api_key)
                .password(!self.show_key)
                .hint_text("Paste your OpenCode API key")
                .desired_width(f32::INFINITY),
        );
        if response.changed() {
            self.on_key_edited();
        }
        if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            request_validate = true;
        }
        if let Some(error) = &self.auth_error {
            let color = ui.visuals().error_fg_color;
            wrapped_label(ui, error, Some(color), false);
        }
        ui.add_space(6.0);
        let pending = matches!(self.validation, ValidationState::Pending { .. });
        ui.horizontal_wrapped(|ui| {
            let label = if pending { "Validating…" } else { "Validate key" };
            let can_validate = !pending && !self.api_key.trim().is_empty();
            if ui
                .add_enabled(can_validate, egui::Button::new(label))
                .clicked()
            {
                request_validate = true;
            }
            match &self.validation {
                ValidationState::Idle => {
                    let color = ui.visuals().weak_text_color();
                    ui.colored_label(
                        color,
                        "Paste a key; validation starts automatically after a short pause.",
                    );
                }
                ValidationState::Pending { .. } => {
                    ui.spinner();
                    ui.label("Checking the key and loading the OpenCode model catalog…");
                }
                ValidationState::Valid => {
                    let color = success_color(ui);
                    let summary = self.catalog.as_ref().map_or_else(
                        || "✓ Key valid".to_string(),
                        |catalog| {
                            format!(
                                "✓ Key valid — {} providers, {} models, {} desktop candidates, {} hosted realtime models.",
                                catalog.provider_count,
                                catalog.model_count,
                                catalog.desktop.len(),
                                catalog.live.len()
                            )
                        },
                    );
                    ui.colored_label(color, summary);
                }
                ValidationState::Failed(error) => {
                    let color = ui.visuals().error_fg_color;
                    ui.colored_label(color, format!("✗ {error}"));
                }
            }
        });
        if matches!(self.validation, ValidationState::Valid)
            && self
                .catalog
                .as_ref()
                .is_some_and(|catalog| catalog.desktop.is_empty())
        {
            let color = ui.visuals().warn_fg_color;
            wrapped_label(
                ui,
                "The key is valid, but no chat-completions model with image input was found for opencode-go or opencode.",
                Some(color),
                false,
            );
        }
        ui.add_space(12.0);
        ui.separator();
        ui.horizontal(|ui| {
            let can_continue = matches!(self.validation, ValidationState::Valid)
                && self
                    .catalog
                    .as_ref()
                    .is_some_and(|catalog| !catalog.desktop.is_empty());
            if ui
                .add_enabled(can_continue, egui::Button::new("Continue →"))
                .clicked()
            {
                self.step = Step::Models;
                self.save_state = SaveState::Idle;
            }
        });

        if request_validate && !pending {
            self.spawn_validation(ctx);
        }
        if load_auth {
            match catalog::load_key_from_auth_file() {
                Ok(key) => {
                    self.api_key = key;
                    self.show_key = false;
                    self.auth_error = None;
                    self.on_key_edited();
                    self.debounce_deadline = None;
                    self.spawn_validation(ctx);
                }
                Err(error) => self.auth_error = Some(error),
            }
        }
    }

    fn render_models(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(
            egui::RichText::new("Step 2 — Desktop model and live-talk source")
                .strong()
                .size(18.0),
        );
        ui.add_space(4.0);
        ui.label(
            "Choose the model that plans desktop work, then explicitly choose what powers live talk. \
             Saved choices are restored on startup; on a fresh profile no live source is preselected.",
        );
        ui.add_space(10.0);

        ui.group(|ui| {
            ui.label(egui::RichText::new("Desktop / agent model").strong());
            let Some(catalog) = &self.catalog else {
                let color = ui.visuals().error_fg_color;
                ui.colored_label(color, "Validate an OpenCode key first.");
                return;
            };
            if catalog.desktop.is_empty() {
                let color = ui.visuals().error_fg_color;
                ui.colored_label(color, "No eligible desktop models were found for this key.");
                return;
            }
            let selected_text = self
                .desktop_selected
                .and_then(|index| catalog.desktop.get(index))
                .map(|candidate| candidate.label())
                .unwrap_or_else(|| "Select a desktop model…".to_owned());
            let mut selected = self.desktop_selected;
            egui::ComboBox::from_id_salt("desktop_model_combo")
                .selected_text(selected_text)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (index, candidate) in catalog.desktop.iter().enumerate() {
                        ui.selectable_value(&mut selected, Some(index), candidate.label());
                    }
                });
            if selected != self.desktop_selected {
                self.desktop_selected = selected;
            }
            if let Some(candidate) = self
                .desktop_selected
                .and_then(|index| catalog.desktop.get(index))
            {
                ui.add_space(4.0);
                ui.label(format!("Display name: {}", candidate.display_name));
                ui.label(format!("Endpoint: {}", candidate.billing.endpoint()));
                ui.label(candidate.billing.note());
                ui.label("Credential: opencode_api_key (and OPENCODE_API_KEY env override)");
            }
        });

        ui.add_space(12.0);
        ui.group(|ui| {
            ui.label(egui::RichText::new("Live talk / voice source (choose one)").strong());
            if self.live_kind.is_none() {
                let color = ui.visuals().warn_fg_color;
                ui.colored_label(
                    color,
                    "Nothing is selected yet. Choose a live-talk source or None to continue.",
                );
            }
            ui.add_space(4.0);
            for kind in LiveKind::ALL {
                let selected = self.live_kind == Some(kind);
                if ui.radio(selected, kind.label()).clicked() && self.live_kind != Some(kind) {
                    self.stop_microphone_test(ctx);
                    self.live_kind = Some(kind);
                }
                let selected = self.live_kind == Some(kind);
                ui.indent(kind.key(), |ui| {
                    let weak = ui.visuals().weak_text_color();
                    wrapped_label(ui, kind.description(), Some(weak), false);
                    if selected {
                        ui.add_space(4.0);
                        self.render_live_fields(ui, ctx, kind);
                    }
                });
                ui.add_space(4.0);
            }
        });

        let live_result = self.build_live_source();
        if self.live_kind.is_some()
            && let Err(errors) = &live_result
        {
            let color = ui.visuals().error_fg_color;
            ui.add_space(6.0);
            for error in errors {
                wrapped_label(ui, &format!("• {error}"), Some(color), false);
            }
        }

        if microphone_section_visible(self.live_kind) {
            ui.add_space(12.0);
            self.render_microphone_panel(ui, ctx);
        }

        ui.add_space(12.0);
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("← Back").clicked() {
                self.step = Step::Key;
            }
            let desktop_ready = self.desktop_selection().is_some();
            let can_review = desktop_ready && live_result.is_ok();
            if ui
                .add_enabled(can_review, egui::Button::new("Review →"))
                .clicked()
            {
                if self.launch_target == LaunchTarget::LiveTalk && !self.live_kind_is_launchable() {
                    self.launch_target = LaunchTarget::ConsoleUi;
                }
                self.binary = deskdive::locate_binary();
                self.paths = paths::default_paths();
                self.save_state = SaveState::Idle;
                self.step = Step::Review;
            }
            if !can_review && self.live_kind.is_none() {
                ui.label("Choose a live-talk option first.");
            }
        });
    }

    fn render_live_fields(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, kind: LiveKind) {
        match kind {
            LiveKind::None => {}
            LiveKind::OpenCodeLive => {
                let Some(catalog) = &self.catalog else {
                    return;
                };
                if catalog.live.is_empty() {
                    let color = ui.visuals().error_fg_color;
                    ui.colored_label(
                        color,
                        "This OpenCode key has no hosted realtime models in the catalog.",
                    );
                } else {
                    ui.label("OpenCode live model (required):");
                    for candidate in &catalog.live {
                        let selected = self.opencode_live_model.as_deref()
                            == Some(candidate.model_id.as_str());
                        if ui
                            .radio(
                                selected,
                                format!(
                                    "{} — Console balance, not the Go allowance",
                                    candidate.label()
                                ),
                            )
                            .clicked()
                        {
                            self.opencode_live_model = Some(candidate.model_id.clone());
                        }
                    }
                }
                let color = ui.visuals().warn_fg_color;
                wrapped_label(
                    ui,
                    "DeskDive upstream does not implement the openai-live wire adapter yet. \
                     The launcher saves the intended deskdive-live.toml config, but live launch stays disabled.",
                    Some(color),
                    false,
                );
                ui.label("Credential: opencode_api_key (same OpenCode key)");
            }
            LiveKind::GeminiLive => {
                text_field(
                    ui,
                    "Gemini Live model (required)",
                    &mut self.gemini_model,
                    "e.g. gemini-4-live",
                );
                text_field(
                    ui,
                    "Gemini Live endpoint",
                    &mut self.gemini_endpoint,
                    "wss://generativelanguage.googleapis.com",
                );
                password_field(
                    ui,
                    "Gemini API key (required)",
                    &mut self.gemini_key,
                    self.show_live_keys,
                    "Google AI API key",
                );
                self.show_live_keys_checkbox(ui);
                ui.label("Stored as credential gemini_api_key (env override GEMINI_API_KEY).");
            }
            LiveKind::OpenAiRealtime => {
                text_field(
                    ui,
                    "OpenAI Realtime model (required)",
                    &mut self.openai_model,
                    "e.g. gpt-realtime",
                );
                text_field(
                    ui,
                    "OpenAI Realtime endpoint",
                    &mut self.openai_endpoint,
                    "wss://api.openai.com/v1/realtime",
                );
                password_field(
                    ui,
                    "OpenAI API key (required)",
                    &mut self.openai_key,
                    self.show_live_keys,
                    "OpenAI API key",
                );
                self.show_live_keys_checkbox(ui);
                ui.label(
                    "Stored as credential openai_realtime_api_key (env override OPENAI_API_KEY).",
                );
            }
            LiveKind::LocalRealtime => {
                text_field(
                    ui,
                    "Local realtime model (required)",
                    &mut self.local_realtime_model,
                    "model ID served by your realtime endpoint",
                );
                text_field(
                    ui,
                    "Local realtime endpoint (ws:// or wss://)",
                    &mut self.local_realtime_endpoint,
                    "ws://127.0.0.1:8000/v1/realtime",
                );
                password_field(
                    ui,
                    "Local realtime API key (optional)",
                    &mut self.local_realtime_key,
                    self.show_live_keys,
                    "Leave empty if the server is keyless",
                );
                self.show_live_keys_checkbox(ui);
                ui.label("Optional key is stored as credential live_api_key.");
            }
            LiveKind::LocalStt => {
                text_field(
                    ui,
                    "Local STT model (required)",
                    &mut self.local_stt_model,
                    "e.g. whisper-1",
                );
                text_field(
                    ui,
                    "Local STT endpoint (http:// or https://)",
                    &mut self.local_stt_endpoint,
                    "http://127.0.0.1:8080/v1",
                );
                password_field(
                    ui,
                    "Local STT API key (optional)",
                    &mut self.local_stt_key,
                    self.show_live_keys,
                    "Leave empty if the server is keyless",
                );
                self.show_live_keys_checkbox(ui);
                ui.label("Optional key is stored as credential speech_api_key.");
                let color = ui.visuals().warn_fg_color;
                wrapped_label(
                    ui,
                    "Voice input only: transcription feeds your OpenCode desktop model \
                     and DeskDive replies with text (upstream has no TTS output role).",
                    Some(color),
                    false,
                );
            }
            LiveKind::LocalLiveTranscription => {
                text_field(
                    ui,
                    "Local live transcription model (required)",
                    &mut self.local_live_model,
                    "e.g. whisper-1",
                );
                text_field(
                    ui,
                    "Local live transcription endpoint (ws:// or wss://)",
                    &mut self.local_live_endpoint,
                    "ws://127.0.0.1:8000/v1",
                );
                password_field(
                    ui,
                    "Local live transcription API key (optional)",
                    &mut self.local_live_key,
                    self.show_live_keys,
                    "Leave empty if the server is keyless",
                );
                self.show_live_keys_checkbox(ui);
                ui.label("Optional key is stored as credential speech_api_key.");
                let color = ui.visuals().warn_fg_color;
                wrapped_label(
                    ui,
                    "Streaming speech-to-text over WebSocket (for example WhisperLiveKit) feeds \
                     your OpenCode desktop model; DeskDive replies with text (upstream has no TTS output role). \
                     For WhisperLiveKit, start the server with --session-idle-timeout 0 so idle silence \
                     does not close the session.",
                    Some(color),
                    false,
                );
                ui.add_space(6.0);
                self.render_local_server_panel(ui, ctx);
            }
        }
    }

    fn render_microphone_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut new_selection = self.microphone.input_device.clone();
        let mut refresh_requested = false;
        let mut toggle_test = false;

        let panel = &self.microphone;
        ui.group(|ui| {
            ui.label(egui::RichText::new("Microphone").strong());
            wrapped_label(
                ui,
                "Records voice input for the selected live source. System default follows the OS default input device; a named device is passed to DeskDive launches as DESKDIVE_INPUT_DEVICE. The choice is saved to launcher state when you save.",
                None,
                false,
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Input device:");
                egui::ComboBox::from_id_salt("microphone_input_device")
                    .selected_text(panel.selected_label())
                    .width(320.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut new_selection,
                            None,
                            audio_input::system_default_label(panel.default_device.as_deref()),
                        );
                        for name in &panel.devices {
                            ui.selectable_value(&mut new_selection, Some(name.clone()), name);
                        }
                    });
                let refresh_label = if panel.devices_refresh_in_flight {
                    "Refreshing…"
                } else {
                    "Refresh"
                };
                if ui
                    .add_enabled(
                        !panel.devices_refresh_in_flight,
                        egui::Button::new(refresh_label),
                    )
                    .clicked()
                {
                    refresh_requested = true;
                }
                if panel.devices_refresh_in_flight {
                    ui.spinner();
                    ui.label("Scanning input devices…");
                }
            });
            if let Some(error) = &panel.devices_error {
                let color = ui.visuals().error_fg_color;
                wrapped_label(ui, error, Some(color), false);
            }
            if panel.devices_loaded
                && panel.devices_error.is_none()
                && panel.devices.is_empty()
                && panel.default_device.is_none()
            {
                let color = ui.visuals().warn_fg_color;
                wrapped_label(
                    ui,
                    "No input devices were detected. Connect or enable a microphone in the OS, then press Refresh.",
                    Some(color),
                    false,
                );
            }
            if let Some(missing) = panel.selected_device_missing() {
                let color = ui.visuals().warn_fg_color;
                wrapped_label(
                    ui,
                    &format!(
                        "Selected input device '{missing}' is not in the current list. Choose another device or System default; DeskDive will report an error if launched with a missing device."
                    ),
                    Some(color),
                    false,
                );
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                let testing = panel.is_testing();
                let button_label = if testing { "Stop test" } else { "Start test" };
                if ui.button(button_label).clicked() {
                    toggle_test = true;
                }
                if panel.starting {
                    ui.spinner();
                    ui.label("Opening microphone…");
                } else if testing {
                    if let Some(device) = &panel.resolved_test_device {
                        ui.label(format!("Testing: {device}"));
                    }
                } else {
                    let weak = ui.visuals().weak_text_color();
                    ui.colored_label(weak, "Not testing");
                }
            });
            if let Some(level) = panel.level {
                let status = level.status();
                let status_color = level_status_color(ui, status);
                ui.horizontal_wrapped(|ui| {
                    ui.label("Status:");
                    ui.colored_label(status_color, status.label());
                    ui.label(format!("RMS {:.1} dBFS", level.rms_dbfs));
                    ui.label(format!("Peak {:.1} dBFS", level.peak_dbfs));
                });
                let _ = ui.add(
                    egui::ProgressBar::new(level.meter_fraction())
                        .desired_width(320.0)
                        .fill(status_color),
                );
            } else if panel.is_testing() && !panel.starting {
                let weak = ui.visuals().weak_text_color();
                ui.colored_label(weak, "Waiting for input audio…");
            }
            if let Some(error) = &panel.test_error {
                let color = ui.visuals().error_fg_color;
                wrapped_label(
                    ui,
                    &format!("Microphone test failed: {error}"),
                    Some(color),
                    false,
                );
            }
            ui.add_space(4.0);
            let weak = ui.visuals().weak_text_color();
            wrapped_label(
                ui,
                "Levels: No signal (peak < -60 dBFS), Quiet (RMS < -35 dBFS), Good (RMS ≥ -35 dBFS), Clipping (peak ≥ -1 dBFS). The bar shows RMS from -60 to 0 dBFS. The test stream stops when you stop it, change the device, leave step 2, or close the launcher.",
                Some(weak),
                false,
            );
            wrapped_label(
                ui,
                "Daemon start passes the microphone only when starting a new daemon; an already-running daemon keeps its previous input device until restarted.",
                Some(weak),
                false,
            );
        });

        if new_selection != self.microphone.input_device {
            self.stop_microphone_test(ctx);
            self.microphone.input_device = new_selection;
        }
        if refresh_requested {
            self.request_microphone_devices(ctx);
        }
        if toggle_test {
            if self.microphone.is_testing() {
                self.stop_microphone_test(ctx);
            } else {
                self.start_microphone_test(ctx);
            }
        }
    }

    fn request_microphone_devices(&mut self, ctx: &egui::Context) {
        if self.microphone.devices_refresh_in_flight {
            return;
        }
        self.microphone.devices_requested = true;
        self.microphone.devices_refresh_in_flight = true;
        let tx = self.audio_devices_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = audio_input::enumerate_input_devices();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn start_microphone_test(&mut self, ctx: &egui::Context) {
        let generation = self.microphone.begin_start();
        let device = self.microphone.input_device.clone();
        if let Err(error) = self.audio_monitor.start(generation, device) {
            self.microphone.apply_monitor_event(MonitorEvent::Failed {
                generation,
                message: error,
            });
        }
        ctx.request_repaint();
    }

    fn stop_microphone_test(&mut self, ctx: &egui::Context) {
        if self.microphone.cancel_test() {
            let _ = self.audio_monitor.stop();
        }
        ctx.request_repaint();
    }

    fn render_local_server_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let mut edited = false;
        let mut endpoint_source_edited = false;
        let mut action = None;

        ui.group(|ui| {
            ui.label(egui::RichText::new("Local WhisperLiveKit server").strong());
            wrapped_label(
                ui,
                "The launcher can test, start, and stop a local WLK process for this endpoint. \
                 Server settings live in launcher state (no secrets).",
                None,
                false,
            );
            if let Some(error) = &self.local_server.load_error {
                let color = ui.visuals().error_fg_color;
                wrapped_label(ui, error, Some(color), false);
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Status:");
                let color = server_status_color(ui, self.local_server.status);
                ui.colored_label(color, self.local_server.status.label());
                if let Some(pending) = self.local_server.pending {
                    ui.spinner();
                    ui.label(pending.label());
                }
            });
            if let Some(detail) = &self.local_server.detail {
                let weak = ui.visuals().weak_text_color();
                wrapped_label(ui, detail, Some(weak), false);
            }
            if let Some(note) = &self.local_server.detached_note {
                let color = ui.visuals().warn_fg_color;
                wrapped_label(ui, note, Some(color), false);
            }
            if let Some(error) = &self.local_server.last_error {
                let color = ui.visuals().error_fg_color;
                wrapped_label(ui, &format!("Last error: {error}"), Some(color), false);
            }

            ui.add_space(4.0);
            let mut kind = self.local_server.program_kind;
            let pending = self.local_server.pending;
            ui.horizontal_wrapped(|ui| {
                ui.label("Program type:");
                ui.radio_value(&mut kind, ProgramKind::Wlk, "WLK executable");
                ui.radio_value(&mut kind, ProgramKind::Python, "Python program");
                if ui
                    .add_enabled(pending.is_none(), egui::Button::new("Auto-detect"))
                    .clicked()
                {
                    action = Some(PanelAction::Detect);
                }
            });
            if kind != self.local_server.program_kind {
                self.local_server.program_kind = kind;
                edited = true;
            }
            let path_label = match self.local_server.program_kind {
                ProgramKind::Wlk => "WLK program path",
                ProgramKind::Python => "Python executable",
            };
            let path_hint = match self.local_server.program_kind {
                ProgramKind::Wlk => "wlk or full path to wlk.exe",
                ProgramKind::Python => "python.exe or interpreter on PATH",
            };
            if text_field_changed(ui, path_label, &mut self.local_server.program, path_hint) {
                edited = true;
            }
            if self.local_server.program_kind == ProgramKind::Python
                && text_field_changed(
                    ui,
                    "Python prefix arguments",
                    &mut self.local_server.python_args,
                    "-m whisperlivekit",
                )
            {
                edited = true;
            }
            if text_field_changed(
                ui,
                "Backend",
                &mut self.local_server.backend,
                local_server::DEFAULT_BACKEND,
            ) {
                edited = true;
            }
            if text_field_changed(
                ui,
                "Backend policy",
                &mut self.local_server.backend_policy,
                local_server::DEFAULT_BACKEND_POLICY,
            ) {
                edited = true;
            }
            if text_field_changed(
                ui,
                "Model",
                &mut self.local_server.model,
                local_server::DEFAULT_MODEL,
            ) {
                edited = true;
            }
            if text_field_changed(
                ui,
                "Language",
                &mut self.local_server.language,
                local_server::DEFAULT_LANGUAGE,
            ) {
                edited = true;
            }
            if text_field_changed(
                ui,
                "Host",
                &mut self.local_server.host,
                local_server::DEFAULT_HOST,
            ) {
                edited = true;
                endpoint_source_edited = true;
            }
            if text_field_changed(ui, "Port", &mut self.local_server.port, "8000") {
                edited = true;
                endpoint_source_edited = true;
            }

            match self.local_server.derived_urls() {
                Ok((endpoint, health)) => {
                    ui.label(format!("Derived endpoint: {endpoint}"));
                    ui.label(format!("Derived health URL: {health}"));
                }
                Err(error) => {
                    let color = ui.visuals().error_fg_color;
                    wrapped_label(
                        ui,
                        &format!("Derived endpoint/health unavailable: {error}"),
                        Some(color),
                        false,
                    );
                }
            }

            if text_field_changed(
                ui,
                "Extra arguments (optional)",
                &mut self.local_server.extra_args,
                "--vac --no-vad",
            ) {
                edited = true;
            }
            if multiline_field_changed(
                ui,
                "Environment overrides (optional, KEY=VALUE per line; no secrets)",
                &mut self.local_server.env,
                "CUDA_VISIBLE_DEVICES=-1",
            ) {
                edited = true;
            }

            let settings_result = self.local_server.build_settings();
            if let Err(error) = &settings_result {
                let color = ui.visuals().error_fg_color;
                wrapped_label(
                    ui,
                    &format!("Invalid local server settings: {error}"),
                    Some(color),
                    false,
                );
            }
            match &settings_result {
                Ok(settings) => match command_preview(settings) {
                    Ok(preview) => {
                        ui.label("Command preview");
                        ui.add(egui::Label::new(egui::RichText::new(preview).monospace()).wrap());
                    }
                    Err(error) => {
                        let color = ui.visuals().error_fg_color;
                        wrapped_label(
                            ui,
                            &format!("Command preview unavailable: {error}"),
                            Some(color),
                            false,
                        );
                    }
                },
                Err(_) => {
                    let weak = ui.visuals().weak_text_color();
                    ui.colored_label(
                        weak,
                        "Command preview unavailable until settings are valid.",
                    );
                }
            }

            ui.add_space(4.0);
            let settings_valid = settings_result.is_ok();
            let status = self.local_server.status;
            let can_test = pending.is_none() && settings_valid;
            let can_start = pending.is_none()
                && settings_valid
                && !matches!(status, ServerStatus::Starting | ServerStatus::Running);
            let can_stop =
                pending.is_none() && matches!(status, ServerStatus::Running | ServerStatus::Failed);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(can_test, egui::Button::new("Test"))
                    .clicked()
                {
                    action = Some(PanelAction::Test);
                }
                let start_label = if pending == Some(ServerOperation::Start) {
                    "Starting…"
                } else {
                    "Start"
                };
                if ui
                    .add_enabled(can_start, egui::Button::new(start_label))
                    .clicked()
                {
                    action = Some(PanelAction::Start);
                }
                let stop_label = if pending == Some(ServerOperation::Stop) {
                    "Stopping…"
                } else {
                    "Stop"
                };
                if ui
                    .add_enabled(can_stop, egui::Button::new(stop_label))
                    .clicked()
                {
                    action = Some(PanelAction::Stop);
                }
                if ui
                    .add_enabled(
                        !self.local_server.log_refresh_in_flight,
                        egui::Button::new("Refresh log"),
                    )
                    .clicked()
                {
                    action = Some(PanelAction::RefreshLog);
                }
                if self.local_server.log_refresh_in_flight {
                    ui.spinner();
                    ui.label("Reading log…");
                }
            });

            if let Some(error) = &self.local_server.detect_error {
                let color = ui.visuals().error_fg_color;
                wrapped_label(ui, error, Some(color), false);
            }
            if let Some(notice) = &self.local_server.detect_notice {
                let color = success_color(ui);
                wrapped_label(ui, &format!("Detected: {notice}"), Some(color), false);
            }

            ui.add_space(4.0);
            ui.label(egui::RichText::new("Server log tail").strong());
            match &self.local_server.log_tail {
                Some(tail) if !tail.trim().is_empty() => {
                    egui::ScrollArea::vertical()
                        .max_height(140.0)
                        .id_salt("local_server_log_tail")
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(tail).monospace()).wrap());
                        });
                }
                _ => {
                    let weak = ui.visuals().weak_text_color();
                    ui.colored_label(weak, "No log output yet.");
                }
            }
        });

        if edited {
            self.local_server.on_edited();
            if endpoint_source_edited {
                self.sync_local_endpoint_from_server();
            }
        }
        match action {
            Some(PanelAction::Detect) => self.detect_local_server(ctx),
            Some(PanelAction::Test) => self.test_local_server(ctx),
            Some(PanelAction::Start) => self.start_local_server(ctx),
            Some(PanelAction::Stop) => self.stop_local_server(ctx),
            Some(PanelAction::RefreshLog) => self.request_log_tail(ctx),
            None => {}
        }
    }

    fn detect_local_server(&mut self, ctx: &egui::Context) {
        if self.local_server.pending.is_some() {
            return;
        }
        let saved = match self.local_server.current_program() {
            Ok(program) => Some(program),
            Err(error) => {
                self.local_server.detect_notice = None;
                self.local_server.detect_error = Some(error);
                return;
            }
        };
        self.local_server.detect_notice = None;
        self.local_server.detect_error = None;
        self.local_server.pending = Some(ServerOperation::Detect);
        if self
            .server_cmd_tx
            .send(ServerCommand::Detect {
                saved,
                ctx: ctx.clone(),
            })
            .is_err()
        {
            self.local_server.pending = None;
            self.local_server.detect_error = Some("Local server worker is unavailable.".to_owned());
        }
        ctx.request_repaint();
    }

    fn test_local_server(&mut self, ctx: &egui::Context) {
        if self.local_server.pending.is_some() {
            return;
        }
        let settings = match self.local_server.build_settings() {
            Ok(settings) => settings,
            Err(error) => {
                self.local_server.status = ServerStatus::NotConfigured;
                self.local_server.last_error = Some(error);
                return;
            }
        };
        self.local_server.pending = Some(ServerOperation::Test);
        if self
            .server_cmd_tx
            .send(ServerCommand::Test {
                settings,
                ctx: ctx.clone(),
            })
            .is_err()
        {
            self.local_server.pending = None;
            self.local_server.status = ServerStatus::Failed;
            self.local_server.last_error = Some("Local server worker is unavailable.".to_owned());
        }
        ctx.request_repaint();
    }

    fn start_local_server(&mut self, ctx: &egui::Context) {
        if self.local_server.pending.is_some() {
            return;
        }
        let settings = match self.local_server.build_settings() {
            Ok(settings) => settings,
            Err(error) => {
                self.local_server.status = ServerStatus::NotConfigured;
                self.local_server.last_error = Some(error);
                return;
            }
        };
        self.local_server.pending = Some(ServerOperation::Start);
        self.local_server.status = ServerStatus::Starting;
        self.local_server.detail = Some("Starting local server and waiting for health…".to_owned());
        self.local_server.last_error = None;
        self.local_server.log_tail = None;
        self.local_server.log_refresh_pending = true;
        self.local_server.next_status_refresh_at =
            Instant::now() + LOCAL_SERVER_STATUS_REFRESH_INTERVAL;
        if self
            .server_cmd_tx
            .send(ServerCommand::Start {
                settings,
                ctx: ctx.clone(),
            })
            .is_err()
        {
            self.local_server.pending = None;
            self.local_server.status = ServerStatus::Failed;
            self.local_server.detail = None;
            self.local_server.last_error = Some("Local server worker is unavailable.".to_owned());
        }
        ctx.request_repaint();
    }

    fn stop_local_server(&mut self, ctx: &egui::Context) {
        if self.local_server.pending.is_some() {
            return;
        }
        self.local_server.pending = Some(ServerOperation::Stop);
        if matches!(self.local_server.status, ServerStatus::Running) {
            self.local_server.detail = Some("Stopping local server…".to_owned());
        }
        if self
            .server_cmd_tx
            .send(ServerCommand::Stop { ctx: ctx.clone() })
            .is_err()
        {
            self.local_server.pending = None;
            self.local_server.status = ServerStatus::Failed;
            self.local_server.detail = None;
            self.local_server.last_error = Some("Local server worker is unavailable.".to_owned());
        }
        ctx.request_repaint();
    }

    fn request_log_tail(&mut self, ctx: &egui::Context) {
        if self.local_server.log_refresh_in_flight {
            return;
        }
        self.local_server.log_refresh_in_flight = true;
        let tx = self.server_tx.clone();
        let path = self.local_server_log_path.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let tail = read_log_tail_file(&path, LOG_TAIL_MAX_BYTES);
            let _ = tx.send(ServerMessage::LogTail { tail });
            ctx.request_repaint();
        });
    }

    fn poll_local_server(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let mut request_log = false;
        let mut request_refresh = false;
        let mut settings_for_refresh = None;
        {
            let panel = &mut self.local_server;
            let periodic_log =
                matches!(panel.status, ServerStatus::Starting | ServerStatus::Running)
                    && now >= panel.next_log_refresh_at;
            if (panel.log_refresh_pending || periodic_log) && !panel.log_refresh_in_flight {
                panel.log_refresh_pending = false;
                panel.next_log_refresh_at = now + LOCAL_SERVER_LOG_REFRESH_INTERVAL;
                request_log = true;
            }
            if panel.status == ServerStatus::Running
                && panel.pending.is_none()
                && !panel.status_refresh_in_flight
                && now >= panel.next_status_refresh_at
            {
                panel.next_status_refresh_at = now + LOCAL_SERVER_STATUS_REFRESH_INTERVAL;
                settings_for_refresh = panel.build_settings().ok();
                request_refresh = true;
            }
        }
        if request_log {
            self.request_log_tail(ctx);
        }
        if request_refresh {
            self.local_server.status_refresh_in_flight = true;
            if self
                .server_cmd_tx
                .send(ServerCommand::Refresh {
                    settings: settings_for_refresh,
                    ctx: ctx.clone(),
                })
                .is_err()
            {
                self.local_server.status_refresh_in_flight = false;
            }
        }
        let panel = &self.local_server;
        if panel.pending.is_some()
            || panel.status_refresh_in_flight
            || panel.log_refresh_in_flight
            || panel.log_refresh_pending
        {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if matches!(panel.status, ServerStatus::Starting | ServerStatus::Running) {
            let now = Instant::now();
            let mut next = panel.next_log_refresh_at;
            if panel.status == ServerStatus::Running
                && panel.pending.is_none()
                && !panel.status_refresh_in_flight
            {
                next = next.min(panel.next_status_refresh_at);
            }
            ctx.request_repaint_after(next.saturating_duration_since(now));
        }
    }

    fn sync_local_endpoint_from_server(&mut self) {
        if let Ok(endpoint) = self.local_server.derived_endpoint() {
            self.local_live_endpoint = endpoint;
        }
    }

    fn show_live_keys_checkbox(&mut self, ui: &mut egui::Ui) {
        ui.checkbox(&mut self.show_live_keys, "Show live API keys");
    }

    fn render_review(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.label(
            egui::RichText::new("Step 3 — Review, save and launch")
                .strong()
                .size(18.0),
        );
        ui.add_space(6.0);

        let desktop = match (self.desktop_selection(), self.build_live_source()) {
            (Some(desktop), Ok(live)) => (desktop, live),
            _ => {
                let color = ui.visuals().error_fg_color;
                wrapped_label(
                    ui,
                    "The desktop model or live-talk selection is incomplete. Go back and finish step 2.",
                    Some(color),
                    false,
                );
                if ui.button("← Back").clicked() {
                    self.step = Step::Models;
                }
                return;
            }
        };
        let (desktop, live) = desktop;
        let credential_names: Vec<String> = match self.collect_credentials(&live) {
            Ok(credentials) => credentials
                .into_iter()
                .map(|credential| credential.name)
                .collect(),
            Err(error) => vec![format!("(unavailable: {error})")],
        };
        if self.launch_target == LaunchTarget::LiveTalk && !live.launch_supported() {
            self.launch_target = LaunchTarget::ConsoleUi;
        }

        ui.group(|ui| {
            ui.label(egui::RichText::new("Selection").strong());
            ui.label("OpenCode API key: validated ✓ (stored as credential opencode_api_key)");
            let billing = desktop
                .billing()
                .map(|source| source.label())
                .unwrap_or("unsupported");
            ui.label(format!(
                "Desktop model: {}/{} — {billing}",
                desktop.provider_id, desktop.model
            ));
            if let Ok(endpoint) = desktop.endpoint() {
                ui.label(format!("Desktop endpoint: {endpoint}"));
            }
            if let Ok(billing) = desktop.billing() {
                ui.label(billing.note());
            }
            ui.separator();
            ui.label(format!("Live talk source: {}", live.label()));
            if let Some(model) = live.model() {
                ui.label(format!("Live model: {model}"));
            }
            if let Some(endpoint) = live.endpoint() {
                ui.label(format!("Live endpoint: {endpoint}"));
            }
            if let Some(note) = live.note() {
                let color = ui.visuals().warn_fg_color;
                wrapped_label(ui, note, Some(color), false);
            }
            if let Some(name) = live.extra_credential_name() {
                ui.label(format!("Extra credential: {name}"));
            } else if matches!(live, LiveSource::OpenCodeLive { .. }) {
                ui.label("Credential: reuses opencode_api_key");
            }
            if microphone_section_visible(self.live_kind) {
                let device_line = match &self.microphone.input_device {
                    Some(name) => {
                        format!("Input device: {name} (DESKDIVE_INPUT_DEVICE={name})")
                    }
                    None => match &self.microphone.default_device {
                        Some(default) => format!(
                            "Input device: System default ({default}; DESKDIVE_INPUT_DEVICE removed)"
                        ),
                        None => {
                            "Input device: System default (DESKDIVE_INPUT_DEVICE removed)"
                                .to_owned()
                        }
                    },
                };
                ui.label(device_line);
            }
        });

        ui.add_space(8.0);
        ui.group(|ui| {
            ui.label(egui::RichText::new("Files and credentials").strong());
            match &self.paths {
                Ok(paths) => {
                    ui.label(format!("Desktop config: {}", paths.desktop_config.display()));
                    if live.writes_live_config() {
                        ui.label(format!(
                            "Live config: {}",
                            paths.live_config.display()
                        ));
                    } else if matches!(
                        live,
                        LiveSource::LocalStt { .. } | LiveSource::LocalLiveTranscription { .. }
                    ) {
                        ui.label(
                            "Live talk: written into deskdive.toml as the speech route (no separate live file).",
                        );
                    } else {
                        ui.label(
                            "Live config: not written (None selected; stale launcher-generated live file is backed up and removed if present).",
                        );
                    }
                    ui.label(format!(
                        "Launcher state: {} (no secrets)",
                        paths.state_file.display()
                    ));
                }
                Err(error) => {
                    let color = ui.visuals().error_fg_color;
                    wrapped_label(
                        ui,
                        &format!("Could not resolve config paths: {error}"),
                        Some(color),
                        false,
                    );
                }
            }
            ui.label(format!(
                "Will store via `deskdive credential set <name> --stdin`: {}",
                credential_names.join(", ")
            ));
            ui.label("Existing config files are backed up before replacement; writes are atomic.");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                match &self.binary {
                    Ok(path) => {
                        let color = success_color(ui);
                        ui.colored_label(color, format!("DeskDive binary: {}", path.display()));
                    }
                    Err(error) => {
                        let color = ui.visuals().error_fg_color;
                        ui.colored_label(color, error);
                    }
                }
                if ui.button("Re-scan binary").clicked() {
                    self.binary = deskdive::locate_binary();
                }
            });
        });

        ui.add_space(8.0);
        ui.group(|ui| {
            ui.label(egui::RichText::new("Launch target").strong());
            for target in LaunchTarget::ALL {
                let enabled = target != LaunchTarget::LiveTalk || live.launch_supported();
                if enabled {
                    ui.radio_value(&mut self.launch_target, target, target.label());
                } else {
                    ui.add_enabled(
                        false,
                        egui::RadioButton::new(self.launch_target == target, target.label()),
                    );
                }
                ui.indent(target.key(), |ui| {
                    let weak = ui.visuals().weak_text_color();
                    wrapped_label(ui, target.description(), Some(weak), false);
                    if target == LaunchTarget::LiveTalk && !live.launch_supported() {
                        let color = ui.visuals().warn_fg_color;
                        wrapped_label(ui, &live_talk_disabled_reason(&live), Some(color), false);
                    }
                });
                if target != LaunchTarget::SaveOnly {
                    ui.add_space(2.0);
                }
            }
            if self.launch_target == LaunchTarget::DaemonStart
                && microphone_section_visible(self.live_kind)
            {
                let color = ui.visuals().warn_fg_color;
                wrapped_label(
                    ui,
                    "Daemon start passes the selected microphone only to a newly started daemon; an already-running daemon keeps its previous input device until restarted.",
                    Some(color),
                    false,
                );
            }
        });

        if matches!(live, LiveSource::LocalLiveTranscription { .. }) {
            let plan = LocalServerPlan::for_target(&live, self.launch_target);
            ui.add_space(8.0);
            ui.group(|ui| {
                ui.label(egui::RichText::new("Local server").strong());
                ui.label(format!("Plan: {}", plan.label()));
                let endpoint = live.endpoint().unwrap_or("the configured endpoint");
                let explanation = match plan {
                    LocalServerPlan::NotRequired => String::new(),
                    LocalServerPlan::SaveOnly => {
                        "Save settings only: the local server will not be started.".to_owned()
                    }
                    LocalServerPlan::EnsureInteractive => format!(
                        "Before launch the launcher will reuse a healthy server at {endpoint} or start managed WLK with the saved settings. A launcher-managed server stops when DeskDive exits or when the launcher closes; an externally started server is never stopped."
                    ),
                    LocalServerPlan::EnsureDaemonDetached => format!(
                        "Before launch the launcher will reuse a healthy server at {endpoint} or start managed WLK with the saved settings, then start the daemon. A launcher-managed server stays running after the launcher exits (detached); Stop in the local server panel still stops it while the launcher is open. An externally started server is never stopped."
                    ),
                };
                let weak = ui.visuals().weak_text_color();
                wrapped_label(ui, &explanation, Some(weak), false);
                ui.label(format!(
                    "Current server status: {}",
                    self.local_server.status.label()
                ));
                if let Some(detail) = &self.local_server.detail {
                    wrapped_label(ui, detail, Some(weak), false);
                }
                if let Some(error) = &self.local_server.last_error {
                    let color = ui.visuals().error_fg_color;
                    wrapped_label(ui, &format!("Last server error: {error}"), Some(color), false);
                }
                if let Some(note) = &self.local_server.detached_note {
                    let color = ui.visuals().warn_fg_color;
                    wrapped_label(ui, note, Some(color), false);
                }
                ui.label(format!(
                    "Server log: {}",
                    self.local_server_log_path.display()
                ));
            });
        }

        ui.add_space(10.0);
        ui.separator();
        let running = matches!(self.save_state, SaveState::Running);
        let mut start_save = false;
        let mut go_back = false;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!running, egui::Button::new("← Back"))
                .clicked()
            {
                go_back = true;
            }
            let binary_ready = self.binary.is_ok() && self.paths.is_ok();
            let label = if self.launch_target == LaunchTarget::SaveOnly {
                "Save configuration"
            } else {
                "Save & launch"
            };
            if ui
                .add_enabled(!running && binary_ready, egui::Button::new(label))
                .clicked()
            {
                start_save = true;
            }
            if running {
                ui.spinner();
                ui.label("Saving credentials and configuration…");
            }
        });
        if !running && self.binary.is_err() {
            let color = ui.visuals().warn_fg_color;
            wrapped_label(
                ui,
                "Saving requires DeskDive so credentials can be stored through its CLI. Set DESKDIVE_BIN or install deskdive next to the launcher, then press Re-scan binary.",
                Some(color),
                false,
            );
        }

        match &self.save_state {
            SaveState::Idle | SaveState::Running => {}
            SaveState::Failed(error) => {
                ui.add_space(8.0);
                let color = ui.visuals().error_fg_color;
                wrapped_label(ui, &format!("Save failed: {error}"), Some(color), true);
            }
            SaveState::Done(report) => {
                ui.add_space(8.0);
                render_save_report(ui, report);
            }
        }

        if start_save {
            self.start_save(ctx);
        }
        if go_back {
            self.step = Step::Models;
            self.save_state = SaveState::Idle;
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_workers();
        self.maybe_auto_validate(ctx);
        self.poll_local_server(ctx);
        if !self.microphone.devices_requested {
            self.request_microphone_devices(ctx);
        }
        let microphone_visible =
            self.step == Step::Models && microphone_section_visible(self.live_kind);
        if !microphone_visible && self.microphone.is_testing() {
            self.stop_microphone_test(ctx);
        }
        if self.microphone.is_testing() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.heading("DeskDive + OpenCode");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let badge =
                                format!("Step {} of 3 · {}", self.step.number(), self.step.title());
                            ui.label(egui::RichText::new(badge).strong());
                        });
                    });
                    ui.separator();
                    ui.add_space(4.0);
                    match self.step {
                        Step::Key => self.render_key(ui, &ctx),
                        Step::Models => self.render_models(ui, &ctx),
                        Step::Review => self.render_review(ui, &ctx),
                    }
                    ui.add_space(12.0);
                });
        });
    }
}

impl LocalServerPanel {
    fn from_settings(settings: &LocalServerSettings) -> Self {
        let (program_kind, program, python_args) = match &settings.program {
            LocalServerProgram::Wlk { path } => (
                ProgramKind::Wlk,
                path.clone(),
                join_args(&["-m".to_owned(), "whisperlivekit".to_owned()]),
            ),
            LocalServerProgram::Python { python, args } => {
                (ProgramKind::Python, python.clone(), join_args(args))
            }
        };
        let now = Instant::now();
        Self {
            program_kind,
            program,
            python_args,
            backend: settings.backend.clone(),
            backend_policy: settings.backend_policy.clone(),
            model: settings.model.clone(),
            language: settings.language.clone(),
            host: settings.host.clone(),
            port: settings.port.to_string(),
            extra_args: join_args(&settings.extra_args),
            env: format_env_lines(&settings.env),
            status: ServerStatus::Stopped,
            detail: None,
            last_error: None,
            log_tail: None,
            detect_notice: None,
            detect_error: None,
            load_error: None,
            detached_note: None,
            pending: None,
            status_refresh_in_flight: false,
            log_refresh_in_flight: false,
            log_refresh_pending: false,
            next_status_refresh_at: now,
            next_log_refresh_at: now,
        }
    }

    fn current_program(&self) -> Result<LocalServerProgram, String> {
        match self.program_kind {
            ProgramKind::Wlk => Ok(LocalServerProgram::wlk(self.program.clone())),
            ProgramKind::Python => Ok(LocalServerProgram::python(
                self.program.clone(),
                split_args(&self.python_args)?,
            )),
        }
    }

    fn build_settings(&self) -> Result<LocalServerSettings, String> {
        let settings = LocalServerSettings {
            program: self.current_program()?,
            backend: self.backend.clone(),
            backend_policy: self.backend_policy.clone(),
            model: self.model.clone(),
            language: self.language.clone(),
            host: self.host.clone(),
            port: local_server::parse_port(&self.port)?,
            extra_args: split_args(&self.extra_args)?,
            env: parse_env_lines(&self.env)?,
        };
        settings.validated()
    }

    fn derived_urls(&self) -> Result<(String, String), String> {
        let host = local_server::validate_host(&self.host)?;
        let port = local_server::parse_port(&self.port)?;
        let settings = LocalServerSettings {
            host,
            port,
            ..LocalServerSettings::default()
        };
        Ok((settings.endpoint()?, settings.health_url()?))
    }

    fn derived_endpoint(&self) -> Result<String, String> {
        Ok(self.derived_urls()?.0)
    }

    fn apply_program(&mut self, program: &LocalServerProgram) {
        match program {
            LocalServerProgram::Wlk { path } => {
                self.program_kind = ProgramKind::Wlk;
                self.program = path.clone();
            }
            LocalServerProgram::Python { python, args } => {
                self.program_kind = ProgramKind::Python;
                self.program = python.clone();
                self.python_args = join_args(args);
            }
        }
    }

    fn recompute_status_after_edit(&mut self) {
        if self.pending.is_some() {
            return;
        }
        match self.build_settings() {
            Ok(_) => {
                if self.status == ServerStatus::NotConfigured {
                    self.status = ServerStatus::Stopped;
                    self.detail = None;
                    self.last_error = None;
                }
            }
            Err(_) => {
                if !matches!(self.status, ServerStatus::Starting | ServerStatus::Running) {
                    self.status = ServerStatus::NotConfigured;
                    self.detail = None;
                }
            }
        }
    }

    fn on_edited(&mut self) {
        self.detect_notice = None;
        self.detect_error = None;
        self.recompute_status_after_edit();
    }

    fn apply_state(&mut self, state: &LocalServerState) {
        match state {
            LocalServerState::Stopped => {
                self.status = ServerStatus::Stopped;
                self.detail = None;
                self.last_error = None;
                self.detached_note = None;
            }
            LocalServerState::Starting { .. } => {
                self.status = ServerStatus::Starting;
                self.detail = Some(state.detail());
                self.detached_note = None;
            }
            LocalServerState::Running { .. } => {
                self.status = ServerStatus::Running;
                self.detail = Some(state.detail());
                self.last_error = None;
            }
            LocalServerState::Failed { message, .. } => {
                self.status = ServerStatus::Failed;
                self.detail = None;
                self.last_error = Some(message.clone());
                self.detached_note = None;
            }
        }
        self.next_log_refresh_at = Instant::now();
        self.log_refresh_pending = true;
    }

    fn apply_action_result(
        &mut self,
        result: Result<LocalServerState, String>,
        state: &LocalServerState,
    ) {
        match result {
            Ok(state) => self.apply_state(&state),
            Err(error) => {
                self.status = ServerStatus::Failed;
                self.last_error = Some(error);
                self.detail = match state {
                    LocalServerState::Stopped | LocalServerState::Failed { .. } => None,
                    _ => Some(state.detail()),
                };
                self.next_log_refresh_at = Instant::now();
                self.log_refresh_pending = true;
            }
        }
    }

    fn apply_test_result(&mut self, result: Result<HealthReport, String>) {
        self.pending = None;
        match result {
            Ok(report) if report.is_healthy() => {
                self.status = ServerStatus::Running;
                self.last_error = None;
                self.detail = Some(format!("Health check: {}", report.describe()));
            }
            Ok(report) => {
                self.status = ServerStatus::Failed;
                self.last_error = Some(format!("Health check failed: {}", report.describe()));
                self.detail = None;
            }
            Err(error) => {
                self.status = ServerStatus::Failed;
                self.last_error = Some(error);
                self.detail = None;
            }
        }
        self.next_log_refresh_at = Instant::now();
        self.log_refresh_pending = true;
    }

    fn apply_detected(&mut self, report: DiscoveryReport) {
        self.pending = None;
        match report.select() {
            Err(error) => {
                self.detect_notice = None;
                self.detect_error = Some(format!("Auto-detect failed: {error}"));
            }
            Ok(Some(candidate)) => {
                self.apply_program(&candidate.program);
                self.recompute_status_after_edit();
                self.detect_error = None;
                let others = report.candidates.len().saturating_sub(1);
                let suffix = if others > 0 {
                    format!("; {others} other candidate(s) available")
                } else {
                    String::new()
                };
                self.detect_notice = Some(format!(
                    "{} ({}){}",
                    describe_program(&candidate.program),
                    source_description(&candidate.source),
                    suffix
                ));
            }
            Ok(None) => {
                self.detect_notice = None;
                let mut message =
                    "No usable WhisperLiveKit installation was found. Install WLK or enter its path manually."
                        .to_owned();
                if let Some(rejected) = report.rejected.first() {
                    message.push_str(&format!(
                        " ({} rejected: {})",
                        source_description(&rejected.source),
                        rejected.reason
                    ));
                }
                self.detect_error = Some(message);
            }
        }
    }

    fn apply_message(&mut self, message: ServerMessage) {
        match message {
            ServerMessage::Discovered(report) => self.apply_detected(report),
            ServerMessage::Tested { result } => self.apply_test_result(result),
            ServerMessage::StartFinished { result, state } => {
                self.pending = None;
                self.detached_note = None;
                self.apply_action_result(result, &state);
            }
            ServerMessage::StopFinished { result, state } => {
                self.pending = None;
                self.detached_note = None;
                self.apply_action_result(result, &state);
            }
            ServerMessage::Refreshed { state, detached } => {
                self.status_refresh_in_flight = false;
                if self.pending.is_none() && self.status == ServerStatus::Running {
                    self.apply_state(&state);
                    self.detached_note =
                        (detached && state.is_managed()).then(|| detached_server_note().to_owned());
                }
            }
            ServerMessage::Detached { state } => {
                if state.is_managed() {
                    self.status = ServerStatus::Running;
                    self.detail = Some(state.detail());
                    self.last_error = None;
                    self.detached_note = Some(detached_server_note().to_owned());
                    self.next_log_refresh_at = Instant::now();
                    self.log_refresh_pending = true;
                }
            }
            ServerMessage::LogTail { tail } => {
                self.log_refresh_in_flight = false;
                self.log_tail = tail;
            }
        }
    }
}

impl Default for LocalServerPanel {
    fn default() -> Self {
        Self::from_settings(&LocalServerSettings::default())
    }
}

fn detached_server_note() -> &'static str {
    "Started by the launcher and left detached: this server stays running after the launcher exits. Use Stop while the launcher is open to stop it."
}

fn spawn_local_server_worker(
    initial_settings: Option<LocalServerSettings>,
    tx: Sender<ServerMessage>,
    cancel: Arc<AtomicBool>,
) -> (Sender<ServerCommand>, std::thread::JoinHandle<()>) {
    let (command_tx, command_rx) = mpsc::channel::<ServerCommand>();
    let handle = std::thread::spawn(move || {
        let mut manager = initial_settings.map(|settings| {
            LocalServerManager::new(settings).with_cancellation(Arc::clone(&cancel))
        });
        let mut detach_managed = false;
        while let Ok(command) = command_rx.recv() {
            match command {
                ServerCommand::Detect { saved, ctx } => {
                    let report = local_server::discover_local_server(saved.as_ref());
                    let _ = tx.send(ServerMessage::Discovered(report));
                    ctx.request_repaint();
                }
                ServerCommand::Test { settings, ctx } => {
                    sync_manager_with_settings(&mut manager, &settings, &cancel);
                    let timeout = manager
                        .as_ref()
                        .map(|active| active.timing().health_timeout)
                        .unwrap_or_else(|| LocalServerTiming::default().health_timeout);
                    let result = settings
                        .health_url()
                        .and_then(|url| local_server::check_health(&url, timeout));
                    let _ = tx.send(ServerMessage::Tested { result });
                    ctx.request_repaint();
                }
                ServerCommand::Start { settings, ctx } => {
                    detach_managed = false;
                    let mut active = manager.take().unwrap_or_else(|| {
                        LocalServerManager::new(settings.clone())
                            .with_cancellation(Arc::clone(&cancel))
                    });
                    let result = ensure_manager_running(&mut active, &settings);
                    let state = active.state().clone();
                    manager = Some(active);
                    let _ = tx.send(ServerMessage::StartFinished { result, state });
                    ctx.request_repaint();
                }
                ServerCommand::Stop { ctx } => {
                    detach_managed = false;
                    let (result, state) = match manager.as_mut() {
                        Some(active) => (active.stop(), active.state().clone()),
                        None => (Ok(LocalServerState::Stopped), LocalServerState::Stopped),
                    };
                    let _ = tx.send(ServerMessage::StopFinished { result, state });
                    ctx.request_repaint();
                }
                ServerCommand::Refresh { settings, ctx } => {
                    if let Some(settings) = &settings {
                        sync_manager_with_settings(&mut manager, settings, &cancel);
                    }
                    let state = manager
                        .as_mut()
                        .map(LocalServerManager::refresh)
                        .unwrap_or(LocalServerState::Stopped);
                    let detached = detach_managed && state.is_managed();
                    let _ = tx.send(ServerMessage::Refreshed { state, detached });
                    ctx.request_repaint();
                }
                ServerCommand::EnsureRunning {
                    settings,
                    reply,
                    ctx,
                } => {
                    detach_managed = false;
                    let mut active = manager.take().unwrap_or_else(|| {
                        LocalServerManager::new(settings.clone())
                            .with_cancellation(Arc::clone(&cancel))
                    });
                    let result = ensure_manager_running(&mut active, &settings);
                    let state = active.state().clone();
                    manager = Some(active);
                    let _ = tx.send(ServerMessage::StartFinished {
                        result: result.clone(),
                        state: state.clone(),
                    });
                    let _ = reply.send(ServerEnsureResult { result, state });
                    ctx.request_repaint();
                }
                ServerCommand::StopManaged { reply, ctx } => {
                    detach_managed = false;
                    let (result, state) = match manager.as_mut() {
                        Some(active) => (active.stop(), active.state().clone()),
                        None => (Ok(LocalServerState::Stopped), LocalServerState::Stopped),
                    };
                    let _ = tx.send(ServerMessage::StopFinished {
                        result: result.clone(),
                        state: state.clone(),
                    });
                    if let Some(reply) = reply {
                        let _ = reply.send(result);
                    }
                    ctx.request_repaint();
                }
                ServerCommand::DetachManaged { reply, ctx } => {
                    let state = manager
                        .as_ref()
                        .map(|active| active.state().clone())
                        .unwrap_or(LocalServerState::Stopped);
                    let result = if matches!(
                        state,
                        LocalServerState::Running {
                            ownership: ServerOwnership::Managed,
                            ..
                        }
                    ) {
                        detach_managed = true;
                        let _ = tx.send(ServerMessage::Detached { state });
                        Ok(())
                    } else {
                        detach_managed = false;
                        Ok(())
                    };
                    let _ = reply.send(result);
                    ctx.request_repaint();
                }
                ServerCommand::Shutdown => {
                    if detach_managed
                        && manager
                            .as_ref()
                            .is_some_and(|active| active.state().is_managed())
                    {
                        if let Some(active) = manager.take() {
                            // Leave the detached WLK process tree running after the launcher exits.
                            std::mem::forget(active);
                        }
                    } else {
                        let _ = manager.take();
                    }
                    break;
                }
            }
        }
    });
    (command_tx, handle)
}

fn ensure_manager_running(
    active: &mut LocalServerManager,
    settings: &LocalServerSettings,
) -> Result<LocalServerState, String> {
    if active.settings() == settings {
        active.start()
    } else {
        if active.state().is_managed() {
            let _ = active.stop();
        }
        match active.set_settings(settings.clone()) {
            Ok(()) => active.start(),
            Err(error) => Err(error),
        }
    }
}

fn sync_manager_with_settings(
    manager: &mut Option<LocalServerManager>,
    settings: &LocalServerSettings,
    cancel: &Arc<AtomicBool>,
) {
    match manager {
        Some(active) => {
            let _ = active.set_settings(settings.clone());
        }
        None => {
            *manager = Some(
                LocalServerManager::new(settings.clone()).with_cancellation(Arc::clone(cancel)),
            );
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.audio_monitor.shutdown();
        self.server_cancel.store(true, Ordering::Relaxed);
        let _ = self.server_cmd_tx.send(ServerCommand::Shutdown);
        if let Some(handle) = self.server_worker.take() {
            let _ = handle.join();
        }
    }
}

fn split_args(raw: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_content = false;
    for ch in raw.chars() {
        match quote {
            Some(active) if ch == active => {
                quote = None;
                has_content = true;
            }
            Some(_) => {
                current.push(ch);
                has_content = true;
            }
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                has_content = true;
            }
            None if ch.is_whitespace() => {
                if has_content {
                    args.push(std::mem::take(&mut current));
                    has_content = false;
                }
            }
            None => {
                current.push(ch);
                has_content = true;
            }
        }
    }
    if let Some(active) = quote {
        return Err(format!("Unclosed {active} quote in argument list."));
    }
    if has_content {
        args.push(current);
    }
    Ok(args)
}

fn quote_arg(arg: &str) -> String {
    if arg.is_empty()
        || arg
            .chars()
            .any(|ch| ch.is_whitespace() || ch == '"' || ch == '\'')
    {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        arg.to_owned()
    }
}

fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| quote_arg(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_env_lines(raw: &str) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    for (index, line) in raw.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("Environment line {} must be KEY=VALUE.", index + 1));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!(
                "Environment line {} is missing a variable name before '='.",
                index + 1
            ));
        }
        env.insert(key.to_owned(), value.trim().to_owned());
    }
    Ok(env)
}

fn format_env_lines(env: &BTreeMap<String, String>) -> String {
    env.iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn command_preview(settings: &LocalServerSettings) -> Result<String, String> {
    let command = settings.command()?;
    let mut text = quote_arg(&command.program);
    for arg in &command.args {
        text.push(' ');
        text.push_str(&quote_arg(arg));
    }
    for (key, value) in &command.env {
        text.push('\n');
        text.push_str(key);
        text.push('=');
        text.push_str(&quote_arg(value));
    }
    Ok(text)
}

fn describe_program(program: &LocalServerProgram) -> String {
    match program {
        LocalServerProgram::Wlk { path } => path.clone(),
        LocalServerProgram::Python { python, args } => {
            format!("{python} {}", join_args(args))
        }
    }
}

fn source_description(source: &CandidateSource) -> String {
    match source {
        CandidateSource::SavedSetting => "current settings".to_owned(),
        other => other.label(),
    }
}

fn read_log_tail_file(path: &Path, max_bytes: u64) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > max_bytes {
        file.seek(SeekFrom::End(-(max_bytes as i64))).ok()?;
    }
    let mut bytes = Vec::new();
    file.take(max_bytes).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn server_status_color(ui: &egui::Ui, status: ServerStatus) -> egui::Color32 {
    match status {
        ServerStatus::NotConfigured | ServerStatus::Stopped => ui.visuals().weak_text_color(),
        ServerStatus::Starting => ui.visuals().warn_fg_color,
        ServerStatus::Running => success_color(ui),
        ServerStatus::Failed => ui.visuals().error_fg_color,
    }
}

fn microphone_section_visible(live_kind: Option<LiveKind>) -> bool {
    live_kind.is_some_and(|kind| kind != LiveKind::None)
}

fn level_status_color(ui: &egui::Ui, status: LevelStatus) -> egui::Color32 {
    match status {
        LevelStatus::NoSignal => ui.visuals().weak_text_color(),
        LevelStatus::Quiet => ui.visuals().warn_fg_color,
        LevelStatus::Good => success_color(ui),
        LevelStatus::Clipping => ui.visuals().error_fg_color,
    }
}

fn resolve_desktop_index(
    saved: Option<&DesktopSelection>,
    candidates: &[(&str, &str, bool)],
) -> Option<usize> {
    saved
        .and_then(|saved| {
            candidates.iter().position(|(provider, model, _)| {
                *provider == saved.provider_id.as_str() && *model == saved.model.as_str()
            })
        })
        .or_else(|| {
            candidates
                .iter()
                .position(|(_, _, recommended)| *recommended)
        })
        .or_else(|| (!candidates.is_empty()).then_some(0))
}

fn validate_or_push(
    errors: &mut Vec<String>,
    field: &str,
    result: Result<String, String>,
) -> Option<String> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            errors.push(format!("{field}: {error}"));
            None
        }
    }
}

fn validate_key_or_push(errors: &mut Vec<String>, field: &str, raw: &str) {
    if let Err(error) = catalog::validate_key_format(raw) {
        errors.push(format!("{field}: {error}"));
    }
}

fn validate_optional_key_or_push(
    errors: &mut Vec<String>,
    field: &str,
    raw: &str,
) -> Option<String> {
    match catalog::normalize_optional_key(raw) {
        Ok(value) => value,
        Err(error) => {
            errors.push(format!("{field}: {error}"));
            None
        }
    }
}

fn text_field(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
}

fn text_field_changed(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) -> bool {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    )
    .changed()
}

fn multiline_field_changed(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) -> bool {
    ui.label(label);
    ui.add(
        egui::TextEdit::multiline(value)
            .hint_text(hint)
            .desired_width(f32::INFINITY)
            .desired_rows(3),
    )
    .changed()
}

fn password_field(ui: &mut egui::Ui, label: &str, value: &mut String, show: bool, hint: &str) {
    ui.label(label);
    ui.add(
        egui::TextEdit::singleline(value)
            .password(!show)
            .hint_text(hint)
            .desired_width(f32::INFINITY),
    );
}

fn success_color(ui: &egui::Ui) -> egui::Color32 {
    ui.visuals().selection.stroke.color
}

fn wrapped_label(ui: &mut egui::Ui, text: &str, color: Option<egui::Color32>, strong: bool) {
    let mut rich = egui::RichText::new(text);
    if let Some(color) = color {
        rich = rich.color(color);
    }
    if strong {
        rich = rich.strong();
    }
    ui.add(egui::Label::new(rich).wrap());
}

fn live_talk_disabled_reason(live: &LiveSource) -> String {
    match live {
        LiveSource::OpenCodeLive { .. } => {
            "deskdive-live.toml is saved with kind = openai-live, but live launch stays disabled until DeskDive adds the openai-live wire adapter.".into()
        }
        LiveSource::None => "No live-talk source was selected.".into(),
        LiveSource::LocalStt { .. } => {
            "Local STT is part of the desktop config; use the console or agent session instead."
                .into()
        }
        LiveSource::LocalLiveTranscription { .. } => {
            "Local live transcription is part of the desktop config; use the console or agent session instead."
                .into()
        }
        _ => "Live talk launch is unavailable for this source.".into(),
    }
}

fn render_server_report(ui: &mut egui::Ui, server: &ServerReport) {
    if server.plan == LocalServerPlan::NotRequired {
        return;
    }
    ui.separator();
    ui.label(egui::RichText::new("Local server").strong());
    ui.label(format!("Plan: {}", server.plan.label()));
    match &server.outcome {
        ServerOutcome::NotRequired => {}
        ServerOutcome::NotStarted => {
            ui.label(
                "Local server: not started (Save only). Settings were saved to launcher state.",
            );
            if let Some(path) = &server.log_path {
                ui.label(format!("Server log: {}", path.display()));
            }
        }
        ServerOutcome::Ready { state, lifecycle } => {
            let color = if state.is_healthy() {
                success_color(ui)
            } else {
                ui.visuals().error_fg_color
            };
            wrapped_label(
                ui,
                &format!("Local server: {} — {}", state.label(), state.detail()),
                Some(color),
                false,
            );
            let note = match lifecycle {
                ServerLifecycle::External => {
                    "Reusing an externally started server; the launcher will not stop it."
                }
                ServerLifecycle::StopWhenInteractiveExits => {
                    "The launcher-managed server stops when the launched DeskDive process exits or when the launcher closes."
                }
                ServerLifecycle::StopWhenLauncherCloses => {
                    "The launcher-managed server stays owned by the launcher until it closes (or until you press Stop)."
                }
                ServerLifecycle::Detached => {
                    "Detached: the launcher-managed server keeps running after the launcher exits. Use Stop in the local server panel while the launcher is open, or stop the process after closing."
                }
            };
            let note_color = if *lifecycle == ServerLifecycle::Detached {
                ui.visuals().warn_fg_color
            } else {
                ui.visuals().weak_text_color()
            };
            wrapped_label(ui, note, Some(note_color), false);
            let managed_log = state
                .log_path()
                .map(Path::to_path_buf)
                .or_else(|| server.log_path.clone());
            if *lifecycle == ServerLifecycle::External {
                match &server.log_path {
                    Some(path) => ui.label(format!(
                        "External server (no launcher-managed log). Launcher log path when managed: {}",
                        path.display()
                    )),
                    None => ui.label("External server (no launcher-managed log)."),
                };
            } else if let Some(path) = managed_log {
                ui.label(format!("Server log: {}", path.display()));
            }
        }
        ServerOutcome::Stopped { reason } => {
            let color = ui.visuals().warn_fg_color;
            wrapped_label(
                ui,
                &format!("Local server stopped: {reason}"),
                Some(color),
                false,
            );
            if let Some(path) = &server.log_path {
                ui.label(format!("Server log: {}", path.display()));
            }
        }
        ServerOutcome::Failed { message, log_path } => {
            let color = ui.visuals().error_fg_color;
            wrapped_label(
                ui,
                &format!("Local server failed: {message}"),
                Some(color),
                false,
            );
            wrapped_label(
                ui,
                "DeskDive was not launched. Saved configuration was left intact.",
                Some(color),
                false,
            );
            if let Some(path) = log_path.as_ref().or(server.log_path.as_ref()) {
                ui.label(format!("Server log: {}", path.display()));
            }
        }
    }
}

fn render_save_report(ui: &mut egui::Ui, report: &SaveReport) {
    ui.group(|ui| {
        ui.label(egui::RichText::new("Saved").strong());
        ui.label(format!(
            "Stored credentials: {}",
            report.stored_credentials.join(", ")
        ));
        render_file_outcome(ui, "Desktop config", &report.desktop_write);
        if let Some(outcome) = &report.live.written {
            render_file_outcome(ui, "Live config", outcome);
        } else if let Some(outcome) = &report.live.removed_stale {
            ui.label(format!(
                "Removed stale generated live config: {} (backup: {})",
                outcome.path.display(),
                outcome
                    .backup
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "none".into())
            ));
        } else if report.live.left_untouched {
            ui.label(
                "Existing non-launcher live config was left untouched (no live config needed for this source).",
            );
        } else {
            ui.label("No live config file was written for this source.");
        }
        render_file_outcome(ui, "Launcher state", &report.state_write);
        render_server_report(ui, &report.server);
        match &report.launch {
            None => {}
            Some(Ok(launch)) => {
                let color = success_color(ui);
                wrapped_label(ui, &launch.summary(), Some(color), false);
            }
            Some(Err(error)) => {
                let color = ui.visuals().error_fg_color;
                wrapped_label(
                    ui,
                    &format!("Configuration saved, but launch failed: {error}"),
                    Some(color),
                    false,
                );
            }
        }
    });
}

fn render_file_outcome(ui: &mut egui::Ui, label: &str, outcome: &config::FileOutcome) {
    let backup = outcome
        .backup
        .as_ref()
        .map(|path| format!(" (backup: {})", path.display()))
        .unwrap_or_default();
    if outcome.changed {
        ui.label(format!("{label}: saved {}{backup}", outcome.path.display()));
    } else {
        ui.label(format!(
            "{label}: already up to date ({})",
            outcome.path.display()
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy_report() -> HealthReport {
        HealthReport {
            http_status: 200,
            status: Some("ok".into()),
            ready: Some(true),
            backend: Some("faster-whisper".into()),
            detail: None,
        }
    }

    #[test]
    fn panel_round_trips_settings_and_derives_urls() {
        let settings = LocalServerSettings {
            program: LocalServerProgram::python(
                r"C:\Python312\python.exe",
                vec!["-m".into(), "whisperlivekit".into()],
            ),
            backend: "whisper".into(),
            backend_policy: "simulstreaming".into(),
            model: "large-v3".into(),
            language: "de".into(),
            host: "localhost".into(),
            port: 9123,
            extra_args: vec!["--vac".into(), "--extra value".into()],
            env: BTreeMap::from([
                ("CUDA_VISIBLE_DEVICES".into(), "-1".into()),
                ("HF_HUB_OFFLINE".into(), "1".into()),
            ]),
        };
        let panel = LocalServerPanel::from_settings(&settings);
        assert_eq!(panel.program_kind, ProgramKind::Python);
        assert_eq!(panel.python_args, "-m whisperlivekit");
        assert_eq!(
            panel.build_settings().unwrap(),
            settings.validated().unwrap()
        );
        assert_eq!(
            panel.derived_urls().unwrap(),
            (
                "ws://localhost:9123/v1".to_owned(),
                "http://localhost:9123/health".to_owned()
            )
        );

        let wlk = LocalServerSettings::default();
        let panel = LocalServerPanel::from_settings(&wlk);
        assert_eq!(panel.program_kind, ProgramKind::Wlk);
        assert_eq!(panel.build_settings().unwrap(), wlk);
        assert_eq!(panel.env, "");
        assert_eq!(panel.derived_endpoint().unwrap(), "ws://127.0.0.1:8000/v1");
    }

    #[test]
    fn parsing_helpers_handle_quotes_env_and_errors() {
        assert_eq!(split_args("").unwrap(), Vec::<String>::new());
        assert_eq!(
            split_args("--vac \"--path C:\\Program Files\\wlk\" '--note x'").unwrap(),
            vec!["--vac", "--path C:\\Program Files\\wlk", "--note x"]
        );
        assert!(split_args("\"unclosed").is_err());

        let env = parse_env_lines("CUDA_VISIBLE_DEVICES=-1\n\nHF_HUB_OFFLINE = 1\n").unwrap();
        assert_eq!(
            env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
            Some("-1")
        );
        assert_eq!(env.get("HF_HUB_OFFLINE").map(String::as_str), Some("1"));
        assert_eq!(
            format_env_lines(&env),
            "CUDA_VISIBLE_DEVICES=-1\nHF_HUB_OFFLINE=1"
        );
        assert!(parse_env_lines("NO_EQUALS").is_err());
        assert!(parse_env_lines("=value").is_err());
        assert_eq!(join_args(&["a".into(), "b c".into()]), "a \"b c\"");
    }

    #[test]
    fn command_preview_includes_managed_flags_and_env() {
        let mut settings = LocalServerSettings::default();
        settings
            .env
            .insert("CUDA_VISIBLE_DEVICES".into(), "-1".into());
        let preview = command_preview(&settings).unwrap();
        assert!(preview.starts_with("wlk serve --backend faster-whisper"));
        assert!(preview.contains("--session-idle-timeout 0"));
        assert!(preview.ends_with("CUDA_VISIBLE_DEVICES=-1"));
    }

    #[test]
    fn log_tail_reads_bounded_tail() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wlk.log");
        assert_eq!(read_log_tail_file(&path, 64), None);
        std::fs::write(&path, "line1\nline2\n").unwrap();
        assert_eq!(
            read_log_tail_file(&path, 64).as_deref(),
            Some("line1\nline2")
        );
        std::fs::write(&path, "0123456789abcdef").unwrap();
        assert_eq!(read_log_tail_file(&path, 6).as_deref(), Some("abcdef"));
    }

    #[test]
    fn panel_status_transitions_follow_worker_results() {
        let mut panel = LocalServerPanel::default();
        assert_eq!(panel.status, ServerStatus::Stopped);
        panel.status = ServerStatus::Starting;
        panel.pending = Some(ServerOperation::Start);
        let running = LocalServerState::Running {
            ownership: local_server::ServerOwnership::Managed,
            pid: Some(42),
            log_path: None,
            health: Some(healthy_report()),
        };
        panel.apply_message(ServerMessage::StartFinished {
            result: Ok(running.clone()),
            state: running,
        });
        assert_eq!(panel.status, ServerStatus::Running);
        assert_eq!(panel.pending, None);
        assert!(panel.last_error.is_none());
        assert!(
            panel
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("launcher-managed")
        );

        let failed_state = LocalServerState::Failed {
            message: "boom".into(),
            log_path: None,
        };
        panel.apply_message(ServerMessage::StartFinished {
            result: Err("boom".into()),
            state: failed_state,
        });
        assert_eq!(panel.status, ServerStatus::Failed);
        assert_eq!(panel.last_error.as_deref(), Some("boom"));

        panel.status = ServerStatus::Running;
        panel.status_refresh_in_flight = true;
        panel.apply_message(ServerMessage::Refreshed {
            state: LocalServerState::Stopped,
            detached: false,
        });
        assert_eq!(panel.status, ServerStatus::Stopped);
        assert!(!panel.status_refresh_in_flight);

        panel.status = ServerStatus::Running;
        panel.pending = Some(ServerOperation::Stop);
        panel.status_refresh_in_flight = true;
        panel.apply_message(ServerMessage::Refreshed {
            state: LocalServerState::Stopped,
            detached: false,
        });
        assert_eq!(panel.status, ServerStatus::Running);
        let stopped = LocalServerState::Stopped;
        panel.apply_message(ServerMessage::StopFinished {
            result: Ok(stopped.clone()),
            state: stopped,
        });
        assert_eq!(panel.status, ServerStatus::Stopped);
        assert_eq!(panel.pending, None);

        panel.pending = Some(ServerOperation::Stop);
        let external = LocalServerState::Running {
            ownership: local_server::ServerOwnership::External,
            pid: None,
            log_path: None,
            health: Some(healthy_report()),
        };
        panel.apply_message(ServerMessage::StopFinished {
            result: Ok(external.clone()),
            state: external,
        });
        assert_eq!(panel.status, ServerStatus::Running);
    }

    #[test]
    fn panel_validation_toggles_not_configured_and_test_results() {
        let mut panel = LocalServerPanel {
            port: "0".into(),
            ..LocalServerPanel::default()
        };
        panel.on_edited();
        assert_eq!(panel.status, ServerStatus::NotConfigured);
        assert!(panel.build_settings().is_err());
        panel.port = "8123".into();
        panel.on_edited();
        assert_eq!(panel.status, ServerStatus::Stopped);
        assert!(panel.build_settings().is_ok());

        panel.env = "OPENAI_API_KEY=sk-secret".into();
        panel.on_edited();
        assert_eq!(panel.status, ServerStatus::NotConfigured);
        panel.env.clear();
        panel.on_edited();
        assert_eq!(panel.status, ServerStatus::Stopped);

        panel.pending = Some(ServerOperation::Test);
        panel.apply_message(ServerMessage::Tested {
            result: Ok(healthy_report()),
        });
        assert_eq!(panel.status, ServerStatus::Running);
        assert!(panel.last_error.is_none());

        panel.pending = Some(ServerOperation::Test);
        panel.apply_message(ServerMessage::Tested {
            result: Err("health check failed: connection refused".into()),
        });
        assert_eq!(panel.status, ServerStatus::Failed);
        assert!(
            panel
                .last_error
                .as_deref()
                .unwrap_or_default()
                .contains("connection refused")
        );
        assert_eq!(panel.pending, None);
    }

    #[test]
    fn panel_accepts_detected_program_and_reports_missing_detection() {
        let mut panel = LocalServerPanel {
            program_kind: ProgramKind::Wlk,
            program: "missing".into(),
            pending: Some(ServerOperation::Detect),
            ..LocalServerPanel::default()
        };
        let detected = LocalServerProgram::python(
            r"C:\venv\Scripts\python.exe",
            vec!["-m".into(), "whisperlivekit".into()],
        );
        let report = DiscoveryReport {
            candidates: vec![local_server::WlkCandidate {
                program: detected.clone(),
                resolved_executable: PathBuf::from(r"C:\venv\Scripts\python.exe"),
                source: CandidateSource::VenvLocation(PathBuf::from(r"C:\venv")),
            }],
            rejected: Vec::new(),
        };
        panel.apply_message(ServerMessage::Discovered(report));
        assert_eq!(panel.pending, None);
        assert_eq!(panel.program_kind, ProgramKind::Python);
        assert_eq!(panel.program, r"C:\venv\Scripts\python.exe");
        assert_eq!(panel.python_args, "-m whisperlivekit");
        assert!(
            panel
                .detect_notice
                .as_deref()
                .unwrap_or_default()
                .contains("venv")
        );
        assert_eq!(
            panel.build_settings().unwrap().program,
            detected.validated().unwrap()
        );

        let rejected = local_server::RejectedCandidate {
            raw: "missing".into(),
            source: CandidateSource::PathVar,
            reason: "not found".into(),
            explicit_override: false,
        };
        panel.pending = Some(ServerOperation::Detect);
        panel.apply_message(ServerMessage::Discovered(DiscoveryReport {
            candidates: Vec::new(),
            rejected: vec![rejected],
        }));
        assert_eq!(panel.pending, None);
        assert!(
            panel
                .detect_error
                .as_deref()
                .unwrap_or_default()
                .contains("No usable")
        );
    }

    #[test]
    fn panel_shows_detached_note_for_managed_server_until_stopped() {
        let mut panel = LocalServerPanel::default();
        let managed = LocalServerState::Running {
            ownership: local_server::ServerOwnership::Managed,
            pid: Some(77),
            log_path: Some(PathBuf::from("wlk.log")),
            health: Some(healthy_report()),
        };
        panel.apply_message(ServerMessage::Detached {
            state: managed.clone(),
        });
        assert_eq!(panel.status, ServerStatus::Running);
        assert!(
            panel
                .detached_note
                .as_deref()
                .unwrap_or_default()
                .contains("detached")
        );

        panel.apply_message(ServerMessage::Refreshed {
            state: managed,
            detached: true,
        });
        assert!(panel.detached_note.is_some());

        panel.pending = Some(ServerOperation::Stop);
        let stopped = LocalServerState::Stopped;
        panel.apply_message(ServerMessage::StopFinished {
            result: Ok(stopped.clone()),
            state: stopped,
        });
        assert_eq!(panel.status, ServerStatus::Stopped);
        assert!(panel.detached_note.is_none());
    }

    fn saved_live(
        kind: LiveKind,
        model: Option<&str>,
        endpoint: Option<&str>,
    ) -> SavedLauncherState {
        SavedLauncherState {
            live_kind: Some(kind),
            live_model: model.map(str::to_owned),
            live_endpoint: endpoint.map(str::to_owned),
            ..SavedLauncherState::default()
        }
    }

    #[test]
    fn restore_maps_local_live_transcription_selection_fields() {
        let saved = saved_live(
            LiveKind::LocalLiveTranscription,
            Some("whisper-1"),
            Some("ws://127.0.0.1:8000/v1"),
        );
        let restored = RestoredLiveSelection::from_saved(&saved, Some("ws://127.0.0.1:8000/v1"));
        assert_eq!(restored.live_kind, Some(LiveKind::LocalLiveTranscription));
        assert_eq!(restored.local_live_model, "whisper-1");
        assert_eq!(restored.local_live_endpoint, "ws://127.0.0.1:8000/v1");
        assert_eq!(restored.opencode_live_model, None);
        assert!(restored.gemini_model.is_empty());
        assert!(restored.openai_model.is_empty());
        assert!(restored.local_realtime_model.is_empty());
        assert!(restored.local_stt_model.is_empty());
        assert_eq!(restored.gemini_endpoint, GEMINI_LIVE_DEFAULT_ENDPOINT);
        assert_eq!(restored.openai_endpoint, OPENAI_REALTIME_DEFAULT_ENDPOINT);
        assert_eq!(
            restored.local_realtime_endpoint,
            LOCAL_REALTIME_DEFAULT_ENDPOINT
        );
        assert_eq!(restored.local_stt_endpoint, LOCAL_STT_DEFAULT_ENDPOINT);
    }

    #[test]
    fn restore_keeps_local_live_transcription_endpoint_consistent_with_local_server() {
        let saved = saved_live(
            LiveKind::LocalLiveTranscription,
            Some("whisper-1"),
            Some("ws://127.0.0.1:8000/v1"),
        );
        let derived = RestoredLiveSelection::from_saved(&saved, Some("ws://127.0.0.1:8123/v1"));
        assert_eq!(derived.local_live_endpoint, "ws://127.0.0.1:8123/v1");
        assert_eq!(derived.local_live_model, "whisper-1");

        let saved_endpoint = RestoredLiveSelection::from_saved(&saved, None);
        assert_eq!(saved_endpoint.local_live_endpoint, "ws://127.0.0.1:8000/v1");

        let default_endpoint = RestoredLiveSelection::from_saved(
            &saved_live(LiveKind::LocalLiveTranscription, Some("whisper-1"), None),
            None,
        );
        assert_eq!(
            default_endpoint.local_live_endpoint,
            LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT
        );
    }

    #[test]
    fn restore_maps_other_live_source_fields() {
        let gemini = RestoredLiveSelection::from_saved(
            &saved_live(
                LiveKind::GeminiLive,
                Some("gemini-4-live"),
                Some("wss://gemini.example/v1"),
            ),
            Some("ws://127.0.0.1:8000/v1"),
        );
        assert_eq!(gemini.live_kind, Some(LiveKind::GeminiLive));
        assert_eq!(gemini.gemini_model, "gemini-4-live");
        assert_eq!(gemini.gemini_endpoint, "wss://gemini.example/v1");
        assert!(gemini.local_live_model.is_empty());

        let openai = RestoredLiveSelection::from_saved(
            &saved_live(
                LiveKind::OpenAiRealtime,
                Some("gpt-realtime"),
                Some(OPENAI_REALTIME_DEFAULT_ENDPOINT),
            ),
            Some("ws://127.0.0.1:8000/v1"),
        );
        assert_eq!(openai.live_kind, Some(LiveKind::OpenAiRealtime));
        assert_eq!(openai.openai_model, "gpt-realtime");
        assert_eq!(openai.openai_endpoint, OPENAI_REALTIME_DEFAULT_ENDPOINT);

        let local_realtime = RestoredLiveSelection::from_saved(
            &saved_live(
                LiveKind::LocalRealtime,
                Some("local-realtime"),
                Some("ws://127.0.0.1:8000/v1/realtime"),
            ),
            Some("ws://127.0.0.1:8000/v1"),
        );
        assert_eq!(local_realtime.live_kind, Some(LiveKind::LocalRealtime));
        assert_eq!(local_realtime.local_realtime_model, "local-realtime");
        assert_eq!(
            local_realtime.local_realtime_endpoint,
            "ws://127.0.0.1:8000/v1/realtime"
        );

        let local_stt = RestoredLiveSelection::from_saved(
            &saved_live(
                LiveKind::LocalStt,
                Some("whisper-1"),
                Some("http://127.0.0.1:8080/v1"),
            ),
            Some("ws://127.0.0.1:8000/v1"),
        );
        assert_eq!(local_stt.live_kind, Some(LiveKind::LocalStt));
        assert_eq!(local_stt.local_stt_model, "whisper-1");
        assert_eq!(local_stt.local_stt_endpoint, "http://127.0.0.1:8080/v1");

        let opencode = RestoredLiveSelection::from_saved(
            &saved_live(LiveKind::OpenCodeLive, Some("gpt-live-1.1"), None),
            None,
        );
        assert_eq!(opencode.live_kind, Some(LiveKind::OpenCodeLive));
        assert_eq!(
            opencode.opencode_live_model.as_deref(),
            Some("gpt-live-1.1")
        );
        assert!(opencode.gemini_model.is_empty());
        assert!(opencode.openai_model.is_empty());
    }

    #[test]
    fn restore_keeps_defaults_for_absent_and_none_selections() {
        let defaults = RestoredLiveSelection::from_saved(
            &SavedLauncherState::default(),
            Some("ws://127.0.0.1:8000/v1"),
        );
        assert_eq!(defaults.live_kind, None);
        assert_eq!(defaults.opencode_live_model, None);
        assert!(defaults.gemini_model.is_empty());
        assert_eq!(defaults.gemini_endpoint, GEMINI_LIVE_DEFAULT_ENDPOINT);
        assert!(defaults.openai_model.is_empty());
        assert_eq!(defaults.openai_endpoint, OPENAI_REALTIME_DEFAULT_ENDPOINT);
        assert!(defaults.local_realtime_model.is_empty());
        assert_eq!(
            defaults.local_realtime_endpoint,
            LOCAL_REALTIME_DEFAULT_ENDPOINT
        );
        assert!(defaults.local_stt_model.is_empty());
        assert_eq!(defaults.local_stt_endpoint, LOCAL_STT_DEFAULT_ENDPOINT);
        assert!(defaults.local_live_model.is_empty());
        assert_eq!(defaults.local_live_endpoint, "ws://127.0.0.1:8000/v1");

        let no_server = RestoredLiveSelection::from_saved(&SavedLauncherState::default(), None);
        assert_eq!(
            no_server.local_live_endpoint,
            LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT
        );

        let none = RestoredLiveSelection::from_saved(
            &saved_live(
                LiveKind::None,
                Some("ignored-model"),
                Some("ws://127.0.0.1:9000/v1"),
            ),
            Some("ws://127.0.0.1:8000/v1"),
        );
        assert_eq!(none.live_kind, Some(LiveKind::None));
        assert_eq!(none.opencode_live_model, None);
        assert!(none.gemini_model.is_empty());
        assert!(none.openai_model.is_empty());
        assert!(none.local_realtime_model.is_empty());
        assert!(none.local_stt_model.is_empty());
        assert!(none.local_live_model.is_empty());
        assert_eq!(none.gemini_endpoint, GEMINI_LIVE_DEFAULT_ENDPOINT);
        assert_eq!(none.openai_endpoint, OPENAI_REALTIME_DEFAULT_ENDPOINT);
        assert_eq!(
            none.local_realtime_endpoint,
            LOCAL_REALTIME_DEFAULT_ENDPOINT
        );
        assert_eq!(none.local_stt_endpoint, LOCAL_STT_DEFAULT_ENDPOINT);
        assert_eq!(none.local_live_endpoint, "ws://127.0.0.1:8000/v1");
    }

    #[test]
    fn restore_prefers_saved_desktop_selection_and_falls_back() {
        let candidates = [
            ("opencode-go", "deepseek-v4.1-flash", true),
            ("opencode", "gpt-5", false),
        ];
        let saved = DesktopSelection::new("opencode", "gpt-5");
        assert_eq!(resolve_desktop_index(Some(&saved), &candidates), Some(1));

        let missing = DesktopSelection::new("opencode", "missing-model");
        assert_eq!(resolve_desktop_index(Some(&missing), &candidates), Some(0));
        assert_eq!(resolve_desktop_index(None, &candidates), Some(0));

        let none_recommended = [
            ("opencode-go", "deepseek-v4.1-flash", false),
            ("opencode", "gpt-5", false),
        ];
        assert_eq!(
            resolve_desktop_index(Some(&missing), &none_recommended),
            Some(0)
        );
        assert_eq!(resolve_desktop_index(None, &none_recommended), Some(0));
        assert_eq!(resolve_desktop_index(Some(&saved), &[]), None);
    }

    #[test]
    fn restore_does_not_restore_secret_fields() {
        let source = r#"
version = 1
desktop_provider = "opencode-go"
desktop_model = "deepseek-v4.1-flash"
live_source = "local_live_transcription"
live_model = "whisper-1"
live_endpoint = "ws://127.0.0.1:8000/v1"
gemini_key = "sk-gemini-secret"
openai_key = "sk-openai-secret"
local_realtime_key = "sk-local-realtime-secret"
local_stt_key = "sk-local-stt-secret"
local_live_key = "sk-local-live-secret"
"#;
        let saved = config::parse_saved_launcher_state(source);
        let restored = RestoredLiveSelection::from_saved(&saved, Some("ws://127.0.0.1:8000/v1"));
        assert_eq!(restored.local_live_model, "whisper-1");
        let rendered = format!("{restored:?}");
        assert!(!rendered.contains("sk-"));
        assert!(!rendered.contains("secret"));
    }

    #[test]
    fn microphone_panel_tracks_start_level_and_ignores_stale_events() {
        let mut panel = MicrophonePanel::new(Some("USB Headset".into()));
        assert!(!panel.is_testing());
        let generation = panel.begin_start();
        assert!(panel.is_testing());
        assert!(panel.starting);

        let level = InputLevel {
            rms_dbfs: -20.0,
            peak_dbfs: -5.0,
        };
        panel.apply_monitor_event(MonitorEvent::Level {
            generation: generation + 1,
            level,
        });
        assert!(panel.level.is_none());
        panel.apply_monitor_event(MonitorEvent::Started {
            generation,
            resolved_device: "USB Headset".into(),
        });
        assert!(!panel.starting);
        assert_eq!(panel.resolved_test_device.as_deref(), Some("USB Headset"));
        panel.apply_monitor_event(MonitorEvent::Level { generation, level });
        assert_eq!(panel.level, Some(level));
        assert_eq!(panel.level.unwrap().status(), LevelStatus::Good);

        panel.apply_monitor_event(MonitorEvent::Failed {
            generation: generation + 1,
            message: "stale".into(),
        });
        assert!(panel.is_testing());
        assert!(panel.test_error.is_none());

        panel.apply_monitor_event(MonitorEvent::Failed {
            generation,
            message: "device lost".into(),
        });
        assert!(!panel.is_testing());
        assert_eq!(panel.test_error.as_deref(), Some("device lost"));
        assert!(panel.level.is_none());
        assert!(panel.resolved_test_device.is_none());
    }

    #[test]
    fn microphone_panel_cancel_clears_state_and_restart_uses_new_generation() {
        let mut panel = MicrophonePanel::default();
        let first = panel.begin_start();
        panel.apply_monitor_event(MonitorEvent::Failed {
            generation: first,
            message: "boom".into(),
        });
        assert_eq!(panel.test_error.as_deref(), Some("boom"));

        let second = panel.begin_start();
        assert_ne!(first, second);
        assert!(panel.test_error.is_none());
        assert!(panel.cancel_test());
        assert!(!panel.cancel_test());
        panel.apply_monitor_event(MonitorEvent::Level {
            generation: second,
            level: InputLevel {
                rms_dbfs: -10.0,
                peak_dbfs: -2.0,
            },
        });
        assert!(panel.level.is_none());
        assert!(!panel.is_testing());
    }

    #[test]
    fn microphone_panel_applies_device_catalog_and_flags_missing_selection() {
        let mut panel = MicrophonePanel {
            devices_refresh_in_flight: true,
            ..MicrophonePanel::default()
        };
        panel.apply_devices(Ok(DeviceCatalog {
            default_device: Some("USB Headset".into()),
            devices: vec!["USB Headset".into(), "Microphone Array".into()],
        }));
        assert!(panel.devices_loaded);
        assert!(!panel.devices_refresh_in_flight);
        assert_eq!(panel.selected_label(), "System default — USB Headset");
        assert!(panel.selected_device_missing().is_none());

        panel.input_device = Some("USB Headset".into());
        assert_eq!(panel.selected_label(), "USB Headset");
        assert!(panel.selected_device_missing().is_none());

        panel.input_device = Some("Gone Mic".into());
        assert_eq!(panel.selected_device_missing(), Some("Gone Mic"));

        panel.apply_devices(Err("enumeration failed".into()));
        assert_eq!(panel.devices_error.as_deref(), Some("enumeration failed"));
        assert_eq!(panel.selected_device_missing(), None);
        assert_eq!(panel.devices.len(), 2);
    }

    #[test]
    fn microphone_section_visibility_hides_only_unset_and_none() {
        assert!(!microphone_section_visible(None));
        assert!(!microphone_section_visible(Some(LiveKind::None)));
        for kind in LiveKind::ALL {
            if kind != LiveKind::None {
                assert!(
                    microphone_section_visible(Some(kind)),
                    "expected microphone section for {kind:?}"
                );
            }
        }
        assert!(microphone_section_visible(Some(
            LiveKind::LocalLiveTranscription
        )));
        assert!(microphone_section_visible(Some(LiveKind::LocalStt)));
    }
}
