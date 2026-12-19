//! OpenCode Console model catalog validation and candidate filtering.

use serde_json::Value;
use std::time::Duration;

use crate::paths;

pub const CONSOLE_MODELS_URL: &str = "https://opencode.ai/console/api/v1/models";
pub const GO_BASE_URL: &str = "https://opencode.ai/inference/go/openai/v1";
pub const CONSOLE_BASE_URL: &str = "https://opencode.ai/inference/openai/v1";
pub const OPENCODE_LIVE_BASE_URL: &str = "https://opencode.ai/inference/openai/v1";
pub const USER_AGENT: &str = concat!("deskdive-opencode-launcher/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BillingSource {
    GoAllowance,
    ConsoleBalance,
}

impl BillingSource {
    pub fn from_provider(provider_id: &str) -> Option<Self> {
        match provider_id {
            "opencode-go" => Some(Self::GoAllowance),
            "opencode" => Some(Self::ConsoleBalance),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GoAllowance => "OpenCode Go allowance",
            Self::ConsoleBalance => "OpenCode Console balance",
        }
    }

    pub fn endpoint(self) -> &'static str {
        match self {
            Self::GoAllowance => GO_BASE_URL,
            Self::ConsoleBalance => CONSOLE_BASE_URL,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::GoAllowance => "go_allowance",
            Self::ConsoleBalance => "console_balance",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Self::GoAllowance => {
                "Uses your OpenCode Go subscription allowance via the Go inference endpoint."
            }
            Self::ConsoleBalance => {
                "Billed from your OpenCode Console balance (not the Go allowance)."
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopCandidate {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
    pub billing: BillingSource,
    pub recommended: bool,
}

impl DesktopCandidate {
    pub fn label(&self) -> String {
        let mut label = format!("{}/{}", self.provider_id, self.model_id);
        if self.recommended {
            label.push_str(" (recommended)");
        }
        label.push_str(match self.billing {
            BillingSource::GoAllowance => " — Go allowance",
            BillingSource::ConsoleBalance => " — Console balance",
        });
        label
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveCandidate {
    pub provider_id: String,
    pub model_id: String,
    pub display_name: String,
}

impl LiveCandidate {
    pub fn label(&self) -> String {
        if self.display_name.is_empty() || self.display_name == self.model_id {
            self.model_id.clone()
        } else {
            format!("{} ({})", self.model_id, self.display_name)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    pub desktop: Vec<DesktopCandidate>,
    pub live: Vec<LiveCandidate>,
    pub provider_count: usize,
    pub model_count: usize,
}

impl Catalog {
    pub fn from_json_str(source: &str) -> Result<Self, String> {
        let value: Value = serde_json::from_str(source)
            .map_err(|_| "the response was not valid JSON".to_string())?;
        Self::from_json_value(&value)
    }

    pub fn from_json_value(value: &Value) -> Result<Self, String> {
        let root = value
            .as_object()
            .ok_or_else(|| "expected a JSON object of providers".to_string())?;
        let mut desktop = Vec::new();
        let mut live = Vec::new();
        let mut provider_count = 0usize;
        let mut model_count = 0usize;

        for (provider_key, provider_value) in root {
            let Some(provider) = provider_value.as_object() else {
                continue;
            };
            provider_count += 1;
            let Some(models) = provider.get("models").and_then(Value::as_object) else {
                continue;
            };
            let Some(billing) = BillingSource::from_provider(provider_key) else {
                continue;
            };
            for (model_id, model_value) in models {
                let Some(model) = model_value.as_object() else {
                    continue;
                };
                model_count += 1;
                let model_type = model
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let display_name = model
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or(model_id);
                let inputs = modality_list(model);
                let apis = api_names(model);
                let recommended_api = model.get("recommended_api").and_then(Value::as_str);

                if model_type == "chat"
                    && inputs
                        .iter()
                        .any(|m| m == "image" || m.starts_with("image/"))
                    && (apis.iter().any(|a| a == "chat-completions")
                        || recommended_api == Some("chat-completions"))
                {
                    let recommended =
                        provider_key == "opencode-go" && model_id == "deepseek-v4.1-flash";
                    desktop.push(DesktopCandidate {
                        provider_id: provider_key.clone(),
                        model_id: model_id.clone(),
                        display_name: display_name.to_owned(),
                        billing,
                        recommended,
                    });
                }

                if model_type == "realtime"
                    && matches!(provider_key.as_str(), "opencode" | "opencode-go")
                {
                    live.push(LiveCandidate {
                        provider_id: provider_key.clone(),
                        model_id: model_id.clone(),
                        display_name: display_name.to_owned(),
                    });
                }
            }
        }

        desktop.sort_by(|a, b| {
            let priority = |candidate: &DesktopCandidate| {
                let provider = match candidate.provider_id.as_str() {
                    "opencode-go" => 0u8,
                    "opencode" => 1,
                    _ => 2,
                };
                (!candidate.recommended, provider, candidate.model_id.clone())
            };
            priority(a).cmp(&priority(b))
        });
        live.sort_by(|a, b| {
            let provider = match a.provider_id.as_str() {
                "opencode" => 0u8,
                "opencode-go" => 1,
                _ => 2,
            };
            let other_provider = match b.provider_id.as_str() {
                "opencode" => 0u8,
                "opencode-go" => 1,
                _ => 2,
            };
            (provider, a.model_id.as_str()).cmp(&(other_provider, b.model_id.as_str()))
        });
        live.dedup_by(|a, b| a.model_id == b.model_id);

        Ok(Self {
            desktop,
            live,
            provider_count,
            model_count,
        })
    }
}

fn modality_list(model: &serde_json::Map<String, Value>) -> Vec<String> {
    model
        .get("modalities")
        .and_then(|m| m.get("input"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_ascii_lowercase)
                .collect()
        })
        .unwrap_or_default()
}

fn api_names(model: &serde_json::Map<String, Value>) -> Vec<String> {
    match model.get("api") {
        Some(Value::Object(map)) => map.keys().cloned().collect(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(Value::String(name)) => vec![name.clone()],
        _ => Vec::new(),
    }
}

/// API keys must be a single line of printable ASCII without whitespace.
pub fn validate_key_format(raw: &str) -> Result<String, String> {
    let key = raw.trim();
    if key.is_empty() {
        return Err("Enter your OpenCode API key.".into());
    }
    if key.len() > 512 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err("The API key must be a single line of printable ASCII characters.".into());
    }
    Ok(key.to_owned())
}

/// Optional key fields (local sources): empty is allowed, otherwise validate.
pub fn normalize_optional_key(raw: &str) -> Result<Option<String>, String> {
    if raw.trim().is_empty() {
        Ok(None)
    } else {
        validate_key_format(raw).map(Some)
    }
}

pub fn load_key_from_auth_json(source: &str) -> Result<String, String> {
    let value: Value = serde_json::from_str(source)
        .map_err(|_| "The OpenCode auth file is not valid JSON.".to_string())?;
    for account in ["opencode-go", "opencode"] {
        if let Some(key) = value
            .get(account)
            .and_then(|entry| entry.get("key"))
            .and_then(Value::as_str)
        {
            return validate_key_format(key)
                .map_err(|_| "The OpenCode login key has an unexpected format.".into());
        }
    }
    Err("No OpenCode API key was found in the OpenCode auth file.".into())
}

pub fn load_key_from_auth_file() -> Result<String, String> {
    let path = paths::opencode_auth_path()?;
    let source = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "Could not read the OpenCode auth file at {} ({}).",
            path.display(),
            e.kind()
        )
    })?;
    load_key_from_auth_json(&source)
}

pub fn fetch_catalog(api_key: &str) -> Result<Catalog, String> {
    let key = validate_key_format(api_key)?;
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(25))
        .timeout_write(Duration::from_secs(10))
        .build();
    let response = agent
        .get(CONSOLE_MODELS_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .set("Accept", "application/json")
        .set("User-Agent", USER_AGENT)
        .call();
    match response {
        Ok(response) => {
            let status = response.status();
            let body = response
                .into_string()
                .map_err(|e| format!("Could not read the OpenCode catalog response ({e})."))?;
            if !(200..300).contains(&status) {
                return Err(format!(
                    "OpenCode catalog request failed (HTTP {status}){}",
                    server_detail(&body, &key)
                ));
            }
            Catalog::from_json_str(&body)
                .map_err(|e| format!("Unexpected OpenCode catalog response: {e}."))
        }
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            if matches!(code, 401 | 403) {
                Err(format!(
                    "OpenCode rejected the key (HTTP {code}). Check the key and try again."
                ))
            } else {
                Err(format!(
                    "OpenCode catalog request failed (HTTP {code}){}",
                    server_detail(&body, &key)
                ))
            }
        }
        Err(ureq::Error::Transport(error)) => Err(format!(
            "Could not reach OpenCode ({error}). Check your connection."
        )),
    }
}

fn server_detail(body: &str, secret: &str) -> String {
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.get("message"))
                .or_else(|| value.pointer("/error/type"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| body.to_owned());
    let redacted = if secret.is_empty() {
        message
    } else {
        message.replace(secret, "[REDACTED]")
    };
    let cleaned: String = redacted
        .chars()
        .take(200)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        String::new()
    } else {
        format!(": {collapsed}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> &'static str {
        r#"{
          "opencode-go": {
            "id": "opencode-go",
            "name": "OpenCode Go",
            "models": {
              "deepseek-v4.1-flash": {
                "type": "chat",
                "name": "DeepSeek V4.1 Flash",
                "modalities": {"input": ["text", "image/jpeg", "image/png"], "output": ["text"]},
                "api": {"chat-completions": {}},
                "recommended_api": "chat-completions"
              },
              "text-only": {
                "type": "chat",
                "modalities": {"input": ["text"], "output": ["text"]},
                "api": {"chat-completions": {}},
                "recommended_api": "chat-completions"
              }
            }
          },
          "opencode": {
            "id": "opencode",
            "name": "OpenCode",
            "models": {
              "deepseek-v4.1-flash": {
                "type": "chat",
                "modalities": {"input": ["text", "image/jpeg", "image/png"], "output": ["text"]},
                "api": {"chat-completions": {}},
                "recommended_api": "chat-completions"
              },
              "responses-only-vision": {
                "type": "chat",
                "modalities": {"input": ["text", "image/png"]},
                "api": {"responses": {}},
                "recommended_api": "responses"
              },
              "recommended-chat-vision": {
                "type": "chat",
                "name": "Recommended Chat Vision",
                "modalities": {"input": ["text", "image/*"]},
                "api": {},
                "recommended_api": "chat-completions"
              },
              "claude-vision-messages": {
                "type": "chat",
                "modalities": {"input": ["text", "image/png"]},
                "api": {"messages": {}},
                "recommended_api": "messages"
              },
              "gpt-live-1.1": {
                "type": "realtime",
                "modalities": {"input": ["text", "audio/pcm"], "output": ["text", "audio/pcm"]},
                "api": {"live": {}},
                "recommended_api": "live"
              },
              "whisper-large-v3": {
                "type": "transcription",
                "modalities": {"input": ["audio/wav"], "output": ["text"]},
                "api": {"transcriptions": {}},
                "recommended_api": "transcriptions"
              }
            }
          },
          "other-provider": {
            "id": "other-provider",
            "models": {
              "ignored-chat": {
                "type": "chat",
                "modalities": {"input": ["text", "image/png"]},
                "api": {"chat-completions": {}},
                "recommended_api": "chat-completions"
              }
            }
          }
        }"#
    }

    #[test]
    fn filters_desktop_candidates_and_recommends_go_deepseek() {
        let catalog = Catalog::from_json_str(fixture()).unwrap();
        assert_eq!(catalog.provider_count, 3);
        let ids: Vec<_> = catalog
            .desktop
            .iter()
            .map(|c| format!("{}/{}", c.provider_id, c.model_id))
            .collect();
        assert_eq!(
            ids,
            vec![
                "opencode-go/deepseek-v4.1-flash",
                "opencode/deepseek-v4.1-flash",
                "opencode/recommended-chat-vision",
            ]
        );
        assert!(catalog.desktop[0].recommended);
        assert_eq!(catalog.desktop[0].billing, BillingSource::GoAllowance);
        assert_eq!(catalog.desktop[1].billing, BillingSource::ConsoleBalance);
        assert!(!catalog.desktop[1].recommended);
        assert!(
            catalog
                .desktop
                .iter()
                .all(|c| !c.model_id.contains("responses") && !c.model_id.contains("messages"))
        );
        assert_eq!(
            catalog.desktop[0].billing.endpoint(),
            "https://opencode.ai/inference/go/openai/v1"
        );
        assert_eq!(
            catalog.desktop[1].billing.endpoint(),
            "https://opencode.ai/inference/openai/v1"
        );
    }

    #[test]
    fn filters_realtime_live_candidates() {
        let catalog = Catalog::from_json_str(fixture()).unwrap();
        assert_eq!(catalog.live.len(), 1);
        assert_eq!(catalog.live[0].model_id, "gpt-live-1.1");
        assert_eq!(catalog.live[0].provider_id, "opencode");
    }

    #[test]
    fn rejects_non_object_catalog() {
        assert!(Catalog::from_json_str("[]").is_err());
        assert!(Catalog::from_json_str("not json").is_err());
    }

    #[test]
    fn validates_key_format_without_echoing_key() {
        assert_eq!(validate_key_format("  abc123  ").unwrap(), "abc123");
        assert!(validate_key_format("").is_err());
        assert!(validate_key_format("abc def").is_err());
        assert!(validate_key_format("abc\ndef").is_err());
        let secret = "super-secret-value";
        let error = validate_key_format(&format!("{secret} x")).unwrap_err();
        assert!(!error.contains(secret));
    }

    #[test]
    fn reads_auth_json_key() {
        let key = load_key_from_auth_json(r#"{"opencode-go":{"type":"api","key":"test-key-123"}}"#)
            .unwrap();
        assert_eq!(key, "test-key-123");
        let fallback =
            load_key_from_auth_json(r#"{"opencode":{"type":"api","key":"console-key"}}"#).unwrap();
        assert_eq!(fallback, "console-key");
        assert!(load_key_from_auth_json("{}").is_err());
        assert!(load_key_from_auth_json("not json").is_err());
    }

    #[test]
    fn server_detail_redacts_secret_and_control_characters() {
        let detail = server_detail(
            r#"{"error":{"message":"bad key secret-token\nforbidden"}}"#,
            "secret-token",
        );
        assert_eq!(detail, ": bad key [REDACTED] forbidden");
        assert!(!detail.contains("secret-token"));
    }

    #[test]
    #[ignore = "requires a real OpenCode key in ~/.local/share/opencode/auth.json"]
    fn real_key_catalog_smoke() {
        let key = load_key_from_auth_file().expect("real OpenCode key");
        let catalog = fetch_catalog(&key).expect("catalog fetch");
        assert!(catalog.provider_count >= 1);
        assert!(
            catalog
                .desktop
                .iter()
                .any(|c| c.provider_id == "opencode-go" && c.model_id == "deepseek-v4.1-flash"),
            "expected recommended Go model in catalog"
        );
        assert!(
            catalog.live.iter().any(|c| c.model_id == "gpt-live-1.1"),
            "expected OpenCode realtime model in catalog"
        );
    }
}
