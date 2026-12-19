//! Local WhisperLiveKit server settings, validation, launcher-state TOML, and command builder.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv6Addr};
use std::path::Path;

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

const MAX_FIELD_LEN: usize = 200;
const MAX_PATH_LEN: usize = 4096;
const MAX_ARG_LEN: usize = 4096;
const MAX_PYTHON_ARGS: usize = 128;
const MAX_ENV_KEY_LEN: usize = 256;
const MAX_ENV_VALUE_LEN: usize = 4096;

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
