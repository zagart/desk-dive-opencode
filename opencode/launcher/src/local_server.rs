//! Local WhisperLiveKit server settings, validation, launcher-state TOML, and command builder.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::net::{IpAddr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::validate_model_id;

pub const DEFAULT_WLK_PROGRAM: &str = "wlk";
pub const DEFAULT_BACKEND: &str = "faster-whisper";
pub const DEFAULT_BACKEND_POLICY: &str = "localagreement";
pub const DEFAULT_MODEL: &str = "base";
pub const DEFAULT_LANGUAGE: &str = "en";
pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 8000;
pub const SESSION_IDLE_TIMEOUT_FLAG: &str = "--session-idle-timeout";
pub const SESSION_IDLE_TIMEOUT_VALUE: &str = "0";

pub const WLK_BIN_ENV: &str = "WLK_BIN";
pub const WLK_PYTHON_ENV: &str = "WLK_PYTHON";
pub const LOCAL_SERVER_LOG_FILE: &str = "wlk.log";

const MAX_FIELD_LEN: usize = 200;
const MAX_PATH_LEN: usize = 4096;
const MAX_ARG_LEN: usize = 4096;
const MAX_PYTHON_ARGS: usize = 128;
const MAX_ENV_KEY_LEN: usize = 256;
const MAX_ENV_VALUE_LEN: usize = 4096;
const MAX_HEALTH_BODY_BYTES: usize = 16 * 1024;
const MAX_LOG_TAIL_BYTES: u64 = 8 * 1024;
const LOG_SUMMARY_CHARS: usize = 400;
const HEALTH_SUMMARY_CHARS: usize = 200;
const DEFAULT_PYTHON_ARGS: [&str; 2] = ["-m", "whisperlivekit"];

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const MANAGED_FLAGS: [&str; 7] = [
    "--backend",
    "--backend-policy",
    "--model",
    "--lan",
    "--host",
    "--port",
    "--session-idle-timeout",
];

/// How the launcher starts WhisperLiveKit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalServerProgram {
    /// A `wlk` executable (absolute path or a name resolved on `PATH`).
    Wlk { path: String },
    /// A Python interpreter plus prefix arguments (for example `python -m whisperlivekit`).
    Python { python: String, args: Vec<String> },
}

impl LocalServerProgram {
    pub fn wlk(path: impl Into<String>) -> Self {
        Self::Wlk { path: path.into() }
    }

    pub fn python(python: impl Into<String>, args: impl IntoIterator<Item = String>) -> Self {
        Self::Python {
            python: python.into(),
            args: args.into_iter().collect(),
        }
    }

    pub fn executable(&self) -> &str {
        match self {
            Self::Wlk { path } => path,
            Self::Python { python, .. } => python,
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        self.validated().map(|_| ())
    }

    pub fn validated(&self) -> Result<Self, String> {
        match self {
            Self::Wlk { path } => Ok(Self::Wlk {
                path: validate_program_path("WLK program", path)?,
            }),
            Self::Python { python, args } => {
                let python = validate_program_path("Python executable", python)?;
                if args.is_empty() {
                    return Err(
                        "Python program requires at least one argument (for example -m whisperlivekit)."
                            .into(),
                    );
                }
                if args.len() > MAX_PYTHON_ARGS {
                    return Err(format!(
                        "Python program accepts at most {MAX_PYTHON_ARGS} arguments."
                    ));
                }
                let args = args
                    .iter()
                    .map(|arg| validate_argument("Python argument", arg))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Self::Python { python, args })
            }
        }
    }
}

/// Settings for the launcher-managed local WhisperLiveKit server.
///
/// These settings contain no credentials: API keys stay in DeskDive's private credential store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalServerSettings {
    pub program: LocalServerProgram,
    pub backend: String,
    pub backend_policy: String,
    pub model: String,
    pub language: String,
    pub host: String,
    pub port: u16,
    pub extra_args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl Default for LocalServerSettings {
    fn default() -> Self {
        Self {
            program: LocalServerProgram::wlk(DEFAULT_WLK_PROGRAM),
            backend: DEFAULT_BACKEND.to_owned(),
            backend_policy: DEFAULT_BACKEND_POLICY.to_owned(),
            model: DEFAULT_MODEL.to_owned(),
            language: DEFAULT_LANGUAGE.to_owned(),
            host: DEFAULT_HOST.to_owned(),
            port: DEFAULT_PORT,
            extra_args: Vec::new(),
            env: BTreeMap::new(),
        }
    }
}

/// Executable and argument vector for spawning the local server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalServerCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
}

impl LocalServerSettings {
    pub fn validate(&self) -> Result<(), String> {
        self.validated().map(|_| ())
    }

    /// Validate every field and return a normalized copy.
    pub fn validated(&self) -> Result<Self, String> {
        Ok(Self {
            program: self.program.validated()?,
            backend: validate_token("Backend", &self.backend, MAX_FIELD_LEN)?,
            backend_policy: validate_token("Backend policy", &self.backend_policy, MAX_FIELD_LEN)?,
            model: validate_model_id(&self.model)?,
            language: validate_language(&self.language)?,
            host: validate_host(&self.host)?,
            port: validate_port(self.port)?,
            extra_args: validate_extra_args(&self.extra_args)?,
            env: validate_env(&self.env)?,
        })
    }

    /// Derived OpenAI Realtime-compatible transcription endpoint (`ws://host:port/v1`).
    pub fn endpoint(&self) -> Result<String, String> {
        let host = validate_host(&self.host)?;
        let port = validate_port(self.port)?;
        Ok(format!("ws://{}/v1", authority(&host, port)))
    }

    /// Derived health-check URL (`http://host:port/health`).
    pub fn health_url(&self) -> Result<String, String> {
        let host = validate_host(&self.host)?;
        let port = validate_port(self.port)?;
        Ok(format!("http://{}/health", authority(&host, port)))
    }

    /// Build the `wlk serve ...` argument vector, always ending with `--session-idle-timeout 0`.
    pub fn wlk_args(&self) -> Result<Vec<String>, String> {
        Ok(self.validated()?.build_wlk_args())
    }

    /// Build the full process command, including any Python prefix arguments and extra env.
    pub fn command(&self) -> Result<LocalServerCommand, String> {
        let settings = self.validated()?;
        let (program, mut args) = match &settings.program {
            LocalServerProgram::Wlk { path } => (path.clone(), Vec::new()),
            LocalServerProgram::Python { python, args } => (python.clone(), args.clone()),
        };
        args.extend(settings.build_wlk_args());
        Ok(LocalServerCommand {
            program,
            args,
            env: settings.env,
        })
    }

    fn build_wlk_args(&self) -> Vec<String> {
        let mut args = vec![
            "serve".to_owned(),
            "--backend".to_owned(),
            self.backend.clone(),
            "--backend-policy".to_owned(),
            self.backend_policy.clone(),
            "--model".to_owned(),
            self.model.clone(),
            "--lan".to_owned(),
            self.language.clone(),
            "--host".to_owned(),
            self.host.clone(),
            "--port".to_owned(),
            self.port.to_string(),
        ];
        args.extend(self.extra_args.iter().cloned());
        args.push(SESSION_IDLE_TIMEOUT_FLAG.to_owned());
        args.push(SESSION_IDLE_TIMEOUT_VALUE.to_owned());
        args
    }
}

fn authority(host: &str, port: u16) -> String {
    if host.parse::<Ipv6Addr>().is_ok() {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn validate_program_path(label: &str, raw: &str) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{label} is required."));
    }
    if value.len() > MAX_PATH_LEN || value.chars().any(char::is_control) {
        return Err(format!(
            "{label} must be at most {MAX_PATH_LEN} bytes and contain no control characters."
        ));
    }
    Ok(value.to_owned())
}

fn validate_token(label: &str, raw: &str, max_len: usize) -> Result<String, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{label} is required."));
    }
    if value.len() > max_len || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(format!(
            "{label} must be a single token without spaces (at most {max_len} bytes)."
        ));
    }
    Ok(value.to_owned())
}

fn validate_language(raw: &str) -> Result<String, String> {
    let language = validate_token("Language", raw, 64)?;
    if !language
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ','))
    {
        return Err("Language must contain only ASCII letters, digits, '-', '_' or ','.".into());
    }
    Ok(language)
}

/// Validate a host as an IP address or DNS hostname.
pub fn validate_host(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty() {
        return Err("Host is required.".into());
    }
    if host.len() > 253 || host.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Host must be a single IP address or hostname without spaces.".into());
    }
    if host.parse::<IpAddr>().is_ok() {
        return Ok(host.to_owned());
    }
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return Err("Host must be a valid IPv4/IPv6 address or hostname.".into());
    }
    let valid_hostname = host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    });
    if !valid_hostname {
        return Err("Host must be a valid IPv4/IPv6 address or hostname.".into());
    }
    Ok(host.to_owned())
}

/// Validate a TCP port; port 0 is rejected because the endpoint/health URLs are derived from it.
pub fn validate_port(port: u16) -> Result<u16, String> {
    if port == 0 {
        return Err("Port must be between 1 and 65535.".into());
    }
    Ok(port)
}

pub fn parse_port(raw: &str) -> Result<u16, String> {
    let port = raw
        .trim()
        .parse::<u16>()
        .map_err(|_| "Port must be a number between 1 and 65535.".to_string())?;
    validate_port(port)
}

fn is_managed_flag(arg: &str) -> bool {
    MANAGED_FLAGS.iter().any(|flag| {
        arg == *flag
            || arg
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
    })
}

fn validate_argument(label: &str, raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err(format!("{label} must not be empty."));
    }
    if raw.len() > MAX_ARG_LEN || raw.chars().any(char::is_control) {
        return Err(format!(
            "{label} must be at most {MAX_ARG_LEN} bytes and contain no control characters."
        ));
    }
    Ok(raw.to_owned())
}

fn validate_extra_args(extra_args: &[String]) -> Result<Vec<String>, String> {
    extra_args
        .iter()
        .map(|arg| {
            let arg = validate_argument("Extra argument", arg)?;
            if is_managed_flag(&arg) {
                return Err(format!(
                    "Extra argument '{arg}' overrides a managed WLK flag; use the dedicated local-server setting instead."
                ));
            }
            Ok(arg)
        })
        .collect()
}

fn is_valid_env_key(key: &str) -> bool {
    if key.is_empty() || key.len() > MAX_ENV_KEY_LEN {
        return false;
    }
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn looks_like_secret_env_key(key: &str) -> bool {
    key.split(|c: char| !c.is_ascii_alphanumeric())
        .map(str::to_ascii_uppercase)
        .any(|token| {
            matches!(
                token.as_str(),
                "KEY"
                    | "APIKEY"
                    | "TOKEN"
                    | "SECRET"
                    | "PASSWORD"
                    | "PASSWD"
                    | "CREDENTIAL"
                    | "CREDENTIALS"
            )
        })
}

fn validate_env(env: &BTreeMap<String, String>) -> Result<BTreeMap<String, String>, String> {
    let mut normalized = BTreeMap::new();
    for (key, value) in env {
        if !is_valid_env_key(key) {
            return Err(format!(
                "Environment variable name '{key}' is invalid; use letters, digits and '_' (not starting with a digit)."
            ));
        }
        if looks_like_secret_env_key(key) {
            return Err(format!(
                "Environment variable '{key}' looks like a secret; launcher state does not store secrets."
            ));
        }
        if value.len() > MAX_ENV_VALUE_LEN || value.chars().any(char::is_control) {
            return Err(format!(
                "Environment variable '{key}' value must be at most {MAX_ENV_VALUE_LEN} bytes and contain no control characters."
            ));
        }
        normalized.insert(key.clone(), value.clone());
    }
    Ok(normalized)
}

/// Serialized `[local_server]` table stored inside `onboarding.toml`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct LocalServerToml {
    #[serde(skip_serializing_if = "Option::is_none")]
    program_kind: Option<String>,
    program: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    program_args: Vec<String>,
    backend: String,
    backend_policy: String,
    model: String,
    language: String,
    host: String,
    port: u16,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    extra_args: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<String, String>,
}

impl Default for LocalServerToml {
    fn default() -> Self {
        Self {
            program_kind: None,
            program: DEFAULT_WLK_PROGRAM.to_owned(),
            program_args: Vec::new(),
            backend: DEFAULT_BACKEND.to_owned(),
            backend_policy: DEFAULT_BACKEND_POLICY.to_owned(),
            model: DEFAULT_MODEL.to_owned(),
            language: DEFAULT_LANGUAGE.to_owned(),
            host: DEFAULT_HOST.to_owned(),
            port: DEFAULT_PORT,
            extra_args: Vec::new(),
            env: BTreeMap::new(),
        }
    }
}

impl LocalServerToml {
    pub(crate) fn from_settings(settings: &LocalServerSettings) -> Result<Self, String> {
        let settings = settings.validated()?;
        let (program_kind, program, program_args) = match settings.program {
            LocalServerProgram::Wlk { path } => ("wlk", path, Vec::new()),
            LocalServerProgram::Python { python, args } => ("python", python, args),
        };
        Ok(Self {
            program_kind: Some(program_kind.to_owned()),
            program,
            program_args,
            backend: settings.backend,
            backend_policy: settings.backend_policy,
            model: settings.model,
            language: settings.language,
            host: settings.host,
            port: settings.port,
            extra_args: settings.extra_args,
            env: settings.env,
        })
    }

    pub(crate) fn into_settings(self) -> Result<LocalServerSettings, String> {
        let kind = match self.program_kind.as_deref() {
            Some(kind) => kind.trim().to_ascii_lowercase(),
            None if !self.program_args.is_empty() => "python".to_owned(),
            None => "wlk".to_owned(),
        };
        let program = match kind.as_str() {
            "wlk" => {
                if !self.program_args.is_empty() {
                    return Err(
                        "Launcher [local_server] program_args is only valid when program_kind = \"python\"."
                            .into(),
                    );
                }
                LocalServerProgram::Wlk { path: self.program }
            }
            "python" => LocalServerProgram::Python {
                python: self.program,
                args: self.program_args,
            },
            other => {
                return Err(format!(
                    "Launcher [local_server] program_kind '{other}' is not supported; use \"wlk\" or \"python\"."
                ));
            }
        };
        LocalServerSettings {
            program,
            backend: self.backend,
            backend_policy: self.backend_policy,
            model: self.model,
            language: self.language,
            host: self.host,
            port: self.port,
            extra_args: self.extra_args,
            env: self.env,
        }
        .validated()
    }
}

/// Parse the additive `[local_server]` table from launcher state TOML.
///
/// Returns `Ok(None)` when the state file predates the table or the table is absent.
pub fn parse_local_server_state(source: &str) -> Result<Option<LocalServerSettings>, String> {
    let document = toml::from_str::<toml::Value>(source)
        .map_err(|e| format!("Launcher state is not valid TOML: {e}"))?;
    let Some(value) = document.get("local_server") else {
        return Ok(None);
    };
    let table = value
        .clone()
        .try_into::<LocalServerToml>()
        .map_err(|e| format!("Launcher [local_server] settings are invalid: {e}"))?;
    table.into_settings().map(Some)
}

/// Load saved local-server settings from `onboarding.toml` at launcher startup.
pub fn load_local_server_settings(path: &Path) -> Result<Option<LocalServerSettings>, String> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "Could not read launcher state {} ({})",
                path.display(),
                error.kind()
            ));
        }
    };
    parse_local_server_state(&source)
}

// ---------------------------------------------------------------------------
// WLK discovery
// ---------------------------------------------------------------------------

/// Where a discovered WhisperLiveKit candidate came from (highest priority first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CandidateSource {
    /// Explicit environment override (`WLK_BIN` or `WLK_PYTHON`).
    EnvOverride(&'static str),
    /// The program saved in launcher settings.
    SavedSetting,
    /// The first `wlk` executable found on `PATH`.
    PathVar,
    /// The active `VIRTUAL_ENV`.
    VirtualEnv,
    /// A well-known virtualenv root containing `wlk`.
    VenvLocation(PathBuf),
}

impl CandidateSource {
    pub fn label(&self) -> String {
        match self {
            Self::EnvOverride(name) => (*name).to_owned(),
            Self::SavedSetting => "saved setting".to_owned(),
            Self::PathVar => "PATH".to_owned(),
            Self::VirtualEnv => "VIRTUAL_ENV".to_owned(),
            Self::VenvLocation(root) => format!("venv {}", root.display()),
        }
    }
}

/// A validated WhisperLiveKit launch candidate with its resolved executable file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WlkCandidate {
    pub program: LocalServerProgram,
    pub resolved_executable: PathBuf,
    pub source: CandidateSource,
}

/// A candidate that was found but rejected (missing file, not executable, invalid saved setting).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedCandidate {
    pub raw: String,
    pub source: CandidateSource,
    pub reason: String,
    pub explicit_override: bool,
}

/// Ordered discovery result. `candidates` are valid and priority-ordered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub candidates: Vec<WlkCandidate>,
    pub rejected: Vec<RejectedCandidate>,
}

impl DiscoveryReport {
    /// Highest-priority valid candidate, if any.
    pub fn best(&self) -> Option<&WlkCandidate> {
        self.candidates.first()
    }

    /// Preferred candidate, failing when an explicit `WLK_BIN`/`WLK_PYTHON` override is invalid.
    pub fn select(&self) -> Result<Option<&WlkCandidate>, String> {
        if let Some(rejected) = self.rejected.iter().find(|r| r.explicit_override) {
            return Err(format!(
                "{} override is invalid: {}",
                rejected.source.label(),
                rejected.reason
            ));
        }
        Ok(self.best())
    }
}

/// Inputs for deterministic discovery (tests supply temp paths instead of process env).
#[derive(Clone, Debug, Default)]
pub struct DiscoveryInputs {
    pub wlk_bin: Option<String>,
    pub wlk_python: Option<String>,
    pub path_var: Option<String>,
    pub virtual_env: Option<String>,
    pub home_dir: Option<PathBuf>,
    pub temp_dir: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub saved: Option<LocalServerProgram>,
}

impl DiscoveryInputs {
    pub fn from_env(saved: Option<LocalServerProgram>) -> Self {
        let env_string =
            |name: &str| env::var_os(name).map(|value| value.to_string_lossy().into_owned());
        Self {
            wlk_bin: env_string(WLK_BIN_ENV),
            wlk_python: env_string(WLK_PYTHON_ENV),
            path_var: env_string("PATH"),
            virtual_env: env_string("VIRTUAL_ENV"),
            home_dir: home_dir_from_env(),
            temp_dir: Some(env::temp_dir()),
            cwd: env::current_dir().ok(),
            saved,
        }
    }
}

/// Discover WLK candidates using the current process environment.
pub fn discover_local_server(saved: Option<&LocalServerProgram>) -> DiscoveryReport {
    discover_local_server_with(&DiscoveryInputs::from_env(saved.cloned()))
}

/// Deterministic discovery from explicit inputs.
///
/// Priority: `WLK_BIN`, `WLK_PYTHON`, the saved setting, `wlk` on `PATH`,
/// `VIRTUAL_ENV`, then common virtualenv roots (temp `opencode/wlk-venv`,
/// home locations, and project-local `.venv`/`venv`). Duplicate executables are
/// reported once under the first source that found them.
pub fn discover_local_server_with(inputs: &DiscoveryInputs) -> DiscoveryReport {
    let mut report = DiscoveryReport::default();
    let mut seen: Vec<String> = Vec::new();
    let path_var = inputs.path_var.as_deref();
    let cwd = inputs.cwd.as_deref();

    if let Some(raw) = nonempty(inputs.wlk_bin.as_deref()) {
        match resolve_executable(raw, path_var, cwd) {
            Ok(resolved) => add_wlk_candidate(
                &mut report,
                &mut seen,
                resolved,
                CandidateSource::EnvOverride(WLK_BIN_ENV),
            ),
            Err(reason) => report.rejected.push(RejectedCandidate {
                raw: raw.to_owned(),
                source: CandidateSource::EnvOverride(WLK_BIN_ENV),
                reason,
                explicit_override: true,
            }),
        }
    }

    if let Some(raw) = nonempty(inputs.wlk_python.as_deref()) {
        let source = CandidateSource::EnvOverride(WLK_PYTHON_ENV);
        match resolve_executable(raw, path_var, cwd) {
            Ok(resolved) => add_python_candidate(
                &mut report,
                &mut seen,
                resolved,
                default_python_args(),
                source,
            ),
            Err(reason) => report.rejected.push(RejectedCandidate {
                raw: raw.to_owned(),
                source,
                reason,
                explicit_override: true,
            }),
        }
    }

    if let Some(saved) = &inputs.saved {
        match saved {
            LocalServerProgram::Wlk { path } => match resolve_executable(path, path_var, cwd) {
                Ok(resolved) => add_wlk_candidate(
                    &mut report,
                    &mut seen,
                    resolved,
                    CandidateSource::SavedSetting,
                ),
                Err(reason) => report.rejected.push(RejectedCandidate {
                    raw: path.clone(),
                    source: CandidateSource::SavedSetting,
                    reason,
                    explicit_override: false,
                }),
            },
            LocalServerProgram::Python { python, args } => {
                if args.is_empty() {
                    report.rejected.push(RejectedCandidate {
                        raw: python.clone(),
                        source: CandidateSource::SavedSetting,
                        reason: "Python program requires at least one argument (for example -m whisperlivekit)."
                            .into(),
                        explicit_override: false,
                    });
                } else {
                    match resolve_executable(python, path_var, cwd) {
                        Ok(resolved) => add_python_candidate(
                            &mut report,
                            &mut seen,
                            resolved,
                            args.clone(),
                            CandidateSource::SavedSetting,
                        ),
                        Err(reason) => report.rejected.push(RejectedCandidate {
                            raw: python.clone(),
                            source: CandidateSource::SavedSetting,
                            reason,
                            explicit_override: false,
                        }),
                    }
                }
            }
        }
    }

    if let Some(path_var) = path_var
        && let Some(resolved) = find_wlk_on_path(path_var)
    {
        add_wlk_candidate(&mut report, &mut seen, resolved, CandidateSource::PathVar);
    }

    let mut venv_roots: Vec<(PathBuf, CandidateSource)> = Vec::new();
    if let Some(virtual_env) = nonempty(inputs.virtual_env.as_deref()) {
        venv_roots.push((PathBuf::from(virtual_env), CandidateSource::VirtualEnv));
    }
    if let Some(temp_dir) = &inputs.temp_dir {
        let root = temp_dir.join("opencode").join("wlk-venv");
        venv_roots.push((root.clone(), CandidateSource::VenvLocation(root)));
    }
    if let Some(home_dir) = &inputs.home_dir {
        for root in common_home_venvs(home_dir) {
            venv_roots.push((root.clone(), CandidateSource::VenvLocation(root)));
        }
    }
    if let Some(cwd) = cwd {
        for root in [cwd.join(".venv"), cwd.join("venv")] {
            venv_roots.push((root.clone(), CandidateSource::VenvLocation(root)));
        }
    }

    let mut venv_seen: Vec<String> = Vec::new();
    for (root, source) in venv_roots {
        let root_key = normalized_path_key(&root);
        if venv_seen.contains(&root_key) {
            continue;
        }
        venv_seen.push(root_key);
        let candidate = venv_wlk_path(&root);
        if !candidate.is_file() {
            continue;
        }
        match validate_executable_file(&candidate) {
            Ok(()) => add_wlk_candidate(&mut report, &mut seen, candidate, source),
            Err(reason) => report.rejected.push(RejectedCandidate {
                raw: candidate.to_string_lossy().into_owned(),
                source,
                reason,
                explicit_override: false,
            }),
        }
    }

    report
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn default_python_args() -> Vec<String> {
    DEFAULT_PYTHON_ARGS
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect()
}

fn common_home_venvs(home_dir: &Path) -> [PathBuf; 4] {
    [
        home_dir.join(".local").join("share").join("whisperlivekit"),
        home_dir.join(".venv"),
        home_dir.join("venv"),
        home_dir.join(".local").join("venvs").join("whisperlivekit"),
    ]
}

fn venv_wlk_path(venv_root: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        venv_root
            .join("Scripts")
            .join(format!("wlk{}", std::env::consts::EXE_SUFFIX))
    }
    #[cfg(not(windows))]
    {
        venv_root.join("bin").join("wlk")
    }
}

fn resolve_executable(
    raw: &str,
    path_var: Option<&str>,
    cwd: Option<&Path>,
) -> Result<PathBuf, String> {
    let value = raw.trim();
    if value.is_empty() {
        return Err("path is empty".into());
    }
    let path = Path::new(value);
    if path.is_absolute() || value.chars().any(std::path::is_separator) {
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else if let Some(cwd) = cwd {
            cwd.join(path)
        } else {
            path.to_path_buf()
        };
        validate_executable_file(&candidate)?;
        return Ok(candidate);
    }
    let Some(path_var) = path_var else {
        return Err(format!("'{value}' was not found on PATH (PATH is not set)"));
    };
    let names = command_names(value);
    for dir in env::split_paths(Path::new(path_var)) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                validate_executable_file(&candidate)?;
                return Ok(candidate);
            }
        }
    }
    Err(format!("'{value}' was not found on PATH"))
}

fn find_wlk_on_path(path_var: &str) -> Option<PathBuf> {
    let names = command_names("wlk");
    for dir in env::split_paths(Path::new(path_var)) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() && validate_executable_file(&candidate).is_ok() {
                return Some(candidate);
            }
        }
    }
    None
}

fn command_names(name: &str) -> Vec<String> {
    let suffix = std::env::consts::EXE_SUFFIX;
    if suffix.is_empty() || Path::new(name).extension().is_some() {
        vec![name.to_owned()]
    } else {
        vec![format!("{name}{suffix}"), name.to_owned()]
    }
}

fn validate_executable_file(path: &Path) -> Result<(), String> {
    let metadata = fs::metadata(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => format!("file does not exist: {}", path.display()),
        _ => format!("cannot access {} ({})", path.display(), error.kind()),
    })?;
    if !metadata.is_file() {
        return Err(format!("not a file: {}", path.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return Err(format!("file is not executable: {}", path.display()));
        }
    }
    Ok(())
}

fn normalized_path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text.into_owned()
    }
}

fn candidate_key(resolved: &Path, program: &LocalServerProgram) -> String {
    let executable = normalized_path_key(resolved);
    match program {
        LocalServerProgram::Wlk { .. } => format!("wlk|{executable}"),
        LocalServerProgram::Python { args, .. } => {
            format!("python|{executable}|{}", args.join("\u{1f}"))
        }
    }
}

fn add_wlk_candidate(
    report: &mut DiscoveryReport,
    seen: &mut Vec<String>,
    resolved: PathBuf,
    source: CandidateSource,
) {
    let program = LocalServerProgram::wlk(resolved.to_string_lossy().into_owned());
    add_candidate(report, seen, program, resolved, source);
}

fn add_python_candidate(
    report: &mut DiscoveryReport,
    seen: &mut Vec<String>,
    resolved: PathBuf,
    args: Vec<String>,
    source: CandidateSource,
) {
    let program = LocalServerProgram::python(resolved.to_string_lossy().into_owned(), args);
    add_candidate(report, seen, program, resolved, source);
}

fn add_candidate(
    report: &mut DiscoveryReport,
    seen: &mut Vec<String>,
    program: LocalServerProgram,
    resolved: PathBuf,
    source: CandidateSource,
) {
    let key = candidate_key(&resolved, &program);
    if seen.contains(&key) {
        return;
    }
    seen.push(key);
    report.candidates.push(WlkCandidate {
        program,
        resolved_executable: resolved,
        source,
    });
}

/// Default log directory: `~/.config/deskdive-opencode/logs/`.
pub fn default_log_dir() -> PathBuf {
    default_log_dir_for(home_dir_from_env().as_deref())
}

/// Log directory for an explicit home directory (testable without touching the process env).
pub fn default_log_dir_for(home_dir: Option<&Path>) -> PathBuf {
    match home_dir {
        Some(home) => home.join(".config").join("deskdive-opencode").join("logs"),
        None => env::temp_dir().join("deskdive-opencode").join("logs"),
    }
}

fn home_dir_from_env() -> Option<PathBuf> {
    let env_path = |name: &str| {
        env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    #[cfg(windows)]
    {
        if let Some(profile) = env_path("USERPROFILE") {
            return Some(profile);
        }
        if let Some(drive) = env::var_os("HOMEDRIVE").filter(|v| !v.is_empty())
            && let Some(path) = env::var_os("HOMEPATH").filter(|v| !v.is_empty())
        {
            let mut home = PathBuf::from(drive);
            home.push(path);
            return Some(home);
        }
        if let Some(home) = env_path("HOME") {
            return Some(home);
        }
        None
    }
    #[cfg(not(windows))]
    {
        env_path("HOME")
    }
}

// ---------------------------------------------------------------------------
// Health check
// ---------------------------------------------------------------------------

/// Parsed result of one bounded `GET <health_url>` probe against WLK.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HealthReport {
    pub http_status: u16,
    pub status: Option<String>,
    pub ready: Option<bool>,
    pub backend: Option<String>,
    pub detail: Option<String>,
}

impl HealthReport {
    /// Healthy only when WLK answered HTTP 200 with `status = "ok"` and `ready = true`.
    pub fn is_healthy(&self) -> bool {
        self.http_status == 200 && self.status.as_deref() == Some("ok") && self.ready == Some(true)
    }

    pub fn describe(&self) -> String {
        let status = self.status.as_deref().unwrap_or("?");
        let ready = match self.ready {
            Some(true) => "true",
            Some(false) => "false",
            None => "?",
        };
        let mut text = format!("HTTP {}, status={status}, ready={ready}", self.http_status);
        if let Some(backend) = &self.backend {
            text.push_str(&format!(", backend={backend}"));
        }
        if let Some(detail) = &self.detail {
            text.push_str(&format!(", detail={detail}"));
        }
        if self.is_healthy() {
            format!("healthy ({text})")
        } else {
            text
        }
    }
}

/// Perform a bounded health probe against `url` using `ureq`.
///
/// Transport failures (connection refused, timeout) return `Err`. Any HTTP response,
/// including non-2xx or non-JSON bodies, returns an (unhealthy) `HealthReport`.
pub fn check_health(url: &str, timeout: Duration) -> Result<HealthReport, String> {
    let timeout = std::cmp::max(timeout, Duration::from_millis(1));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_write(timeout)
        .timeout_read(timeout)
        .timeout(timeout)
        .build();
    match agent.get(url).call() {
        Ok(response) => {
            let status = response.status();
            let body = read_health_body(response);
            Ok(parse_health_report(status, &body))
        }
        Err(ureq::Error::Status(status, response)) => {
            let body = read_health_body(response);
            Ok(parse_health_report(status, &body))
        }
        Err(ureq::Error::Transport(error)) => Err(format!("health check failed: {error}")),
    }
}

fn read_health_body(response: ureq::Response) -> String {
    let mut bytes = Vec::new();
    let mut reader = response.into_reader().take(MAX_HEALTH_BODY_BYTES as u64);
    let _ = reader.read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

fn parse_health_report(http_status: u16, body: &str) -> HealthReport {
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(value) => {
            let text_field = |name: &str, max_chars: usize| {
                value
                    .get(name)
                    .and_then(|field| field.as_str())
                    .map(|text| summarize_text_prefix(text, max_chars))
                    .filter(|text| !text.is_empty())
            };
            let status = text_field("status", 64);
            let backend = text_field("backend", 64);
            let detail = text_field("error", HEALTH_SUMMARY_CHARS)
                .or_else(|| text_field("message", HEALTH_SUMMARY_CHARS));
            HealthReport {
                http_status,
                ready: value.get("ready").and_then(|field| field.as_bool()),
                status,
                backend,
                detail,
            }
        }
        Err(error) => HealthReport {
            http_status,
            status: None,
            ready: None,
            backend: None,
            detail: Some(format!("health response was not valid JSON ({error})")),
        },
    }
}

fn summarize_text_prefix(text: &str, max_chars: usize) -> String {
    let cleaned: String = text
        .chars()
        .take(max_chars)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------------------------------------------------------------------------
// Managed process lifecycle
// ---------------------------------------------------------------------------

/// Timing knobs for health probes, readiness waits, and graceful stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalServerTiming {
    /// Per-request health probe timeout.
    pub health_timeout: Duration,
    /// Total time to wait for a spawned WLK process to become healthy.
    pub startup_timeout: Duration,
    /// Delay between readiness probes and early-exit checks.
    pub poll_interval: Duration,
    /// Grace period between graceful termination and forced kill (Unix process group).
    pub stop_grace: Duration,
}

impl Default for LocalServerTiming {
    fn default() -> Self {
        Self {
            health_timeout: Duration::from_secs(1),
            startup_timeout: Duration::from_secs(120),
            poll_interval: Duration::from_millis(250),
            stop_grace: Duration::from_secs(3),
        }
    }
}

/// Who owns the currently running local server process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerOwnership {
    /// Started by this launcher manager; stopped by `stop`/`Drop`.
    Managed,
    /// Already healthy when `start` was called; never stopped by the launcher.
    External,
}

/// UI/orchestrator-facing state of the local WLK server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalServerState {
    Stopped,
    Starting {
        pid: u32,
        log_path: PathBuf,
    },
    Running {
        ownership: ServerOwnership,
        pid: Option<u32>,
        log_path: Option<PathBuf>,
        health: Option<HealthReport>,
    },
    Failed {
        message: String,
        log_path: Option<PathBuf>,
    },
}

impl LocalServerState {
    pub fn pid(&self) -> Option<u32> {
        match self {
            Self::Starting { pid, .. } => Some(*pid),
            Self::Running { pid, .. } => *pid,
            Self::Stopped | Self::Failed { .. } => None,
        }
    }

    pub fn log_path(&self) -> Option<&Path> {
        match self {
            Self::Starting { log_path, .. } => Some(log_path),
            Self::Running { log_path, .. } | Self::Failed { log_path, .. } => log_path.as_deref(),
            Self::Stopped => None,
        }
    }

    pub fn is_managed(&self) -> bool {
        match self {
            Self::Starting { .. } => true,
            Self::Running { ownership, .. } => *ownership == ServerOwnership::Managed,
            Self::Stopped | Self::Failed { .. } => false,
        }
    }

    pub fn is_healthy(&self) -> bool {
        matches!(self, Self::Running { health: Some(health), .. } if health.is_healthy())
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Stopped => "Stopped",
            Self::Starting { .. } => "Starting",
            Self::Running {
                ownership: ServerOwnership::Managed,
                ..
            } => "Running (managed)",
            Self::Running {
                ownership: ServerOwnership::External,
                ..
            } => "Running (external)",
            Self::Failed { .. } => "Failed",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Stopped => "Local server is not running.".into(),
            Self::Starting { pid, log_path } => format!(
                "Starting local server (pid {pid}); log: {}",
                log_path.display()
            ),
            Self::Running {
                ownership, health, ..
            } => {
                let owner = match ownership {
                    ServerOwnership::Managed => "launcher-managed",
                    ServerOwnership::External => "external",
                };
                match health {
                    Some(report) => format!("{owner} server: {}", report.describe()),
                    None => {
                        format!("{owner} server is running but did not answer the health check.")
                    }
                }
            }
            Self::Failed { message, .. } => message.clone(),
        }
    }
}

struct ManagedChild {
    child: Child,
    pid: u32,
    log_path: PathBuf,
}

/// Owns discovery-independent lifecycle state for one configured WLK server.
///
/// `start` reuses an already-healthy external server without taking ownership.
/// Only a server spawned by this manager (or its child tree) is stopped by `stop`
/// and `Drop`; an external server is never terminated.
pub struct LocalServerManager {
    settings: LocalServerSettings,
    log_dir: PathBuf,
    timing: LocalServerTiming,
    state: LocalServerState,
    child: Option<ManagedChild>,
    cancel: Arc<AtomicBool>,
}

impl LocalServerManager {
    pub fn new(settings: LocalServerSettings) -> Self {
        Self {
            settings,
            log_dir: default_log_dir(),
            timing: LocalServerTiming::default(),
            state: LocalServerState::Stopped,
            child: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_log_dir(mut self, log_dir: impl Into<PathBuf>) -> Self {
        self.log_dir = log_dir.into();
        self
    }

    pub fn with_timing(mut self, timing: LocalServerTiming) -> Self {
        self.timing = timing;
        self
    }

    /// Share a cancellation token that aborts an in-progress startup wait when set.
    pub fn with_cancellation(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = cancel;
        self
    }

    /// Token that stops a blocked `start()` promptly when set to `true` (for launcher shutdown).
    pub fn cancellation_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    pub fn settings(&self) -> &LocalServerSettings {
        &self.settings
    }

    pub fn timing(&self) -> LocalServerTiming {
        self.timing
    }

    pub fn log_dir(&self) -> &Path {
        &self.log_dir
    }

    pub fn log_path(&self) -> PathBuf {
        self.log_dir.join(LOCAL_SERVER_LOG_FILE)
    }

    pub fn state(&self) -> &LocalServerState {
        &self.state
    }

    /// Replace settings while no managed child is running.
    pub fn set_settings(&mut self, settings: LocalServerSettings) -> Result<(), String> {
        let settings = settings.validated()?;
        if self.child.is_some() {
            return Err(
                "Stop the launcher-managed local server before changing its settings.".into(),
            );
        }
        self.settings = settings;
        self.state = LocalServerState::Stopped;
        Ok(())
    }

    /// Start WLK if needed and wait until its health endpoint is ready.
    ///
    /// Returns `Ok` only with a healthy state: either an externally started server
    /// (left untouched, `ownership = External`) or a launcher-managed child.
    pub fn start(&mut self) -> Result<LocalServerState, String> {
        if self.cancel.load(Ordering::Relaxed) {
            let message = "Local server start was cancelled.".to_owned();
            self.state = LocalServerState::Failed {
                message: message.clone(),
                log_path: None,
            };
            return Err(message);
        }
        let command = match self.settings.command() {
            Ok(command) => command,
            Err(message) => {
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: None,
                };
                return Err(message);
            }
        };
        let health_url = match self.settings.health_url() {
            Ok(url) => url,
            Err(message) => {
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: None,
                };
                return Err(message);
            }
        };

        if self.child.is_some() {
            let check = match self.child.as_mut() {
                Some(managed) => match managed.child.try_wait() {
                    Ok(None) => Ok(None),
                    Ok(Some(status)) => Ok(Some((status, managed.log_path.clone()))),
                    Err(error) => Err(error),
                },
                None => Ok(None),
            };
            match check {
                Err(error) => {
                    return Err(format!(
                        "Could not check local server process status ({})",
                        error.kind()
                    ));
                }
                Ok(Some(_)) => {
                    self.child = None;
                }
                Ok(None) => {
                    let state = self.refresh();
                    if state.is_healthy() {
                        return Ok(state);
                    }
                    return Err(format!(
                        "Launcher-managed local server is running but not healthy: {}",
                        state.detail()
                    ));
                }
            }
        }

        match check_health(&health_url, self.timing.health_timeout) {
            Ok(report) if report.is_healthy() => {
                self.state = LocalServerState::Running {
                    ownership: ServerOwnership::External,
                    pid: None,
                    log_path: None,
                    health: Some(report),
                };
                return Ok(self.state.clone());
            }
            Ok(report) => {
                let message = format!(
                    "A server is already responding at {health_url} but is not healthy ({}); not starting another WLK process.",
                    report.describe()
                );
                self.state = LocalServerState::Running {
                    ownership: ServerOwnership::External,
                    pid: None,
                    log_path: None,
                    health: Some(report),
                };
                return Err(message);
            }
            Err(_) => {}
        }

        self.spawn_and_wait_ready(&command, &health_url)
    }

    fn spawn_and_wait_ready(
        &mut self,
        command: &LocalServerCommand,
        health_url: &str,
    ) -> Result<LocalServerState, String> {
        let log_path = self.log_path();
        if let Err(error) = fs::create_dir_all(&self.log_dir) {
            let message = format!(
                "Could not create local server log directory {} ({})",
                self.log_dir.display(),
                error.kind()
            );
            self.state = LocalServerState::Failed {
                message: message.clone(),
                log_path: Some(log_path),
            };
            return Err(message);
        }
        let log_file = match OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
        {
            Ok(file) => file,
            Err(error) => {
                let message = format!(
                    "Could not open local server log {} ({})",
                    log_path.display(),
                    error.kind()
                );
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: Some(log_path),
                };
                return Err(message);
            }
        };
        let stderr_file = match log_file.try_clone() {
            Ok(file) => file,
            Err(error) => {
                let message = format!(
                    "Could not duplicate local server log handle ({})",
                    error.kind()
                );
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: Some(log_path),
                };
                return Err(message);
            }
        };

        let mut cmd = Command::new(&command.program);
        cmd.args(&command.args);
        cmd.envs(&command.env);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(stderr_file));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                let message = spawn_error_message(&command.program, &error);
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: Some(log_path),
                };
                return Err(message);
            }
        };
        let pid = child.id();
        self.child = Some(ManagedChild {
            child,
            pid,
            log_path: log_path.clone(),
        });
        self.state = LocalServerState::Starting {
            pid,
            log_path: log_path.clone(),
        };

        let deadline = Instant::now() + self.timing.startup_timeout;
        let mut last_health: Option<String> = None;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                let _ = self.stop_managed_child();
                let message = "Local server start was cancelled.".to_owned();
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: Some(log_path.clone()),
                };
                return Err(message);
            }
            let exit_check = match self.child.as_mut() {
                Some(managed) => match managed.child.try_wait() {
                    Ok(Some(status)) => Ok(Some(status)),
                    Ok(None) => Ok(None),
                    Err(error) => Err(error),
                },
                None => Ok(None),
            };
            match exit_check {
                Err(error) => {
                    let _ = self.stop_managed_child();
                    let message = format!(
                        "Could not check local server process status ({})",
                        error.kind()
                    );
                    self.state = LocalServerState::Failed {
                        message: message.clone(),
                        log_path: Some(log_path.clone()),
                    };
                    return Err(message);
                }
                Ok(Some(status)) => {
                    self.child = None;
                    let mut message =
                        format!("Local server exited before becoming healthy ({status})");
                    if let Some(tail) = read_log_tail(&log_path) {
                        message.push_str(&format!("; log: {tail}"));
                    }
                    self.state = LocalServerState::Failed {
                        message: message.clone(),
                        log_path: Some(log_path.clone()),
                    };
                    return Err(message);
                }
                Ok(None) => {}
            }

            let now = Instant::now();
            if now >= deadline {
                let last = last_health.unwrap_or_else(|| "no health response".to_owned());
                let stop_result = self.stop_managed_child();
                let mut message = format!(
                    "Local server did not become healthy within {:?} (last health: {last})",
                    self.timing.startup_timeout
                );
                if let Err(error) = stop_result {
                    message.push_str(&format!("; failed to stop child: {error}"));
                }
                if let Some(tail) = read_log_tail(&log_path) {
                    message.push_str(&format!("; log: {tail}"));
                }
                self.state = LocalServerState::Failed {
                    message: message.clone(),
                    log_path: Some(log_path.clone()),
                };
                return Err(message);
            }

            let remaining = deadline.saturating_duration_since(now);
            let probe_timeout = std::cmp::min(remaining, self.timing.health_timeout);
            match check_health(health_url, probe_timeout) {
                Ok(report) if report.is_healthy() => {
                    let pid = self.child.as_ref().map(|managed| managed.pid);
                    self.state = LocalServerState::Running {
                        ownership: ServerOwnership::Managed,
                        pid,
                        log_path: Some(log_path),
                        health: Some(report),
                    };
                    return Ok(self.state.clone());
                }
                Ok(report) => last_health = Some(report.describe()),
                Err(error) => last_health = Some(error),
            }

            let now = Instant::now();
            if now >= deadline {
                continue;
            }
            let sleep_for = std::cmp::max(
                std::cmp::min(
                    self.timing.poll_interval,
                    deadline.saturating_duration_since(now),
                ),
                Duration::from_millis(1),
            );
            std::thread::sleep(sleep_for);
        }
    }

    /// Probe health / reap the managed child and update cached state.
    ///
    /// A managed child that exited is reported as `Failed` with its log tail.
    /// Without a managed child, a healthy (or already tracked external) server is
    /// reported as `Running { ownership: External }`.
    pub fn refresh(&mut self) -> LocalServerState {
        let health_url = match self.settings.health_url() {
            Ok(url) => url,
            Err(_) => return self.state.clone(),
        };
        if self.child.is_some() {
            enum ChildCheck {
                Alive,
                Exited(ExitStatus, PathBuf),
                Error,
            }
            let check = match self.child.as_mut() {
                Some(managed) => match managed.child.try_wait() {
                    Ok(None) => ChildCheck::Alive,
                    Ok(Some(status)) => ChildCheck::Exited(status, managed.log_path.clone()),
                    Err(_) => ChildCheck::Error,
                },
                None => ChildCheck::Error,
            };
            match check {
                ChildCheck::Error => return self.state.clone(),
                ChildCheck::Exited(status, log_path) => {
                    self.child = None;
                    let mut message = format!("Local server exited unexpectedly ({status})");
                    if let Some(tail) = read_log_tail(&log_path) {
                        message.push_str(&format!("; log: {tail}"));
                    }
                    self.state = LocalServerState::Failed {
                        message,
                        log_path: Some(log_path),
                    };
                    return self.state.clone();
                }
                ChildCheck::Alive => {
                    let Some((pid, log_path)) = self
                        .child
                        .as_ref()
                        .map(|managed| (managed.pid, managed.log_path.clone()))
                    else {
                        return self.state.clone();
                    };
                    let health = check_health(&health_url, self.timing.health_timeout).ok();
                    self.state = LocalServerState::Running {
                        ownership: ServerOwnership::Managed,
                        pid: Some(pid),
                        log_path: Some(log_path),
                        health,
                    };
                    return self.state.clone();
                }
            }
        }

        match check_health(&health_url, self.timing.health_timeout) {
            Ok(report) => {
                let track = report.is_healthy()
                    || matches!(self.state, LocalServerState::Stopped)
                    || matches!(
                        self.state,
                        LocalServerState::Running {
                            ownership: ServerOwnership::External,
                            ..
                        }
                    );
                if track {
                    self.state = LocalServerState::Running {
                        ownership: ServerOwnership::External,
                        pid: None,
                        log_path: None,
                        health: Some(report),
                    };
                }
            }
            Err(_) => {
                if matches!(
                    self.state,
                    LocalServerState::Running {
                        ownership: ServerOwnership::External,
                        ..
                    }
                ) {
                    self.state = LocalServerState::Stopped;
                }
            }
        }
        self.state.clone()
    }

    /// Stop a launcher-managed server and its child process tree.
    ///
    /// An externally started server is never terminated; when it is still running
    /// this returns the refreshed `Running { ownership: External, .. }` state.
    pub fn stop(&mut self) -> Result<LocalServerState, String> {
        if self.child.is_some() {
            self.stop_managed_child()?;
            self.state = LocalServerState::Stopped;
            return Ok(self.state.clone());
        }
        if matches!(
            self.state,
            LocalServerState::Running {
                ownership: ServerOwnership::External,
                ..
            }
        ) {
            return Ok(self.refresh());
        }
        self.state = LocalServerState::Stopped;
        Ok(self.state.clone())
    }

    fn stop_managed_child(&mut self) -> Result<bool, String> {
        let Some(mut managed) = self.child.take() else {
            return Ok(false);
        };
        let pid = managed.pid;

        // Avoid signalling a PID that already exited (and may have been reused).
        match managed.child.try_wait() {
            Ok(Some(_)) => {
                let _ = managed.child.wait();
                return Ok(true);
            }
            Ok(None) => {}
            Err(_) => {}
        }

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut taskkill = Command::new("taskkill");
            taskkill.args(["/PID", &pid.to_string(), "/T", "/F"]);
            taskkill
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            taskkill.creation_flags(CREATE_NO_WINDOW);
            let taskkill_ok = taskkill
                .status()
                .map(|status| status.success())
                .unwrap_or(false);
            if !taskkill_ok {
                match managed.child.try_wait() {
                    Ok(Some(_)) => {}
                    _ => {
                        let _ = managed.child.kill();
                    }
                }
            }
            managed.child.wait().map_err(|error| {
                format!(
                    "Could not reap local server process {pid} ({})",
                    error.kind()
                )
            })?;
        }
        #[cfg(unix)]
        {
            send_group_signal("-TERM", pid);
            let deadline = Instant::now() + self.timing.stop_grace;
            loop {
                match managed.child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        std::thread::sleep(std::cmp::min(remaining, Duration::from_millis(25)));
                    }
                    Err(_) => break,
                }
            }
            send_group_signal("-KILL", pid);
            let _ = managed.child.wait();
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = managed.child.kill();
            let _ = managed.child.wait();
        }
        Ok(true)
    }
}

impl Drop for LocalServerManager {
    fn drop(&mut self) {
        if self.child.is_some() {
            let _ = self.stop_managed_child();
        }
    }
}

#[cfg(unix)]
fn send_group_signal(signal: &str, pid: u32) {
    let mut command = Command::new("kill");
    command.args([signal, &format!("-{pid}")]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = command.status();
}

fn spawn_error_message(program: &str, error: &std::io::Error) -> String {
    let reason = match error.kind() {
        ErrorKind::NotFound => "program not found".to_owned(),
        ErrorKind::PermissionDenied => "permission denied".to_owned(),
        kind => kind.to_string(),
    };
    format!("Could not start local server '{program}' ({reason}): {error}")
}

/// Bounded log tail (last 8 KiB, collapsed whitespace, last 400 chars) for error messages.
fn read_log_tail(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > MAX_LOG_TAIL_BYTES {
        file.seek(SeekFrom::End(-(MAX_LOG_TAIL_BYTES as i64)))
            .ok()?;
    }
    let mut bytes = Vec::new();
    let _ = file.take(MAX_LOG_TAIL_BYTES).read_to_end(&mut bytes);
    let text = String::from_utf8_lossy(&bytes);
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    let char_count = collapsed.chars().count();
    if char_count <= LOG_SUMMARY_CHARS {
        Some(collapsed)
    } else {
        Some(
            collapsed
                .chars()
                .skip(char_count - LOG_SUMMARY_CHARS)
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};

    fn default_args(settings: &LocalServerSettings) -> Vec<String> {
        settings.wlk_args().unwrap()
    }

    #[test]
    fn defaults_match_verified_wlk_invocation_and_derived_urls() {
        let settings = LocalServerSettings::default();
        assert_eq!(
            default_args(&settings),
            vec![
                "serve",
                "--backend",
                "faster-whisper",
                "--backend-policy",
                "localagreement",
                "--model",
                "base",
                "--lan",
                "en",
                "--host",
                "127.0.0.1",
                "--port",
                "8000",
                "--session-idle-timeout",
                "0",
            ]
        );
        assert_eq!(settings.endpoint().unwrap(), "ws://127.0.0.1:8000/v1");
        assert_eq!(
            settings.health_url().unwrap(),
            "http://127.0.0.1:8000/health"
        );
        let command = settings.command().unwrap();
        assert_eq!(command.program, "wlk");
        assert_eq!(command.args, default_args(&settings));
        assert!(command.env.is_empty());
    }

    #[test]
    fn custom_settings_build_flags_urls_and_preserve_idle_timeout() {
        let mut settings = LocalServerSettings {
            backend: "whisper".into(),
            backend_policy: "simulstreaming".into(),
            model: "large-v3".into(),
            language: "de".into(),
            host: "localhost".into(),
            port: 9123,
            extra_args: vec!["--vac".into(), "--no-vad".into()],
            ..LocalServerSettings::default()
        };
        settings
            .env
            .insert("CUDA_VISIBLE_DEVICES".into(), "-1".into());
        let args = default_args(&settings);
        assert_eq!(
            args,
            vec![
                "serve",
                "--backend",
                "whisper",
                "--backend-policy",
                "simulstreaming",
                "--model",
                "large-v3",
                "--lan",
                "de",
                "--host",
                "localhost",
                "--port",
                "9123",
                "--vac",
                "--no-vad",
                "--session-idle-timeout",
                "0",
            ]
        );
        assert_eq!(
            args.iter()
                .filter(|a| *a == "--session-idle-timeout")
                .count(),
            1
        );
        assert_eq!(settings.endpoint().unwrap(), "ws://localhost:9123/v1");
        assert_eq!(
            settings.health_url().unwrap(),
            "http://localhost:9123/health"
        );
        let command = settings.command().unwrap();
        assert_eq!(
            command.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
            Some("-1")
        );
    }

    #[test]
    fn python_program_prefixes_interpreter_args_before_serve() {
        let settings = LocalServerSettings {
            program: LocalServerProgram::python(
                r"C:\Python312\python.exe",
                vec!["-m".into(), "whisperlivekit".into()],
            ),
            port: 8001,
            ..LocalServerSettings::default()
        };
        assert_eq!(
            settings.wlk_args().unwrap(),
            vec![
                "serve",
                "--backend",
                "faster-whisper",
                "--backend-policy",
                "localagreement",
                "--model",
                "base",
                "--lan",
                "en",
                "--host",
                "127.0.0.1",
                "--port",
                "8001",
                "--session-idle-timeout",
                "0",
            ]
        );
        let command = settings.command().unwrap();
        assert_eq!(command.program, r"C:\Python312\python.exe");
        assert_eq!(&command.args[..3], ["-m", "whisperlivekit", "serve"]);
        assert_eq!(
            &command.args[command.args.len() - 2..],
            ["--session-idle-timeout", "0"]
        );
    }

    #[test]
    fn ipv6_host_is_bracketed_in_derived_urls() {
        let settings = LocalServerSettings {
            host: "::1".into(),
            port: 8010,
            ..LocalServerSettings::default()
        };
        assert_eq!(settings.endpoint().unwrap(), "ws://[::1]:8010/v1");
        assert_eq!(settings.health_url().unwrap(), "http://[::1]:8010/health");
    }

    #[test]
    fn invalid_host_port_and_model_are_rejected() {
        for host in [
            "",
            " ",
            "http://127.0.0.1",
            "127.0.0.1:8000",
            "bad host",
            "999.999.999.999",
            "host/path",
            "[::1]",
        ] {
            let settings = LocalServerSettings {
                host: host.into(),
                ..LocalServerSettings::default()
            };
            assert!(settings.validate().is_err(), "host {host:?} should fail");
        }
        assert!(validate_host("localhost").is_ok());
        assert!(validate_host("0.0.0.0").is_ok());
        assert!(validate_host("::1").is_ok());

        let zero_port = LocalServerSettings {
            port: 0,
            ..LocalServerSettings::default()
        };
        assert!(zero_port.validate().is_err());
        assert!(parse_port("0").is_err());
        assert!(parse_port("70000").is_err());
        assert!(parse_port("abc").is_err());
        assert_eq!(parse_port(" 8123 ").unwrap(), 8123);

        for model in ["", "   ", "base model"] {
            let settings = LocalServerSettings {
                model: model.into(),
                ..LocalServerSettings::default()
            };
            assert!(settings.validate().is_err(), "model {model:?} should fail");
        }
        for backend in ["", "faster whisper"] {
            let settings = LocalServerSettings {
                backend: backend.into(),
                ..LocalServerSettings::default()
            };
            assert!(settings.validate().is_err());
        }
        for language in ["", "en us", "en/us"] {
            let settings = LocalServerSettings {
                language: language.into(),
                ..LocalServerSettings::default()
            };
            assert!(settings.validate().is_err());
        }
    }

    #[test]
    fn extra_args_cannot_override_managed_flags() {
        for arg in [
            "--session-idle-timeout",
            "--session-idle-timeout=5",
            "--backend=whisper",
            "--port=9000",
            "--host=0.0.0.0",
        ] {
            let settings = LocalServerSettings {
                extra_args: vec![arg.into()],
                ..LocalServerSettings::default()
            };
            assert!(settings.validate().is_err(), "arg {arg:?} should fail");
        }
        let settings = LocalServerSettings {
            extra_args: vec!["--session-idle-timeout".into()],
            ..LocalServerSettings::default()
        };
        let error = settings.wlk_args().unwrap_err();
        assert!(error.contains("managed WLK flag"));
    }

    #[test]
    fn environment_validation_rejects_bad_names_and_secrets() {
        let mut settings = LocalServerSettings::default();
        settings
            .env
            .insert("CUDA_VISIBLE_DEVICES".into(), "-1".into());
        assert!(settings.validate().is_ok());

        for (key, value) in [
            ("", "1"),
            ("1BAD", "1"),
            ("BAD-NAME", "1"),
            ("BAD NAME", "1"),
            ("OPENAI_API_KEY", "sk-secret"),
            ("HF_TOKEN", "hf-secret"),
            ("MY_SECRET", "shh"),
            ("CUDA_VISIBLE_DEVICES", "bad\nvalue"),
        ] {
            let settings = LocalServerSettings {
                env: BTreeMap::from([(key.into(), value.into())]),
                ..LocalServerSettings::default()
            };
            assert!(
                settings.validate().is_err(),
                "env {key:?}={value:?} should fail"
            );
        }
    }

    #[test]
    fn partial_local_server_table_fills_defaults_and_invalid_values_fail() {
        let parsed =
            parse_local_server_state("[local_server]\nport = 8123\nbackend = \"whisper\"\n")
                .unwrap()
                .unwrap();
        let expected = LocalServerSettings {
            port: 8123,
            backend: "whisper".into(),
            ..LocalServerSettings::default()
        };
        assert_eq!(parsed, expected);

        let inferred_python = parse_local_server_state(
            "[local_server]\nprogram = \"python\"\nprogram_args = [\"-m\", \"whisperlivekit\"]\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            inferred_python.program,
            LocalServerProgram::python("python", vec!["-m".into(), "whisperlivekit".into()])
        );

        assert!(parse_local_server_state("not toml =").is_err());
        assert!(parse_local_server_state("local_server = \"nope\"").is_err());
        assert!(parse_local_server_state("[local_server]\nport = 0\n").is_err());
        assert!(parse_local_server_state("[local_server]\nport = 70000\n").is_err());
        assert!(parse_local_server_state("[local_server]\nport = -1\n").is_err());
        assert!(parse_local_server_state("[local_server]\nmodel = \"bad model\"\n").is_err());
        assert!(parse_local_server_state("[local_server]\nhost = \"http://x\"\n").is_err());
        assert!(
            parse_local_server_state(
                "[local_server]\nprogram_kind = \"ruby\"\nprogram = \"ruby\"\n"
            )
            .is_err()
        );
        assert!(
            parse_local_server_state(
                "[local_server]\nprogram_kind = \"wlk\"\nprogram_args = [\"-m\"]\n"
            )
            .is_err()
        );
        assert!(
            parse_local_server_state(
                "[local_server]\nprogram_kind = \"python\"\nprogram = \"python\"\n"
            )
            .is_err()
        );
        assert!(
            parse_local_server_state("[local_server]\nenv = { OPENAI_API_KEY = \"sk-secret\" }\n")
                .is_err()
        );
    }

    #[test]
    fn load_local_server_settings_handles_missing_and_present_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("onboarding.toml");
        assert_eq!(load_local_server_settings(&path).unwrap(), None);

        let legacy = format!(
            "{}version = 1\ndesktop_provider = \"opencode-go\"\n",
            crate::paths::GENERATED_HEADER
        );
        fs::write(&path, &legacy).unwrap();
        assert_eq!(load_local_server_settings(&path).unwrap(), None);

        let settings = LocalServerSettings {
            port: 8321,
            env: BTreeMap::from([("CUDA_VISIBLE_DEVICES".into(), "-1".into())]),
            ..LocalServerSettings::default()
        };
        fs::write(
            &path,
            format!(
                "{legacy}\n[local_server]\nprogram_kind = \"wlk\"\nprogram = \"wlk\"\nbackend = \"faster-whisper\"\nbackend_policy = \"localagreement\"\nmodel = \"base\"\nlanguage = \"en\"\nhost = \"127.0.0.1\"\nport = 8321\n\n[local_server.env]\nCUDA_VISIBLE_DEVICES = \"-1\"\n"
            ),
        )
        .unwrap();
        assert_eq!(load_local_server_settings(&path).unwrap(), Some(settings));
    }

    // -- Runtime helpers ---------------------------------------------------

    fn write_fake_executable(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"fake executable").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = fs::metadata(path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(path, permissions).unwrap();
        }
    }

    fn wlk_exe_name() -> String {
        format!("wlk{}", std::env::consts::EXE_SUFFIX)
    }

    fn reserve_free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn read_pid_file(path: &Path) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(text) = fs::read_to_string(path)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "pid file {} was not written",
                path.display()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    struct TestHealthServer {
        port: u16,
        url: String,
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl TestHealthServer {
        fn start(body: &'static str) -> Self {
            Self::spawn(Some(body), "200 OK")
        }

        fn start_status(body: &'static str, status: &'static str) -> Self {
            Self::spawn(Some(body), status)
        }

        fn hanging() -> Self {
            Self::spawn(None, "200 OK")
        }

        fn spawn(body: Option<&'static str>, status: &'static str) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);
            let handle = thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                            let mut buffer = [0u8; 1024];
                            let _ = stream.read(&mut buffer);
                            match body {
                                Some(body) => {
                                    let response = format!(
                                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                        body.len(),
                                        body
                                    );
                                    let _ = stream.write_all(response.as_bytes());
                                    let _ = stream.flush();
                                }
                                None => thread::sleep(Duration::from_millis(100)),
                            }
                        }
                        Err(error) if error.kind() == ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                url: format!("http://127.0.0.1:{port}/health"),
                stop,
                handle: Some(handle),
            }
        }

        fn port(&self) -> u16 {
            self.port
        }

        fn url(&self) -> &str {
            &self.url
        }
    }

    impl Drop for TestHealthServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn write_fake_wlk_wrapper(dir: &Path) -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        let child_args =
            "--exact --nocapture --test-threads=1 local_server::tests::fake_wlk_child_entry";
        #[cfg(windows)]
        {
            let path = dir.join("fake-wlk.cmd");
            let script = format!("@echo off\r\n\"{}\" {child_args}\r\n", exe.display());
            fs::write(&path, script).unwrap();
            path
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join("fake-wlk.sh");
            let script = format!("#!/bin/sh\nexec \"{}\" {child_args}\n", exe.display());
            fs::write(&path, script).unwrap();
            let mut permissions = fs::metadata(&path).unwrap().permissions();
            permissions.set_mode(0o755);
            fs::set_permissions(&path, permissions).unwrap();
            path
        }
    }

    fn fake_settings(wrapper: &Path, port: u16, mode: &str) -> LocalServerSettings {
        let mut settings = LocalServerSettings {
            program: LocalServerProgram::wlk(wrapper.to_string_lossy().into_owned()),
            host: "127.0.0.1".into(),
            port,
            ..LocalServerSettings::default()
        };
        settings
            .env
            .insert("DESKDIVE_FAKE_WLK_MODE".into(), mode.into());
        settings
            .env
            .insert("DESKDIVE_FAKE_WLK_PORT".into(), port.to_string());
        settings
    }

    fn fast_timing(startup_timeout: Duration) -> LocalServerTiming {
        LocalServerTiming {
            health_timeout: Duration::from_millis(200),
            startup_timeout,
            poll_interval: Duration::from_millis(20),
            stop_grace: Duration::from_millis(400),
        }
    }

    fn process_is_alive(pid: u32) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut command = Command::new("tasklist");
            command.args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]);
            command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            command.creation_flags(CREATE_NO_WINDOW);
            match command.output() {
                Ok(output) => {
                    let text = String::from_utf8_lossy(&output.stdout);
                    text.lines().any(|line| {
                        line.split(',')
                            .any(|column| column.trim().trim_matches('"') == pid.to_string())
                    })
                }
                Err(_) => false,
            }
        }
        #[cfg(unix)]
        {
            Command::new("kill")
                .arg("-0")
                .arg(pid.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = pid;
            false
        }
    }

    fn assert_process_dead(pid: u32, label: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if !process_is_alive(pid) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{label} process {pid} is still alive"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    // Fake WLK child process. Normal `cargo test` runs see no env marker and return immediately;
    // the wrapper script re-invokes this test binary with only libtest args plus the marker.
    #[test]
    fn fake_wlk_child_entry() {
        let Ok(mode) = std::env::var("DESKDIVE_FAKE_WLK_MODE") else {
            return;
        };
        if let Ok(pid_file) = std::env::var("DESKDIVE_FAKE_WLK_PID_FILE") {
            let _ = fs::write(pid_file, std::process::id().to_string());
        }
        match mode.as_str() {
            "healthy" => fake_child_serve(true),
            "ready-false" => fake_child_serve(false),
            "exit" => {
                eprintln!("fake wlk: intentional startup failure");
                std::process::exit(17);
            }
            "hang" => fake_child_hang(),
            "healthy-with-grandchild" => {
                let grandchild = spawn_fake_grandchild();
                if let Ok(pid_file) = std::env::var("DESKDIVE_FAKE_WLK_GRANDCHILD_PID_FILE") {
                    let _ = fs::write(pid_file, grandchild.id().to_string());
                }
                let _keep_grandchild = grandchild;
                fake_child_serve(true);
            }
            "grandchild" => loop {
                thread::sleep(Duration::from_secs(60));
            },
            other => {
                eprintln!("fake wlk: unknown mode {other}");
                std::process::exit(2);
            }
        }
    }

    fn spawn_fake_grandchild() -> Child {
        let exe = std::env::current_exe().unwrap();
        let mut command = Command::new(exe);
        command.args([
            "--exact",
            "--nocapture",
            "--test-threads=1",
            "local_server::tests::fake_wlk_child_entry",
        ]);
        command.env("DESKDIVE_FAKE_WLK_MODE", "grandchild");
        command.env_remove("DESKDIVE_FAKE_WLK_PID_FILE");
        command.env_remove("DESKDIVE_FAKE_WLK_GRANDCHILD_PID_FILE");
        command.stdin(Stdio::null());
        command.spawn().expect("spawn fake grandchild")
    }

    fn fake_child_port() -> u16 {
        std::env::var("DESKDIVE_FAKE_WLK_PORT")
            .expect("fake wlk port env")
            .parse()
            .expect("fake wlk port number")
    }

    fn fake_child_serve(ready: bool) {
        let port = fake_child_port();
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        println!("fake wlk listening on 127.0.0.1:{port}");
        if let Ok(cuda) = std::env::var("CUDA_VISIBLE_DEVICES") {
            println!("fake wlk CUDA_VISIBLE_DEVICES={cuda}");
        }
        let _ = std::io::stdout().flush();
        let body = if ready {
            r#"{"status":"ok","backend":"faster-whisper","ready":true}"#
        } else {
            r#"{"status":"ok","backend":"faster-whisper","ready":false}"#
        };
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    }

    fn fake_child_hang() {
        let port = fake_child_port();
        let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
        println!("fake wlk hanging on 127.0.0.1:{port}");
        let _ = std::io::stdout().flush();
        let mut held = Vec::new();
        for stream in listener.incoming().flatten() {
            held.push(stream);
        }
    }

    // -- Discovery tests ---------------------------------------------------

    #[test]
    fn discovery_orders_overrides_saved_path_and_venvs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bin_dir = root.join("bin");
        let path_wlk = bin_dir.join(wlk_exe_name());
        write_fake_executable(&path_wlk);

        let override_wlk = root.join("custom").join(wlk_exe_name());
        write_fake_executable(&override_wlk);
        let override_python = root
            .join("custom")
            .join(format!("python{}", std::env::consts::EXE_SUFFIX));
        write_fake_executable(&override_python);

        let saved_wlk = root.join("saved").join("saved-wlk");
        write_fake_executable(&saved_wlk);

        let home = root.join("home");
        let home_venv = home.join(".venv");
        write_fake_executable(&venv_wlk_path(&home_venv));

        let temp = root.join("temp");
        let temp_venv = temp.join("opencode").join("wlk-venv");
        write_fake_executable(&venv_wlk_path(&temp_venv));

        let active_venv = root.join("active-venv");
        write_fake_executable(&venv_wlk_path(&active_venv));

        let path_var = env::join_paths([&bin_dir])
            .unwrap()
            .to_string_lossy()
            .into_owned();

        let base_inputs = DiscoveryInputs {
            wlk_bin: None,
            wlk_python: None,
            path_var: Some(path_var),
            virtual_env: Some(active_venv.to_string_lossy().into_owned()),
            home_dir: Some(home.clone()),
            temp_dir: Some(temp.clone()),
            cwd: None,
            saved: Some(LocalServerProgram::wlk(
                saved_wlk.to_string_lossy().into_owned(),
            )),
        };

        let report = discover_local_server_with(&base_inputs);
        let sources: Vec<CandidateSource> = report
            .candidates
            .iter()
            .map(|candidate| candidate.source.clone())
            .collect();
        assert_eq!(sources[0], CandidateSource::SavedSetting);
        assert_eq!(report.candidates[0].resolved_executable, saved_wlk);
        assert!(sources.contains(&CandidateSource::PathVar));
        assert!(sources.contains(&CandidateSource::VirtualEnv));
        assert!(sources.iter().any(|source| matches!(
            source,
            CandidateSource::VenvLocation(location) if location == &temp_venv
        )));
        assert!(sources.iter().any(|source| matches!(
            source,
            CandidateSource::VenvLocation(location) if location == &home_venv
        )));
        assert_eq!(report.best().unwrap().source, CandidateSource::SavedSetting);
        assert_eq!(
            report.select().unwrap().unwrap().source,
            CandidateSource::SavedSetting
        );

        let with_bin = DiscoveryInputs {
            wlk_bin: Some(override_wlk.to_string_lossy().into_owned()),
            wlk_python: Some(override_python.to_string_lossy().into_owned()),
            ..base_inputs
        };
        let report = discover_local_server_with(&with_bin);
        assert_eq!(
            report.candidates[0].source,
            CandidateSource::EnvOverride(WLK_BIN_ENV)
        );
        assert_eq!(report.candidates[0].resolved_executable, override_wlk);
        assert_eq!(
            report.candidates[0].program,
            LocalServerProgram::wlk(override_wlk.to_string_lossy().into_owned())
        );
        assert_eq!(
            report.candidates[1].source,
            CandidateSource::EnvOverride(WLK_PYTHON_ENV)
        );
        assert_eq!(
            report.candidates[1].program,
            LocalServerProgram::python(
                override_python.to_string_lossy().into_owned(),
                vec!["-m".into(), "whisperlivekit".into()]
            )
        );
    }

    #[test]
    fn discovery_rejects_invalid_overrides_and_saved_programs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bin_dir = root.join("bin");
        let path_wlk = bin_dir.join(wlk_exe_name());
        write_fake_executable(&path_wlk);
        let path_var = env::join_paths([&bin_dir])
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let missing = root.join("missing").join("wlk");
        let directory = root.join("a-directory");
        fs::create_dir_all(&directory).unwrap();

        let inputs = DiscoveryInputs {
            wlk_bin: Some(missing.to_string_lossy().into_owned()),
            path_var: Some(path_var.clone()),
            ..DiscoveryInputs::default()
        };
        let report = discover_local_server_with(&inputs);
        assert_eq!(report.best().unwrap().source, CandidateSource::PathVar);
        let rejected = report
            .rejected
            .iter()
            .find(|candidate| candidate.source == CandidateSource::EnvOverride(WLK_BIN_ENV))
            .unwrap();
        assert!(rejected.explicit_override);
        assert!(
            rejected.reason.contains("does not exist"),
            "{}",
            rejected.reason
        );
        let error = report.select().unwrap_err();
        assert!(error.contains("WLK_BIN"), "{error}");

        let inputs = DiscoveryInputs {
            wlk_bin: Some(directory.to_string_lossy().into_owned()),
            path_var: Some(path_var.clone()),
            ..DiscoveryInputs::default()
        };
        let report = discover_local_server_with(&inputs);
        let rejected = report.rejected.first().unwrap();
        assert!(
            rejected.reason.contains("not a file"),
            "{}",
            rejected.reason
        );

        let inputs = DiscoveryInputs {
            wlk_python: Some(missing.to_string_lossy().into_owned()),
            path_var: Some(path_var.clone()),
            ..DiscoveryInputs::default()
        };
        let report = discover_local_server_with(&inputs);
        let error = report.select().unwrap_err();
        assert!(error.contains("WLK_PYTHON"), "{error}");

        let inputs = DiscoveryInputs {
            path_var: Some(path_var.clone()),
            saved: Some(LocalServerProgram::wlk(
                missing.to_string_lossy().into_owned(),
            )),
            ..DiscoveryInputs::default()
        };
        let report = discover_local_server_with(&inputs);
        assert_eq!(report.best().unwrap().source, CandidateSource::PathVar);
        assert!(report.rejected.iter().any(|candidate| {
            candidate.source == CandidateSource::SavedSetting && !candidate.explicit_override
        }));
        assert!(report.select().unwrap().is_some());

        let python = root.join("python");
        write_fake_executable(&python);
        let inputs = DiscoveryInputs {
            saved: Some(LocalServerProgram::python(
                python.to_string_lossy().into_owned(),
                Vec::new(),
            )),
            ..DiscoveryInputs::default()
        };
        let report = discover_local_server_with(&inputs);
        assert!(
            report
                .rejected
                .iter()
                .any(|candidate| candidate.reason.contains("at least one argument"))
        );

        // Same executable via saved setting and PATH is reported once (saved setting wins).
        let inputs = DiscoveryInputs {
            path_var: Some(path_var),
            saved: Some(LocalServerProgram::wlk(
                path_wlk.to_string_lossy().into_owned(),
            )),
            ..DiscoveryInputs::default()
        };
        let report = discover_local_server_with(&inputs);
        let matches = report
            .candidates
            .iter()
            .filter(|candidate| candidate.resolved_executable == path_wlk)
            .count();
        assert_eq!(matches, 1);
        assert_eq!(report.candidates[0].source, CandidateSource::SavedSetting);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let not_executable = root.join("not-executable");
            fs::write(&not_executable, b"text").unwrap();
            let mut permissions = fs::metadata(&not_executable).unwrap().permissions();
            permissions.set_mode(0o644);
            fs::set_permissions(&not_executable, permissions).unwrap();
            let inputs = DiscoveryInputs {
                wlk_bin: Some(not_executable.to_string_lossy().into_owned()),
                ..DiscoveryInputs::default()
            };
            let report = discover_local_server_with(&inputs);
            let rejected = report.rejected.first().unwrap();
            assert!(
                rejected.reason.contains("not executable"),
                "{}",
                rejected.reason
            );
        }
    }

    #[test]
    fn default_log_dir_is_under_config_deskdive_opencode_logs() {
        let home = Path::new("/home/example");
        assert_eq!(
            default_log_dir_for(Some(home)),
            home.join(".config").join("deskdive-opencode").join("logs")
        );
        let manager =
            LocalServerManager::new(LocalServerSettings::default()).with_log_dir(home.join("logs"));
        assert_eq!(
            manager.log_path(),
            home.join("logs").join(LOCAL_SERVER_LOG_FILE)
        );
        assert_eq!(manager.state(), &LocalServerState::Stopped);
    }

    // -- Health check tests ------------------------------------------------

    #[test]
    fn health_probe_parses_healthy_unhealthy_and_error_responses() {
        let healthy =
            TestHealthServer::start(r#"{"status":"ok","backend":"faster-whisper","ready":true}"#);
        let report = check_health(healthy.url(), Duration::from_secs(1)).unwrap();
        assert!(report.is_healthy());
        assert_eq!(report.http_status, 200);
        assert_eq!(report.status.as_deref(), Some("ok"));
        assert_eq!(report.ready, Some(true));
        assert_eq!(report.backend.as_deref(), Some("faster-whisper"));
        assert!(
            report.describe().starts_with("healthy ("),
            "{}",
            report.describe()
        );
        drop(healthy);

        let not_ready =
            TestHealthServer::start(r#"{"status":"ok","backend":"faster-whisper","ready":false}"#);
        let report = check_health(not_ready.url(), Duration::from_secs(1)).unwrap();
        assert!(!report.is_healthy());
        assert_eq!(report.ready, Some(false));
        assert!(report.describe().contains("ready=false"));
        drop(not_ready);

        let failing = TestHealthServer::start_status(
            r#"{"status":"error","error":"model failed to load"}"#,
            "503 Service Unavailable",
        );
        let report = check_health(failing.url(), Duration::from_secs(1)).unwrap();
        assert!(!report.is_healthy());
        assert_eq!(report.http_status, 503);
        assert_eq!(report.status.as_deref(), Some("error"));
        assert_eq!(report.detail.as_deref(), Some("model failed to load"));
        drop(failing);

        let invalid_json = TestHealthServer::start("<html>not json</html>");
        let report = check_health(invalid_json.url(), Duration::from_secs(1)).unwrap();
        assert!(!report.is_healthy());
        assert_eq!(report.http_status, 200);
        assert!(
            report
                .detail
                .as_deref()
                .unwrap_or_default()
                .contains("not valid JSON")
        );
        drop(invalid_json);

        let parsed = parse_health_report(200, r#"{"status":"ok"}"#);
        assert!(!parsed.is_healthy());
        assert_eq!(parsed.ready, None);
        let parsed = parse_health_report(200, r#"{"ready":true}"#);
        assert!(!parsed.is_healthy());
        assert_eq!(parsed.status, None);
    }

    #[test]
    fn health_probe_is_bounded_and_reports_transport_errors() {
        let hanging = TestHealthServer::hanging();
        let started = Instant::now();
        let result = check_health(hanging.url(), Duration::from_millis(120));
        let elapsed = started.elapsed();
        assert!(result.is_err(), "hanging probe should fail");
        assert!(elapsed >= Duration::from_millis(80), "elapsed {elapsed:?}");
        assert!(
            elapsed < Duration::from_secs(2),
            "probe was not bounded: {elapsed:?}"
        );
        drop(hanging);

        let port = reserve_free_port();
        let url = format!("http://127.0.0.1:{port}/health");
        let result = check_health(&url, Duration::from_millis(200));
        assert!(result.is_err(), "closed port should be a transport error");
    }

    // -- Managed lifecycle tests -------------------------------------------

    #[test]
    fn start_reuses_healthy_external_server_and_never_stops_it() {
        let server =
            TestHealthServer::start(r#"{"status":"ok","backend":"faster-whisper","ready":true}"#);
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("never-spawned");
        let settings = LocalServerSettings {
            program: LocalServerProgram::wlk(missing.to_string_lossy().into_owned()),
            host: "127.0.0.1".into(),
            port: server.port(),
            ..LocalServerSettings::default()
        };
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(dir.path().join("logs"))
            .with_timing(fast_timing(Duration::from_secs(2)));

        let state = manager.start().unwrap();
        assert_eq!(
            state,
            LocalServerState::Running {
                ownership: ServerOwnership::External,
                pid: None,
                log_path: None,
                health: Some(check_health(server.url(), Duration::from_secs(1)).unwrap()),
            }
        );
        assert!(state.is_healthy());
        assert!(!state.is_managed());
        assert_eq!(state.label(), "Running (external)");
        assert!(!manager.log_path().exists());

        let after_stop = manager.stop().unwrap();
        assert!(
            matches!(
                after_stop,
                LocalServerState::Running {
                    ownership: ServerOwnership::External,
                    ..
                }
            ),
            "external server state should remain running: {after_stop:?}"
        );
        drop(manager);
        assert!(
            check_health(server.url(), Duration::from_secs(1))
                .unwrap()
                .is_healthy()
        );
    }

    #[test]
    fn start_refuses_unhealthy_external_server_without_spawning() {
        let server =
            TestHealthServer::start(r#"{"status":"ok","backend":"faster-whisper","ready":false}"#);
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("never-spawned");
        let settings = LocalServerSettings {
            program: LocalServerProgram::wlk(missing.to_string_lossy().into_owned()),
            host: "127.0.0.1".into(),
            port: server.port(),
            ..LocalServerSettings::default()
        };
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(dir.path().join("logs"))
            .with_timing(fast_timing(Duration::from_secs(1)));

        let error = manager.start().unwrap_err();
        assert!(error.contains("not healthy"), "{error}");
        assert!(error.contains("ready=false"), "{error}");
        assert!(matches!(
            manager.state(),
            LocalServerState::Running {
                ownership: ServerOwnership::External,
                ..
            }
        ));
        let after_stop = manager.stop().unwrap();
        assert!(matches!(
            after_stop,
            LocalServerState::Running {
                ownership: ServerOwnership::External,
                ..
            }
        ));
        drop(manager);
        assert!(check_health(server.url(), Duration::from_secs(1)).is_ok());
    }

    #[test]
    fn managed_start_stop_captures_log_applies_env_and_kills_tree() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = write_fake_wlk_wrapper(dir.path());
        let port = reserve_free_port();
        let log_dir = dir.path().join("logs");
        let child_pid_file = dir.path().join("child.pid");
        let grandchild_pid_file = dir.path().join("grandchild.pid");
        let mut settings = fake_settings(&wrapper, port, "healthy-with-grandchild");
        settings
            .env
            .insert("CUDA_VISIBLE_DEVICES".into(), "-1".into());
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_PID_FILE".into(),
            child_pid_file.to_string_lossy().into_owned(),
        );
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_GRANDCHILD_PID_FILE".into(),
            grandchild_pid_file.to_string_lossy().into_owned(),
        );
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(&log_dir)
            .with_timing(fast_timing(Duration::from_secs(10)));

        let state = manager.start().unwrap();
        let root_pid = state.pid().expect("managed pid");
        assert!(
            matches!(
                state,
                LocalServerState::Running {
                    ownership: ServerOwnership::Managed,
                    log_path: Some(_),
                    health: Some(_),
                    ..
                }
            ),
            "unexpected state: {state:?}"
        );
        assert!(state.is_managed());
        assert!(state.is_healthy());
        assert_eq!(state.label(), "Running (managed)");
        assert_eq!(
            state.log_path(),
            Some(log_dir.join(LOCAL_SERVER_LOG_FILE).as_path())
        );

        let log = fs::read_to_string(log_dir.join(LOCAL_SERVER_LOG_FILE)).unwrap();
        assert!(
            log.contains("fake wlk listening"),
            "log missing marker: {log}"
        );
        assert!(
            log.contains("CUDA_VISIBLE_DEVICES=-1"),
            "extra env was not applied: {log}"
        );

        let child_pid = read_pid_file(&child_pid_file);
        let grandchild_pid = read_pid_file(&grandchild_pid_file);
        assert!(process_is_alive(child_pid), "fake child should be running");
        assert!(
            process_is_alive(grandchild_pid),
            "fake grandchild should be running"
        );

        let stopped = manager.stop().unwrap();
        assert_eq!(stopped, LocalServerState::Stopped);
        assert_process_dead(root_pid, "root wrapper");
        assert_process_dead(child_pid, "fake child");
        assert_process_dead(grandchild_pid, "fake grandchild");
        assert_eq!(manager.stop().unwrap(), LocalServerState::Stopped);
    }

    #[test]
    fn start_fails_on_early_exit_and_reports_log_tail() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = write_fake_wlk_wrapper(dir.path());
        let port = reserve_free_port();
        let log_dir = dir.path().join("logs");
        let child_pid_file = dir.path().join("child.pid");
        let mut settings = fake_settings(&wrapper, port, "exit");
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_PID_FILE".into(),
            child_pid_file.to_string_lossy().into_owned(),
        );
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(&log_dir)
            .with_timing(fast_timing(Duration::from_secs(5)));

        let started = Instant::now();
        let error = manager.start().unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "early exit should fail before startup timeout"
        );
        assert!(error.contains("exited before becoming healthy"), "{error}");
        assert!(error.contains("intentional startup failure"), "{error}");
        let log_path = log_dir.join(LOCAL_SERVER_LOG_FILE);
        assert_eq!(
            manager.state(),
            &LocalServerState::Failed {
                message: error.clone(),
                log_path: Some(log_path),
            }
        );
        assert!(
            manager
                .state()
                .detail()
                .contains("intentional startup failure")
        );
        let child_pid = read_pid_file(&child_pid_file);
        assert_process_dead(child_pid, "early-exit child");
        assert_eq!(manager.stop().unwrap(), LocalServerState::Stopped);
    }

    #[test]
    fn start_fails_for_missing_binary_with_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist").join("wlk");
        let settings = LocalServerSettings {
            program: LocalServerProgram::wlk(missing.to_string_lossy().into_owned()),
            host: "127.0.0.1".into(),
            port: reserve_free_port(),
            ..LocalServerSettings::default()
        };
        let log_dir = dir.path().join("logs");
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(&log_dir)
            .with_timing(fast_timing(Duration::from_secs(1)));

        let error = manager.start().unwrap_err();
        assert!(error.contains("program not found"), "{error}");
        assert!(
            error.contains(&missing.to_string_lossy().to_string()),
            "{error}"
        );
        assert_eq!(
            manager.state(),
            &LocalServerState::Failed {
                message: error.clone(),
                log_path: Some(log_dir.join(LOCAL_SERVER_LOG_FILE)),
            }
        );
        assert_eq!(manager.stop().unwrap(), LocalServerState::Stopped);
    }

    #[test]
    fn start_times_out_hanging_child_stops_it_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = write_fake_wlk_wrapper(dir.path());
        let port = reserve_free_port();
        let log_dir = dir.path().join("logs");
        let child_pid_file = dir.path().join("child.pid");
        let mut settings = fake_settings(&wrapper, port, "hang");
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_PID_FILE".into(),
            child_pid_file.to_string_lossy().into_owned(),
        );
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(&log_dir)
            .with_timing(fast_timing(Duration::from_millis(400)));

        let started = Instant::now();
        let error = manager.start().unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            elapsed >= Duration::from_millis(300),
            "timed out too early: {elapsed:?}"
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "timeout was not bounded: {elapsed:?}"
        );
        assert!(error.contains("did not become healthy"), "{error}");
        assert!(error.contains("fake wlk hanging"), "{error}");
        assert!(matches!(
            manager.state(),
            LocalServerState::Failed {
                log_path: Some(path),
                ..
            } if path == &log_dir.join(LOCAL_SERVER_LOG_FILE)
        ));
        let child_pid = read_pid_file(&child_pid_file);
        assert_process_dead(child_pid, "timed-out child");
        assert_eq!(manager.stop().unwrap(), LocalServerState::Stopped);
    }

    #[test]
    fn drop_stops_managed_child_and_grandchild() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = write_fake_wlk_wrapper(dir.path());
        let port = reserve_free_port();
        let log_dir = dir.path().join("logs");
        let child_pid_file = dir.path().join("child.pid");
        let grandchild_pid_file = dir.path().join("grandchild.pid");
        let mut settings = fake_settings(&wrapper, port, "healthy-with-grandchild");
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_PID_FILE".into(),
            child_pid_file.to_string_lossy().into_owned(),
        );
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_GRANDCHILD_PID_FILE".into(),
            grandchild_pid_file.to_string_lossy().into_owned(),
        );
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(&log_dir)
            .with_timing(fast_timing(Duration::from_secs(10)));

        let state = manager.start().unwrap();
        let root_pid = state.pid().expect("managed pid");
        let child_pid = read_pid_file(&child_pid_file);
        let grandchild_pid = read_pid_file(&grandchild_pid_file);
        assert!(process_is_alive(child_pid));
        assert!(process_is_alive(grandchild_pid));

        drop(manager);
        assert_process_dead(root_pid, "dropped root wrapper");
        assert_process_dead(child_pid, "dropped fake child");
        assert_process_dead(grandchild_pid, "dropped fake grandchild");
    }

    #[test]
    fn cancellation_token_aborts_startup_and_stops_child() {
        let dir = tempfile::tempdir().unwrap();
        let wrapper = write_fake_wlk_wrapper(dir.path());
        let port = reserve_free_port();
        let log_dir = dir.path().join("logs");
        let child_pid_file = dir.path().join("child.pid");
        let mut settings = fake_settings(&wrapper, port, "hang");
        settings.env.insert(
            "DESKDIVE_FAKE_WLK_PID_FILE".into(),
            child_pid_file.to_string_lossy().into_owned(),
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let mut manager = LocalServerManager::new(settings)
            .with_log_dir(&log_dir)
            .with_timing(fast_timing(Duration::from_secs(10)))
            .with_cancellation(Arc::clone(&cancel));
        let setter = Arc::clone(&cancel);
        let pid_file = child_pid_file.clone();
        let handle = thread::spawn(move || {
            let _ = read_pid_file(&pid_file);
            setter.store(true, Ordering::Relaxed);
        });

        let started = Instant::now();
        let error = manager.start().unwrap_err();
        handle.join().unwrap();
        assert!(error.contains("cancelled"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "cancel was slow: {:?}",
            started.elapsed()
        );
        assert!(matches!(
            manager.state(),
            LocalServerState::Failed { message, .. } if message.contains("cancelled")
        ));
        let child_pid = read_pid_file(&child_pid_file);
        assert_process_dead(child_pid, "cancelled child");
        assert_eq!(manager.stop().unwrap(), LocalServerState::Stopped);
    }
}
