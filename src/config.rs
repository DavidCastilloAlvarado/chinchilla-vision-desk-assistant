//! Settings, provider defaults and on-disk locations.
//!
//! The app is usable without a settings file: environment variables seed the
//! defaults, and the in-app settings screen writes `config.json` for people who
//! prefer a UI. Real environment variables always win over a `.env` file.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

pub const PROVIDER_IDS: [&str; 5] = ["openai", "anthropic", "openrouter", "copilot", "custom"];
pub const DEFAULT_LANGUAGE: &str = "Spanish";
pub const DEFAULT_LEVEL: &str = "B1";
pub const DEFAULT_MAX_SIDE: u32 = 1400;
pub const DEFAULT_MAX_TOKENS: u32 = 4096;
pub const DEFAULT_PANEL_WIDTH: u32 = 404;
pub const DEFAULT_PANEL_HEIGHT: u32 = 780;
pub const DEFAULT_REASONING_EFFORT: &str = "default";
pub const REASONING_EFFORTS: [&str; 5] = ["default", "low", "medium", "high", "xhigh"];

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderConfig {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    /// Empty means "read the provider's environment variable at request time".
    #[serde(default)]
    pub api_key: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionConfig {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub prompt: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    #[serde(default = "default_active")]
    pub active_provider: String,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderConfig>,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_level")]
    pub level: String,
    #[serde(default = "default_max_side")]
    pub max_side: u32,
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_save_sessions")]
    pub save_sessions: bool,
    #[serde(default = "default_action")]
    pub default_action: String,
    #[serde(default)]
    pub start_at_login: bool,
    #[serde(default = "default_panel_width")]
    pub panel_width: u32,
    #[serde(default = "default_panel_height")]
    pub panel_height: u32,
    /// Extra instructions appended to the built-in system prompt for every
    /// conversation across the app.
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
    /// User-edited titles and prompts for the three quick actions, keyed by a
    /// stable id (`translate`, `explain`, `fix_grammar`) so renaming an action
    /// does not break the default-action setting.
    #[serde(default)]
    pub actions: BTreeMap<String, ActionConfig>,
    /// GitHub OAuth token used by the Copilot provider. It is exchanged for a
    /// short-lived Copilot API token at request time.
    #[serde(default)]
    pub copilot_github_token: String,
    /// GitHub login shown in Settings after the device-flow sign-in.
    #[serde(default)]
    pub copilot_login: String,
}

fn default_active() -> String {
    "openai".into()
}
fn default_language() -> String {
    DEFAULT_LANGUAGE.into()
}
fn default_level() -> String {
    DEFAULT_LEVEL.into()
}
fn default_max_side() -> u32 {
    DEFAULT_MAX_SIDE
}
fn default_max_tokens() -> u32 {
    DEFAULT_MAX_TOKENS
}
fn default_save_sessions() -> bool {
    true
}
fn default_action() -> String {
    "translate".into()
}
fn default_panel_width() -> u32 {
    DEFAULT_PANEL_WIDTH
}
fn default_panel_height() -> u32 {
    DEFAULT_PANEL_HEIGHT
}
fn default_reasoning_effort() -> String {
    DEFAULT_REASONING_EFFORT.into()
}

impl Default for Config {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Config {
    /// Build a fresh configuration from the process environment (and `.env`).
    pub fn from_env() -> Self {
        let mut providers = BTreeMap::new();
        let openai = ProviderConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: env_value("OPENAI_MODEL").unwrap_or_else(|| "gpt-4o-mini".into()),
            api_key: String::new(),
        };
        let anthropic = ProviderConfig {
            base_url: "https://api.anthropic.com".into(),
            model: env_value("ANTHROPIC_MODEL").unwrap_or_else(|| "claude-sonnet-4-5".into()),
            api_key: String::new(),
        };
        let openrouter = ProviderConfig {
            base_url: "https://openrouter.ai/api/v1".into(),
            model: env_value("OPENROUTER_MODEL").unwrap_or_else(|| "openai/gpt-4o-mini".into()),
            api_key: String::new(),
        };
        let copilot = ProviderConfig {
            base_url: "https://api.githubcopilot.com".into(),
            model: env_value("COPILOT_MODEL").unwrap_or_else(|| "gpt-4.1".into()),
            api_key: String::new(),
        };
        let custom = ProviderConfig {
            base_url: env_value("LLM_BASE_URL").unwrap_or_default(),
            model: env_value("LLM_MODEL").unwrap_or_default(),
            api_key: String::new(),
        };
        providers.insert("openai".into(), openai);
        providers.insert("anthropic".into(), anthropic);
        providers.insert("openrouter".into(), openrouter);
        providers.insert("copilot".into(), copilot);
        providers.insert("custom".into(), custom);

        let custom_ready =
            !providers["custom"].base_url.is_empty() && !providers["custom"].model.is_empty();
        let active = env_value("CHINCHILLA_PROVIDER")
            .filter(|id| PROVIDER_IDS.contains(&id.as_str()))
            .unwrap_or_else(|| {
                if custom_ready {
                    "custom".into()
                } else {
                    "openai".into()
                }
            });

        Self {
            active_provider: active,
            providers,
            language: env_value("CHINCHILLA_LANGUAGE").unwrap_or_else(|| DEFAULT_LANGUAGE.into()),
            level: env_value("CHINCHILLA_LEVEL").unwrap_or_else(|| DEFAULT_LEVEL.into()),
            max_side: env_value("CHINCHILLA_MAX_SIDE")
                .and_then(|v| v.parse().ok())
                .filter(|v| (320..=4096).contains(v))
                .unwrap_or(DEFAULT_MAX_SIDE),
            max_tokens: env_value("CHINCHILLA_MAX_TOKENS")
                .and_then(|v| v.parse().ok())
                .filter(|v| (256..=131_072).contains(v))
                .unwrap_or(DEFAULT_MAX_TOKENS),
            save_sessions: true,
            default_action: default_action(),
            start_at_login: false,
            panel_width: DEFAULT_PANEL_WIDTH,
            panel_height: DEFAULT_PANEL_HEIGHT,
            system_prompt: env_value("CHINCHILLA_SYSTEM_PROMPT").unwrap_or_default(),
            reasoning_effort: env_value("CHINCHILLA_REASONING_EFFORT")
                .filter(|value| REASONING_EFFORTS.contains(&value.as_str()))
                .unwrap_or_else(|| DEFAULT_REASONING_EFFORT.into()),
            actions: BTreeMap::new(),
            copilot_github_token: String::new(),
            copilot_login: String::new(),
        }
    }

    pub fn load() -> Self {
        let path = config_path();
        let mut config = match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Config>(&text) {
                Ok(config) => config,
                Err(error) => {
                    eprintln!(
                        "chinchilla: ignoring unreadable {}: {error}",
                        path.display()
                    );
                    Self::from_env()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::from_env(),
            Err(error) => {
                eprintln!("chinchilla: cannot read {}: {error}", path.display());
                Self::from_env()
            }
        };
        config.normalize();
        config
    }

    /// Fill in providers missing from an older or hand-edited file.
    pub fn normalize(&mut self) {
        let defaults = Self::from_env();
        for id in PROVIDER_IDS {
            let default = defaults.providers.get(id).cloned().unwrap_or_default();
            let entry = self
                .providers
                .entry(id.to_string())
                .or_insert_with(|| default.clone());
            if entry.base_url.trim().is_empty() {
                entry.base_url = default.base_url;
            }
            if entry.model.trim().is_empty() {
                entry.model = default.model;
            }
        }
        if !PROVIDER_IDS.contains(&self.active_provider.as_str()) {
            self.active_provider = "openai".into();
        }
        if self.max_side < 320 {
            self.max_side = DEFAULT_MAX_SIDE;
        }
        if self.max_tokens < 256 {
            self.max_tokens = DEFAULT_MAX_TOKENS;
        }
        self.panel_width = self.panel_width.clamp(320, 1200);
        self.panel_height = self.panel_height.clamp(420, 1600);
        if !REASONING_EFFORTS.contains(&self.reasoning_effort.as_str()) {
            self.reasoning_effort = DEFAULT_REASONING_EFFORT.into();
        }
        for action in crate::prompts::ACTIONS {
            let entry = self.actions.entry(action.id.to_string()).or_default();
            let title = entry
                .title
                .replace(['\n', '\r'], " ")
                .trim()
                .chars()
                .take(18)
                .collect::<String>();
            entry.title = if title.is_empty() {
                action.title.into()
            } else {
                title
            };
            if entry.prompt.trim().is_empty() {
                entry.prompt = action.prompt.into();
            } else {
                entry.prompt = entry.prompt.trim().to_string();
            }
        }
        if let Some(action) = crate::prompts::ACTIONS.iter().find(|action| {
            action.id == self.default_action
                || action
                    .title
                    .eq_ignore_ascii_case(self.default_action.trim())
        }) {
            self.default_action = action.id.into();
        }
        if !crate::prompts::ACTIONS
            .iter()
            .any(|action| action.id == self.default_action)
        {
            self.default_action = crate::prompts::ACTIONS[0].id.into();
        }
    }

    /// The title shown on the action buttons, with the user's override applied.
    pub fn action_title(&self, index: usize) -> &str {
        let Some(action) = crate::prompts::ACTIONS.get(index) else {
            return "";
        };
        self.actions
            .get(action.id)
            .map(|entry| entry.title.trim())
            .filter(|title| !title.is_empty())
            .unwrap_or(action.title)
    }

    /// The prompt sent for an action, with the user's override applied.
    pub fn action_prompt(&self, index: usize) -> &str {
        let Some(action) = crate::prompts::ACTIONS.get(index) else {
            return "";
        };
        self.actions
            .get(action.id)
            .map(|entry| entry.prompt.as_str())
            .filter(|prompt| !prompt.trim().is_empty())
            .unwrap_or(action.prompt)
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|error| format!("cannot encode settings: {error}"))?;
        write_private(&path, json.as_bytes())
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        Ok(path)
    }

    pub fn provider(&self) -> &ProviderConfig {
        self.providers
            .get(&self.active_provider)
            .expect("normalize fills every provider")
    }

    pub fn provider_label(&self) -> &'static str {
        provider_label(&self.active_provider)
    }

    pub fn base_url(&self) -> String {
        let saved = self.provider().base_url.trim();
        if self.active_provider == "copilot" {
            return crate::copilot::base_url(saved);
        }
        if !saved.is_empty() {
            return normalize_base_url(saved);
        }
        match self.active_provider.as_str() {
            "openai" => "https://api.openai.com/v1".into(),
            "anthropic" => "https://api.anthropic.com".into(),
            "openrouter" => "https://openrouter.ai/api/v1".into(),
            "copilot" => "https://api.githubcopilot.com".into(),
            _ => normalize_base_url(&env_value("LLM_BASE_URL").unwrap_or_default()),
        }
    }

    pub fn model(&self) -> String {
        let saved = self.provider().model.trim();
        if !saved.is_empty() {
            return saved.to_string();
        }
        match self.active_provider.as_str() {
            "openai" => env_value("OPENAI_MODEL").unwrap_or_else(|| "gpt-4o-mini".into()),
            "anthropic" => {
                env_value("ANTHROPIC_MODEL").unwrap_or_else(|| "claude-sonnet-4-5".into())
            }
            "openrouter" => {
                env_value("OPENROUTER_MODEL").unwrap_or_else(|| "openai/gpt-4o-mini".into())
            }
            "copilot" => env_value("COPILOT_MODEL").unwrap_or_else(|| "gpt-4.1".into()),
            _ => env_value("LLM_MODEL").unwrap_or_default(),
        }
    }

    /// Saved key first, then the process environment / `.env`.
    pub fn api_key(&self) -> String {
        if self.active_provider == "copilot" {
            if let Some(token) = env_value("GITHUB_COPILOT_API_TOKEN") {
                if !token.trim().is_empty() {
                    return token;
                }
            }
            return crate::copilot::github_token(&self.copilot_github_token).unwrap_or_default();
        }
        let saved = self.provider().api_key.trim();
        if !saved.is_empty() {
            return saved.to_string();
        }
        env_value(env_key_name(&self.active_provider)).unwrap_or_default()
    }

    /// Where the key in use came from, for `doctor` and the settings screen.
    pub fn key_source(&self) -> KeySource {
        if self.active_provider == "copilot" {
            if !self.copilot_github_token.trim().is_empty() {
                return KeySource::Settings;
            }
            if env_value("GITHUB_COPILOT_API_TOKEN")
                .map(|value| !value.is_empty())
                .unwrap_or(false)
            {
                return KeySource::Environment;
            }
            if crate::copilot::github_token("").is_some() {
                return KeySource::Environment;
            }
            return KeySource::Missing;
        }
        if !self.provider().api_key.trim().is_empty() {
            KeySource::Settings
        } else if env_value(env_key_name(&self.active_provider))
            .map(|key| !key.is_empty())
            .unwrap_or(false)
        {
            KeySource::Environment
        } else {
            KeySource::Missing
        }
    }

    /// A local server does not need a key.
    pub fn ready(&self) -> bool {
        !self.model().is_empty()
            && (!self.api_key().is_empty() || is_local_endpoint(&self.base_url()))
    }

    pub fn problem(&self) -> Option<String> {
        if self.model().is_empty() {
            return Some("Set a model in Settings.".into());
        }
        if self.base_url().is_empty() {
            return Some("Set the provider base URL in Settings.".into());
        }
        if self.active_provider == "copilot" && self.api_key().is_empty() {
            return Some("Sign in with GitHub in Settings > Providers to use Copilot.".into());
        }
        if self.api_key().is_empty() && !is_local_endpoint(&self.base_url()) {
            let name = env_key_name(&self.active_provider);
            return Some(format!(
                "Add an API key in Settings (or set {name}) to start."
            ));
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeySource {
    Settings,
    Environment,
    Missing,
}

impl KeySource {
    pub fn label(self) -> &'static str {
        match self {
            KeySource::Settings => "saved in settings",
            KeySource::Environment => "environment",
            KeySource::Missing => "missing",
        }
    }
}

pub fn provider_label(id: &str) -> &'static str {
    match id {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "openrouter" => "OpenRouter",
        "copilot" => "GitHub Copilot",
        "custom" => "Custom / OpenAI-compatible",
        _ => "Provider",
    }
}

pub fn env_key_name(provider: &str) -> &'static str {
    match provider {
        "openai" => "OPENAI_API_KEY",
        "anthropic" => "ANTHROPIC_API_KEY",
        "openrouter" => "OPENROUTER_API_KEY",
        "copilot" => "COPILOT_GITHUB_TOKEN",
        _ => "LLM_API_KEY",
    }
}

/// `localhost:1234/v1` is a common paste; reqwest needs a scheme.
pub fn normalize_base_url(url: &str) -> String {
    let mut value = url.trim().trim_end_matches('/').to_string();
    if !value.is_empty() && !value.contains("://") {
        value = format!("http://{value}");
    }
    value
}

pub fn is_local_endpoint(url: &str) -> bool {
    let Some((_scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().unwrap_or(stripped)
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || host == "::1"
        || host == "0.0.0.0"
        || host.ends_with(".local")
        || host.starts_with("127.")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn config_dir() -> PathBuf {
    if let Some(path) = env::var_os("CHINCHILLA_CONFIG_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    project_dirs()
        .map(|dirs| dirs.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".chinchilla/config"))
}

pub fn data_dir() -> PathBuf {
    if let Some(path) = env::var_os("CHINCHILLA_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    project_dirs()
        .map(|dirs| dirs.data_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(".chinchilla/data"))
}

pub fn state_dir() -> PathBuf {
    if let Some(path) = env::var_os("CHINCHILLA_STATE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(path);
    }
    project_dirs()
        .map(|dirs| {
            dirs.state_dir()
                .unwrap_or_else(|| dirs.data_dir())
                .to_path_buf()
        })
        .unwrap_or_else(|| PathBuf::from(".chinchilla/state"))
}

pub fn sessions_dir() -> PathBuf {
    data_dir().join("sessions")
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("", "", "chinchilla")
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}

// --------------------------------------------------------------- environment

static DOTENV: OnceLock<BTreeMap<String, String>> = OnceLock::new();

fn dotenv() -> &'static BTreeMap<String, String> {
    DOTENV.get_or_init(|| {
        let mut values = BTreeMap::new();
        let mut candidates = vec![config_dir().join(".env")];
        if let Ok(cwd) = env::current_dir() {
            candidates.push(cwd.join(".env"));
        }
        // The repository `.env` is the last candidate, and only if the app was
        // started from its checkout.
        for path in candidates {
            if let Ok(text) = fs::read_to_string(&path) {
                parse_dotenv(&text, &mut values);
            }
        }
        values
    })
}

fn parse_dotenv(text: &str, into: &mut BTreeMap<String, String>) {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let mut value = value.trim().to_string();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = value[1..value.len() - 1].to_string();
        }
        into.insert(key.to_string(), value);
    }
}

/// Real environment wins over `.env`.
pub fn env_value(name: &str) -> Option<String> {
    if let Ok(value) = env::var(name) {
        if !value.trim().is_empty() {
            return Some(value.trim().to_string());
        }
    }
    dotenv()
        .get(name)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_parses_quotes_comments_and_export() {
        let mut values = BTreeMap::new();
        parse_dotenv(
            "# comment\nexport A=1\nB = \"two words\"\nC='three'\nD=\n",
            &mut values,
        );
        assert_eq!(values.get("A").map(String::as_str), Some("1"));
        assert_eq!(values.get("B").map(String::as_str), Some("two words"));
        assert_eq!(values.get("C").map(String::as_str), Some("three"));
        assert_eq!(values.get("D").map(String::as_str), Some(""));
    }

    #[test]
    fn base_urls_get_a_scheme() {
        assert_eq!(
            normalize_base_url(" 127.0.0.1:1234/v1/ "),
            "http://127.0.0.1:1234/v1"
        );
        assert_eq!(
            normalize_base_url("https://api.openai.com/v1/"),
            "https://api.openai.com/v1"
        );
    }

    #[test]
    fn local_endpoints_are_recognised() {
        assert!(is_local_endpoint("http://localhost:11434/v1"));
        assert!(is_local_endpoint("http://127.0.0.1:8080"));
        assert!(is_local_endpoint("http://[::1]:8080"));
        assert!(is_local_endpoint("http://box.local:1234/v1"));
        assert!(!is_local_endpoint("https://api.openai.com/v1"));
    }

    #[test]
    fn ready_needs_a_key_or_a_local_server() {
        let mut config = Config::from_env();
        config.active_provider = "custom".into();
        {
            let provider = config.providers.get_mut("custom").unwrap();
            provider.base_url = "http://localhost:1234/v1".into();
            provider.model = "local".into();
            provider.api_key.clear();
        }
        assert!(config.ready());
        assert!(config.problem().is_none());
        assert!(!is_local_endpoint("https://example.com/v1"));
    }

    #[test]
    fn action_overrides_use_stable_ids_and_guarded_titles() {
        let mut config = Config::from_env();
        config.default_action = "Translate".into();
        config.normalize();
        assert_eq!(config.default_action, "translate");

        {
            let entry = config.actions.get_mut("translate").unwrap();
            entry.title = "  Traducir\nnow  ".into();
            entry.prompt = "  Translate to {language}.  ".into();
        }
        config.normalize();
        assert_eq!(config.action_title(0), "Traducir now");
        assert_eq!(config.action_prompt(0), "Translate to {language}.");

        config.actions.get_mut("translate").unwrap().title = "x".repeat(30);
        config.normalize();
        assert_eq!(config.action_title(0).chars().count(), 18);
    }
}
