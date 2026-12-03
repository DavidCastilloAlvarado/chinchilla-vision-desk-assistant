//! Conversation files.
//!
//! One directory per chat under the data directory:
//!
//! ```text
//! sessions/<id>/session.json
//! sessions/<id>/assets/<content-hash>.png
//! ```
//!
//! Assets are content-addressed so saving the same screenshot twice is free.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config;
use crate::llm::Role;

pub const DEFAULT_TITLE: &str = "New chat";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredImage {
    pub file: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredMessage {
    pub role: Role,
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub text: String,
    /// Short label shown in the bubble for a quick action ("Translate").
    #[serde(default)]
    pub display: Option<String>,
    #[serde(default)]
    pub images: Vec<StoredImage>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredSession {
    pub version: u32,
    pub id: String,
    pub title: String,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default)]
    pub messages: Vec<StoredMessage>,
}

#[derive(Clone, Debug)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated_at: u64,
    pub message_count: usize,
}

impl StoredSession {
    pub fn new() -> Self {
        let now = now_ms();
        Self {
            version: 1,
            id: new_id(now),
            title: DEFAULT_TITLE.into(),
            created_at: now,
            updated_at: now,
            messages: Vec::new(),
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = now_ms();
    }

    pub fn auto_title(&mut self) {
        if self.title != DEFAULT_TITLE {
            return;
        }
        let first = self
            .messages
            .iter()
            .find(|message| message.role == Role::User && !message.text.trim().is_empty());
        if let Some(message) = first {
            let text = message
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let mut title: String = text.chars().take(52).collect();
            if text.chars().count() > 52 {
                title.push('…');
            }
            if !title.is_empty() {
                self.title = title;
            }
        } else if self
            .messages
            .iter()
            .any(|message| !message.images.is_empty())
        {
            self.title = "Screenshot chat".into();
        }
    }
}

impl Default for StoredSession {
    fn default() -> Self {
        Self::new()
    }
}

pub fn session_dir(id: &str) -> PathBuf {
    config::sessions_dir().join(id)
}

pub fn save(session: &mut StoredSession, assets: &[(StoredImage, Vec<u8>)]) -> Result<(), String> {
    if !safe_id(&session.id) {
        return Err("invalid chat id".into());
    }
    session.touch();
    for root in [config::data_dir(), config::sessions_dir()] {
        create_private_dir(&root)
            .map_err(|error| format!("cannot create {}: {error}", root.display()))?;
    }
    let dir = session_dir(&session.id);
    create_private_dir(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    create_private_dir(&dir.join("assets"))
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    for (image, png) in assets {
        let path = dir.join(&image.file);
        if !path.is_file() {
            write_private(&path, png)
                .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        }
    }
    let path = dir.join("session.json");
    let json = serde_json::to_string_pretty(session)
        .map_err(|error| format!("cannot encode the session: {error}"))?;
    let tmp = dir.join("session.json.tmp");
    write_private(&tmp, json.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|error| format!("cannot save {}: {error}", path.display()))?;
    Ok(())
}

/// Chats contain screenshots, so keep them private even in a shared home.
fn create_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::write(path, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn load(id: &str) -> Result<StoredSession, String> {
    if !safe_id(id) {
        return Err("invalid chat id".into());
    }
    let path = session_dir(id).join("session.json");
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("cannot parse {}: {error}", path.display()))
}

pub fn load_asset(id: &str, file: &str) -> Option<Vec<u8>> {
    // Session files are local, but an absolute path or `..` must never escape
    // the session directory.
    if !safe_id(id) || file.contains("..") || Path::new(file).is_absolute() {
        return None;
    }
    fs::read(session_dir(id).join(file)).ok()
}

pub fn list() -> Vec<SessionSummary> {
    let root = config::sessions_dir();
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path().join("session.json");
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(session) = serde_json::from_str::<StoredSession>(&text) else {
            continue;
        };
        sessions.push(SessionSummary {
            id: session.id,
            title: session.title,
            updated_at: session.updated_at,
            message_count: session.messages.len(),
        });
    }
    sessions.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
    sessions
}

pub fn load_latest() -> Option<StoredSession> {
    let summary = list().into_iter().next()?;
    load(&summary.id).ok()
}

pub fn delete(id: &str) -> Result<(), String> {
    let dir = session_dir(id);
    let root = config::sessions_dir();
    // Refuse anything that is not exactly one child of the sessions directory.
    if !safe_id(id) || dir.parent() != Some(root.as_path()) {
        return Err("refusing to delete an unexpected path".into());
    }
    if dir.is_dir() {
        fs::remove_dir_all(&dir)
            .map_err(|error| format!("cannot delete {}: {error}", dir.display()))?;
    }
    Ok(())
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && !id.contains('/') && !id.contains('\\')
}

/// Content hash, used as the asset filename.
pub fn asset_hash(png: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    png.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn new_id(now: u64) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.subsec_nanos())
        .unwrap_or(0);
    let process = std::process::id() as u64;
    format!("{now:x}{nanos:04x}{process:04x}")
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

pub fn format_time(timestamp_ms: u64) -> String {
    // No chrono dependency: a compact relative age is enough for the history
    // list and avoids a calendar crate in a desktop chat window.
    let now = now_ms();
    let seconds = now.saturating_sub(timestamp_ms) / 1000;
    match seconds {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        86_400..=604_799 => format!("{} d ago", seconds / 86_400),
        _ => {
            let days = seconds / 86_400;
            format!("{} d ago", days)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_enough() {
        let a = new_id(now_ms());
        let b = new_id(now_ms());
        assert_ne!(a, b);
    }

    #[test]
    fn titles_use_the_first_question() {
        let mut session = StoredSession::new();
        session.messages.push(StoredMessage {
            role: Role::User,
            at: now_ms(),
            text: "  Translate this   menu  ".into(),
            display: None,
            images: vec![],
        });
        session.auto_title();
        assert_eq!(session.title, "Translate this menu");
    }

    #[test]
    fn assets_are_content_addressed() {
        assert_eq!(asset_hash(b"abc"), asset_hash(b"abc"));
        assert_ne!(asset_hash(b"abc"), asset_hash(b"abd"));
    }

    #[test]
    fn deletion_refuses_traversal() {
        assert!(delete("../etc").is_err());
        assert!(delete("a/b").is_err());
        assert!(load("../etc").is_err());
        assert!(load_asset("../etc", "assets/x.png").is_none());
    }
}
