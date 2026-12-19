//! DeskDive v1 TOML generation, launcher state, validation and atomic writes.

use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use url::Url;

use crate::catalog::{BillingSource, OPENCODE_LIVE_BASE_URL};
use crate::local_server::{LocalServerSettings, LocalServerToml};
pub use crate::paths::ConfigPaths;
use crate::paths::{GENERATED_HEADER, GENERATED_MARKER};

pub const OPENCODE_CREDENTIAL_NAME: &str = "opencode_api_key";
pub const OPENCODE_ENV: &str = "OPENCODE_API_KEY";
pub const GEMINI_CREDENTIAL_NAME: &str = "gemini_api_key";
pub const GEMINI_ENV: &str = "GEMINI_API_KEY";
pub const OPENAI_REALTIME_CREDENTIAL_NAME: &str = "openai_realtime_api_key";
pub const OPENAI_ENV: &str = "OPENAI_API_KEY";
pub const LIVE_CREDENTIAL_NAME: &str = "live_api_key";
pub const SPEECH_CREDENTIAL_NAME: &str = "speech_api_key";

pub const GEMINI_LIVE_DEFAULT_ENDPOINT: &str = "wss://generativelanguage.googleapis.com";
pub const OPENAI_REALTIME_DEFAULT_ENDPOINT: &str = "wss://api.openai.com/v1/realtime";
pub const LOCAL_REALTIME_DEFAULT_ENDPOINT: &str = "ws://127.0.0.1:8000/v1/realtime";
pub const LOCAL_STT_DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080/v1";
pub const LOCAL_LIVE_TRANSCRIPTION_DEFAULT_ENDPOINT: &str = "ws://127.0.0.1:8000/v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopSelection {
    pub provider_id: String,
    pub model: String,
}

impl DesktopSelection {
    pub fn new(provider_id: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            provider_id: provider_id.into(),
            model: model.into(),
        }
    }

    pub fn billing(&self) -> Result<BillingSource, String> {
        BillingSource::from_provider(&self.provider_id).ok_or_else(|| {
            format!(
                "Unsupported OpenCode desktop provider '{}'.",
                self.provider_id
            )
        })
    }

    pub fn endpoint(&self) -> Result<&'static str, String> {
        Ok(self.billing()?.endpoint())
    }

    pub fn validate(&self) -> Result<(), String> {
        self.billing()?;
        validate_model_id(&self.model).map(|_| ())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LiveKind {
    None,
    OpenCodeLive,
    GeminiLive,
    OpenAiRealtime,
    LocalRealtime,
    LocalStt,
    LocalLiveTranscription,
}

impl LiveKind {
    pub const ALL: [Self; 7] = [
        Self::None,
        Self::OpenCodeLive,
        Self::GeminiLive,
        Self::OpenAiRealtime,
        Self::LocalRealtime,
        Self::LocalStt,
        Self::LocalLiveTranscription,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None — no voice or live talk",
            Self::OpenCodeLive => "OpenCode live (hosted realtime)",
            Self::GeminiLive => "External Gemini Live",
            Self::OpenAiRealtime => "External OpenAI Realtime",
            Self::LocalRealtime => "Local compatible realtime",
            Self::LocalStt => "Local compatible STT",
            Self::LocalLiveTranscription => "Local live transcription (WebSocket)",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::None => "Text and desktop control only. Speech stays disabled in DeskDive.",
            Self::OpenCodeLive => {
                "OpenCode-hosted realtime voice model. Billed from your Console balance, not the Go allowance. Needs the openai-live wire adapter, which upstream DeskDive does not have yet."
            }
            Self::GeminiLive => {
                "Full-duplex Gemini Live WebSocket with your own Google API key. Billing is handled by Google."
            }
            Self::OpenAiRealtime => {
                "OpenAI Realtime WebSocket (or a custom compatible endpoint) with your own OpenAI key."
            }
            Self::LocalRealtime => {
                "Self-hosted OpenAI Realtime-compatible WebSocket server (for example vLLM, sglang, or whisper servers). No key is required unless your server asks for one."
            }
            Self::LocalStt => {
                "OpenAI-compatible speech-to-text HTTP server feeds your OpenCode desktop model. Voice input only; upstream DeskDive has no TTS reply role."
            }
            Self::LocalLiveTranscription => {
                "Speech-only OpenAI Realtime-compatible transcription WebSocket server (for example WhisperLiveKit) streams partial transcripts into your OpenCode desktop model. No key is required unless your server asks for one."
            }
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::OpenCodeLive => "opencode_live",
            Self::GeminiLive => "gemini_live",
            Self::OpenAiRealtime => "openai_realtime",
            Self::LocalRealtime => "local_realtime",
            Self::LocalStt => "local_stt",
            Self::LocalLiveTranscription => "local_live_transcription",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveSource {
    None,
    OpenCodeLive {
        model: String,
    },
    GeminiLive {
        model: String,
        endpoint: String,
    },
    OpenAiRealtime {
        model: String,
        endpoint: String,
    },
    LocalRealtime {
        model: String,
        endpoint: String,
        has_api_key: bool,
    },
    LocalStt {
        model: String,
        endpoint: String,
        has_api_key: bool,
    },
    LocalLiveTranscription {
        model: String,
        endpoint: String,
        has_api_key: bool,
    },
}

impl LiveSource {
    pub fn kind(&self) -> LiveKind {
        match self {
            Self::None => LiveKind::None,
            Self::OpenCodeLive { .. } => LiveKind::OpenCodeLive,
            Self::GeminiLive { .. } => LiveKind::GeminiLive,
            Self::OpenAiRealtime { .. } => LiveKind::OpenAiRealtime,
            Self::LocalRealtime { .. } => LiveKind::LocalRealtime,
            Self::LocalStt { .. } => LiveKind::LocalStt,
            Self::LocalLiveTranscription { .. } => LiveKind::LocalLiveTranscription,
        }
    }

    pub fn label(&self) -> &'static str {
        self.kind().label()
    }

    pub fn model(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::OpenCodeLive { model }
            | Self::GeminiLive { model, .. }
            | Self::OpenAiRealtime { model, .. }
            | Self::LocalRealtime { model, .. }
            | Self::LocalStt { model, .. }
            | Self::LocalLiveTranscription { model, .. } => Some(model),
        }
    }

    pub fn endpoint(&self) -> Option<&str> {
        match self {
            Self::None | Self::OpenCodeLive { .. } => None,
            Self::GeminiLive { endpoint, .. }
            | Self::OpenAiRealtime { endpoint, .. }
            | Self::LocalRealtime { endpoint, .. }
            | Self::LocalStt { endpoint, .. }
            | Self::LocalLiveTranscription { endpoint, .. } => Some(endpoint),
        }
    }

    /// Credentials that must be stored in addition to the OpenCode key.
    pub fn extra_credential_name(&self) -> Option<&'static str> {
        match self {
            Self::None | Self::OpenCodeLive { .. } => None,
            Self::GeminiLive { .. } => Some(GEMINI_CREDENTIAL_NAME),
            Self::OpenAiRealtime { .. } => Some(OPENAI_REALTIME_CREDENTIAL_NAME),
            Self::LocalRealtime { has_api_key, .. } => has_api_key.then_some(LIVE_CREDENTIAL_NAME),
            Self::LocalStt { has_api_key, .. }
            | Self::LocalLiveTranscription { has_api_key, .. } => {
                has_api_key.then_some(SPEECH_CREDENTIAL_NAME)
            }
        }
    }

    pub fn writes_live_config(&self) -> bool {
        matches!(
            self,
            Self::OpenCodeLive { .. }
                | Self::GeminiLive { .. }
                | Self::OpenAiRealtime { .. }
                | Self::LocalRealtime { .. }
        )
    }

    pub fn launch_supported(&self) -> bool {
        matches!(
            self,
            Self::GeminiLive { .. } | Self::OpenAiRealtime { .. } | Self::LocalRealtime { .. }
        )
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::None => Ok(()),
            Self::OpenCodeLive { model } => validate_model_id(model).map(|_| ()),
            Self::GeminiLive { model, endpoint } => {
                validate_model_id(model)?;
                validate_endpoint(endpoint, &["ws", "wss"]).map(|_| ())
            }
            Self::OpenAiRealtime { model, endpoint }
            | Self::LocalRealtime {
                model, endpoint, ..
            }
            | Self::LocalLiveTranscription {
                model, endpoint, ..
            } => {
                validate_model_id(model)?;
                validate_endpoint(endpoint, &["ws", "wss"]).map(|_| ())
            }
            Self::LocalStt {
                model, endpoint, ..
            } => {
                validate_model_id(model)?;
                validate_endpoint(endpoint, &["http", "https"]).map(|_| ())
            }
        }
    }

    pub fn note(&self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::OpenCodeLive { .. } => Some(
                "OpenCode live uses OpenAI's Live API (not OpenAI Realtime). Upstream DeskDive does not ship the openai-live wire adapter yet, so deskdive-live.toml is saved for a future fork update, but live launch stays disabled.",
            ),
            Self::GeminiLive { .. } => None,
            Self::OpenAiRealtime { .. } => None,
            Self::LocalRealtime { .. } => None,
            Self::LocalStt { .. } => Some(
                "Local STT is written into deskdive.toml as the speech route; DeskDive replies with text only (upstream has no TTS output role).",
            ),
            Self::LocalLiveTranscription { .. } => Some(
                "Local live transcription is written into deskdive.toml as the speech route; DeskDive replies with text only (upstream has no TTS output role).",
            ),
        }
    }
}

pub fn validate_model_id(raw: &str) -> Result<String, String> {
    let model = raw.trim();
    if model.is_empty() {
        return Err("Enter a model ID.".into());
    }
    if model.len() > 200 || model.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Model ID must be a single token without spaces.".into());
    }
    Ok(model.to_owned())
}

pub fn validate_endpoint(raw: &str, allowed_schemes: &[&str]) -> Result<String, String> {
    let endpoint = raw.trim();
    if endpoint.is_empty() {
        return Err("Endpoint is required.".into());
    }
    if endpoint.len() > 2048
        || endpoint
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Endpoint must be a URL without spaces.".into());
    }
    let url = Url::parse(endpoint).map_err(|_| "Endpoint is not a valid URL.".to_string())?;
    if !allowed_schemes.contains(&url.scheme()) {
        let expected = allowed_schemes
            .iter()
            .map(|scheme| format!("{scheme}://"))
            .collect::<Vec<_>>()
            .join(" or ");
        return Err(format!("Endpoint must start with {expected}."));
    }
    if url.host().is_none() {
        return Err("Endpoint must include a host.".into());
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("Endpoint must not include credentials, a query, or a fragment.".into());
    }
    Ok(endpoint.to_owned())
}

#[derive(Serialize)]
struct TomlProvider {
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    credential_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key_env: Option<String>,
}

impl TomlProvider {
    fn new(kind: &str, endpoint: Option<&str>, model: Option<&str>) -> Self {
        Self {
            kind: kind.to_owned(),
            endpoint: endpoint.map(str::to_owned),
            model: model.map(str::to_owned),
            credential_name: None,
            api_key_env: None,
        }
    }

    fn credential(mut self, name: &str, env: Option<&str>) -> Self {
        self.credential_name = Some(name.to_owned());
        self.api_key_env = env.map(str::to_owned);
        self
    }
}

#[derive(Serialize)]
struct TomlRoutes {
    speech: String,
    brain: String,
    decide: String,
    motor: String,
    verify: String,
}

impl TomlRoutes {
    fn desktop(speech: &str) -> Self {
        Self {
            speech: speech.to_owned(),
            brain: "opencode_desktop".to_owned(),
            decide: "local".to_owned(),
            motor: "direct".to_owned(),
            verify: "os".to_owned(),
        }
    }

    fn live() -> Self {
        Self {
            speech: "passthrough".to_owned(),
            brain: "live".to_owned(),
            decide: "local".to_owned(),
            motor: "direct".to_owned(),
            verify: "os".to_owned(),
        }
    }
}

#[derive(Serialize)]
struct TomlControl {
    model_timeout_secs: u64,
    action_block_enabled: bool,
}

#[derive(Serialize)]
struct TomlUi {
    locale: String,
    onboarding_completed: bool,
}

#[derive(Serialize)]
struct TomlDoc {
    version: u32,
    providers: BTreeMap<String, TomlProvider>,
    routing: TomlRoutes,
    control: TomlControl,
    ui: TomlUi,
}

impl TomlDoc {
    fn new(providers: BTreeMap<String, TomlProvider>, routing: TomlRoutes) -> Self {
        Self {
            version: 1,
            providers,
            routing,
            control: TomlControl {
                model_timeout_secs: 60,
                action_block_enabled: false,
            },
            ui: TomlUi {
                locale: "en".to_owned(),
                onboarding_completed: true,
            },
        }
    }
}

pub fn desktop_config_toml(
    desktop: &DesktopSelection,
    live: &LiveSource,
) -> Result<String, String> {
    desktop.validate()?;
    live.validate()?;
    let mut providers = BTreeMap::new();
    providers.insert(
        "opencode_desktop".to_owned(),
        TomlProvider::new(
            "openai-compat",
            Some(desktop.endpoint()?),
            Some(&validate_model_id(&desktop.model)?),
        )
        .credential(OPENCODE_CREDENTIAL_NAME, Some(OPENCODE_ENV)),
    );
    let speech = match live {
        LiveSource::LocalStt {
            model,
            endpoint,
            has_api_key,
        } => {
            let mut provider = TomlProvider::new(
                "openai-transcribe",
                Some(&validate_endpoint(endpoint, &["http", "https"])?),
                Some(&validate_model_id(model)?),
            );
            if *has_api_key {
                provider = provider.credential(SPEECH_CREDENTIAL_NAME, None);
            }
            providers.insert("speech".to_owned(), provider);
            "speech"
        }
        LiveSource::LocalLiveTranscription {
            model,
            endpoint,
            has_api_key,
        } => {
            let mut provider = TomlProvider::new(
                "openai-realtime",
                Some(&validate_endpoint(endpoint, &["ws", "wss"])?),
                Some(&validate_model_id(model)?),
            );
            if *has_api_key {
                provider = provider.credential(SPEECH_CREDENTIAL_NAME, None);
            }
            providers.insert("speech".to_owned(), provider);
            "speech"
        }
        _ => "disabled",
    };
    let doc = TomlDoc::new(providers, TomlRoutes::desktop(speech));
    let body = toml::to_string(&doc)
        .map_err(|e| format!("Could not serialize desktop configuration: {e}"))?;
    let full = format!("{GENERATED_HEADER}{body}");
    toml::from_str::<toml::Value>(&full)
        .map_err(|e| format!("Generated desktop configuration was invalid: {e}"))?;
    Ok(full)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedLiveConfig {
    pub toml: String,
    pub launch_supported: bool,
    pub note: Option<&'static str>,
}

pub fn live_config_toml(live: &LiveSource) -> Result<Option<GeneratedLiveConfig>, String> {
    live.validate()?;
    let (provider, launch_supported) = match live {
        LiveSource::None
        | LiveSource::LocalStt { .. }
        | LiveSource::LocalLiveTranscription { .. } => return Ok(None),
        LiveSource::OpenCodeLive { model } => (
            TomlProvider::new(
                "openai-live",
                Some(OPENCODE_LIVE_BASE_URL),
                Some(model.trim()),
            )
            .credential(OPENCODE_CREDENTIAL_NAME, Some(OPENCODE_ENV)),
            false,
        ),
        LiveSource::GeminiLive { model, endpoint } => (
            TomlProvider::new(
                "gemini-live",
                Some(&validate_endpoint(endpoint, &["ws", "wss"])?),
                Some(model.trim()),
            )
            .credential(GEMINI_CREDENTIAL_NAME, Some(GEMINI_ENV)),
            true,
        ),
        LiveSource::OpenAiRealtime { model, endpoint } => (
            TomlProvider::new(
                "openai-realtime",
                Some(&validate_endpoint(endpoint, &["ws", "wss"])?),
                Some(model.trim()),
            )
            .credential(OPENAI_REALTIME_CREDENTIAL_NAME, Some(OPENAI_ENV)),
            true,
        ),
        LiveSource::LocalRealtime {
            model,
            endpoint,
            has_api_key,
        } => {
            let mut provider = TomlProvider::new(
                "openai-realtime",
                Some(&validate_endpoint(endpoint, &["ws", "wss"])?),
                Some(model.trim()),
            );
            if *has_api_key {
                provider = provider.credential(LIVE_CREDENTIAL_NAME, None);
            }
            (provider, true)
        }
    };
    let mut providers = BTreeMap::new();
    providers.insert("live".to_owned(), provider);
    let doc = TomlDoc::new(providers, TomlRoutes::live());
    let body = toml::to_string(&doc)
        .map_err(|e| format!("Could not serialize live configuration: {e}"))?;
    let mut extra = String::new();
    if !launch_supported {
        extra.push_str(
            "# NOTE: this file is saved for a future openai-live adapter; upstream DeskDive cannot load it yet.\n",
        );
    }
    let full = format!("{GENERATED_HEADER}{extra}{body}");
    toml::from_str::<toml::Value>(&full)
        .map_err(|e| format!("Generated live configuration was invalid: {e}"))?;
    Ok(Some(GeneratedLiveConfig {
        toml: full,
        launch_supported,
        note: live.note(),
    }))
}

#[derive(Serialize)]
struct AudioToml<'a> {
    input_device: &'a str,
}

#[derive(Serialize)]
struct LauncherState<'a> {
    version: u32,
    desktop_provider: &'a str,
    desktop_model: &'a str,
    desktop_billing: &'a str,
    desktop_endpoint: &'a str,
    desktop_credential_name: &'a str,
    live_source: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_model: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_endpoint: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    live_credential_name: Option<&'a str>,
    live_launch_supported: bool,
    live_config_written: bool,
    desktop_config: String,
    live_config: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_server: Option<LocalServerToml>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audio: Option<AudioToml<'a>>,
}

fn normalize_input_device(raw: Option<&str>) -> Result<Option<String>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let name = raw.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.chars().any(char::is_control) {
        return Err("Input device name must be a single line without control characters.".into());
    }
    if name.len() > 512 {
        return Err("Input device name is too long (maximum 512 bytes).".into());
    }
    Ok(Some(name.to_owned()))
}

pub fn state_toml(
    desktop: &DesktopSelection,
    live: &LiveSource,
    paths: &ConfigPaths,
    live_config_written: bool,
) -> Result<String, String> {
    state_toml_with_settings(desktop, live, paths, live_config_written, None, None)
}

/// Generate launcher state, optionally including the additive `[local_server]` settings table.
pub fn state_toml_with_local_server(
    desktop: &DesktopSelection,
    live: &LiveSource,
    paths: &ConfigPaths,
    live_config_written: bool,
    local_server: Option<&LocalServerSettings>,
) -> Result<String, String> {
    state_toml_with_settings(
        desktop,
        live,
        paths,
        live_config_written,
        local_server,
        None,
    )
}

/// Generate launcher state, optionally including the additive `[local_server]`
/// settings table and the additive `[audio] input_device` selection.
///
/// `input_device` is `None` for System default, which omits the `[audio]` table.
pub fn state_toml_with_settings(
    desktop: &DesktopSelection,
    live: &LiveSource,
    paths: &ConfigPaths,
    live_config_written: bool,
    local_server: Option<&LocalServerSettings>,
    input_device: Option<&str>,
) -> Result<String, String> {
    desktop.validate()?;
    live.validate()?;
    let billing = desktop.billing()?;
    let local_server = local_server
        .map(LocalServerToml::from_settings)
        .transpose()?;
    let input_device = normalize_input_device(input_device)?;
    let audio = input_device
        .as_deref()
        .map(|input_device| AudioToml { input_device });
    let state = LauncherState {
        version: 1,
        desktop_provider: &desktop.provider_id,
        desktop_model: &desktop.model,
        desktop_billing: billing.key(),
        desktop_endpoint: desktop.endpoint()?,
        desktop_credential_name: OPENCODE_CREDENTIAL_NAME,
        live_source: live.kind().key(),
        live_model: live.model(),
        live_endpoint: live.endpoint(),
        live_credential_name: live.extra_credential_name(),
        live_launch_supported: live.launch_supported(),
        live_config_written,
        desktop_config: paths.desktop_config.display().to_string(),
        live_config: paths.live_config.display().to_string(),
        local_server,
        audio,
    };
    let body =
        toml::to_string(&state).map_err(|e| format!("Could not serialize launcher state: {e}"))?;
    let full = format!("{GENERATED_HEADER}{body}");
    toml::from_str::<toml::Value>(&full)
        .map_err(|e| format!("Generated launcher state was invalid: {e}"))?;
    Ok(full)
}

/// Non-secret launcher selections restored on startup from `onboarding.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SavedLauncherState {
    pub desktop: Option<DesktopSelection>,
    pub live_kind: Option<LiveKind>,
    pub live_model: Option<String>,
    pub live_endpoint: Option<String>,
    pub input_device: Option<String>,
}

/// Parse saved launcher selections from state TOML.
///
/// Missing, legacy, unknown, or invalid fields are ignored and yield defaults.
/// Secret-like or unknown keys are never read.
pub fn parse_saved_launcher_state(source: &str) -> SavedLauncherState {
    let Ok(value) = toml::from_str::<toml::Value>(source) else {
        return SavedLauncherState::default();
    };
    let Some(table) = value.as_table() else {
        return SavedLauncherState::default();
    };
    let string_field = |key: &str| -> Option<String> {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };

    let desktop = match (
        string_field("desktop_provider"),
        string_field("desktop_model"),
    ) {
        (Some(provider), Some(model)) => validate_model_id(&model).ok().and_then(|model| {
            let selection = DesktopSelection::new(provider, model);
            selection.validate().ok().map(|()| selection)
        }),
        _ => None,
    };

    let live_kind = string_field("live_source").and_then(|key| LiveKind::from_key(&key));
    let live_model = match live_kind {
        Some(LiveKind::None) | None => None,
        Some(_) => string_field("live_model").and_then(|model| validate_model_id(&model).ok()),
    };
    let live_endpoint = match live_kind {
        Some(
            LiveKind::GeminiLive
            | LiveKind::OpenAiRealtime
            | LiveKind::LocalRealtime
            | LiveKind::LocalLiveTranscription,
        ) => string_field("live_endpoint")
            .and_then(|endpoint| validate_endpoint(&endpoint, &["ws", "wss"]).ok()),
        Some(LiveKind::LocalStt) => string_field("live_endpoint")
            .and_then(|endpoint| validate_endpoint(&endpoint, &["http", "https"]).ok()),
        _ => None,
    };
    let input_device = table
        .get("audio")
        .and_then(toml::Value::as_table)
        .and_then(|audio| audio.get("input_device"))
        .and_then(toml::Value::as_str)
        .and_then(|raw| normalize_input_device(Some(raw)).ok().flatten());

    SavedLauncherState {
        desktop,
        live_kind,
        live_model,
        live_endpoint,
        input_device,
    }
}

/// Load saved non-secret launcher selections; missing or unreadable state yields defaults.
pub fn load_saved_launcher_state(path: &Path) -> SavedLauncherState {
    match fs::read_to_string(path) {
        Ok(source) => parse_saved_launcher_state(&source),
        Err(_) => SavedLauncherState::default(),
    }
}

static UNIQUE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileOutcome {
    pub path: PathBuf,
    pub changed: bool,
    pub backup: Option<PathBuf>,
}

fn io_err(context: &str, path: &Path, error: std::io::Error) -> String {
    format!("{context} {} ({})", path.display(), error.kind())
}

fn backup_existing(path: &Path) -> Result<PathBuf, String> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "System clock is before the Unix epoch.".to_string())?
        .as_millis();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("Invalid file name for {}", path.display()))?;
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for counter in 0u32..10_000 {
        let suffix = if counter == 0 {
            format!("{file_name}.bak-{millis}")
        } else {
            format!("{file_name}.bak-{millis}-{counter}")
        };
        let candidate = parent.join(suffix);
        if !candidate.exists() {
            fs::copy(path, &candidate).map_err(|e| io_err("Could not back up", path, e))?;
            return Ok(candidate);
        }
    }
    Err(format!(
        "Could not choose a backup name for {}",
        path.display()
    ))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| io_err("Could not create directory for", path, e))?;
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("Invalid file name for {}", path.display()))?;
    let unique = UNIQUE.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        unique
    ));
    let result = (|| -> Result<(), String> {
        let mut file = fs::File::create(&temp).map_err(|e| io_err("Could not create", &temp, e))?;
        file.write_all(bytes)
            .map_err(|e| io_err("Could not write", &temp, e))?;
        file.sync_all()
            .map_err(|e| io_err("Could not sync", &temp, e))?;
        drop(file);
        fs::rename(&temp, path).map_err(|e| io_err("Could not replace", path, e))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Write a generated file atomically, backing up a differing existing file.
pub fn write_generated_file(path: &Path, content: &str) -> Result<FileOutcome, String> {
    let existing = match fs::read(path) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_err("Could not read", path, error)),
    };
    if existing.as_deref() == Some(content.as_bytes()) {
        return Ok(FileOutcome {
            path: path.to_path_buf(),
            changed: false,
            backup: None,
        });
    }
    let backup = if existing.is_some() {
        Some(backup_existing(path)?)
    } else {
        None
    };
    atomic_write(path, content.as_bytes())?;
    Ok(FileOutcome {
        path: path.to_path_buf(),
        changed: true,
        backup,
    })
}

pub fn is_generated_file(path: &Path) -> bool {
    match fs::read_to_string(path) {
        Ok(source) => source.starts_with(GENERATED_MARKER),
        Err(_) => false,
    }
}

/// Remove a stale generated live config (after backing it up), never a user file.
pub fn remove_generated_file_if_ours(path: &Path) -> Result<Option<FileOutcome>, String> {
    let existing = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io_err("Could not read", path, error)),
    };
    if !existing.starts_with(GENERATED_MARKER) {
        return Ok(None);
    }
    let backup = backup_existing(path)?;
    fs::remove_file(path).map_err(|e| io_err("Could not remove stale generated file", path, e))?;
    Ok(Some(FileOutcome {
        path: path.to_path_buf(),
        changed: true,
        backup: Some(backup),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop(provider: &str) -> DesktopSelection {
        DesktopSelection::new(provider, "deepseek-v4.1-flash")
    }

    fn parse(source: &str) -> toml::Value {
        toml::from_str(source).unwrap()
    }

    #[test]
    fn desktop_go_config_uses_go_endpoint_and_credential_reference() {
        let live = LiveSource::None;
        let source = desktop_config_toml(&desktop("opencode-go"), &live).unwrap();
        assert!(source.starts_with(GENERATED_MARKER));
        let value = parse(&source);
        assert_eq!(value["version"].as_integer(), Some(1));
        let provider = &value["providers"]["opencode_desktop"];
        assert_eq!(provider["kind"].as_str(), Some("openai-compat"));
        assert_eq!(
            provider["endpoint"].as_str(),
            Some("https://opencode.ai/inference/go/openai/v1")
        );
        assert_eq!(provider["model"].as_str(), Some("deepseek-v4.1-flash"));
        assert_eq!(
            provider["credential_name"].as_str(),
            Some("opencode_api_key")
        );
        assert_eq!(provider["api_key_env"].as_str(), Some("OPENCODE_API_KEY"));
        assert_eq!(value["routing"]["speech"].as_str(), Some("disabled"));
        assert_eq!(value["routing"]["brain"].as_str(), Some("opencode_desktop"));
        assert_eq!(value["routing"]["decide"].as_str(), Some("local"));
        assert_eq!(value["routing"]["motor"].as_str(), Some("direct"));
        assert_eq!(value["routing"]["verify"].as_str(), Some("os"));
        assert_eq!(
            value["control"]["model_timeout_secs"].as_integer(),
            Some(60)
        );
        assert_eq!(value["ui"]["onboarding_completed"].as_bool(), Some(true));
    }

    #[test]
    fn desktop_console_config_uses_console_endpoint() {
        let source = desktop_config_toml(&desktop("opencode"), &LiveSource::None).unwrap();
        let value = parse(&source);
        assert_eq!(
            value["providers"]["opencode_desktop"]["endpoint"].as_str(),
            Some("https://opencode.ai/inference/openai/v1")
        );
    }

    #[test]
    fn local_stt_is_written_into_desktop_config_and_supports_optional_key() {
        let live = LiveSource::LocalStt {
            model: "whisper-1".into(),
            endpoint: "http://127.0.0.1:8080/v1".into(),
            has_api_key: true,
        };
        let source = desktop_config_toml(&desktop("opencode-go"), &live).unwrap();
        let value = parse(&source);
        let speech = &value["providers"]["speech"];
        assert_eq!(speech["kind"].as_str(), Some("openai-transcribe"));
        assert_eq!(
            speech["endpoint"].as_str(),
            Some("http://127.0.0.1:8080/v1")
        );
        assert_eq!(speech["model"].as_str(), Some("whisper-1"));
        assert_eq!(speech["credential_name"].as_str(), Some("speech_api_key"));
        assert_eq!(value["routing"]["speech"].as_str(), Some("speech"));
        assert_eq!(value["routing"]["brain"].as_str(), Some("opencode_desktop"));
        assert!(live_config_toml(&live).unwrap().is_none());

        let keyless = LiveSource::LocalStt {
            model: "whisper-1".into(),
            endpoint: "http://localhost:8080/v1".into(),
            has_api_key: false,
        };
        let value = parse(&desktop_config_toml(&desktop("opencode-go"), &keyless).unwrap());
        assert!(
            value["providers"]["speech"]
                .get("credential_name")
                .is_none()
        );
    }

    #[test]
    fn local_live_transcription_writes_realtime_speech_route_into_desktop_config() {
        let live = LiveSource::LocalLiveTranscription {
            model: "whisper-1".into(),
            endpoint: "ws://127.0.0.1:8000/v1".into(),
            has_api_key: true,
        };
        let source = desktop_config_toml(&desktop("opencode-go"), &live).unwrap();
        let value = parse(&source);
        let speech = &value["providers"]["speech"];
        assert_eq!(speech["kind"].as_str(), Some("openai-realtime"));
        assert_eq!(speech["endpoint"].as_str(), Some("ws://127.0.0.1:8000/v1"));
        assert_eq!(speech["model"].as_str(), Some("whisper-1"));
        assert_eq!(speech["credential_name"].as_str(), Some("speech_api_key"));
        assert!(speech.get("api_key_env").is_none());
        assert_eq!(value["routing"]["speech"].as_str(), Some("speech"));
        assert_eq!(value["routing"]["brain"].as_str(), Some("opencode_desktop"));
        assert_eq!(value["routing"]["decide"].as_str(), Some("local"));
        assert!(!live.writes_live_config());
        assert!(!live.launch_supported());
        assert!(live_config_toml(&live).unwrap().is_none());

        let keyless = LiveSource::LocalLiveTranscription {
            model: "whisper-1".into(),
            endpoint: "ws://127.0.0.1:8000/v1".into(),
            has_api_key: false,
        };
        let value = parse(&desktop_config_toml(&desktop("opencode-go"), &keyless).unwrap());
        assert!(
            value["providers"]["speech"]
                .get("credential_name")
                .is_none()
        );
        assert!(
            LiveSource::LocalLiveTranscription {
                model: "whisper-1".into(),
                endpoint: "http://127.0.0.1:8000/v1".into(),
                has_api_key: false,
            }
            .validate()
            .is_err()
        );
        assert!(
            LiveSource::LocalLiveTranscription {
                model: "".into(),
                endpoint: "ws://127.0.0.1:8000/v1".into(),
                has_api_key: false,
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn live_configs_match_supported_deskedive_wire_routes() {
        let gemini = LiveSource::GeminiLive {
            model: "gemini-4-live".into(),
            endpoint: "wss://generativelanguage.googleapis.com".into(),
        };
        let generated = live_config_toml(&gemini).unwrap().unwrap();
        assert!(generated.launch_supported);
        let value = parse(&generated.toml);
        let provider = &value["providers"]["live"];
        assert_eq!(provider["kind"].as_str(), Some("gemini-live"));
        assert_eq!(provider["credential_name"].as_str(), Some("gemini_api_key"));
        assert_eq!(provider["api_key_env"].as_str(), Some("GEMINI_API_KEY"));
        assert_eq!(value["routing"]["speech"].as_str(), Some("passthrough"));
        assert_eq!(value["routing"]["brain"].as_str(), Some("live"));

        let openai = LiveSource::OpenAiRealtime {
            model: "gpt-realtime".into(),
            endpoint: "wss://api.openai.com/v1/realtime".into(),
        };
        let value = parse(&live_config_toml(&openai).unwrap().unwrap().toml);
        let provider = &value["providers"]["live"];
        assert_eq!(provider["kind"].as_str(), Some("openai-realtime"));
        assert_eq!(provider["model"].as_str(), Some("gpt-realtime"));
        assert_eq!(
            provider["credential_name"].as_str(),
            Some("openai_realtime_api_key")
        );
        assert_eq!(provider["api_key_env"].as_str(), Some("OPENAI_API_KEY"));

        let local = LiveSource::LocalRealtime {
            model: "local-realtime".into(),
            endpoint: "ws://127.0.0.1:8000/v1/realtime".into(),
            has_api_key: false,
        };
        let value = parse(&live_config_toml(&local).unwrap().unwrap().toml);
        let provider = &value["providers"]["live"];
        assert_eq!(provider["kind"].as_str(), Some("openai-realtime"));
        assert!(provider.get("credential_name").is_none());
        assert!(provider.get("api_key_env").is_none());
    }

    #[test]
    fn opencode_live_is_saved_as_intended_but_not_launch_supported() {
        let live = LiveSource::OpenCodeLive {
            model: "gpt-live-1.1".into(),
        };
        let generated = live_config_toml(&live).unwrap().unwrap();
        assert!(!generated.launch_supported);
        assert!(generated.note.unwrap().contains("openai-live"));
        let value = parse(&generated.toml);
        let provider = &value["providers"]["live"];
        assert_eq!(provider["kind"].as_str(), Some("openai-live"));
        assert_eq!(
            provider["endpoint"].as_str(),
            Some("https://opencode.ai/inference/openai/v1")
        );
        assert_eq!(provider["model"].as_str(), Some("gpt-live-1.1"));
        assert_eq!(
            provider["credential_name"].as_str(),
            Some("opencode_api_key")
        );
        assert_eq!(value["routing"]["speech"].as_str(), Some("passthrough"));
        assert_eq!(value["routing"]["brain"].as_str(), Some("live"));
        assert!(!live.launch_supported());
        assert!(live.writes_live_config());
    }

    #[test]
    fn validators_mirror_deskedive_endpoint_constraints() {
        assert!(validate_model_id("gpt-live-1.1").is_ok());
        assert!(validate_model_id("model with space").is_err());
        assert!(validate_model_id("").is_err());
        assert!(validate_endpoint("wss://api.openai.com/v1/realtime", &["ws", "wss"]).is_ok());
        assert!(validate_endpoint("https://api.openai.com/v1", &["ws", "wss"]).is_err());
        assert!(validate_endpoint("wss://user:pass@host/v1", &["ws", "wss"]).is_err());
        assert!(validate_endpoint("wss://host/v1?x=1", &["ws", "wss"]).is_err());
        assert!(validate_endpoint("wss://host/v1#f", &["ws", "wss"]).is_err());
        assert!(validate_endpoint("http://127.0.0.1:8080/v1", &["http", "https"]).is_ok());
    }

    #[test]
    fn state_file_contains_no_secrets_and_records_choices() {
        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::GeminiLive {
            model: "gemini-4-live".into(),
            endpoint: "wss://generativelanguage.googleapis.com".into(),
        };
        let source = state_toml(&desktop("opencode-go"), &live, &paths, true).unwrap();
        let value = parse(&source);
        assert_eq!(value["version"].as_integer(), Some(1));
        assert_eq!(value["desktop_provider"].as_str(), Some("opencode-go"));
        assert_eq!(value["desktop_billing"].as_str(), Some("go_allowance"));
        assert_eq!(value["live_source"].as_str(), Some("gemini_live"));
        assert_eq!(value["live_model"].as_str(), Some("gemini-4-live"));
        assert_eq!(
            value["live_credential_name"].as_str(),
            Some("gemini_api_key")
        );
        assert_eq!(value["live_launch_supported"].as_bool(), Some(true));
        assert_eq!(value["live_config_written"].as_bool(), Some(true));
        assert!(!source.contains("api_key ="));
    }

    #[test]
    fn write_backs_up_changed_files_and_removes_only_generated_live_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("deskdive.toml");
        let first =
            write_generated_file(&path, &format!("{GENERATED_HEADER}version = 1\n")).unwrap();
        assert!(first.changed);
        assert!(first.backup.is_none());
        let same =
            write_generated_file(&path, &format!("{GENERATED_HEADER}version = 1\n")).unwrap();
        assert!(!same.changed);
        assert!(same.backup.is_none());

        let old = fs::read_to_string(&path).unwrap();
        let changed = write_generated_file(
            &path,
            &format!("{GENERATED_HEADER}version = 1\n# changed\n"),
        )
        .unwrap();
        assert!(changed.changed);
        let backup = changed.backup.unwrap();
        assert_eq!(fs::read_to_string(backup).unwrap(), old);

        let removed = remove_generated_file_if_ours(&path).unwrap().unwrap();
        assert!(removed.changed);
        assert!(!path.exists());
        assert!(removed.backup.unwrap().exists());

        let user_file = dir.path().join("deskdive-live.toml");
        fs::write(&user_file, "version = 1\n").unwrap();
        assert!(remove_generated_file_if_ours(&user_file).unwrap().is_none());
        assert!(user_file.exists());
    }

    #[test]
    fn state_toml_round_trips_local_server_settings_without_secrets() {
        use crate::local_server::{
            LocalServerProgram, load_local_server_settings, parse_local_server_state,
        };

        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::LocalLiveTranscription {
            model: "whisper-1".into(),
            endpoint: "ws://127.0.0.1:8123/v1".into(),
            has_api_key: false,
        };
        let settings = LocalServerSettings {
            program: LocalServerProgram::python(
                r"C:\Program Files\Python312\python.exe",
                vec!["-m".into(), "whisperlivekit".into()],
            ),
            backend: "faster-whisper".into(),
            backend_policy: "localagreement".into(),
            model: "large-v3".into(),
            language: "en".into(),
            host: "127.0.0.1".into(),
            port: 8123,
            extra_args: vec!["--vac".into()],
            env: BTreeMap::from([
                ("CUDA_VISIBLE_DEVICES".into(), "-1".into()),
                ("HF_HUB_OFFLINE".into(), "1".into()),
            ]),
        };
        let source = state_toml_with_local_server(
            &desktop("opencode-go"),
            &live,
            &paths,
            false,
            Some(&settings),
        )
        .unwrap();
        assert!(source.starts_with(GENERATED_MARKER));
        let value = parse(&source);
        let table = &value["local_server"];
        assert_eq!(table["program_kind"].as_str(), Some("python"));
        assert_eq!(
            table["program"].as_str(),
            Some(r"C:\Program Files\Python312\python.exe")
        );
        assert_eq!(table["program_args"].as_array().map(Vec::len), Some(2));
        assert_eq!(table["backend"].as_str(), Some("faster-whisper"));
        assert_eq!(table["backend_policy"].as_str(), Some("localagreement"));
        assert_eq!(table["model"].as_str(), Some("large-v3"));
        assert_eq!(table["language"].as_str(), Some("en"));
        assert_eq!(table["host"].as_str(), Some("127.0.0.1"));
        assert_eq!(table["port"].as_integer(), Some(8123));
        assert_eq!(table["extra_args"].as_array().map(Vec::len), Some(1));
        assert_eq!(table["env"]["CUDA_VISIBLE_DEVICES"].as_str(), Some("-1"));
        assert_eq!(
            parse_local_server_state(&source).unwrap(),
            Some(settings.clone())
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("onboarding.toml");
        fs::write(&path, &source).unwrap();
        assert_eq!(load_local_server_settings(&path).unwrap(), Some(settings));

        assert!(!source.contains("api_key ="));
        assert!(!source.contains("sk-"));
        assert!(!source.contains("api-token"));
        assert!(source.contains("Secrets are not stored here"));
    }

    #[test]
    fn state_toml_omits_local_server_when_unset_and_stays_parseable() {
        use crate::local_server::parse_local_server_state;

        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::None;
        let legacy = state_toml(&desktop("opencode-go"), &live, &paths, false).unwrap();
        let value = parse(&legacy);
        assert!(value.get("local_server").is_none());
        assert!(value.get("audio").is_none());
        assert_eq!(parse_local_server_state(&legacy).unwrap(), None);

        let explicit_none =
            state_toml_with_local_server(&desktop("opencode-go"), &live, &paths, false, None)
                .unwrap();
        assert_eq!(legacy, explicit_none);
    }

    #[test]
    fn state_toml_rejects_invalid_local_server_settings() {
        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::None;
        let zero_port = LocalServerSettings {
            port: 0,
            ..LocalServerSettings::default()
        };
        assert!(
            state_toml_with_local_server(
                &desktop("opencode-go"),
                &live,
                &paths,
                false,
                Some(&zero_port)
            )
            .is_err()
        );

        let secret_env = LocalServerSettings {
            env: BTreeMap::from([("OPENAI_API_KEY".into(), "sk-secret".into())]),
            ..LocalServerSettings::default()
        };
        let error = state_toml_with_local_server(
            &desktop("opencode-go"),
            &live,
            &paths,
            false,
            Some(&secret_env),
        )
        .unwrap_err();
        assert!(error.contains("secret"));
    }

    #[test]
    fn saved_state_parses_live_transcription_selection_and_ignores_secrets() {
        let source = r#"# Generated by deskdive-opencode launcher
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
unknown_field = "ignored"

[local_server]
program_kind = "wlk"
program = 'C:\wlk\wlk.exe'
backend = "faster-whisper"
backend_policy = "localagreement"
model = "base"
language = "en"
host = "127.0.0.1"
port = 8000
"#;
        let saved = parse_saved_launcher_state(source);
        assert_eq!(
            saved,
            SavedLauncherState {
                desktop: Some(DesktopSelection::new("opencode-go", "deepseek-v4.1-flash")),
                live_kind: Some(LiveKind::LocalLiveTranscription),
                live_model: Some("whisper-1".into()),
                live_endpoint: Some("ws://127.0.0.1:8000/v1".into()),
                input_device: None,
            }
        );

        let without_secret_or_unknown_keys = parse_saved_launcher_state(
            &source
                .lines()
                .filter(|line| !line.contains("_key") && !line.contains("unknown_field"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        assert_eq!(saved, without_secret_or_unknown_keys);
        let rendered = format!("{saved:?}");
        assert!(!rendered.contains("sk-"));
        assert!(!rendered.contains("secret"));
        assert!(!rendered.contains("ignored"));
    }

    #[test]
    fn saved_state_maps_every_live_source_kind_and_endpoint_scheme() {
        let keys = [
            ("none", LiveKind::None),
            ("opencode_live", LiveKind::OpenCodeLive),
            ("gemini_live", LiveKind::GeminiLive),
            ("openai_realtime", LiveKind::OpenAiRealtime),
            ("local_realtime", LiveKind::LocalRealtime),
            ("local_stt", LiveKind::LocalStt),
            ("local_live_transcription", LiveKind::LocalLiveTranscription),
        ];
        for (key, kind) in keys {
            assert_eq!(LiveKind::from_key(key), Some(kind));
            let source = format!(
                "live_source = \"{key}\"\nlive_model = \"model-1\"\nlive_endpoint = \"{}\"\n",
                if kind == LiveKind::LocalStt {
                    "http://127.0.0.1:8080/v1"
                } else {
                    "ws://127.0.0.1:8000/v1"
                }
            );
            let saved = parse_saved_launcher_state(&source);
            assert_eq!(saved.live_kind, Some(kind));
            match kind {
                LiveKind::None => {
                    assert_eq!(saved.live_model, None);
                    assert_eq!(saved.live_endpoint, None);
                }
                LiveKind::OpenCodeLive => {
                    assert_eq!(saved.live_model.as_deref(), Some("model-1"));
                    assert_eq!(saved.live_endpoint, None);
                }
                _ => {
                    assert_eq!(saved.live_model.as_deref(), Some("model-1"));
                    assert!(saved.live_endpoint.is_some());
                }
            }
        }
        assert_eq!(LiveKind::from_key("unknown_source"), None);

        let wrong_ws_for_stt = parse_saved_launcher_state(
            "live_source = \"local_stt\"\nlive_endpoint = \"ws://127.0.0.1:8000/v1\"\n",
        );
        assert_eq!(wrong_ws_for_stt.live_kind, Some(LiveKind::LocalStt));
        assert_eq!(wrong_ws_for_stt.live_endpoint, None);

        let wrong_http_for_gemini = parse_saved_launcher_state(
            "live_source = \"gemini_live\"\nlive_endpoint = \"http://127.0.0.1:8000/v1\"\n",
        );
        assert_eq!(wrong_http_for_gemini.live_kind, Some(LiveKind::GeminiLive));
        assert_eq!(wrong_http_for_gemini.live_endpoint, None);
    }

    #[test]
    fn saved_state_handles_absent_legacy_and_invalid_state_gracefully() {
        assert_eq!(
            parse_saved_launcher_state(""),
            SavedLauncherState::default()
        );
        assert_eq!(
            parse_saved_launcher_state("not = [valid toml"),
            SavedLauncherState::default()
        );

        // Legacy state without desktop or live fields keeps defaults.
        let legacy = parse_saved_launcher_state(
            "version = 1\n\
             desktop_config = 'C:\\Users\\example\\deskdive.toml'\n\
             live_config = 'C:\\Users\\example\\deskdive-live.toml'\n",
        );
        assert_eq!(legacy, SavedLauncherState::default());

        // Partial migrated state restores only the usable fields.
        let migrated = parse_saved_launcher_state(
            "live_source = \"gemini_live\"\nlive_model = \"gemini-4-live\"\nlive_endpoint = \"wss://generativelanguage.googleapis.com\"\n",
        );
        assert_eq!(migrated.desktop, None);
        assert_eq!(migrated.live_kind, Some(LiveKind::GeminiLive));
        assert_eq!(migrated.live_model.as_deref(), Some("gemini-4-live"));
        assert_eq!(
            migrated.live_endpoint.as_deref(),
            Some("wss://generativelanguage.googleapis.com")
        );

        // Invalid values are dropped without dropping other valid fields.
        let invalid = parse_saved_launcher_state(
            "desktop_provider = \"unsupported\"\n\
             desktop_model = \"deepseek-v4.1-flash\"\n\
             live_source = \"local_stt\"\n\
             live_model = \"model with space\"\n\
             live_endpoint = \"http://127.0.0.1:8080/v1\"\n",
        );
        assert_eq!(invalid.desktop, None);
        assert_eq!(invalid.live_kind, Some(LiveKind::LocalStt));
        assert_eq!(invalid.live_model, None);
        assert_eq!(
            invalid.live_endpoint.as_deref(),
            Some("http://127.0.0.1:8080/v1")
        );

        let missing_model = parse_saved_launcher_state("desktop_provider = \"opencode-go\"\n");
        assert_eq!(missing_model.desktop, None);

        let unknown_source = parse_saved_launcher_state(
            "live_source = \"unknown_source\"\nlive_model = \"model-1\"\nlive_endpoint = \"ws://127.0.0.1:8000/v1\"\n",
        );
        assert_eq!(unknown_source, SavedLauncherState::default());
    }

    #[test]
    fn saved_state_load_reads_file_and_defaults_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("onboarding.toml");
        assert_eq!(
            load_saved_launcher_state(&path),
            SavedLauncherState::default()
        );

        fs::write(
            &path,
            "desktop_provider = \"opencode\"\n\
             desktop_model = \"gpt-5\"\n\
             live_source = \"local_stt\"\n\
             live_model = \"whisper-1\"\n\
             live_endpoint = \"http://127.0.0.1:8080/v1\"\n",
        )
        .unwrap();
        let saved = load_saved_launcher_state(&path);
        assert_eq!(
            saved.desktop,
            Some(DesktopSelection::new("opencode", "gpt-5"))
        );
        assert_eq!(saved.live_kind, Some(LiveKind::LocalStt));
        assert_eq!(saved.live_model.as_deref(), Some("whisper-1"));
        assert_eq!(
            saved.live_endpoint.as_deref(),
            Some("http://127.0.0.1:8080/v1")
        );
    }

    #[test]
    fn generated_state_round_trips_into_saved_launcher_selections() {
        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::LocalLiveTranscription {
            model: "whisper-1".into(),
            endpoint: "ws://127.0.0.1:8000/v1".into(),
            has_api_key: false,
        };
        let source = state_toml(&desktop("opencode-go"), &live, &paths, false).unwrap();
        let saved = parse_saved_launcher_state(&source);
        assert_eq!(saved.desktop, Some(desktop("opencode-go")));
        assert_eq!(saved.live_kind, Some(LiveKind::LocalLiveTranscription));
        assert_eq!(saved.live_model.as_deref(), Some("whisper-1"));
        assert_eq!(
            saved.live_endpoint.as_deref(),
            Some("ws://127.0.0.1:8000/v1")
        );
    }

    #[test]
    fn state_toml_round_trips_audio_input_device_without_secrets() {
        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::LocalStt {
            model: "whisper-1".into(),
            endpoint: "http://127.0.0.1:8080/v1".into(),
            has_api_key: false,
        };
        let source = state_toml_with_settings(
            &desktop("opencode-go"),
            &live,
            &paths,
            false,
            None,
            Some("  USB Headset  "),
        )
        .unwrap();
        assert!(source.starts_with(GENERATED_MARKER));
        let value = parse(&source);
        assert_eq!(value["audio"]["input_device"].as_str(), Some("USB Headset"));
        assert!(!source.contains("api_key ="));
        assert!(!source.contains("sk-"));
        let saved = parse_saved_launcher_state(&source);
        assert_eq!(saved.input_device.as_deref(), Some("USB Headset"));
        assert_eq!(saved.live_kind, Some(LiveKind::LocalStt));

        let default_source =
            state_toml_with_settings(&desktop("opencode-go"), &live, &paths, false, None, None)
                .unwrap();
        let value = parse(&default_source);
        assert!(value.get("audio").is_none());
        assert_eq!(
            parse_saved_launcher_state(&default_source).input_device,
            None
        );

        let blank = state_toml_with_settings(
            &desktop("opencode-go"),
            &live,
            &paths,
            false,
            None,
            Some("   "),
        )
        .unwrap();
        assert_eq!(blank, default_source);

        let error = state_toml_with_settings(
            &desktop("opencode-go"),
            &live,
            &paths,
            false,
            None,
            Some("bad\nname"),
        )
        .unwrap_err();
        assert!(error.contains("single line"));
    }

    #[test]
    fn state_toml_combines_local_server_and_audio_tables() {
        let paths = ConfigPaths::for_home(Path::new("C:/Users/example"));
        let live = LiveSource::LocalLiveTranscription {
            model: "whisper-1".into(),
            endpoint: "ws://127.0.0.1:8000/v1".into(),
            has_api_key: false,
        };
        let settings = LocalServerSettings::default();
        let source = state_toml_with_settings(
            &desktop("opencode-go"),
            &live,
            &paths,
            false,
            Some(&settings),
            Some("USB Mic"),
        )
        .unwrap();
        let value = parse(&source);
        assert_eq!(value["local_server"]["port"].as_integer(), Some(8000));
        assert_eq!(value["audio"]["input_device"].as_str(), Some("USB Mic"));
        let saved = parse_saved_launcher_state(&source);
        assert_eq!(saved.input_device.as_deref(), Some("USB Mic"));
        assert_eq!(saved.live_kind, Some(LiveKind::LocalLiveTranscription));
    }

    #[test]
    fn saved_state_parses_audio_input_device_and_drops_invalid_values() {
        let named = parse_saved_launcher_state("[audio]\ninput_device = \"  USB Headset  \"\n");
        assert_eq!(named.input_device.as_deref(), Some("USB Headset"));
        assert_eq!(named.live_kind, None);

        let absent =
            parse_saved_launcher_state("version = 1\ndesktop_provider = \"opencode-go\"\n");
        assert_eq!(absent.input_device, None);
        assert_eq!(parse_saved_launcher_state("").input_device, None);
        let legacy = parse_saved_launcher_state(
            "version = 1\ndesktop_config = 'C:\\example\\deskdive.toml'\n",
        );
        assert_eq!(legacy.input_device, None);

        let blank = parse_saved_launcher_state("[audio]\ninput_device = \"   \"\n");
        assert_eq!(blank.input_device, None);
        let wrong_type = parse_saved_launcher_state("[audio]\ninput_device = 42\n");
        assert_eq!(wrong_type.input_device, None);
        let top_level = parse_saved_launcher_state("input_device = \"USB Headset\"\n");
        assert_eq!(top_level.input_device, None);
        let control = parse_saved_launcher_state("[audio]\ninput_device = \"bad\\nname\"\n");
        assert_eq!(control.input_device, None);
        let unknown = parse_saved_launcher_state(
            "[audio]\ninput_device = \"USB Headset\"\nsecret = \"sk-x\"\n",
        );
        assert_eq!(unknown.input_device.as_deref(), Some("USB Headset"));
        assert!(!format!("{unknown:?}").contains("sk-x"));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("onboarding.toml");
        fs::write(
            &path,
            "[audio]\ninput_device = \"USB Headset\"\napi_key = \"sk-secret\"\n",
        )
        .unwrap();
        let loaded = load_saved_launcher_state(&path);
        assert_eq!(loaded.input_device.as_deref(), Some("USB Headset"));
        assert!(!format!("{loaded:?}").contains("sk-"));
        assert_eq!(
            load_saved_launcher_state(&dir.path().join("missing.toml")).input_device,
            None
        );
    }
}
