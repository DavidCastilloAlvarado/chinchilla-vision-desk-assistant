//! MCP web search for the agent.
//!
//! The search server is the same stdio MCP package the original Python build
//! used (`dsh-google-chrome-search`), driven through the local Chrome browser.
//! We expose its search/fetch tools to the model; the UI never opens a browser
//! window or a separate search panel.

use std::collections::BTreeSet;
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PROTOCOL_VERSION: &str = "2024-11-05";
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const SOURCE_LIMIT: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSource {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug)]
pub struct SearchTool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

pub struct SearchResult {
    pub text: String,
    pub sources: Vec<SearchSource>,
}

/// One live MCP server process. Starting it is deliberately explicit: the
/// caller falls back to a normal answer if Node or Chrome is missing.
pub struct SearchClient {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Value>,
    next_id: u64,
    tools: Vec<SearchTool>,
}

impl SearchClient {
    pub fn start() -> Result<Self, String> {
        let (program, args) = command();
        let npx_dir = Path::new(&program)
            .parent()
            .map(|path| path.to_path_buf())
            .unwrap_or_default();
        let mut child = Command::new(&program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("NODE_NO_WARNINGS", "1")
            .env("CHROME_PATH", chrome_path())
            .env("GSEARCH_PROFILE", profile_dir())
            .env("PATH", search_path(&npx_dir))
            .spawn()
            .map_err(|error| format!("cannot start {}: {error}", program))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "the search server has no input".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "the search server has no output".to_string())?;

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                if let Ok(value) = serde_json::from_str::<Value>(line) {
                    if tx.send(value).is_err() {
                        break;
                    }
                }
            }
        });

        let mut client = Self {
            child,
            stdin,
            rx,
            next_id: 0,
            tools: Vec::new(),
        };
        client.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "chinchilla",
                    "version": env!("CARGO_PKG_VERSION"),
                },
            }),
        )?;
        client.notify("notifications/initialized", json!({}))?;
        client.tools = client
            .request("tools/list", json!({}))?
            .get("tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| {
                        let name = tool.get("name")?.as_str()?.to_string();
                        // Never expose the visible login helper: the agent must
                        // not pop a Chrome window over the user's screen.
                        if name == "login" || name == "account" {
                            return None;
                        }
                        Some(SearchTool {
                            name,
                            description: tool
                                .get("description")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            parameters: tool
                                .get("inputSchema")
                                .cloned()
                                .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if client.tools.is_empty() {
            return Err("the search server exposes no tools".into());
        }
        Ok(client)
    }

    pub fn tools(&self) -> &[SearchTool] {
        &self.tools
    }

    pub fn call(&mut self, name: &str, arguments: Value) -> SearchResult {
        let result = self.request("tools/call", json!({"name": name, "arguments": arguments}));
        match result {
            Ok(result) => {
                let mut text = String::new();
                if let Some(items) = result.get("content").and_then(Value::as_array) {
                    for item in items {
                        if item.get("type").and_then(Value::as_str) == Some("text") {
                            if let Some(part) = item.get("text").and_then(Value::as_str) {
                                if !part.is_empty() {
                                    text.push_str(part);
                                    text.push('\n');
                                }
                            }
                        }
                    }
                }
                if text.trim().is_empty() {
                    if let Some(structured) = result.get("structuredContent") {
                        text = serde_json::to_string(structured).unwrap_or_default();
                    }
                }
                let text = if text.trim().is_empty() {
                    "the search server returned no text".to_string()
                } else {
                    text.trim().to_string()
                };
                SearchResult {
                    sources: extract_sources(&text),
                    text,
                }
            }
            Err(error) => SearchResult {
                text: format!("search failed: {error}"),
                sources: Vec::new(),
            },
        }
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.write(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.write(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("the search server did not answer in time".into());
            }
            let value = self
                .rx
                .recv_timeout(remaining)
                .map_err(|_| "the search server closed the connection".to_string())?;
            if value.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            if let Some(error) = value.get("error") {
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the search server refused the request");
                return Err(message.to_string());
            }
            return Ok(value.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    fn write(&mut self, payload: Value) -> Result<(), String> {
        let line = serde_json::to_string(&payload).map_err(|error| error.to_string())?;
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.write_all(b"\n"))
            .and_then(|_| self.stdin.flush())
            .map_err(|error| format!("cannot talk to the search server: {error}"))
    }
}

impl Drop for SearchClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Extract openable pages from the result text. The server prints numbered
/// results followed by URLs and also returns markdown links; search-engine
/// redirects and assets are not citations.
pub fn extract_sources(text: &str) -> Vec<SearchSource> {
    let mut sources = Vec::new();
    let mut seen = BTreeSet::new();
    let lines: Vec<&str> = text.lines().collect();

    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        let body = numbered_body(trimmed);
        let Some(body) = body else { continue };
        if let Some((title, url)) = markdown_link(body) {
            push_source(&mut sources, &mut seen, title, url);
            continue;
        }
        if let Some(rest) = body.strip_prefix("http") {
            let url = format!("http{rest}");
            push_source(&mut sources, &mut seen, "", &url);
            continue;
        }
        if let Some(next) = lines.get(index + 1) {
            let candidate = clean_url(next.trim());
            if is_url(&candidate) {
                push_source(&mut sources, &mut seen, body, &candidate);
            }
        }
    }
    for (title, url) in markdown_links(text) {
        push_source(&mut sources, &mut seen, &title, &url);
    }
    for line in lines {
        let candidate = clean_url(line.trim());
        if is_url(&candidate) {
            push_source(&mut sources, &mut seen, "", &candidate);
        }
    }
    sources
}

fn numbered_body(line: &str) -> Option<&str> {
    let mut chars = line.char_indices().peekable();
    let mut digits = 0;
    while let Some((_, ch)) = chars.peek().copied() {
        if ch.is_ascii_digit() {
            digits += 1;
            chars.next();
        } else {
            break;
        }
    }
    if digits > 0 {
        let rest = line[chars.peek().map(|(index, _)| *index).unwrap_or(line.len())..].trim_start();
        if let Some(rest) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
            let body = rest.trim_start();
            if !body.is_empty() {
                return Some(body);
            }
        }
    }
    for prefix in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            if !rest.trim().is_empty() {
                return Some(rest.trim());
            }
        }
    }
    None
}

fn markdown_link(text: &str) -> Option<(&str, &str)> {
    let close = text.find("](")?;
    let title = text[..close].trim_start_matches('[').trim();
    let rest = &text[close + 2..];
    let end = rest.find(')')?;
    let url = rest[..end].trim();
    is_url(url).then_some((title, url))
}

fn markdown_links(text: &str) -> Vec<(String, String)> {
    let mut links = Vec::new();
    for line in text.lines() {
        if let Some((title, url)) = markdown_link(line) {
            links.push((title.to_string(), url.to_string()));
        }
    }
    links
}

fn push_source(
    sources: &mut Vec<SearchSource>,
    seen: &mut BTreeSet<String>,
    title: &str,
    url: &str,
) {
    if sources.len() >= SOURCE_LIMIT {
        return;
    }
    let url = clean_url(url);
    if !is_source_url(&url) || !seen.insert(url.clone()) {
        return;
    }
    let title = clean_title(title);
    let title = if title.is_empty() {
        host_of(&url).unwrap_or_else(|| url.clone())
    } else {
        title
    };
    sources.push(SearchSource { title, url });
}

fn clean_url(url: &str) -> String {
    url.trim()
        .trim_matches(|ch| "<>\"'`()[]{}".contains(ch))
        .trim_end_matches([',', '.', ';', ':', ')', ']', '}', '"', '\''])
        .to_string()
}

fn is_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn is_source_url(url: &str) -> bool {
    if !is_url(url) {
        return false;
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or(authority)
        .split(':')
        .next()
        .unwrap_or(authority)
        .trim_start_matches("www.")
        .to_ascii_lowercase();
    if matches!(
        host.as_str(),
        "google.com"
            | "news.google.com"
            | "lens.google.com"
            | "bing.com"
            | "duckduckgo.com"
            | "html.duckduckgo.com"
            | "search.yahoo.com"
            | "schema.org"
            | "fonts.googleapis.com"
    ) {
        return false;
    }
    let path = rest.split('/').skip(1).collect::<Vec<_>>().join("/");
    let lower = path.to_ascii_lowercase();
    if [
        ".css", ".js", ".mjs", ".map", ".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico",
        ".woff", ".woff2", ".ttf",
    ]
    .iter()
    .any(|suffix| lower.ends_with(suffix))
    {
        return false;
    }
    !lower.starts_with("2000/svg")
        && !lower.starts_with("1999/xlink")
        && !lower.starts_with("2000/xmlns")
}

fn clean_title(title: &str) -> String {
    let mut text = title
        .replace(['<', '>'], " ")
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&quot;", "\"");
    text = text
        .trim()
        .trim_start_matches(['#', '>', '*', '-', '–', '—', ' '])
        .trim()
        .to_string();
    if let Some(rest) = text
        .strip_prefix("(source:")
        .or_else(|| text.strip_prefix("source:"))
    {
        text = rest.trim().to_string();
    }
    text = text
        .trim_matches(|ch: char| "()[]<>\"'`*_ ".contains(ch))
        .to_string();
    if text.contains('{') || text.contains('}') || text.contains(":root") {
        return String::new();
    }
    if text.chars().count() > 160 {
        text = text.chars().take(157).collect::<String>();
        text.push_str("...");
    }
    text
}

fn host_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    Some(rest.split('/').next()?.to_string())
}

fn command() -> (String, Vec<String>) {
    if let Some(raw) = crate::config::env_value("WEBSEARCH_MCP_COMMAND") {
        if !raw.trim().is_empty() {
            let args = crate::config::env_value("WEBSEARCH_MCP_ARGS")
                .unwrap_or_else(|| "-y dsh-google-chrome-search mcp".into())
                .split_whitespace()
                .map(str::to_string)
                .collect();
            return (raw.trim().to_string(), args);
        }
    }
    (
        find_binary("npx").unwrap_or_else(|| {
            if cfg!(windows) {
                "npx.cmd".into()
            } else {
                "npx".into()
            }
        }),
        ["-y", "dsh-google-chrome-search", "mcp"]
            .iter()
            .map(|part| part.to_string())
            .collect(),
    )
}

fn search_path(npx_dir: &Path) -> String {
    let mut parts = Vec::new();
    if !npx_dir.as_os_str().is_empty() {
        parts.push(npx_dir.to_path_buf());
    }
    if let Some(path) = env::var_os("PATH") {
        parts.extend(env::split_paths(&path));
    }
    env::join_paths(parts)
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn find_binary(name: &str) -> Option<String> {
    let mut names = vec![name.to_string()];
    if cfg!(windows) && !name.ends_with(".cmd") {
        names.push(format!("{name}.cmd"));
    }
    if let Some(path) = env::var_os("PATH") {
        for dir in env::split_paths(&path) {
            for name in &names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate.display().to_string());
                }
            }
        }
    }
    let home = env::var_os("HOME").map(std::path::PathBuf::from)?;
    let nvm = home.join(".nvm/versions/node");
    if let Ok(entries) = std::fs::read_dir(nvm) {
        let mut versions: Vec<_> = entries.flatten().collect();
        versions.sort_by_key(|entry| entry.file_name());
        for entry in versions.into_iter().rev() {
            for name in &names {
                let candidate = entry.path().join("bin").join(name);
                if candidate.is_file() {
                    return Some(candidate.display().to_string());
                }
            }
        }
    }
    [
        format!("/usr/local/bin/{name}"),
        format!("/opt/homebrew/bin/{name}"),
    ]
    .into_iter()
    .find(|candidate| Path::new(candidate).is_file())
}

fn chrome_path() -> String {
    if let Some(path) = crate::config::env_value("CHROME_PATH") {
        if !path.trim().is_empty() {
            return path;
        }
    }
    for browser in [
        "google-chrome",
        "chromium",
        "chromium-browser",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    ] {
        if let Some(found) = find_binary(browser) {
            return found;
        }
        if Path::new(browser).is_file() {
            return browser.to_string();
        }
    }
    #[cfg(windows)]
    for variable in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
        if let Some(root) = env::var_os(variable) {
            let candidate = Path::new(&root).join("Google/Chrome/Application/chrome.exe");
            if candidate.is_file() {
                return candidate.display().to_string();
            }
        }
    }
    "/usr/bin/google-chrome".into()
}

fn profile_dir() -> String {
    crate::config::env_value("GSEARCH_PROFILE").unwrap_or_else(|| {
        env::var("HOME")
            .map(|home| format!("{home}/.dsh-chrome-google"))
            .unwrap_or_else(|_| ".dsh-chrome-google".into())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_results_become_sources() {
        let text = "Organic results:\n1. Keiko Fujimori\n   https://en.wikipedia.org/wiki/Keiko_Fujimori\n   summary\n2. BBC report\n   https://www.bbc.com/news/articles/abc\n";
        let sources = extract_sources(text);
        assert_eq!(sources.len(), 2);
        assert_eq!(
            sources[0].url,
            "https://en.wikipedia.org/wiki/Keiko_Fujimori"
        );
        assert_eq!(sources[1].title, "BBC report");
    }

    #[test]
    fn search_engine_pages_and_assets_are_not_sources() {
        let text = "1. Result\n   https://www.google.com/search?q=x\n2. Style\n   https://example.com/app.css\n3. Page\n   https://example.com/page";
        let sources = extract_sources(text);
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].url, "https://example.com/page");
    }
}
