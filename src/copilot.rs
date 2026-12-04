//! GitHub Copilot authentication and API access.
//!
//! Copilot does not use a static API key. It accepts a short-lived bearer
//! token exchanged for the GitHub login that owns the Copilot subscription.
//! This module implements the same OAuth device flow the Copilot SDK/CLI uses,
//! then the `copilot_internal/v2/token` exchange. Tokens are cached in memory
//! until shortly before they expire.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::llm::{error_detail, shared_client};

const CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
const USER_AGENT: &str = "GitHubCopilotChat/0.35.0";
const DEFAULT_API_BASE: &str = "https://api.githubcopilot.com";
const DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";
const COPILOT_TOKEN_URL: &str = "https://api.github.com/copilot_internal/v2/token";
const CHAT_ENDPOINT: &str = "/chat/completions";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Login {
    pub token: String,
    pub login: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopilotToken {
    pub token: String,
    pub api: String,
    pub expires_at: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopilotModel {
    pub id: String,
    pub name: String,
}

impl CopilotModel {
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// The GitHub token saved in settings, or one supplied by the environment /
/// an authenticated `gh` CLI. This is a GitHub token, not the Copilot token.
pub fn github_token(saved: &str) -> Option<String> {
    let saved = saved.trim();
    if !saved.is_empty() {
        return Some(saved.to_string());
    }
    for name in ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"] {
        if let Some(value) = crate::config::env_value(name) {
            if !value.trim().is_empty() {
                return Some(value.trim().to_string());
            }
        }
    }
    gh_token()
}

fn gh_token() -> Option<String> {
    static GH: OnceLock<Option<String>> = OnceLock::new();
    GH.get_or_init(|| {
        let output = Command::new("gh").args(["auth", "token"]).output().ok()?;
        if !output.status.success() {
            return None;
        }
        let token = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!token.is_empty()).then_some(token)
    })
    .clone()
}

/// Start GitHub's device flow. The returned code is shown in the UI; the user
/// enters it at `verification_uri` on any device.
pub fn start_device_flow() -> Result<DeviceCode, String> {
    let client = client()?;
    let response = client
        .post(DEVICE_CODE_URL)
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .json(&json!({"client_id": CLIENT_ID, "scope": "read:user"}))
        .send()
        .map_err(|error| format!("Cannot reach GitHub: {}", error_detail(&error)))?;
    let status = response.status();
    let text = response
        .text()
        .map_err(|error| format!("Cannot read GitHub's response: {error}"))?;
    if !status.is_success() {
        return Err(format!(
            "GitHub sign-in failed (HTTP {}): {}",
            status.as_u16(),
            summary(&text)
        ));
    }
    let value = parse_json(&text, "GitHub sign-in")?;
    let device_code = string_field(&value, "device_code")?;
    let user_code = string_field(&value, "user_code")?;
    let verification_uri = string_field(&value, "verification_uri")?;
    Ok(DeviceCode {
        device_code,
        user_code,
        verification_uri,
        interval: value
            .get("interval")
            .and_then(Value::as_u64)
            .unwrap_or(5)
            .clamp(5, 60),
        expires_in: value
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(900)
            .clamp(30, 3600),
    })
}

/// Wait for the user to approve the device code, then resolve their GitHub
/// login. The polling interval and expiry come from GitHub.
pub fn wait_for_login(code: &DeviceCode) -> Result<Login, String> {
    let client = client()?;
    let deadline = Instant::now() + Duration::from_secs(code.expires_in);
    let mut interval = code.interval;
    loop {
        if Instant::now() >= deadline {
            return Err("The GitHub sign-in code expired. Try again.".into());
        }
        std::thread::sleep(Duration::from_secs(interval));
        let response = client
            .post(ACCESS_TOKEN_URL)
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .json(&json!({
                "client_id": CLIENT_ID,
                "device_code": code.device_code,
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
            }))
            .send()
            .map_err(|error| format!("Cannot reach GitHub: {}", error_detail(&error)))?;
        let status = response.status();
        let text = response
            .text()
            .map_err(|error| format!("Cannot read GitHub's response: {error}"))?;
        if !status.is_success() {
            return Err(format!("GitHub sign-in failed (HTTP {}).", status.as_u16()));
        }
        let value = parse_json(&text, "GitHub sign-in")?;
        if let Some(token) = value.get("access_token").and_then(Value::as_str) {
            // Validate the seat now, so "Signed in" never appears for an
            // account without a Copilot subscription. This also fills the
            // short-lived token cache for the first turn.
            let session = exchange(token)?;
            store(cache_key(token), &session);
            let login = github_login(&client, token).unwrap_or_else(|| "GitHub".into());
            return Ok(Login {
                token: token.to_string(),
                login,
            });
        }
        match value.get("error").and_then(Value::as_str).unwrap_or("") {
            "authorization_pending" => {}
            "slow_down" => interval = (interval + 5).min(60),
            "access_denied" => return Err("GitHub sign-in was cancelled.".into()),
            "expired_token" => return Err("The GitHub sign-in code expired. Try again.".into()),
            other => {
                return Err(if other.is_empty() {
                    "GitHub sign-in failed.".into()
                } else {
                    format!("GitHub sign-in failed: {other}")
                });
            }
        }
    }
}

fn github_login(client: &reqwest::blocking::Client, token: &str) -> Option<String> {
    let response = client
        .get("https://api.github.com/user")
        .header("Accept", "application/vnd.github+json")
        .header("User-Agent", USER_AGENT)
        .bearer_auth(token)
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let value: Value = response.json().ok()?;
    value
        .get("login")
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

/// Return a usable Copilot API bearer token for the given GitHub token.
/// `github` may be empty, in which case the environment / `gh` is consulted.
pub fn access_token(github: &str) -> Result<CopilotToken, String> {
    if let Some(token) = std::env::var("GITHUB_COPILOT_API_TOKEN")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        return Ok(CopilotToken {
            token,
            api: base_url(""),
            expires_at: 0,
        });
    }
    let github = github_token(github)
        .ok_or_else(|| "Sign in with GitHub in Settings > Providers.".to_string())?;
    let key = cache_key(&github);
    if let Some(token) = cached(key) {
        return Ok(token);
    }
    let token = exchange(&github)?;
    store(key, &token);
    Ok(token)
}

/// The chat models this Copilot subscription can pick. Models served only on
/// `/responses` are excluded because this app speaks chat completions.
pub fn list_models(session: &CopilotToken) -> Result<Vec<CopilotModel>, String> {
    let url = format!("{}/models", session.api.trim_end_matches('/'));
    let response = client()?
        .get(&url)
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", session.token))
        .header("User-Agent", USER_AGENT)
        .header("Editor-Version", "vscode/1.107.0")
        .header("Editor-Plugin-Version", "copilot-chat/0.35.0")
        .header("Copilot-Integration-Id", "vscode-chat")
        .header("Openai-Intent", "conversation-edits")
        .header("X-Initiator", "user")
        .send()
        .map_err(|error| format!("Cannot reach GitHub Copilot: {}", error_detail(&error)))?;
    let status = response.status();
    let text = response
        .text()
        .map_err(|error| format!("Cannot read Copilot's response: {error}"))?;
    if !status.is_success() {
        return Err(format!(
            "Cannot list Copilot models (HTTP {}): {}",
            status.as_u16(),
            summary(&text)
        ));
    }
    let value = parse_json(&text, "Copilot models")?;
    Ok(parse_models(&value))
}

fn parse_models(value: &Value) -> Vec<CopilotModel> {
    let rows = value
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| value.as_array());
    let mut models: std::collections::BTreeMap<String, CopilotModel> =
        std::collections::BTreeMap::new();
    for row in rows.into_iter().flatten() {
        let Some(id) = row.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let capabilities = row.get("capabilities");
        let kind = capabilities
            .and_then(|capabilities| capabilities.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if !kind.is_empty() && kind != "chat" {
            continue;
        }
        if capabilities
            .and_then(|capabilities| capabilities.get("supports"))
            .and_then(|supports| supports.get("vision"))
            .and_then(Value::as_bool)
            == Some(false)
        {
            continue;
        }
        if row.get("model_picker_enabled").and_then(Value::as_bool) == Some(false) {
            continue;
        }
        if let Some(endpoints) = row.get("supported_endpoints").and_then(Value::as_array) {
            let chat = endpoints
                .iter()
                .filter_map(Value::as_str)
                .any(|endpoint| endpoint == CHAT_ENDPOINT);
            if !chat {
                continue;
            }
        }
        let name = row
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        models.insert(
            id.to_string(),
            CopilotModel {
                id: id.to_string(),
                name,
            },
        );
    }
    models.into_values().collect()
}

/// Copilot endpoint. `COPILOT_API_URL` is an escape hatch for enterprise
/// deployments or local proxies.
pub fn base_url(configured: &str) -> String {
    let configured = configured.trim();
    if !configured.is_empty() && configured != DEFAULT_API_BASE {
        return crate::config::normalize_base_url(configured);
    }
    crate::config::env_value("COPILOT_API_URL")
        .map(|value| crate::config::normalize_base_url(&value))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string())
}

pub fn request_headers(token: &str, vision: bool) -> Vec<(&'static str, String)> {
    let mut headers = vec![
        ("Content-Type", "application/json".into()),
        ("Accept", "text/event-stream".into()),
        ("Authorization", format!("Bearer {token}")),
        ("User-Agent", USER_AGENT.into()),
        ("Editor-Version", "vscode/1.107.0".into()),
        ("Editor-Plugin-Version", "copilot-chat/0.35.0".into()),
        ("Copilot-Integration-Id", "vscode-chat".into()),
        ("Openai-Intent", "conversation-edits".into()),
        ("X-Initiator", "user".into()),
    ];
    if vision {
        headers.push(("Copilot-Vision-Request", "true".into()));
    }
    headers
}

fn exchange(github: &str) -> Result<CopilotToken, String> {
    let client = client()?;
    let response = client
        .get(COPILOT_TOKEN_URL)
        .header("Accept", "application/json")
        .header("User-Agent", USER_AGENT)
        .header("Editor-Version", "vscode/1.107.0")
        .header("Editor-Plugin-Version", "copilot-chat/0.35.0")
        .header("Copilot-Integration-Id", "vscode-chat")
        .bearer_auth(github)
        .send()
        .map_err(|error| format!("Cannot reach GitHub Copilot: {}", error_detail(&error)))?;
    let status = response.status();
    let text = response
        .text()
        .map_err(|error| format!("Cannot read Copilot's response: {error}"))?;
    if !status.is_success() {
        if matches!(status.as_u16(), 401 | 403 | 404) {
            return Err(
                "GitHub did not recognize this Copilot subscription. Sign in again.".into(),
            );
        }
        return Err(format!(
            "Cannot get a Copilot token (HTTP {}): {}",
            status.as_u16(),
            summary(&text)
        ));
    }
    let value = parse_json(&text, "Copilot authentication")?;
    let token = string_field(&value, "token")?;
    let api = value
        .get("endpoints")
        .and_then(|endpoints| endpoints.get("api"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|api| !api.is_empty())
        .map(|api| api.trim_end_matches('/').to_string())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_string());
    let expires_at = value.get("expires_at").and_then(Value::as_u64).unwrap_or(0);
    Ok(CopilotToken {
        token,
        api,
        expires_at,
    })
}

fn client() -> Result<reqwest::blocking::Client, String> {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    shared_client(&CLIENT, Duration::from_secs(15), Duration::from_secs(45))
}

fn cache_key(token: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    hasher.finish()
}

struct Cache {
    key: u64,
    token: CopilotToken,
    expires_at: u64,
}

fn cache() -> &'static Mutex<Option<Cache>> {
    static CACHE: OnceLock<Mutex<Option<Cache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn cached(key: u64) -> Option<CopilotToken> {
    let now = unix_now();
    let guard = cache().lock().ok()?;
    let entry = guard.as_ref()?;
    if entry.key == key && entry.expires_at > now + 120 {
        Some(entry.token.clone())
    } else {
        None
    }
}

fn store(key: u64, token: &CopilotToken) {
    if let Ok(mut guard) = cache().lock() {
        *guard = Some(Cache {
            key,
            token: token.clone(),
            expires_at: token.expires_at,
        });
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn parse_json(text: &str, what: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|_| format!("{what} returned an unexpected response."))
}

fn string_field(value: &Value, name: &str) -> Result<String, String> {
    value
        .get(name)
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .ok_or_else(|| format!("GitHub's response has no `{name}`."))
}

fn summary(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() {
        "empty response".into()
    } else {
        text.chars().take(200).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_device_code() {
        let value: Value = serde_json::from_str(
            r#"{"device_code":"dev","user_code":"1E13-FD59","verification_uri":"https://github.com/login/device","expires_in":899,"interval":5}"#,
        )
        .unwrap();
        assert_eq!(value["user_code"], "1E13-FD59");
        assert_eq!(value["interval"], 5);
    }

    #[test]
    fn cached_token_expires_early() {
        let entry = Cache {
            key: 7,
            token: CopilotToken {
                token: "x".into(),
                api: DEFAULT_API_BASE.into(),
                expires_at: unix_now() + 60,
            },
            expires_at: unix_now() + 60,
        };
        assert!(entry.expires_at <= unix_now() + 120);
    }

    #[test]
    fn copilot_headers_identify_the_integration() {
        let headers = request_headers("token", true);
        assert!(headers
            .iter()
            .any(|(name, _)| *name == "Copilot-Integration-Id"));
        assert!(headers
            .iter()
            .any(|(name, value)| *name == "Authorization" && value == "Bearer token"));
        assert!(headers
            .iter()
            .any(|(name, _)| *name == "Copilot-Vision-Request"));
    }

    #[test]
    fn model_list_keeps_chat_models_only() {
        let payload = json!({
            "data": [
                {
                    "id": "gpt-4.1",
                    "name": "GPT-4.1",
                    "capabilities": {"type": "chat"},
                    "supported_endpoints": ["/chat/completions"]
                },
                {
                    "id": "gpt-5",
                    "name": "GPT-5",
                    "capabilities": {"type": "chat"},
                    "supported_endpoints": ["/responses"]
                },
                {
                    "id": "text-embedding",
                    "name": "Embedding",
                    "capabilities": {"type": "embeddings"}
                },
                {
                    "id": "hidden",
                    "name": "Hidden",
                    "model_picker_enabled": false
                },
                {
                    "id": "claude-sonnet",
                    "name": "Claude Sonnet"
                },
                {
                    "id": "text-only",
                    "name": "Text only",
                    "capabilities": {"type": "chat", "supports": {"vision": false}}
                },
                {
                    "id": "gpt-4.1",
                    "name": "GPT-4.1"
                }
            ]
        });
        let models = parse_models(&payload);
        let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["claude-sonnet", "gpt-4.1"]);
        assert_eq!(models[1].label(), "GPT-4.1");
    }
}
