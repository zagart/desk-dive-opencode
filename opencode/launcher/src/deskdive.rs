//! DeskDive executable discovery, credential storage via CLI, and launching.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// Environment variable understood by DeskDive to select a named input device.
pub const INPUT_DEVICE_ENV: &str = "DESKDIVE_INPUT_DEVICE";

/// Set `DESKDIVE_INPUT_DEVICE` for a named input device, or remove it so
/// DeskDive uses the system default. Blank names are treated as System default.
pub fn apply_input_device_env(command: &mut Command, input_device: Option<&str>) {
    match input_device.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => {
            command.env(INPUT_DEVICE_ENV, name);
        }
        None => {
            command.env_remove(INPUT_DEVICE_ENV);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchTarget {
    SaveOnly,
    ConsoleUi,
    AgentSession,
    LiveTalk,
    DaemonStart,
}

impl LaunchTarget {
    pub const ALL: [Self; 5] = [
        Self::ConsoleUi,
        Self::AgentSession,
        Self::LiveTalk,
        Self::DaemonStart,
        Self::SaveOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SaveOnly => "Save only (no launch)",
            Self::ConsoleUi => "Open DeskDive console (ui) — desktop config",
            Self::AgentSession => "Start DeskDive agent session (run) — desktop config",
            Self::LiveTalk => "Start live talk session (run) — live config",
            Self::DaemonStart => "Start resident daemon (daemon start) — desktop config",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::SaveOnly => "Write the configuration, credentials, and launcher state only.",
            Self::ConsoleUi => {
                "Opens the terminal console with the OpenCode desktop config (new console window on Windows)."
            }
            Self::AgentSession => {
                "Runs an interactive session with the desktop config; uses local STT when selected, otherwise text/desktop input."
            }
            Self::LiveTalk => {
                "Runs an interactive realtime voice session with deskdive-live.toml. Available for Gemini Live, OpenAI Realtime, and local compatible realtime."
            }
            Self::DaemonStart => {
                "Starts the resident DeskDive daemon with the desktop config and reports whether it became ready."
            }
        }
    }

    pub fn uses_live_config(self) -> bool {
        matches!(self, Self::LiveTalk)
    }

    pub fn interactive(self) -> bool {
        matches!(self, Self::ConsoleUi | Self::AgentSession | Self::LiveTalk)
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::SaveOnly => "save_only",
            Self::ConsoleUi => "console_ui",
            Self::AgentSession => "agent_session",
            Self::LiveTalk => "live_talk",
            Self::DaemonStart => "daemon_start",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchReport {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub pid: Option<u32>,
    pub stdout: Option<String>,
}

impl LaunchReport {
    pub fn summary(&self) -> String {
        let command = format!("{} {}", self.program.display(), self.args.join(" "));
        match self.pid {
            Some(pid) => format!("Launched DeskDive (pid {pid}): {command}"),
            None => match self.stdout.as_deref() {
                Some(output) if !output.is_empty() => {
                    format!("DeskDive finished successfully: {command} -> {output}")
                }
                _ => format!("DeskDive finished successfully: {command}"),
            },
        }
    }
}

pub fn locate_binary() -> Result<PathBuf, String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let override_path = std::env::var_os("DESKDIVE_BIN");
    locate_binary_with(
        override_path.as_deref(),
        exe_dir.as_deref(),
        std::env::var_os("PATH").as_deref(),
    )
}

pub fn locate_binary_with(
    override_path: Option<&OsStr>,
    exe_dir: Option<&Path>,
    path_var: Option<&OsStr>,
) -> Result<PathBuf, String> {
    if let Some(raw) = override_path
        && !raw.to_string_lossy().trim().is_empty()
    {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err(format!(
            "DESKDIVE_BIN does not point to a file: {}",
            candidate.display()
        ));
    }
    let names = binary_names();
    if let Some(dir) = exe_dir {
        for name in &names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            for name in &names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(format!(
        "DeskDive binary was not found. Set DESKDIVE_BIN or place {} next to the launcher or on PATH.",
        names.join(" / ")
    ))
}

fn binary_names() -> Vec<String> {
    vec![format!("deskdive{}", std::env::consts::EXE_SUFFIX)]
}

pub fn is_valid_credential_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

pub fn credential_set_args(name: &str) -> Vec<OsString> {
    vec![
        OsString::from("credential"),
        OsString::from("set"),
        OsString::from(name),
        OsString::from("--stdin"),
    ]
}

pub fn redact_secret(text: &str, secret: &str) -> String {
    let secret = secret.trim();
    if secret.is_empty() {
        text.to_owned()
    } else {
        text.replace(secret, "[REDACTED]")
    }
}

fn summarize_output(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .take(400)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Store a credential with `deskdive credential set <name> --stdin`.
pub fn set_credential(binary: &Path, name: &str, secret: &str) -> Result<(), String> {
    if !is_valid_credential_name(name) {
        return Err("Invalid credential name.".into());
    }
    if secret.is_empty() || secret.contains(['\r', '\n', '\0']) {
        return Err("Credential value must be a nonempty single line.".into());
    }
    let mut command = Command::new(binary);
    command
        .args(credential_set_args(name))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not run DeskDive ({})", e.kind()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(secret.as_bytes());
        let _ = stdin.write_all(b"\n");
    }
    let output = child.wait_with_output().map_err(|e| {
        format!(
            "Could not finish DeskDive credential command ({})",
            e.kind()
        )
    })?;
    if output.status.success() {
        Ok(())
    } else {
        let combined = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let redacted = redact_secret(&combined, secret);
        let detail = summarize_output(&redacted);
        Err(format!(
            "deskdive credential set {name} failed ({}){}",
            output.status,
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {detail}")
            }
        ))
    }
}

pub fn launch_args(target: LaunchTarget, config_path: &Path) -> Vec<OsString> {
    if target == LaunchTarget::SaveOnly {
        return Vec::new();
    }
    let subcommand: &[&str] = match target {
        LaunchTarget::ConsoleUi => &["ui"],
        LaunchTarget::AgentSession => &["run"],
        LaunchTarget::LiveTalk => &["run"],
        LaunchTarget::DaemonStart => &["daemon", "start"],
        LaunchTarget::SaveOnly => &[],
    };
    let mut args = vec![
        OsString::from("--config"),
        config_path.as_os_str().to_owned(),
    ];
    args.extend(subcommand.iter().map(OsString::from));
    args
}

/// A spawned interactive DeskDive process whose exit can be monitored.
#[derive(Debug)]
pub struct SpawnedInteractive {
    report: LaunchReport,
    child: std::process::Child,
}

impl SpawnedInteractive {
    pub fn report(&self) -> &LaunchReport {
        &self.report
    }

    pub fn wait(mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait()
    }
}

/// Spawn an interactive DeskDive target and keep the child handle for exit monitoring.
pub fn spawn_interactive(
    binary: &Path,
    target: LaunchTarget,
    config_path: &Path,
) -> Result<SpawnedInteractive, String> {
    spawn_interactive_with_input_device(binary, target, config_path, None)
}

/// Spawn an interactive DeskDive target, passing a named microphone through
/// `DESKDIVE_INPUT_DEVICE` or removing it for System default.
pub fn spawn_interactive_with_input_device(
    binary: &Path,
    target: LaunchTarget,
    config_path: &Path,
    input_device: Option<&str>,
) -> Result<SpawnedInteractive, String> {
    if target == LaunchTarget::SaveOnly {
        return Err("No launch target was selected.".into());
    }
    if !target.interactive() {
        return Err("Only interactive DeskDive targets can be monitored.".into());
    }
    if !config_path.is_file() {
        return Err(format!(
            "Configuration file does not exist: {}",
            config_path.display()
        ));
    }
    let args = launch_args(target, config_path);
    let display_args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut command = Command::new(binary);
    command.args(&args);
    apply_input_device_env(&mut command, input_device);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    let child = command
        .spawn()
        .map_err(|e| format!("Could not launch DeskDive ({})", e.kind()))?;
    Ok(SpawnedInteractive {
        report: LaunchReport {
            program: binary.to_path_buf(),
            args: display_args,
            pid: Some(child.id()),
            stdout: None,
        },
        child,
    })
}

pub fn launch(
    binary: &Path,
    target: LaunchTarget,
    config_path: &Path,
) -> Result<LaunchReport, String> {
    launch_with_input_device(binary, target, config_path, None)
}

/// Launch an interactive or daemon DeskDive target, passing a named microphone
/// through `DESKDIVE_INPUT_DEVICE` or removing it for System default.
pub fn launch_with_input_device(
    binary: &Path,
    target: LaunchTarget,
    config_path: &Path,
    input_device: Option<&str>,
) -> Result<LaunchReport, String> {
    if target == LaunchTarget::SaveOnly {
        return Err("No launch target was selected.".into());
    }
    if !config_path.is_file() {
        return Err(format!(
            "Configuration file does not exist: {}",
            config_path.display()
        ));
    }
    let args = launch_args(target, config_path);
    let display_args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut command = Command::new(binary);
    command.args(&args);
    apply_input_device_env(&mut command, input_device);
    if target.interactive() {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NEW_CONSOLE);
        }
        let child = command
            .spawn()
            .map_err(|e| format!("Could not launch DeskDive ({})", e.kind()))?;
        Ok(LaunchReport {
            program: binary.to_path_buf(),
            args: display_args,
            pid: Some(child.id()),
            stdout: None,
        })
    } else {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let output = command
            .output()
            .map_err(|e| format!("Could not run DeskDive ({})", e.kind()))?;
        let stdout = summarize_output(&String::from_utf8_lossy(&output.stdout));
        let stderr = summarize_output(&String::from_utf8_lossy(&output.stderr));
        if !output.status.success() {
            let detail = if stderr.is_empty() { stdout } else { stderr };
            return Err(format!(
                "deskdive daemon start failed ({}){}",
                output.status,
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
        }
        Ok(LaunchReport {
            program: binary.to_path_buf(),
            args: display_args,
            pid: None,
            stdout: Some(stdout),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_and_launch_arguments_have_expected_shape() {
        assert_eq!(
            credential_set_args("opencode_api_key"),
            vec![
                OsString::from("credential"),
                OsString::from("set"),
                OsString::from("opencode_api_key"),
                OsString::from("--stdin"),
            ]
        );
        let config = Path::new("C:/Users/example/.config/deskdive/deskdive.toml");
        assert_eq!(
            launch_args(LaunchTarget::ConsoleUi, config),
            vec![
                OsString::from("--config"),
                config.as_os_str().to_owned(),
                OsString::from("ui"),
            ]
        );
        assert_eq!(
            launch_args(LaunchTarget::DaemonStart, config),
            vec![
                OsString::from("--config"),
                config.as_os_str().to_owned(),
                OsString::from("daemon"),
                OsString::from("start"),
            ]
        );
        assert!(launch_args(LaunchTarget::SaveOnly, config).is_empty());
    }

    #[test]
    fn spawn_interactive_validates_target_and_config_before_spawning() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("deskdive");
        std::fs::write(&binary, b"").unwrap();
        let config = dir.path().join("deskdive.toml");
        assert!(spawn_interactive(&binary, LaunchTarget::SaveOnly, &config).is_err());
        let error = spawn_interactive(&binary, LaunchTarget::DaemonStart, &config).unwrap_err();
        assert!(error.contains("interactive"), "{error}");
        let error = spawn_interactive(&binary, LaunchTarget::ConsoleUi, &config).unwrap_err();
        assert!(error.contains("does not exist"), "{error}");
    }

    #[test]
    fn redacts_secret_and_validates_credential_names() {
        let text = redact_secret("failed with super-secret key", "super-secret");
        assert_eq!(text, "failed with [REDACTED] key");
        assert!(!text.contains("super-secret"));
        assert!(is_valid_credential_name("opencode_api_key"));
        assert!(is_valid_credential_name("gemini-api.key"));
        assert!(!is_valid_credential_name("bad name"));
        assert!(!is_valid_credential_name(""));
    }

    #[test]
    fn locates_override_sibling_and_path() {
        let dir = tempfile::tempdir().unwrap();
        let bin_name = format!("deskdive{}", std::env::consts::EXE_SUFFIX);
        let override_file = dir.path().join("custom-deskdive");
        std::fs::write(&override_file, b"").unwrap();
        assert_eq!(
            locate_binary_with(Some(override_file.as_os_str()), None, None).unwrap(),
            override_file
        );

        let missing = dir.path().join("missing");
        let error = locate_binary_with(Some(missing.as_os_str()), None, None).unwrap_err();
        assert!(error.contains("does not point to a file"));

        let sibling_dir = dir.path().join("sibling");
        std::fs::create_dir_all(&sibling_dir).unwrap();
        let sibling = sibling_dir.join(&bin_name);
        std::fs::write(&sibling, b"").unwrap();
        assert_eq!(
            locate_binary_with(None, Some(&sibling_dir), None).unwrap(),
            sibling
        );

        let path_dir = dir.path().join("pathdir");
        std::fs::create_dir_all(&path_dir).unwrap();
        let path_bin = path_dir.join(&bin_name);
        std::fs::write(&path_bin, b"").unwrap();
        let path_var = std::env::join_paths([&path_dir]).unwrap();
        assert_eq!(
            locate_binary_with(None, None, Some(path_var.as_os_str())).unwrap(),
            path_bin
        );
        assert!(locate_binary_with(None, None, Some(OsStr::new(""))).is_err());
    }

    #[test]
    fn input_device_env_sets_named_device_and_removes_for_system_default() {
        let mut named = Command::new("deskdive");
        apply_input_device_env(&mut named, Some("  USB Headset  "));
        let envs: Vec<(&OsStr, Option<&OsStr>)> = named.get_envs().collect();
        assert_eq!(
            envs,
            vec![(
                OsStr::new(INPUT_DEVICE_ENV),
                Some(OsStr::new("USB Headset"))
            )]
        );

        let mut removed = Command::new("deskdive");
        apply_input_device_env(&mut removed, None);
        let envs: Vec<(&OsStr, Option<&OsStr>)> = removed.get_envs().collect();
        assert_eq!(envs, vec![(OsStr::new(INPUT_DEVICE_ENV), None)]);

        let mut blank = Command::new("deskdive");
        apply_input_device_env(&mut blank, Some("   "));
        let envs: Vec<(&OsStr, Option<&OsStr>)> = blank.get_envs().collect();
        assert_eq!(envs, vec![(OsStr::new(INPUT_DEVICE_ENV), None)]);

        let mut overridden = Command::new("deskdive");
        apply_input_device_env(&mut overridden, Some("USB Headset"));
        apply_input_device_env(&mut overridden, None);
        let envs: Vec<(&OsStr, Option<&OsStr>)> = overridden.get_envs().collect();
        assert_eq!(envs, vec![(OsStr::new(INPUT_DEVICE_ENV), None)]);
    }
}
