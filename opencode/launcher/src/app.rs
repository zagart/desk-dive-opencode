//! Three-step egui onboarding wizard.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::catalog::{self, Catalog};
use crate::config::{
    self, ConfigPaths, DesktopSelection, GEMINI_LIVE_DEFAULT_ENDPOINT,
    LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT, LOCAL_REALTIME_DEFAULT_ENDPOINT,
    LOCAL_STT_DEFAULT_ENDPOINT, LiveKind, LiveSource, OPENAI_REALTIME_DEFAULT_ENDPOINT,
};
use crate::deskdive::{self, LaunchTarget};
use crate::paths;
use crate::save::{self, CredentialInput, SavePlan, SaveReport};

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
    live_kind: Option<LiveKind>,
    opencode_live_model: Option<String>,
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
        let auth_available = paths::opencode_auth_path()
            .map(|path| path.is_file())
            .unwrap_or(false);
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
            live_kind: None,
            opencode_live_model: None,
            show_live_keys: false,
            gemini_model: String::new(),
            gemini_endpoint: GEMINI_LIVE_DEFAULT_ENDPOINT.to_owned(),
            gemini_key: String::new(),
            openai_model: String::new(),
            openai_endpoint: OPENAI_REALTIME_DEFAULT_ENDPOINT.to_owned(),
            openai_key: String::new(),
            local_realtime_model: String::new(),
            local_realtime_endpoint: LOCAL_REALTIME_DEFAULT_ENDPOINT.to_owned(),
            local_realtime_key: String::new(),
            local_stt_model: String::new(),
            local_stt_endpoint: LOCAL_STT_DEFAULT_ENDPOINT.to_owned(),
            local_stt_key: String::new(),
            local_live_model: String::new(),
            local_live_endpoint: LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT.to_owned(),
            local_live_key: String::new(),
            launch_target: LaunchTarget::ConsoleUi,
            binary: deskdive::locate_binary(),
            paths: paths::default_paths(),
            save_state: SaveState::Idle,
            save_tx,
            save_rx,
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
                    self.desktop_selected = catalog
                        .desktop
                        .iter()
                        .position(|candidate| candidate.recommended)
                        .or_else(|| (!catalog.desktop.is_empty()).then_some(0));
                    self.opencode_live_model = previous_live_model.filter(|model| {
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
        let plan = SavePlan {
            desktop,
            live,
            credentials,
            launch_target,
        };
        self.save_state = SaveState::Running;
        let tx = self.save_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = save::save_and_maybe_launch(&binary, &paths, &plan);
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

    fn render_models(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.label(
            egui::RichText::new("Step 2 — Desktop model and live-talk source")
                .strong()
                .size(18.0),
        );
        ui.add_space(4.0);
        ui.label(
            "Choose the model that plans desktop work, then explicitly choose what powers live talk. \
             No live source is preselected.",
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
                if ui.radio(selected, kind.label()).clicked() {
                    self.live_kind = Some(kind);
                }
                let selected = self.live_kind == Some(kind);
                ui.indent(kind.key(), |ui| {
                    let weak = ui.visuals().weak_text_color();
                    wrapped_label(ui, kind.description(), Some(weak), false);
                    if selected {
                        ui.add_space(4.0);
                        self.render_live_fields(ui, kind);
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

    fn render_live_fields(&mut self, ui: &mut egui::Ui, kind: LiveKind) {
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
            }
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
        });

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
