//! Vision-model clients.
//!
//! Anthropic has its own request/stream shape; OpenAI, OpenRouter and every
//! "OpenAI compatible" server share the chat-completions dialect. Both clients
//! stream into a channel so the UI stays responsive.

use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, OnceLock};
use std::time::Duration;

use base64::Engine;
use serde_json::{json, Value};

use crate::websearch::{SearchClient, SearchSource, SearchTool};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: Role,
    pub text: String,
    /// Normalised PNG bytes; empty for a text-only turn.
    pub images: Vec<Arc<Vec<u8>>>,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub max_tokens: u32,
    pub reasoning_effort: String,
    pub system: String,
    pub messages: Vec<ChatMessage>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl Usage {
    pub fn label(&self) -> String {
        if self.input_tokens == 0 && self.output_tokens == 0 {
            String::new()
        } else {
            format!("in {} · out {}", self.input_tokens, self.output_tokens)
        }
    }

    fn merge(&mut self, other: Usage) {
        if other.input_tokens > 0 {
            self.input_tokens = other.input_tokens;
        }
        if other.output_tokens > 0 {
            self.output_tokens = other.output_tokens;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    Delta(String),
    Usage(Usage),
    /// A short, user-visible progress line (a web tool call, a fallback notice).
    Notice(String),
    Done,
    Error(String),
}

/// Start a background request. The returned receiver yields UI-friendly events.
pub fn spawn(request: Request, cancel: Arc<AtomicBool>) -> mpsc::Receiver<StreamEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = run(&request, &cancel, &tx);
        if let Err(error) = result {
            let _ = tx.send(StreamEvent::Error(error));
        } else {
            let _ = tx.send(StreamEvent::Done);
        }
    });
    rx
}

/// Run one turn with the MCP web-search tools available. The search server is
/// started here, on the worker thread, so a slow Node/Chrome startup never
/// freezes the panel. If it cannot start we answer without tools and say so.
pub fn spawn_with_search(request: Request, cancel: Arc<AtomicBool>) -> mpsc::Receiver<StreamEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = run_with_search(&request, &cancel, &tx);
        match result {
            Ok(()) => {
                let _ = tx.send(StreamEvent::Done);
            }
            Err(error) => {
                let _ = tx.send(StreamEvent::Error(error));
            }
        }
    });
    rx
}

#[derive(Clone, Debug)]
struct ToolCall {
    id: String,
    name: String,
    arguments: Value,
}

fn reasoning_effort(request: &Request) -> Option<&str> {
    let effort = request.reasoning_effort.trim();
    (!effort.is_empty() && effort != "default").then_some(effort)
}

fn openai_reasoning(body: &mut Value, request: &Request) {
    if let Some(effort) = reasoning_effort(request) {
        body["reasoning_effort"] = json!(effort);
    }
}

fn anthropic_system(request: &Request) -> String {
    match reasoning_effort(request) {
        Some(effort) => format!(
            "{}\n\nReasoning effort: {effort}. Think through the problem carefully before \
             answering, but keep the final answer concise.",
            request.system
        ),
        None => request.system.clone(),
    }
}

#[derive(Clone, Debug)]
enum AgentMessage {
    User(ChatMessage),
    Assistant {
        text: String,
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        id: String,
        text: String,
    },
    SystemFinal,
}

fn run_with_search(
    request: &Request,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let mut search = match SearchClient::start() {
        Ok(client) => client,
        Err(error) => {
            let _ = tx.send(StreamEvent::Notice(format!(
                "Web search unavailable ({error}); answering without it"
            )));
            let mut fallback = request.clone();
            fallback.system.push_str(
                "\n\nWeb search is unavailable in this session. Do not claim to have searched \
                 the web or to have opened pages; answer from the screenshot and say that you \
                 could not check online.",
            );
            return run(&fallback, cancel, tx);
        }
    };

    let mut messages: Vec<AgentMessage> = request
        .messages
        .iter()
        .map(|message| AgentMessage::User(message.clone()))
        .collect();
    let mut answer = String::new();
    let mut sources: Vec<SearchSource> = Vec::new();
    let mut calls = 0usize;
    let started = std::time::Instant::now();
    let tools = search.tools().to_vec();
    let mut rounds = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let (text, tool_calls, usage) = chat_once(request, &messages, Some(&tools))?;
        if !text.is_empty() {
            answer.push_str(&text);
            let _ = tx.send(StreamEvent::Delta(text.clone()));
        }
        if usage != Usage::default() {
            let _ = tx.send(StreamEvent::Usage(usage));
        }
        if tool_calls.is_empty() {
            break;
        }

        messages.push(AgentMessage::Assistant {
            text: text.clone(),
            tool_calls: tool_calls.clone(),
        });
        let mut skipped = 0usize;
        for call in &tool_calls {
            if calls >= 6 || started.elapsed() > Duration::from_secs(150) {
                skipped += 1;
                messages.push(AgentMessage::Tool {
                    id: call.id.clone(),
                    text: "search skipped: the tool budget for this turn is spent. Answer \
                           with the results you already have."
                        .into(),
                });
                continue;
            }
            calls += 1;
            let detail = describe_call(call);
            let _ = tx.send(StreamEvent::Notice(if detail.is_empty() {
                format!("Searching the web with {}", call.name)
            } else {
                format!("Web search: {detail}")
            }));
            let result = search.call(&call.name, call.arguments.clone());
            for source in result.sources {
                if !sources.iter().any(|seen| seen.url == source.url) {
                    sources.push(source);
                }
            }
            messages.push(AgentMessage::Tool {
                id: call.id.clone(),
                text: result.text,
            });
        }
        if skipped > 0 {
            let _ = tx.send(StreamEvent::Notice(
                "Search budget reached; answering with what we have".into(),
            ));
        }
        rounds += 1;
        if rounds >= 4 {
            messages.push(AgentMessage::SystemFinal);
            let (text, _calls, usage) = chat_once(request, &messages, None)?;
            if !text.is_empty() {
                answer.push_str(&text);
                let _ = tx.send(StreamEvent::Delta(text));
            }
            if usage != Usage::default() {
                let _ = tx.send(StreamEvent::Usage(usage));
            }
            let _ = tx.send(StreamEvent::Notice(
                "Stopped after several tool rounds".into(),
            ));
            break;
        }
        if skipped > 0 {
            messages.push(AgentMessage::SystemFinal);
            let (text, _calls, usage) = chat_once(request, &messages, None)?;
            if !text.is_empty() {
                answer.push_str(&text);
                let _ = tx.send(StreamEvent::Delta(text));
            }
            if usage != Usage::default() {
                let _ = tx.send(StreamEvent::Usage(usage));
            }
            break;
        }
    }

    if !sources.is_empty()
        && !answer.trim().is_empty()
        && !answer.contains("http")
        && !answer.contains("\nSources")
    {
        let mut block = String::from("\n\nSources\n");
        for (index, source) in sources.iter().take(10).enumerate() {
            block.push_str(&format!(
                "[{}] {} — {}\n",
                index + 1,
                source.title,
                source.url
            ));
        }
        let _ = tx.send(StreamEvent::Delta(block));
    }
    Ok(())
}

fn describe_call(call: &ToolCall) -> String {
    call.arguments
        .get("query")
        .and_then(Value::as_str)
        .or_else(|| call.arguments.get("url").and_then(Value::as_str))
        .map(|text| truncate(text, 90))
        .unwrap_or_default()
}

fn chat_once(
    request: &Request,
    messages: &[AgentMessage],
    tools: Option<&[SearchTool]>,
) -> Result<(String, Vec<ToolCall>, Usage), String> {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    let client = shared_client(&CLIENT, Duration::from_secs(20), Duration::from_secs(240))?;
    let copilot_token = if request.provider == "copilot" {
        Some(crate::copilot::access_token(&request.api_key)?)
    } else {
        None
    };
    let (url, body, headers) = if request.provider == "anthropic" {
        (
            anthropic_url(&request.base_url),
            anthropic_agent_body(request, messages, tools),
            anthropic_headers(request),
        )
    } else if let Some(copilot) = copilot_token.as_ref() {
        (
            openai_url(&copilot.api),
            openai_agent_body(request, messages, tools),
            crate::copilot::request_headers(&copilot.token, request_has_vision(request)),
        )
    } else {
        (
            openai_url(&request.base_url),
            openai_agent_body(request, messages, tools),
            openai_headers(request),
        )
    };

    let mut builder = client.post(&url).json(&body);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    let response = builder
        .send()
        .map_err(|error| friendly_network_error(&error))?;
    let status = response.status();
    let text = response
        .text()
        .map_err(|error| format!("Cannot read the response: {error}"))?;
    if !status.is_success() {
        if reasoning_refused(&text) {
            if let Some(retry) = without_reasoning(request) {
                return chat_once(&retry, messages, tools);
            }
        }
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            error_message(&text)
        ));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| format!("The server did not return JSON: {}", truncate(&text, 300)))?;
    if let Some(message) = json_error(&value) {
        return Err(message);
    }
    if request.provider == "anthropic" {
        Ok(anthropic_agent_response(&value))
    } else {
        Ok(openai_agent_response(&value))
    }
}

fn agent_tool_specs(tools: &[SearchTool]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.parameters,
                })
            })
            .collect(),
    )
}

fn openai_agent_body(
    request: &Request,
    messages: &[AgentMessage],
    tools: Option<&[SearchTool]>,
) -> Value {
    let mut chat = vec![json!({"role": "system", "content": request.system})];
    for message in messages {
        match message {
            AgentMessage::User(message) => {
                let content = if message.images.is_empty() {
                    Value::String(message.text.clone())
                } else {
                    let mut blocks = Vec::new();
                    if !message.text.is_empty() {
                        blocks.push(json!({"type": "text", "text": message.text}));
                    }
                    for image in &message.images {
                        blocks.push(json!({
                            "type": "image_url",
                            "image_url": {"url": data_uri(image)}
                        }));
                    }
                    Value::Array(blocks)
                };
                chat.push(json!({"role": message.role.as_str(), "content": content}));
            }
            AgentMessage::Assistant { text, tool_calls } => {
                if tool_calls.is_empty() {
                    chat.push(json!({"role": "assistant", "content": text}));
                } else {
                    let calls: Vec<Value> = tool_calls
                        .iter()
                        .map(|call| {
                            json!({
                                "id": call.id,
                                "type": "function",
                                "function": {
                                    "name": call.name,
                                    "arguments": serde_json::to_string(&call.arguments)
                                        .unwrap_or_else(|_| "{}".into()),
                                }
                            })
                        })
                        .collect();
                    chat.push(json!({
                        "role": "assistant",
                        "content": if text.is_empty() { Value::Null } else { json!(text) },
                        "tool_calls": calls,
                    }));
                }
            }
            AgentMessage::Tool { id, text } => {
                chat.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
            }
            AgentMessage::SystemFinal => {
                chat.push(json!({
                    "role": "system",
                    "content": "Search budget reached. Answer now with the information you \
                                already have, without calling more tools, and cite the pages \
                                you used as [1], [2]."
                }));
            }
        }
    }
    let mut body = json!({
        "model": request.model,
        "messages": chat,
        "stream": false,
    });
    if let Some(tools) = tools.filter(|tools| !tools.is_empty()) {
        body["tools"] = Value::Array(
            tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        }
                    })
                })
                .collect(),
        );
        body["tool_choice"] = json!("auto");
    }
    openai_reasoning(&mut body, request);
    body
}

fn anthropic_agent_body(
    request: &Request,
    messages: &[AgentMessage],
    tools: Option<&[SearchTool]>,
) -> Value {
    let mut chat: Vec<Value> = Vec::new();
    for message in messages {
        match message {
            AgentMessage::User(message) => {
                let mut blocks = Vec::new();
                for image in &message.images {
                    blocks.push(json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": "image/png",
                            "data": base64::engine::general_purpose::STANDARD
                                .encode(image.as_ref().as_slice())
                        }
                    }));
                }
                if !message.text.is_empty() {
                    blocks.push(json!({"type": "text", "text": message.text}));
                }
                chat.push(json!({"role": "user", "content": blocks}));
            }
            AgentMessage::Assistant { text, tool_calls } => {
                let mut blocks = Vec::new();
                if !text.is_empty() {
                    blocks.push(json!({"type": "text", "text": text}));
                }
                for call in tool_calls {
                    blocks.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": call.arguments,
                    }));
                }
                chat.push(json!({"role": "assistant", "content": blocks}));
            }
            AgentMessage::Tool { id, text } => {
                let result = json!({
                    "type": "tool_result",
                    "tool_use_id": id,
                    "content": text,
                });
                // Consecutive tool results belong to one user turn.
                if let Some(last) = chat.last_mut() {
                    if last.get("role").and_then(Value::as_str) == Some("user")
                        && last
                            .get("content")
                            .and_then(Value::as_array)
                            .is_some_and(|blocks| {
                                blocks.iter().any(|block| {
                                    block.get("type").and_then(Value::as_str) == Some("tool_result")
                                })
                            })
                    {
                        if let Some(blocks) = last.get_mut("content").and_then(Value::as_array_mut)
                        {
                            blocks.push(result);
                        }
                        continue;
                    }
                }
                chat.push(json!({"role": "user", "content": [result]}));
            }
            AgentMessage::SystemFinal => {
                chat.push(json!({
                    "role": "user",
                    "content": [{
                        "type": "text",
                        "text": "Search budget reached. Answer now with the information you \
                                 already have, without calling more tools, and cite the pages \
                                 you used as [1], [2]."
                    }]
                }));
            }
        }
    }
    let mut body = json!({
        "model": request.model,
        "max_tokens": request.max_tokens,
        "stream": false,
        "system": anthropic_system(request),
        "messages": chat,
    });
    if let Some(tools) = tools.filter(|tools| !tools.is_empty()) {
        body["tools"] = agent_tool_specs(tools);
    }
    body
}

fn openai_agent_response(value: &Value) -> (String, Vec<ToolCall>, Usage) {
    let message = value.pointer("/choices/0/message").unwrap_or(&Value::Null);
    let text = message
        .get("content")
        .and_then(content_text)
        .unwrap_or_default();
    let mut calls = Vec::new();
    if let Some(items) = message.get("tool_calls").and_then(Value::as_array) {
        for (index, item) in items.iter().enumerate() {
            let function = item.get("function").unwrap_or(&Value::Null);
            let name = function
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if name.is_empty() {
                continue;
            }
            let arguments = match function.get("arguments") {
                Some(Value::String(raw)) => serde_json::from_str(raw).unwrap_or(Value::Null),
                Some(value) => value.clone(),
                None => Value::Null,
            };
            calls.push(ToolCall {
                id: item
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{index}")),
                name,
                arguments: if arguments.is_null() {
                    json!({})
                } else {
                    arguments
                },
            });
        }
    }
    let usage = value
        .get("usage")
        .and_then(Value::as_object)
        .map(openai_usage)
        .unwrap_or_default();
    (text, calls, usage)
}

fn anthropic_agent_response(value: &Value) -> (String, Vec<ToolCall>, Usage) {
    let mut text = String::new();
    let mut calls = Vec::new();
    if let Some(blocks) = value.get("content").and_then(Value::as_array) {
        for (index, block) in blocks.iter().enumerate() {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(part) = block.get("text").and_then(Value::as_str) {
                        text.push_str(part);
                    }
                }
                Some("tool_use") => {
                    let name = block
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if name.is_empty() {
                        continue;
                    }
                    calls.push(ToolCall {
                        id: block
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("toolu_{index}")),
                        name,
                        arguments: block.get("input").cloned().unwrap_or_else(|| json!({})),
                    });
                }
                _ => {}
            }
        }
    }
    let usage = value
        .get("usage")
        .and_then(Value::as_object)
        .map(anthropic_usage)
        .unwrap_or_default();
    (text, calls, usage)
}

fn run(
    request: &Request,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    if request.base_url.is_empty() {
        return Err("No base URL is configured.".into());
    }
    if request.model.is_empty() {
        return Err("No model is configured.".into());
    }
    if request.provider != "anthropic"
        && request.provider != "copilot"
        && request.api_key.is_empty()
        && !crate::config::is_local_endpoint(&request.base_url)
    {
        return Err("No API key is configured.".into());
    }

    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    let client = shared_client(&CLIENT, Duration::from_secs(20), Duration::from_secs(600))?;

    let copilot_token = if request.provider == "copilot" {
        Some(crate::copilot::access_token(&request.api_key)?)
    } else {
        None
    };
    let (url, body, headers) = if request.provider == "anthropic" {
        (
            anthropic_url(&request.base_url),
            anthropic_body(request),
            anthropic_headers(request),
        )
    } else if let Some(copilot) = copilot_token.as_ref() {
        (
            openai_url(&copilot.api),
            openai_body(request),
            crate::copilot::request_headers(&copilot.token, request_has_vision(request)),
        )
    } else {
        (
            openai_url(&request.base_url),
            openai_body(request),
            openai_headers(request),
        )
    };

    let mut builder = client.post(&url).json(&body);
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    let response = builder
        .send()
        .map_err(|error| friendly_network_error(&error))?;

    let status = response.status();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if !status.is_success() {
        let mut text = String::new();
        let _ = response.take(1024 * 1024).read_to_string(&mut text);
        if reasoning_refused(&text) {
            if let Some(retry) = without_reasoning(request) {
                return run(&retry, cancel, tx);
            }
        }
        return Err(format!(
            "HTTP {}: {}",
            status.as_u16(),
            error_message(&text)
        ));
    }

    if content_type.contains("text/event-stream") {
        let reader = BufReader::new(response);
        if request.provider == "anthropic" {
            parse_anthropic_stream(reader, cancel, tx)
        } else {
            parse_openai_stream(reader, cancel, tx)
        }
    } else {
        // A local server or gateway may ignore `stream` and answer with one
        // JSON document. Accepting that keeps custom endpoints working.
        let mut text = String::new();
        response
            .take(16 * 1024 * 1024)
            .read_to_string(&mut text)
            .map_err(|error| format!("Cannot read the response: {error}"))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|_| format!("The server did not return JSON: {}", truncate(&text, 300)))?;
        if let Some(message) = json_error(&value) {
            return Err(message);
        }
        let (answer, usage) = if request.provider == "anthropic" {
            anthropic_json(&value)
        } else {
            openai_json(&value)
        };
        if !answer.is_empty() {
            let _ = tx.send(StreamEvent::Delta(answer));
        }
        if usage != Usage::default() {
            let _ = tx.send(StreamEvent::Usage(usage));
        }
        Ok(())
    }
}

fn openai_url(base: &str) -> String {
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

fn anthropic_url(base: &str) -> String {
    if base.ends_with("/messages") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/messages")
    } else {
        format!("{base}/v1/messages")
    }
}

fn openai_headers(request: &Request) -> Vec<(&'static str, String)> {
    let mut headers = vec![("Content-Type", "application/json".to_string())];
    if !request.api_key.is_empty() {
        headers.push(("Authorization", format!("Bearer {}", request.api_key)));
    }
    if request.provider == "openrouter" {
        headers.push(("HTTP-Referer", "https://github.com/chinchilla".into()));
        headers.push(("X-Title", "Chinchilla".into()));
    }
    headers
}

fn request_has_vision(request: &Request) -> bool {
    request
        .messages
        .iter()
        .any(|message| !message.images.is_empty())
}

fn reasoning_refused(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("reasoning_effort")
        || message.contains("reasoning effort")
        || (message.contains("supported values") && message.contains("reasoning"))
}

fn without_reasoning(request: &Request) -> Option<Request> {
    (request.provider == "copilot" && request.reasoning_effort != "default").then(|| {
        let mut retry = request.clone();
        retry.reasoning_effort = "default".into();
        retry
    })
}

fn anthropic_headers(request: &Request) -> Vec<(&'static str, String)> {
    vec![
        ("Content-Type", "application/json".into()),
        ("x-api-key", request.api_key.clone()),
        ("anthropic-version", "2023-06-01".into()),
    ]
}

fn data_uri(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

fn openai_body(request: &Request) -> Value {
    let mut messages = Vec::new();
    if !request.system.trim().is_empty() {
        messages.push(json!({"role": "system", "content": request.system}));
    }
    for message in &request.messages {
        if message.text.trim().is_empty() && message.images.is_empty() {
            continue;
        }
        let content = if message.images.is_empty() {
            Value::String(message.text.clone())
        } else {
            let mut blocks = Vec::new();
            if !message.text.is_empty() {
                blocks.push(json!({"type": "text", "text": message.text}));
            }
            for image in &message.images {
                blocks.push(json!({
                    "type": "image_url",
                    "image_url": {"url": data_uri(image)}
                }));
            }
            Value::Array(blocks)
        };
        messages.push(json!({"role": message.role.as_str(), "content": content}));
    }
    // Deliberately no max_tokens/temperature: those two fields are the most
    // common reason a newer model or a small local server rejects a request.
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": true,
    });
    openai_reasoning(&mut body, request);
    body
}

fn anthropic_body(request: &Request) -> Value {
    let mut messages = Vec::new();
    for message in &request.messages {
        if message.text.trim().is_empty() && message.images.is_empty() {
            continue;
        }
        let mut blocks = Vec::new();
        for image in &message.images {
            blocks.push(json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/png",
                    "data": base64::engine::general_purpose::STANDARD
                        .encode(image.as_ref().as_slice())
                }
            }));
        }
        if !message.text.is_empty() {
            blocks.push(json!({"type": "text", "text": message.text}));
        }
        messages.push(json!({"role": message.role.as_str(), "content": blocks}));
    }
    let body = json!({
        "model": request.model,
        "max_tokens": request.max_tokens,
        "stream": true,
        "system": anthropic_system(request),
        "messages": messages,
    });
    body
}

fn parse_openai_stream<R: BufRead>(
    reader: R,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let mut usage = Usage::default();
    for line in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let line = line.map_err(|error| format!("The stream ended early: {error}"))?;
        let Some(data) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() {
            continue;
        }
        if data == "[DONE]" {
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if let Some(error) = json_error(&value) {
            return Err(error);
        }
        if let Some(choices) = value.get("choices").and_then(Value::as_array) {
            for choice in choices {
                let delta = &choice["delta"];
                if let Some(text) = content_text(&delta["content"]) {
                    if !text.is_empty() {
                        let _ = tx.send(StreamEvent::Delta(text));
                    }
                }
            }
        }
        if let Some(block) = value.get("usage").and_then(Value::as_object) {
            usage.merge(openai_usage(block));
        }
    }
    if usage != Usage::default() {
        let _ = tx.send(StreamEvent::Usage(usage));
    }
    Ok(())
}

fn parse_anthropic_stream<R: BufRead>(
    reader: R,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let mut usage = Usage::default();
    for line in reader.lines() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let line = line.map_err(|error| format!("The stream ended early: {error}"))?;
        let Some(data) = line.trim().strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "content_block_delta" => {
                if let Some(text) = value.pointer("/delta/text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        let _ = tx.send(StreamEvent::Delta(text.to_string()));
                    }
                }
            }
            "message_start" => {
                if let Some(block) = value.pointer("/message/usage").and_then(Value::as_object) {
                    usage.merge(anthropic_usage(block));
                }
            }
            "message_delta" => {
                if let Some(block) = value.get("usage").and_then(Value::as_object) {
                    usage.merge(anthropic_usage(block));
                }
            }
            "error" => {
                let message = value
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("the provider returned an error");
                return Err(message.to_string());
            }
            "message_stop" => break,
            _ => {}
        }
    }
    if usage != Usage::default() {
        let _ = tx.send(StreamEvent::Usage(usage));
    }
    Ok(())
}

fn content_text(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let mut out = String::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    out.push_str(text);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(out)
            }
        }
        _ => None,
    }
}

fn openai_json(value: &Value) -> (String, Usage) {
    let answer = value
        .pointer("/choices/0/message/content")
        .and_then(content_text)
        .unwrap_or_default();
    let usage = value
        .get("usage")
        .and_then(Value::as_object)
        .map(openai_usage)
        .unwrap_or_default();
    (answer, usage)
}

fn anthropic_json(value: &Value) -> (String, Usage) {
    let mut answer = String::new();
    if let Some(blocks) = value.get("content").and_then(Value::as_array) {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    answer.push_str(text);
                }
            }
        }
    }
    let usage = value
        .get("usage")
        .and_then(Value::as_object)
        .map(anthropic_usage)
        .unwrap_or_default();
    (answer, usage)
}

fn openai_usage(block: &serde_json::Map<String, Value>) -> Usage {
    Usage {
        input_tokens: block
            .get("prompt_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: block
            .get("completion_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn anthropic_usage(block: &serde_json::Map<String, Value>) -> Usage {
    let input = block
        .get("input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = block
        .get("cache_read_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = block
        .get("cache_creation_input_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    Usage {
        input_tokens: input + cache_read + cache_write,
        output_tokens: block
            .get("output_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    }
}

fn json_error(value: &Value) -> Option<String> {
    if let Some(error) = value.get("error") {
        if let Some(message) = error.get("message").and_then(Value::as_str) {
            return Some(message.to_string());
        }
        if let Some(message) = error.as_str() {
            return Some(message.to_string());
        }
    }
    value
        .get("message")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
        .map(str::to_string)
}

fn error_message(text: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(message) = json_error(&value) {
            return message;
        }
    }
    truncate(text.trim(), 400)
}

fn friendly_network_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        return "The provider timed out. Try again.".into();
    }
    if error.is_connect() {
        return format!("Cannot reach the provider: {}", error_detail(error));
    }
    format!("The request failed: {}", error_detail(error))
}

/// Build an HTTP client once per call site and reuse it: loading the OS
/// certificate store is slow on macOS, too slow to repeat for every request.
/// Idle connections are not kept, since proxies may drop them silently.
pub(crate) fn shared_client(
    cell: &'static OnceLock<reqwest::blocking::Client>,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<reqwest::blocking::Client, String> {
    if let Some(client) = cell.get() {
        return Ok(client.clone());
    }
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(connect_timeout)
        .timeout(timeout)
        .pool_max_idle_per_host(0)
        .build()
        .map_err(|error| format!("Cannot start the HTTP client: {error}"))?;
    Ok(cell.get_or_init(|| client).clone())
}

/// Append an error's underlying causes. reqwest's own message ("error sending
/// request …") hides the useful part, such as a TLS certificate rejection.
pub(crate) fn error_detail(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let cause_text = cause.to_string();
        if !cause_text.is_empty() && !text.contains(&cause_text) {
            text.push_str(": ");
            text.push_str(&cause_text);
        }
        source = cause.source();
    }
    text
}

fn truncate(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for (index, character) in text.chars().enumerate() {
        if index >= limit {
            out.push('…');
            break;
        }
        out.push(character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicBool;

    fn collect_events(reader: &str, anthropic: bool) -> (String, Usage, Option<String>) {
        let (tx, rx) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        let result = if anthropic {
            parse_anthropic_stream(Cursor::new(reader.as_bytes()), &cancel, &tx)
        } else {
            parse_openai_stream(Cursor::new(reader.as_bytes()), &cancel, &tx)
        };
        let mut text = String::new();
        let mut usage = Usage::default();
        for event in rx.try_iter() {
            match event {
                StreamEvent::Delta(delta) => text.push_str(&delta),
                StreamEvent::Usage(value) => usage = value,
                StreamEvent::Notice(_) => {}
                StreamEvent::Error(error) => return (text, usage, Some(error)),
                StreamEvent::Done => {}
            }
        }
        (text, usage, result.err())
    }

    #[test]
    fn openai_sse_is_concatenated() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3}}\n\n",
            "data: [DONE]\n\n",
        );
        let (text, usage, error) = collect_events(stream, false);
        assert_eq!(text, "Hello");
        assert_eq!(usage.input_tokens, 12);
        assert_eq!(usage.output_tokens, 3);
        assert!(error.is_none());
    }

    #[test]
    fn anthropic_sse_is_concatenated() {
        let stream = concat!(
            "event: message_start\n",
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":9}}}\n\n",
            "event: content_block_delta\n",
            "data: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hola\"}}\n\n",
            "event: message_delta\n",
            "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":4}}\n\n",
            "event: message_stop\n",
            "data: {\"type\":\"message_stop\"}\n\n",
        );
        let (text, usage, error) = collect_events(stream, true);
        assert_eq!(text, "Hola");
        assert_eq!(usage.input_tokens, 9);
        assert_eq!(usage.output_tokens, 4);
        assert!(error.is_none());
    }

    #[test]
    fn stream_errors_surface_as_errors() {
        let stream = "data: {\"error\":{\"message\":\"rate limited\"}}\n";
        let (_, _, error) = collect_events(stream, false);
        assert_eq!(error.as_deref(), Some("rate limited"));
    }

    #[test]
    fn json_fallbacks_work() {
        let openai: Value = serde_json::from_str(
            r#"{"choices":[{"message":{"content":"one"}}],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#,
        )
        .unwrap();
        assert_eq!(openai_json(&openai).0, "one");

        let anthropic: Value = serde_json::from_str(
            r#"{"content":[{"type":"text","text":"two"}],"usage":{"input_tokens":3,"output_tokens":4}}"#,
        )
        .unwrap();
        assert_eq!(anthropic_json(&anthropic).0, "two");
    }

    #[test]
    fn urls_do_not_double_suffix() {
        assert_eq!(
            openai_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            anthropic_url("https://api.anthropic.com"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            anthropic_url("https://proxy.example/v1"),
            "https://proxy.example/v1/messages"
        );
    }

    #[test]
    fn request_bodies_carry_images_and_stream() {
        let request = Request {
            provider: "openai".into(),
            base_url: "https://example.test/v1".into(),
            model: "vision".into(),
            api_key: "k".into(),
            max_tokens: 128,
            reasoning_effort: "default".into(),
            system: "be brief".into(),
            messages: vec![
                ChatMessage {
                    role: Role::User,
                    text: "hi".into(),
                    images: vec![Arc::new(vec![1, 2, 3])],
                },
                ChatMessage {
                    role: Role::User,
                    text: String::new(),
                    images: vec![Arc::new(vec![4])],
                },
            ],
        };

        let body = openai_body(&request);
        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "vision");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(
            body["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AQID"
        );
        // An image-only turn has no empty text block.
        assert_eq!(body["messages"][2]["content"].as_array().unwrap().len(), 1);

        let body = anthropic_body(&request);
        assert_eq!(body["max_tokens"], 128);
        assert_eq!(body["system"], "be brief");
        assert_eq!(
            body["messages"][0]["content"][0]["source"]["media_type"],
            "image/png"
        );
    }

    #[test]
    fn http_stream_reaches_the_ui_channel() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 8192];
            let _ = stream.read(&mut request);
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"}}]}\n\n",
                "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":1}}\n\n",
                "data: [DONE]\n\n",
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        let request = Request {
            provider: "custom".into(),
            base_url: format!("http://{address}/v1"),
            model: "mock".into(),
            api_key: "test".into(),
            max_tokens: 64,
            reasoning_effort: "default".into(),
            system: "test".into(),
            messages: vec![ChatMessage {
                role: Role::User,
                text: "hi".into(),
                images: vec![],
            }],
        };
        let receiver = spawn(request, Arc::new(AtomicBool::new(false)));
        let mut text = String::new();
        let mut usage = Usage::default();
        let mut done = false;
        for _ in 0..50 {
            match receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(StreamEvent::Delta(delta)) => text.push_str(&delta),
                Ok(StreamEvent::Usage(value)) => usage = value,
                Ok(StreamEvent::Notice(_)) => {}
                Ok(StreamEvent::Done) => {
                    done = true;
                    break;
                }
                Ok(StreamEvent::Error(error)) => panic!("{error}"),
                Err(_) => break,
            }
        }
        assert_eq!(text, "Hola");
        assert_eq!(usage.input_tokens, 7);
        assert_eq!(usage.output_tokens, 1);
        assert!(done);
        server.join().unwrap();
    }

    #[test]
    fn copilot_requests_use_its_headers_and_vision_flag() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 8192];
            let read = stream.read(&mut request).unwrap();
            let headers = String::from_utf8_lossy(&request[..read]).to_lowercase();
            assert!(headers.starts_with("post /chat/completions "));
            assert!(headers.contains("authorization: bearer direct-token"));
            assert!(headers.contains("copilot-integration-id: vscode-chat"));
            assert!(headers.contains("copilot-vision-request: true"));
            let body = concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"Hola\"}}]}\n\n",
                "data: [DONE]\n\n",
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        std::env::set_var("GITHUB_COPILOT_API_TOKEN", "direct-token");
        std::env::set_var("COPILOT_API_URL", format!("http://{address}"));
        let request = Request {
            provider: "copilot".into(),
            base_url: "https://api.githubcopilot.com".into(),
            model: "gpt-4.1".into(),
            api_key: String::new(),
            max_tokens: 64,
            reasoning_effort: "default".into(),
            system: "test".into(),
            messages: vec![ChatMessage {
                role: Role::User,
                text: "hi".into(),
                images: vec![Arc::new(vec![1, 2, 3])],
            }],
        };
        let receiver = spawn(request, Arc::new(AtomicBool::new(false)));
        let mut text = String::new();
        for _ in 0..50 {
            match receiver.recv_timeout(Duration::from_millis(200)) {
                Ok(StreamEvent::Delta(delta)) => text.push_str(&delta),
                Ok(StreamEvent::Done) | Ok(StreamEvent::Error(_)) => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        server.join().unwrap();
        std::env::remove_var("GITHUB_COPILOT_API_TOKEN");
        std::env::remove_var("COPILOT_API_URL");
        assert_eq!(text, "Hola");
    }

    #[test]
    fn copilot_reasoning_refusal_retries_without_effort() {
        assert!(reasoning_refused(
            "Unsupported reasoning_effort: xhigh. Supported values: [low medium high]"
        ));
        assert!(!reasoning_refused("invalid model"));
        let mut request = agent_request();
        request.provider = "copilot".into();
        request.reasoning_effort = "xhigh".into();
        let retry = without_reasoning(&request).expect("a retry");
        assert_eq!(retry.reasoning_effort, "default");
        request.reasoning_effort = "default".into();
        assert!(without_reasoning(&request).is_none());
    }

    fn search_tool() -> SearchTool {
        SearchTool {
            name: "search".into(),
            description: "Search the web".into(),
            parameters: json!({
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"]
            }),
        }
    }

    fn agent_request() -> Request {
        Request {
            provider: "custom".into(),
            base_url: "http://localhost/v1".into(),
            model: "vision".into(),
            api_key: "test".into(),
            max_tokens: 512,
            reasoning_effort: "default".into(),
            system: "system".into(),
            messages: vec![ChatMessage {
                role: Role::User,
                text: "who is the president?".into(),
                images: vec![],
            }],
        }
    }

    #[test]
    fn openai_tool_rounds_are_serialized() {
        let messages = vec![
            AgentMessage::User(agent_request().messages[0].clone()),
            AgentMessage::Assistant {
                text: String::new(),
                tool_calls: vec![ToolCall {
                    id: "call_1".into(),
                    name: "search".into(),
                    arguments: json!({"query": "peru president"}),
                }],
            },
            AgentMessage::Tool {
                id: "call_1".into(),
                text: "result text".into(),
            },
        ];
        let body = openai_agent_body(&agent_request(), &messages, Some(&[search_tool()]));
        assert_eq!(body["stream"], false);
        assert_eq!(body["tool_choice"], "auto");
        assert_eq!(body["tools"][0]["function"]["name"], "search");
        assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "call_1");
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["messages"][3]["tool_call_id"], "call_1");
    }

    #[test]
    fn reasoning_effort_is_forwarded() {
        let mut request = agent_request();
        request.reasoning_effort = "xhigh".into();
        let body = openai_body(&request);
        assert_eq!(body["reasoning_effort"], "xhigh");
        let body = openai_agent_body(&request, &[], None);
        assert_eq!(body["reasoning_effort"], "xhigh");
        let body = anthropic_body(&request);
        assert!(body["system"]
            .as_str()
            .is_some_and(|system| system.contains("Reasoning effort: xhigh")));

        request.reasoning_effort = "default".into();
        assert!(openai_body(&request).get("reasoning_effort").is_none());
    }

    #[test]
    fn openai_tool_calls_are_parsed() {
        let value: Value = serde_json::from_str(
            r#"{"choices":[{"message":{"content":"","tool_calls":[{"id":"call_9","type":"function","function":{"name":"search","arguments":"{\"query\":\"peru\"}"}}]}}],"usage":{"prompt_tokens":4,"completion_tokens":2}}"#,
        )
        .unwrap();
        let (text, calls, usage) = openai_agent_response(&value);
        assert!(text.is_empty());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "search");
        assert_eq!(calls[0].arguments["query"], "peru");
        assert_eq!(usage.input_tokens, 4);
    }

    #[test]
    fn anthropic_tool_rounds_are_serialized() {
        let messages = vec![
            AgentMessage::User(agent_request().messages[0].clone()),
            AgentMessage::Assistant {
                text: "Let me check.".into(),
                tool_calls: vec![ToolCall {
                    id: "toolu_1".into(),
                    name: "search".into(),
                    arguments: json!({"query": "peru"}),
                }],
            },
            AgentMessage::Tool {
                id: "toolu_1".into(),
                text: "result".into(),
            },
            AgentMessage::Tool {
                id: "toolu_2".into(),
                text: "second result".into(),
            },
        ];
        let body = anthropic_agent_body(&agent_request(), &messages, Some(&[search_tool()]));
        assert_eq!(body["tools"][0]["name"], "search");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        assert_eq!(body["messages"][1]["content"][1]["type"], "tool_use");
        // Both results share one user turn, as the Messages API expects.
        assert_eq!(body["messages"].as_array().unwrap().len(), 3);
        assert_eq!(body["messages"][2]["content"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn anthropic_tool_use_is_parsed() {
        let value: Value = serde_json::from_str(
            r#"{"content":[{"type":"text","text":"Checking"},{"type":"tool_use","id":"toolu_1","name":"search","input":{"query":"peru"}}],"usage":{"input_tokens":3,"output_tokens":1}}"#,
        )
        .unwrap();
        let (text, calls, usage) = anthropic_agent_response(&value);
        assert_eq!(text, "Checking");
        assert_eq!(calls[0].arguments["query"], "peru");
        assert_eq!(usage.input_tokens, 3);
    }

    #[test]
    fn error_detail_includes_underlying_causes() {
        let tls = std::io::Error::other("invalid peer certificate: UnknownIssuer");
        let outer = std::io::Error::other(Wrapped(tls));
        assert_eq!(
            error_detail(&Wrapped(outer)),
            "error sending request: invalid peer certificate: UnknownIssuer"
        );
    }

    #[derive(Debug)]
    struct Wrapped(std::io::Error);

    impl std::fmt::Display for Wrapped {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("error sending request")
        }
    }

    impl std::error::Error for Wrapped {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }
}
