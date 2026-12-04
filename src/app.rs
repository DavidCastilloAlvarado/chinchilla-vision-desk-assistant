//! The whole UI: a frameless panel that reads the clipboard, talks to a vision
//! model and keeps the conversation on disk. No screen overlay, no capture
//! backend, no tray icon.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::viewport::ResizeDirection;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Key, Layout, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Vec2,
};
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};

use crate::clipboard::{self, ImageAsset, Paste};
use crate::config::{self, Config};
use crate::copilot;
use crate::hotkey::{self, Hotkey};
use crate::llm::{self, ChatMessage, Role, StreamEvent, Usage};
use crate::platform;
use crate::prompts;
use crate::session::{self, SessionSummary, StoredImage, StoredMessage, StoredSession};
use crate::theme;

const MAX_IMAGES_IN_CONTEXT: usize = 4;
const PANEL_MIN_SIZE: Vec2 = Vec2::new(320.0, 420.0);
const RESIZE_EDGE: f32 = 7.0;
const RESIZE_GRIP: f32 = 18.0;
const SETTINGS_HEADER_HEIGHT: f32 = 51.0;
fn settings_window_size(tab: SettingsTab) -> Vec2 {
    match tab {
        SettingsTab::General => Vec2::new(560.0, 620.0),
        SettingsTab::Actions => Vec2::new(700.0, 668.0),
        SettingsTab::Providers => Vec2::new(700.0, 525.0),
        SettingsTab::Web => Vec2::new(560.0, 500.0),
        SettingsTab::Data => Vec2::new(560.0, 600.0),
    }
}

struct Attachment {
    asset: ImageAsset,
    texture: egui::TextureHandle,
}

#[derive(Clone, Copy)]
struct ResizeDrag {
    direction: ResizeDirection,
    start_pointer: Pos2,
    start_size: Vec2,
}

enum ClipboardRequest {
    Read { loud: bool },
}

enum ClipboardEvent {
    Image(ImageAsset, bool),
    Empty { loud: bool },
    Error(String),
}

enum CopilotAuthState {
    Pending {
        device: copilot::DeviceCode,
        rx: Receiver<Result<copilot::Login, String>>,
    },
    Failed(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Actions,
    Providers,
    Web,
    Data,
}

struct Message {
    role: Role,
    at: u64,
    /// What is sent to the model (a rendered action prompt for quick actions).
    text: String,
    /// What the bubble shows; quick actions use their short title.
    display: Option<String>,
    images: Vec<Attachment>,
}

struct Toast {
    text: String,
    at: Instant,
    error: bool,
}

pub struct App {
    ctx: egui::Context,
    config: Config,
    session: StoredSession,
    messages: Vec<Message>,
    pending: Option<Attachment>,
    clipboard_tx: mpsc::Sender<ClipboardRequest>,
    clipboard_rx: Receiver<ClipboardEvent>,
    clipboard_available: bool,
    web_search: bool,
    input: String,
    busy: bool,
    stopped: bool,
    stream_rx: Option<Receiver<StreamEvent>>,
    streaming: Option<usize>,
    cancel: Option<Arc<AtomicBool>>,
    usage: Usage,
    error: Option<String>,
    toast: Option<Toast>,
    settings_open: bool,
    settings_tab: SettingsTab,
    settings_draft: Option<Config>,
    clear_armed: bool,
    copilot_auth: Option<CopilotAuthState>,
    copilot_models: Vec<copilot::CopilotModel>,
    copilot_models_error: Option<String>,
    copilot_models_rx: Option<Receiver<Result<Vec<copilot::CopilotModel>, String>>>,
    copilot_models_requested: bool,
    copilot_model_open: bool,
    history_open: bool,
    history: Vec<SessionSummary>,
    hotkey: Hotkey,
    hotkey_rx: Option<Receiver<GlobalHotKeyEvent>>,
    ipc_rx: Option<Receiver<()>>,
    shortcut_installed: bool,
    focus_composer: bool,
    focus_epoch: Arc<AtomicU64>,
    previous_window: Option<u32>,
    panel_shown: bool,
    panel_size: Vec2,
    screen_width: f32,
    screen_height: f32,
    resize_drag: Option<ResizeDrag>,
    positioned: bool,
    allow_close: bool,
    texture_seq: u64,
    #[cfg(feature = "screenshot")]
    demo: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, startup_window: Option<u32>) -> Self {
        theme::apply(&cc.egui_ctx);
        let mut config = Config::load();
        config.start_at_login = platform::autostart_enabled();
        let (screen_width, screen_height) = platform::screen_size().unwrap_or((1920, 1080));
        let panel_size = Vec2::new(
            (config.panel_width as f32).min(screen_width as f32 - 48.0),
            (config.panel_height as f32).min(screen_height as f32 - 84.0),
        )
        .max(PANEL_MIN_SIZE);
        let (clipboard_tx, clipboard_rx) = spawn_clipboard(config.max_side, cc.egui_ctx.clone());
        let session = session::load_latest().unwrap_or_default();
        let messages = restore_messages(&cc.egui_ctx, &session);
        let hotkey = Hotkey::register();
        let hotkey_rx = if hotkey.native {
            Some(spawn_hotkey_events(cc.egui_ctx.clone()))
        } else {
            None
        };
        let shortcut_installed = platform::gnome_shortcut_installed();
        let focus_epoch = Arc::new(AtomicU64::new(0));
        let startup_epoch = focus_epoch.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(700));
            if startup_epoch.load(Ordering::SeqCst) != 0 {
                return;
            }
            if let Some(own) = platform::own_window_id() {
                focus_process(own, 3);
            }
        });

        #[allow(unused_mut)]
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            config,
            session,
            messages,
            pending: None,
            clipboard_tx,
            clipboard_rx,
            clipboard_available: false,
            input: String::new(),
            busy: false,
            stopped: false,
            stream_rx: None,
            streaming: None,
            cancel: None,
            usage: Usage::default(),
            error: None,
            web_search: false,
            toast: None,
            settings_open: false,
            settings_tab: SettingsTab::General,
            settings_draft: None,
            clear_armed: false,
            copilot_auth: None,
            copilot_models: Vec::new(),
            copilot_models_error: None,
            copilot_models_rx: None,
            copilot_models_requested: false,
            copilot_model_open: false,
            history_open: false,
            history: Vec::new(),
            hotkey,
            hotkey_rx,
            ipc_rx: None,
            shortcut_installed,
            focus_composer: true,
            focus_epoch,
            previous_window: startup_window,
            panel_shown: true,
            panel_size,
            screen_width: f32::from(screen_width),
            screen_height: f32::from(screen_height),
            resize_drag: None,
            positioned: false,
            allow_close: false,
            texture_seq: 0,
            #[cfg(feature = "screenshot")]
            demo: false,
        };

        // Make the floating panel stay above normal windows. This is a no-op
        // on Wayland, where the compositor owns stacking.
        app.ctx
            .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::viewport::WindowLevel::AlwaysOnTop,
            ));

        #[cfg(feature = "screenshot")]
        if std::env::var_os("CHINCHILLA_DEMO").is_some() {
            app.seed_demo(&app.ctx.clone());
        }

        app
    }

    #[cfg(unix)]
    pub fn attach_ipc(&mut self, listener: std::os::unix::net::UnixListener) {
        let (tx, rx) = mpsc::channel();
        let ctx = self.ctx.clone();
        platform::ipc::serve(listener, move || {
            let _ = tx.send(());
            ctx.request_repaint();
        });
        self.ipc_rx = Some(rx);
    }

    // ------------------------------------------------------------------ actions

    fn new_chat(&mut self) {
        self.stop_stream();
        self.save_session();
        self.session = StoredSession::new();
        self.messages.clear();
        self.pending = None;
        self.input.clear();
        self.error = None;
        self.usage = Usage::default();
        self.history_open = false;
        self.web_search = false;
        self.toast = None;
        self.focus_composer = true;
    }

    fn clear_conversation(&mut self) {
        self.stop_stream();
        let id = self.session.id.clone();
        let deleted = session::delete(&id);
        self.session = StoredSession::new();
        self.messages.clear();
        self.pending = None;
        self.input.clear();
        self.error = None;
        self.usage = Usage::default();
        self.history_open = false;
        self.web_search = false;
        self.toast = None;
        self.focus_composer = true;
        if let Err(error) = deleted {
            self.toast(error, true);
        }
    }

    fn open_settings(&mut self) {
        self.settings_draft = Some(self.config.clone());
        self.settings_open = true;
        self.settings_tab = SettingsTab::General;
        self.clear_armed = false;
        self.copilot_model_open = false;
        self.set_window_mode(true);
    }

    fn set_window_mode(&self, settings: bool) {
        let size = if settings {
            settings_window_size(self.settings_tab)
        } else {
            self.panel_size
        };
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::OuterPosition(anchored_position(
                size.x,
                self.screen_width,
            )));
    }

    fn close_settings(&mut self) {
        self.settings_open = false;
        self.settings_draft = None;
        self.clear_armed = false;
        self.copilot_model_open = false;
        self.set_window_mode(false);
    }

    fn open_history(&mut self) {
        self.history = session::list();
        self.history_open = true;
    }

    fn hide_window(&mut self) {
        self.save_session();
        self.panel_shown = false;
        // A minimised eframe window stops receiving IPC wake-ups on X11, and
        // Wayland cannot unminimise at all. Shrinking to one pixel keeps the
        // window mapped and its event loop alive on X11, Windows and macOS.
        // Wayland ignores position/size requests, so there the panel closes and
        // the desktop shortcut starts it again on the next press.
        if cfg!(target_os = "linux") && platform::is_wayland() {
            self.quit();
            return;
        }
        #[cfg(any(target_os = "windows", target_os = "macos"))]
        {
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            return;
        }
        let epoch = self.focus_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let previous = self
            .previous_window
            .filter(|previous| Some(*previous) != platform::own_window_id());
        if let Some(previous) = previous {
            let shared = self.focus_epoch.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                if shared.load(Ordering::SeqCst) == epoch {
                    focus_process(previous, 2);
                }
                std::thread::sleep(Duration::from_millis(1200));
                if shared.load(Ordering::SeqCst) == epoch {
                    focus_process(previous, 3);
                }
                std::thread::sleep(Duration::from_millis(1200));
                if shared.load(Ordering::SeqCst) == epoch {
                    focus_process(previous, 3);
                }
            });
        }
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::viewport::WindowLevel::AlwaysOnBottom,
            ));
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::splat(1.0)));
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::OuterPosition(egui::pos2(0.0, 0.0)));
    }

    fn reveal(&mut self) {
        self.panel_shown = true;
        if let Some(active) = platform::active_window() {
            if Some(active) != platform::own_window_id() {
                self.previous_window = Some(active);
            }
        }
        if !(cfg!(target_os = "linux") && platform::is_wayland()) {
            #[cfg(any(target_os = "windows", target_os = "macos"))]
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                    egui::viewport::WindowLevel::AlwaysOnTop,
                ));
            let size = if self.settings_open {
                settings_window_size(self.settings_tab)
            } else {
                self.panel_size
            };
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            let position = anchored_position(size.x, self.screen_width);
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
        }
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        let epoch = self.focus_epoch.fetch_add(1, Ordering::SeqCst) + 1;
        let shared = self.focus_epoch.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            if shared.load(Ordering::SeqCst) != epoch {
                return;
            }
            if let Some(own) = platform::own_window_id() {
                focus_process(own, 3);
            }
        });
        self.paste(&self.ctx.clone(), true);
        self.focus_composer = true;
    }

    fn quit(&mut self) {
        self.save_session();
        self.allow_close = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toast = Some(Toast {
            text: text.into(),
            at: Instant::now(),
            error,
        });
    }

    fn paste(&mut self, _ctx: &egui::Context, quiet: bool) {
        // Reading the clipboard can block while the Wayland/XWayland bridge
        // negotiates with the screenshot owner. Keep that work off the UI
        // thread; the result is delivered through `clipboard_rx`.
        let _ = self
            .clipboard_tx
            .send(ClipboardRequest::Read { loud: !quiet });
        self.ctx.request_repaint();
    }

    fn poll_clipboard(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.clipboard_rx.try_recv() {
            match event {
                ClipboardEvent::Image(asset, loud) => {
                    let texture = self.make_texture(ctx, &asset, "clipboard");
                    self.pending = Some(Attachment { asset, texture });
                    self.clipboard_available = true;
                    if loud {
                        self.toast("Screenshot read from the clipboard.", false);
                    }
                }
                ClipboardEvent::Empty { loud } => {
                    self.clipboard_available = false;
                    if loud {
                        self.toast("There is no image on the clipboard.", true);
                    }
                }
                ClipboardEvent::Error(message) => {
                    self.clipboard_available = false;
                    self.toast(message, true);
                }
            }
        }
    }

    fn make_texture(
        &mut self,
        ctx: &egui::Context,
        asset: &ImageAsset,
        tag: &str,
    ) -> egui::TextureHandle {
        self.texture_seq += 1;
        let name = format!(
            "chinchilla-{tag}-{}-{}x{}",
            self.texture_seq, asset.width, asset.height
        );
        ctx.load_texture(
            name,
            egui::ColorImage::from_rgb([asset.width as usize, asset.height as usize], &asset.rgb),
            egui::TextureOptions::LINEAR,
        )
    }

    fn send_typed(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            if self.pending.is_none() {
                return;
            }
            let index = prompts::ACTIONS
                .iter()
                .position(|action| action.id == self.config.default_action)
                .unwrap_or(0);
            self.send_action(index);
            return;
        }
        self.send_message(text, None);
    }

    fn send_action(&mut self, index: usize) {
        let title = self.config.action_title(index).to_string();
        let prompt = prompts::render_prompt(
            self.config.action_prompt(index),
            &self.config.language,
            &self.config.level,
        );
        self.send_message(prompt, Some(title));
    }

    fn send_message(&mut self, text: String, display: Option<String>) {
        if self.busy {
            return;
        }
        if let Some(problem) = self.config.problem() {
            self.toast(problem, true);
            self.open_settings();
            return;
        }
        let images: Vec<Attachment> = self.pending.take().into_iter().collect();
        let mut text = text;
        if text.trim().is_empty() && !images.is_empty() {
            text = "What is in this screenshot?".to_string();
        }
        if text.trim().is_empty() && images.is_empty() {
            return;
        }
        self.messages.push(Message {
            role: Role::User,
            at: session::now_ms(),
            text,
            display,
            images,
        });
        self.input.clear();
        self.error = None;
        self.start_request();
    }

    fn start_request(&mut self) {
        if !self.config.ready() {
            if let Some(problem) = self.config.problem() {
                self.toast(problem, true);
            }
            return;
        }

        let mut history: Vec<ChatMessage> = self
            .messages
            .iter()
            .filter(|message| {
                !(message.role == Role::Assistant
                    && message.text.trim().is_empty()
                    && message.images.is_empty())
            })
            .map(|message| ChatMessage {
                role: message.role,
                text: message.text.clone(),
                images: message
                    .images
                    .iter()
                    .map(|image| Arc::new(image.asset.png.clone()))
                    .collect(),
            })
            .collect();

        // Screenshots are expensive. Keep the newest four, so the current
        // question always wins the budget.
        let mut budget = MAX_IMAGES_IN_CONTEXT;
        for message in history.iter_mut().rev() {
            if budget == 0 {
                message.images.clear();
            } else if message.images.len() > budget {
                let keep = message.images.len() - budget;
                message.images.drain(..keep);
                budget = 0;
            } else {
                budget -= message.images.len();
            }
        }

        let request = llm::Request {
            provider: self.config.active_provider.clone(),
            base_url: self.config.base_url(),
            model: self.config.model(),
            api_key: self.config.api_key(),
            max_tokens: self.config.max_tokens,
            reasoning_effort: self.config.reasoning_effort.clone(),
            system: prompts::system_prompt(
                &self.config.language,
                self.web_search,
                &self.config.system_prompt,
            ),
            messages: history,
        };

        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.stream_rx = Some(if self.web_search {
            llm::spawn_with_search(request, cancel)
        } else {
            llm::spawn(request, cancel)
        });
        self.messages.push(Message {
            role: Role::Assistant,
            at: session::now_ms(),
            text: String::new(),
            display: None,
            images: Vec::new(),
        });
        self.streaming = Some(self.messages.len() - 1);
        self.busy = true;
        self.usage = Usage::default();
        self.error = None;
        self.save_session();
        self.ctx.request_repaint();
    }

    fn retry(&mut self) {
        if self.busy {
            return;
        }
        self.error = None;
        if self
            .messages
            .iter()
            .any(|message| message.role == Role::User)
        {
            self.start_request();
        }
    }

    fn stop_stream(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.stopped = true;
        self.finish_stream();
    }

    fn finish_stream(&mut self) {
        self.busy = false;
        self.stream_rx = None;
        self.cancel = None;
        let stopped = std::mem::take(&mut self.stopped);
        if let Some(index) = self.streaming.take() {
            let empty = self
                .messages
                .get(index)
                .map(|message| message.text.trim().is_empty())
                .unwrap_or(false);
            if empty {
                self.messages.remove(index);
                if self.error.is_none() && !stopped {
                    self.error = Some(
                        "The model returned no text. Try again, or rephrase the question.".into(),
                    );
                }
            }
        }
        self.save_session();
        if self.history_open {
            self.history = session::list();
        }
    }

    fn start_copilot_login(&mut self) {
        let device = match copilot::start_device_flow() {
            Ok(device) => device,
            Err(error) => {
                self.copilot_auth = Some(CopilotAuthState::Failed(error.clone()));
                self.toast(error, true);
                return;
            }
        };
        let (tx, rx) = mpsc::channel();
        let worker = device.clone();
        std::thread::spawn(move || {
            let result = copilot::wait_for_login(&worker);
            let _ = tx.send(result);
        });
        platform::open_url(&device.verification_uri);
        self.toast(
            format!(
                "Enter code {} at {}",
                device.user_code, device.verification_uri
            ),
            false,
        );
        self.copilot_auth = Some(CopilotAuthState::Pending { device, rx });
        self.ctx.request_repaint();
    }

    fn poll_copilot_auth(&mut self) {
        let event = match self.copilot_auth.as_ref() {
            Some(CopilotAuthState::Pending { rx, .. }) => match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => {
                    Some(Err("GitHub sign-in stopped unexpectedly.".into()))
                }
                Err(TryRecvError::Empty) => None,
            },
            _ => None,
        };
        match event {
            Some(Ok(login)) => {
                self.config.copilot_github_token = login.token.clone();
                self.config.copilot_login = login.login.clone();
                self.config.active_provider = "copilot".into();
                if let Some(draft) = self.settings_draft.as_mut() {
                    draft.copilot_github_token = login.token;
                    draft.copilot_login = login.login.clone();
                    draft.active_provider = "copilot".into();
                }
                let _ = self.config.save();
                self.copilot_auth = None;
                self.reset_copilot_models();
                let token = self.config.copilot_github_token.clone();
                self.request_copilot_models(token);
                self.toast(
                    format!("Signed in to GitHub Copilot as {}.", login.login),
                    false,
                );
            }
            Some(Err(error)) => {
                self.copilot_auth = Some(CopilotAuthState::Failed(error.clone()));
                self.toast(error, true);
            }
            None => {}
        }
    }

    fn reset_copilot_models(&mut self) {
        self.copilot_models.clear();
        self.copilot_models_error = None;
        self.copilot_models_rx = None;
        self.copilot_models_requested = false;
        self.copilot_model_open = false;
    }

    fn ensure_copilot_models(&mut self, saved: &str) {
        if self.copilot_models_requested
            || self.copilot_models_rx.is_some()
            || !self.copilot_models.is_empty()
        {
            return;
        }
        let direct = config::env_value("GITHUB_COPILOT_API_TOKEN").is_some();
        if saved.trim().is_empty() && !direct && copilot::github_token("").is_none() {
            return;
        }
        self.request_copilot_models(saved.to_string());
    }

    fn request_copilot_models(&mut self, saved: String) {
        if self.copilot_models_rx.is_some() {
            return;
        }
        self.copilot_models_requested = true;
        self.copilot_models_error = None;
        let (tx, rx) = mpsc::channel();
        self.copilot_models_rx = Some(rx);
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let result =
                copilot::access_token(&saved).and_then(|session| copilot::list_models(&session));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    fn poll_copilot_models(&mut self) {
        let event = match self.copilot_models_rx.as_ref() {
            Some(rx) => match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => {
                    Some(Err("The Copilot model list stopped unexpectedly.".into()))
                }
                Err(TryRecvError::Empty) => None,
            },
            None => None,
        };
        match event {
            Some(Ok(models)) => {
                self.copilot_models_rx = None;
                self.copilot_models = models;
                self.copilot_models_error = if self.copilot_models.is_empty() {
                    Some("This Copilot account has no chat models available.".into())
                } else {
                    None
                };
                self.ctx.request_repaint();
            }
            Some(Err(error)) => {
                self.copilot_models_rx = None;
                self.copilot_models.clear();
                self.copilot_models_error = Some(error);
                self.ctx.request_repaint();
            }
            None => {}
        }
    }

    fn sign_out_copilot(&mut self) {
        self.config.copilot_github_token.clear();
        self.config.copilot_login.clear();
        if let Some(draft) = self.settings_draft.as_mut() {
            draft.copilot_github_token.clear();
            draft.copilot_login.clear();
        }
        self.copilot_auth = None;
        self.reset_copilot_models();
        let _ = self.config.save();
        self.toast("Signed out of GitHub Copilot.", false);
    }

    fn poll_stream(&mut self) {
        if self.stream_rx.is_none() {
            return;
        }
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(receiver) = &self.stream_rx {
            loop {
                match receiver.try_recv() {
                    Ok(event) => {
                        let terminal = matches!(event, StreamEvent::Done | StreamEvent::Error(_));
                        events.push(event);
                        if terminal {
                            break;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        for event in events {
            match event {
                StreamEvent::Delta(text) => {
                    if let Some(index) = self.streaming {
                        if let Some(message) = self.messages.get_mut(index) {
                            message.text.push_str(&text);
                        }
                    }
                }
                StreamEvent::Usage(usage) => self.usage = usage,
                StreamEvent::Notice(text) => self.toast(text, false),
                StreamEvent::Done => self.finish_stream(),
                StreamEvent::Error(message) => {
                    self.error = Some(message);
                    self.finish_stream();
                }
            }
        }
        if disconnected && self.busy {
            self.finish_stream();
        }
    }

    // ----------------------------------------------------------------- sessions

    fn save_session(&mut self) {
        #[cfg(feature = "screenshot")]
        if self.demo {
            return;
        }
        if !self.config.save_sessions {
            return;
        }
        let mut stored = Vec::new();
        let mut assets: Vec<(StoredImage, Vec<u8>)> = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for message in &self.messages {
            if message.role == Role::Assistant
                && message.text.trim().is_empty()
                && message.images.is_empty()
            {
                continue;
            }
            let mut images = Vec::new();
            for attachment in &message.images {
                let hash = session::asset_hash(&attachment.asset.png);
                let file = format!("assets/{hash}.png");
                if seen.insert(hash) {
                    assets.push((
                        StoredImage {
                            file: file.clone(),
                            width: attachment.asset.width,
                            height: attachment.asset.height,
                        },
                        attachment.asset.png.clone(),
                    ));
                }
                images.push(StoredImage {
                    file,
                    width: attachment.asset.width,
                    height: attachment.asset.height,
                });
            }
            stored.push(StoredMessage {
                role: message.role,
                at: message.at,
                text: message.text.clone(),
                display: message.display.clone(),
                images,
            });
        }

        if stored.is_empty() {
            return;
        }
        self.session.messages = stored;
        self.session.auto_title();
        if let Err(error) = session::save(&mut self.session, &assets) {
            eprintln!("chinchilla: {error}");
        }
    }

    fn load_session(&mut self, id: &str) {
        let loaded = match session::load(id) {
            Ok(loaded) => loaded,
            Err(error) => {
                self.toast(error, true);
                return;
            }
        };
        self.stop_stream();
        if self.session.id != loaded.id {
            self.save_session();
        }
        self.messages = restore_messages(&self.ctx.clone(), &loaded);
        self.session = loaded;
        self.pending = None;
        self.input.clear();
        self.error = None;
        self.usage = Usage::default();
        self.history_open = false;
        self.focus_composer = true;
    }

    fn delete_session(&mut self, id: &str) {
        if self.session.id == id {
            self.stop_stream();
            self.messages.clear();
            self.pending = None;
            self.input.clear();
            self.error = None;
            self.usage = Usage::default();
            self.session = StoredSession::new();
        }
        if let Err(error) = session::delete(id) {
            self.toast(error, true);
        }
        self.history = session::list();
    }

    fn save_config(&mut self, mut draft: Config) {
        draft.normalize();
        if let Err(error) = platform::set_autostart(draft.start_at_login) {
            self.toast(error, true);
            self.settings_draft = Some(draft);
            return;
        }
        self.config = draft;
        match self.config.save() {
            Ok(_) => {
                self.close_settings();
                self.toast("Settings saved.", false);
            }
            Err(error) => self.toast(error, true),
        }
    }

    // ---------------------------------------------------------------- shortcuts

    fn handle_shortcuts(&mut self) {
        let paste_key = self
            .ctx
            .input(|input| input.modifiers.command && input.key_pressed(Key::V));
        if paste_key && !self.settings_open && self.clipboard_available {
            self.ctx
                .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::V));
            self.paste(&self.ctx.clone(), false);
        }
        let capture_key = self
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::R));
        if capture_key && !self.settings_open {
            self.paste(&self.ctx.clone(), false);
        }

        if !self.settings_open && self.panel_shown {
            let step = 40.0;
            let mut delta = Vec2::ZERO;
            let down = self.ctx.input_mut(|input| {
                input.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    Key::ArrowDown,
                )
            });
            let up = self.ctx.input_mut(|input| {
                input.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    Key::ArrowUp,
                )
            });
            let right = self.ctx.input_mut(|input| {
                input.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    Key::ArrowRight,
                )
            });
            let left = self.ctx.input_mut(|input| {
                input.consume_key(
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                    Key::ArrowLeft,
                )
            });
            if down {
                delta.y += step;
            }
            if up {
                delta.y -= step;
            }
            if right {
                delta.x += step;
            }
            if left {
                delta.x -= step;
            }
            if delta != Vec2::ZERO {
                self.resize_by(delta);
            }
        }

        let quit = self
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::Q));
        if quit {
            self.quit();
            return;
        }
        let new_chat = self
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::N));
        if new_chat {
            self.new_chat();
        }
        let hide = self
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, Key::W));
        if hide {
            self.hide_window();
        }
        let escape = self
            .ctx
            .input_mut(|input| input.consume_key(egui::Modifiers::NONE, Key::Escape));
        if escape {
            if self.settings_open {
                if self.copilot_model_open {
                    self.copilot_model_open = false;
                } else {
                    self.close_settings();
                }
            } else if self.history_open {
                self.history_open = false;
            } else {
                self.hide_window();
            }
        }
    }

    fn resize_by(&mut self, delta: Vec2) {
        let size = egui::vec2(
            (self.panel_size.x + delta.x)
                .clamp(PANEL_MIN_SIZE.x, (self.screen_width - 48.0).max(320.0))
                .round(),
            (self.panel_size.y + delta.y)
                .clamp(PANEL_MIN_SIZE.y, (self.screen_height - 84.0).max(420.0))
                .round(),
        );
        if size == self.panel_size {
            return;
        }
        self.panel_size = size;
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::OuterPosition(anchored_position(
                size.x,
                self.screen_width,
            )));
        self.save_panel_size();
    }

    fn handle_hotkey_events(&mut self) {
        let mut toggles = Vec::new();
        if let Some(receiver) = &self.hotkey_rx {
            while let Ok(event) = receiver.try_recv() {
                if Some(event.id) == self.hotkey.id && event.state == HotKeyState::Pressed {
                    toggles.push(());
                }
            }
        }
        if let Some(receiver) = &self.ipc_rx {
            while receiver.try_recv().is_ok() {
                toggles.push(());
            }
        }
        if !toggles.is_empty() {
            // The shortcut is a real toggle: a focused panel goes away, an
            // unfocused one comes forward. This is also what makes the second
            // press feel like an answer instead of a silent no-op.
            let minimized = self
                .ctx
                .input(|input| input.viewport().minimized.unwrap_or(false));
            if minimized || !self.panel_shown {
                self.reveal();
            } else {
                self.hide_window();
            }
        }
    }

    // --------------------------------------------------------------------- UI

    fn header(&mut self, ctx: &egui::Context) {
        let thumb = self
            .pending
            .as_ref()
            .or_else(|| {
                self.messages
                    .iter()
                    .rev()
                    .find_map(|message| message.images.last())
            })
            .map(|attachment| {
                (
                    attachment.texture.id(),
                    attachment.asset.width,
                    attachment.asset.height,
                )
            });
        let title = if self.messages.is_empty() {
            "New capture".to_string()
        } else {
            self.session.title.clone()
        };
        let ready = self.config.ready();
        let captures: usize = self
            .messages
            .iter()
            .map(|message| message.images.len())
            .sum();
        let turns = self
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .count();
        let capture_count = captures + usize::from(self.pending.is_some());
        let subtitle = if !ready {
            self.config
                .problem()
                .unwrap_or_else(|| "needs setup · open settings".into())
        } else if let Some((_, width, height)) = thumb {
            if captures == 0 && self.pending.is_some() {
                format!("{width} × {height} · PNG · new capture")
            } else {
                format!("{width} × {height} · PNG · current capture")
            }
        } else if self.messages.is_empty() {
            "No capture yet · copy a screenshot".into()
        } else {
            format!("{captures} captures · {turns} turns · saved")
        };

        let mut open_history = false;
        let mut open_settings = false;
        let mut hide = false;
        let mut dragging = false;

        egui::TopBottomPanel::top("panel_head")
            .exact_height(49.0)
            .frame(
                Frame::new()
                    .fill(theme::SURFACE_ALT)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .stroke(Stroke::new(1.0_f32, theme::BORDER)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    thumbnail(ui, thumb, Vec2::new(46.0, 32.0), capture_count);
                    ui.add_space(2.0);
                    let meta_width = (ui.available_width() - 58.0).max(90.0);
                    let response = ui
                        .allocate_ui_with_layout(
                            Vec2::new(meta_width, 34.0),
                            Layout::top_down(Align::LEFT),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                let title = ui
                                    .horizontal(|ui| {
                                        let response = ui.add(
                                            egui::Label::new(
                                                RichText::new(&title)
                                                    .size(12.0)
                                                    .strong()
                                                    .color(theme::TEXT),
                                            )
                                            .truncate()
                                            .sense(Sense::click_and_drag()),
                                        );
                                        let (rect, _) = ui
                                            .allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                                        let center = rect.center();
                                        ui.painter().add(egui::Shape::convex_polygon(
                                            vec![
                                                center + Vec2::new(-3.0, -1.5),
                                                center + Vec2::new(3.0, -1.5),
                                                center + Vec2::new(0.0, 2.0),
                                            ],
                                            theme::DIM,
                                            Stroke::NONE,
                                        ));
                                        response
                                    })
                                    .inner;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&subtitle).size(10.0).color(if ready {
                                            theme::DIM
                                        } else {
                                            theme::RED
                                        }),
                                    )
                                    .truncate(),
                                );
                                title
                            },
                        )
                        .inner;

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if gear_button(ui, !ready).clicked() {
                            open_settings = true;
                        }
                        if close_button(ui).clicked() {
                            hide = true;
                        }
                    });

                    if response.clicked() {
                        open_history = true;
                    }
                    if response.drag_started() {
                        dragging = true;
                    }
                    response.on_hover_text("Saved sessions");
                });
            });

        if dragging {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if open_history {
            self.open_history();
        }
        if open_settings {
            self.open_settings();
        }
        if hide {
            self.hide_window();
        }
    }

    fn has_capture(&self) -> bool {
        self.pending.is_some()
            || self
                .messages
                .iter()
                .any(|message| !message.images.is_empty())
    }

    fn tools(&mut self, ctx: &egui::Context) {
        let mut capture = false;
        let mut new_session = false;
        let mut web = self.web_search;
        egui::TopBottomPanel::top("panel_tools")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 12,
                        top: 12,
                        bottom: 8,
                    }),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.horizontal(|ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(108.0, 24.0), Sense::click());
                    let hovered = response.hovered();
                    ui.painter().rect(
                        rect,
                        CornerRadius::same(7),
                        if hovered {
                            theme::SURFACE_RAISED
                        } else {
                            Color32::from_rgb(27, 33, 42)
                        },
                        Stroke::new(
                            1.0_f32,
                            if web {
                                theme::ACCENT.gamma_multiply(0.55)
                            } else {
                                theme::BORDER
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        rect.min + Vec2::new(36.0, 7.0),
                        Align2::LEFT_TOP,
                        "Web search",
                        FontId::proportional(10.0),
                        if web { theme::TEXT } else { theme::MUTED },
                    );
                    let switch = egui::Rect::from_min_size(
                        rect.left_top() + Vec2::new(8.0, 6.0),
                        Vec2::new(24.0, 12.0),
                    );
                    ui.painter().rect_filled(
                        switch,
                        CornerRadius::same(7),
                        if web {
                            theme::ACCENT
                        } else {
                            theme::SURFACE_RAISED
                        },
                    );
                    let knob = if web {
                        switch.right() - 6.0
                    } else {
                        switch.left() + 6.0
                    };
                    ui.painter().circle_filled(
                        Pos2::new(knob, switch.center().y),
                        4.5,
                        Color32::WHITE,
                    );
                    if response
                        .on_hover_text("Let the agent search the web when the answer needs it.")
                        .clicked()
                    {
                        web = !web;
                    }

                    let response = ui.add(
                        egui::Button::new(
                            RichText::new("+ Capture  Ctrl R")
                                .size(10.0)
                                .color(theme::MUTED),
                        )
                        .fill(Color32::from_rgb(27, 33, 42))
                        .stroke(Stroke::new(1.0_f32, theme::BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(96.0, 24.0)),
                    );
                    if response.clicked() {
                        capture = true;
                    }

                    ui.add_space((ui.available_width() - 90.0).max(6.0));
                    let response = ui.add(
                        egui::Button::new(
                            RichText::new("+ New session")
                                .size(10.0)
                                .color(theme::MUTED),
                        )
                        .fill(Color32::from_rgb(27, 33, 42))
                        .stroke(Stroke::new(1.0_f32, theme::BORDER))
                        .corner_radius(CornerRadius::same(7))
                        .min_size(Vec2::new(90.0, 24.0)),
                    );
                    if response.clicked() {
                        new_session = true;
                    }
                });
            });
        self.web_search = web;
        if capture {
            self.paste(ctx, false);
        }
        if new_session {
            self.new_chat();
        }
    }

    fn actions(&mut self, ctx: &egui::Context) {
        let has_capture = self.has_capture();
        let mut chosen: Option<usize> = None;
        egui::TopBottomPanel::top("panel_actions")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 12,
                        top: 9,
                        bottom: 0,
                    }),
            )
            .show(ctx, |ui| {
                let gap = 7.0;
                let width = ((ui.available_width() - gap * 2.0) / 3.0).max(60.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (index, action) in prompts::ACTIONS.iter().enumerate() {
                        let title = self.config.action_title(index).to_string();
                        let prompt = self.config.action_prompt(index).to_string();
                        let enabled = has_capture && !self.busy;
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(width, 51.0),
                            if enabled {
                                Sense::click()
                            } else {
                                Sense::hover()
                            },
                        );
                        let base =
                            Color32::from_rgb(action.color.0, action.color.1, action.color.2);
                        let color = if enabled { base } else { theme::DIM };
                        let painter = ui.painter();
                        let tinted = index == 0;
                        let fill = if enabled && response.hovered() {
                            theme::SURFACE_RAISED
                        } else if enabled && tinted {
                            Color32::from_rgb(26, 34, 51)
                        } else if enabled {
                            Color32::from_rgb(27, 33, 42)
                        } else {
                            theme::SURFACE
                        };
                        painter.rect(
                            rect,
                            CornerRadius::same(8),
                            fill,
                            Stroke::new(
                                1.0_f32,
                                if enabled && (response.hovered() || tinted) {
                                    base.gamma_multiply(0.55)
                                } else {
                                    theme::BORDER
                                },
                            ),
                            egui::StrokeKind::Inside,
                        );
                        let glyph = egui::Rect::from_min_size(
                            rect.min + Vec2::new(9.0, 8.0),
                            Vec2::splat(14.0),
                        );
                        painter.rect_filled(glyph, CornerRadius::same(4), color);
                        painter.text(
                            egui::pos2(rect.right() - 7.0, rect.top() + 7.0),
                            Align2::RIGHT_TOP,
                            format!("{}", index + 1),
                            FontId::monospace(9.0),
                            theme::DIM,
                        );
                        painter.text(
                            egui::pos2(rect.left() + 9.0, rect.bottom() - 8.0),
                            Align2::LEFT_BOTTOM,
                            &title,
                            FontId::proportional(11.5),
                            if enabled { theme::TEXT } else { theme::DIM },
                        );
                        if enabled {
                            if response
                                .on_hover_text(prompts::render_prompt(
                                    &prompt,
                                    &self.config.language,
                                    &self.config.level,
                                ))
                                .clicked()
                            {
                                chosen = Some(index);
                            }
                        } else {
                            response.on_disabled_hover_text(if self.busy {
                                "Wait for the current reply to finish."
                            } else {
                                "Paste a screenshot first."
                            });
                        }
                    }
                });
            });
        if let Some(index) = chosen {
            self.send_action(index);
        }
    }

    fn thread(&mut self, ui: &mut egui::Ui) {
        let mut retry = false;
        let mut dismiss_error = false;
        let mut paste = false;
        let mut settings = false;
        let busy = self.busy;
        let streaming = self.streaming;
        let error = self.error.clone();
        let problem = self.config.problem();
        let ready = self.config.ready();
        let has_capture = self.has_capture();
        let has_user = self
            .messages
            .iter()
            .any(|message| message.role == Role::User);

        ScrollArea::vertical()
            .id_salt("thread")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.messages.is_empty() {
                    match empty_state(ui, has_capture, ready, problem.as_deref()) {
                        EmptyAction::Paste => paste = true,
                        EmptyAction::Settings => settings = true,
                        EmptyAction::None => {}
                    }
                } else {
                    for (index, message) in self.messages.iter().enumerate() {
                        render_message(ui, message, busy && Some(index) == streaming);
                    }
                }

                if let Some(problem) = error {
                    Frame::new()
                        .fill(theme::tint(theme::RED, 18))
                        .stroke(Stroke::new(1.0_f32, theme::RED.gamma_multiply(0.45)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(problem).size(11.5).color(theme::TEXT));
                            ui.add_space(3.0);
                            ui.horizontal(|ui| {
                                if has_user && ui.add(theme::primary_button("Retry")).clicked() {
                                    retry = true;
                                }
                                if ui.add(theme::ghost_button("Dismiss")).clicked() {
                                    dismiss_error = true;
                                }
                            });
                        });
                }
                ui.add_space(6.0);
            });

        if paste {
            self.paste(&self.ctx.clone(), false);
        }
        if settings {
            self.open_settings();
        }
        if retry {
            self.retry();
        }
        if dismiss_error {
            self.error = None;
        }
    }

    fn composer(&mut self, ctx: &egui::Context) {
        let mut send = false;
        let mut stop = false;
        let mut copy = false;
        let mut retry = false;
        let mut quit = false;
        let has_messages = !self.messages.is_empty();
        let has_user = self
            .messages
            .iter()
            .any(|message| message.role == Role::User);
        let turns = self
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .count();
        let last_answer = self
            .messages
            .iter()
            .rev()
            .find(|message| message.role == Role::Assistant && !message.text.is_empty())
            .map(|message| message.text.clone());
        let provider = short_provider(&self.config.active_provider);
        let model = if self.config.model().is_empty() {
            "no model".to_string()
        } else {
            self.config.model()
        };
        let usage = self.usage.label();
        let ready = self.config.ready();

        egui::TopBottomPanel::bottom("panel_footer")
            .exact_height(40.0)
            .frame(
                Frame::new()
                    .fill(theme::SURFACE_ALT)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().button_padding = Vec2::new(6.0, 4.0);
                ui.horizontal(|ui| {
                    let left_width = (ui.available_width() - 112.0).max(80.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(left_width, 18.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let mut label = format!("{provider} · {model}");
                            if turns > 0 {
                                label.push_str(&format!(
                                    " · {turns} turn{}",
                                    if turns == 1 { "" } else { "s" }
                                ));
                            }
                            ui.add(
                                egui::Label::new(RichText::new(label).size(9.5).color(if ready {
                                    theme::DIM
                                } else {
                                    theme::RED
                                }))
                                .truncate(),
                            )
                            .on_hover_text(if usage.is_empty() {
                                provider.clone()
                            } else {
                                format!("{provider} · {usage}")
                            });
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if has_messages && has_user && !self.busy {
                            let retry_button = theme::primary_button("Retry")
                                .small()
                                .min_size(Vec2::new(44.0, 24.0));
                            if ui.add(retry_button).clicked() {
                                retry = true;
                            }
                        }
                        if has_messages
                            && last_answer.is_some()
                            && ui.add(theme::chip_button("Copy").small()).clicked()
                        {
                            copy = true;
                        }
                        if !has_messages {
                            let close_button = ui.add(theme::ghost_button("Close").small());
                            if close_button.clicked() {
                                quit = true;
                            }
                            close_button.on_hover_text("Close the panel · Ctrl+Q quits");
                        }
                    });
                });
            });

        egui::TopBottomPanel::bottom("panel_composer")
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 20,
                        top: 6,
                        bottom: 6,
                    }),
            )
            .show(ctx, |ui| {
                if let Some(toast) = &self.toast {
                    ui.label(RichText::new(&toast.text).size(10.5).color(if toast.error {
                        theme::RED
                    } else {
                        theme::GREEN
                    }));
                    ui.add_space(2.0);
                }

                let (response, send_clicked) = Frame::new()
                    .fill(theme::INK)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SOFT))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin {
                        left: 9,
                        right: 14,
                        top: 6,
                        bottom: 6,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let input_width = (ui.available_width() - 26.0).max(80.0);
                            let response = ui.add(
                                TextEdit::multiline(&mut self.input)
                                    .frame(false)
                                    .desired_rows(1)
                                    .desired_width(input_width)
                                    .hint_text(if has_messages {
                                        "Follow up…"
                                    } else {
                                        "Ask anything about this capture…"
                                    }),
                            );
                            (response, send_button(ui, self.busy).clicked())
                        })
                        .inner
                    })
                    .inner;
                if self.focus_composer {
                    response.request_focus();
                    self.focus_composer = false;
                }
                if response.has_focus()
                    && ctx.input(|input| input.key_pressed(Key::Enter) && !input.modifiers.shift)
                    && !self.busy
                {
                    send = true;
                }
                if send_clicked {
                    if self.busy {
                        stop = true;
                    } else {
                        send = true;
                    }
                }
            });

        if send {
            self.send_typed();
        }
        if stop {
            self.stop_stream();
        }
        if copy {
            if let Some(text) = last_answer {
                ctx.copy_text(text);
                self.toast("Copied the last reply.", false);
            }
        }
        if retry {
            self.retry();
        }
        if quit {
            self.hide_window();
        }
    }

    fn settings_ui(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        let Some(mut draft) = self.settings_draft.clone() else {
            return;
        };
        let mut tab = self.settings_tab;
        let mut close = false;
        let mut save = false;
        let mut clear = false;
        let mut reset_actions = false;
        let mut test_connection = false;
        let mut change_shortcut = false;

        if tab == SettingsTab::General && draft.active_provider == "copilot" {
            let saved = self.config.copilot_github_token.clone();
            self.ensure_copilot_models(&saved);
        }

        egui::TopBottomPanel::top("settings-header")
            .show_separator_line(false)
            .exact_height(SETTINGS_HEADER_HEIGHT)
            .frame(
                Frame::new()
                    .fill(theme::SURFACE_ALT)
                    .stroke(Stroke::new(1.0_f32, theme::DIVIDER))
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 7,
                        top: 15,
                        bottom: 1,
                    }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(6), theme::ACCENT);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "C",
                        FontId::proportional(11.0),
                        theme::INK,
                    );
                    ui.label(RichText::new("Settings").size(14.0).strong());

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (id, label) in [
                            (SettingsTab::Data, "Data"),
                            (SettingsTab::Web, "Web"),
                            (SettingsTab::Providers, "Providers"),
                            (SettingsTab::Actions, "Actions"),
                            (SettingsTab::General, "General"),
                        ] {
                            let selected = tab == id;
                            let button = egui::Button::new(
                                RichText::new(label)
                                    .size(11.0)
                                    .color(if selected {
                                        theme::TEXT
                                    } else {
                                        Color32::from_rgb(138, 147, 162)
                                    })
                                    .strong(),
                            )
                            .fill(if selected {
                                Color32::from_rgb(38, 45, 57)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(0.0, 24.0));
                            if ui.add(button).clicked() {
                                tab = id;
                            }
                        }
                    });
                });
            });

        egui::TopBottomPanel::bottom("settings-footer")
            .frame(
                Frame::new()
                    .fill(theme::SURFACE_ALT)
                    .stroke(Stroke::new(1.0_f32, theme::DIVIDER))
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ctx, |ui| {
                ui.set_height(32.0);
                ui.horizontal(|ui| {
                    if let Some(toast) = &self.toast {
                        ui.label(RichText::new(&toast.text).size(10.5).color(if toast.error {
                            theme::RED
                        } else {
                            theme::MUTED
                        }));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                theme::primary_button("Save")
                                    .small()
                                    .min_size(Vec2::new(54.0, 30.0)),
                            )
                            .clicked()
                        {
                            save = true;
                        }
                        if ui.add(theme::outline_button("Cancel")).clicked() {
                            close = true;
                        }
                        if tab == SettingsTab::Actions
                            && ui.add(theme::outline_button("Reset all")).clicked()
                        {
                            reset_actions = true;
                        }
                        if tab == SettingsTab::Providers
                            && ui.add(theme::outline_button("Test connection")).clicked()
                        {
                            test_connection = true;
                        }
                    });
                });
            });

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin {
                        left: 16,
                        right: 16,
                        top: 14,
                        bottom: 12,
                    }),
            )
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match tab {
                            SettingsTab::General => {
                                self.settings_general(ui, &mut draft, &mut change_shortcut);
                            }
                            SettingsTab::Actions => {
                                self.settings_actions(ui, &mut draft);
                            }
                            SettingsTab::Providers => self.settings_providers(ui, &mut draft),
                            SettingsTab::Web => self.settings_web(ui),
                            SettingsTab::Data => self.settings_data(ui, &mut draft, &mut clear),
                        }
                    });
            });

        let width = ctx.content_rect().width();
        let gap = Rect::from_min_max(
            Pos2::new(0.0, SETTINGS_HEADER_HEIGHT),
            Pos2::new(width, SETTINGS_HEADER_HEIGHT + 2.0),
        );
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Background,
            egui::Id::new("settings-divider"),
        ));
        painter.rect_filled(gap, CornerRadius::ZERO, theme::SURFACE);
        painter.hline(
            0.0..=width,
            SETTINGS_HEADER_HEIGHT + 0.5,
            Stroke::new(1.0_f32, theme::DIVIDER),
        );
        painter.rect_stroke(
            ctx.content_rect().shrink(0.5),
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, theme::DIVIDER),
            egui::StrokeKind::Inside,
        );

        let resized = tab != self.settings_tab;
        self.settings_tab = tab;
        if resized {
            self.copilot_model_open = false;
            let size = settings_window_size(tab);
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
            self.ctx
                .send_viewport_cmd(egui::ViewportCommand::OuterPosition(anchored_position(
                    size.x,
                    self.screen_width,
                )));
        }
        if close {
            self.close_settings();
            return;
        }
        if clear {
            self.clear_armed = false;
            self.clear_conversation();
            self.close_settings();
            return;
        }
        if change_shortcut {
            match platform::install_gnome_shortcut() {
                Ok(message) => {
                    self.shortcut_installed = platform::gnome_shortcut_installed();
                    self.toast(message, false);
                }
                Err(error) => self.toast(error, true),
            }
        }
        if test_connection {
            if draft.ready() {
                self.toast(
                    format!(
                        "Settings are complete for {} · {}.",
                        config::provider_label(&draft.active_provider),
                        draft.model()
                    ),
                    false,
                );
            } else {
                self.toast(
                    draft
                        .problem()
                        .unwrap_or_else(|| "This provider still needs attention.".into()),
                    true,
                );
            }
        }
        if reset_actions {
            for action in prompts::ACTIONS {
                draft.actions.insert(
                    action.id.to_string(),
                    config::ActionConfig {
                        title: action.title.into(),
                        prompt: action.prompt.into(),
                    },
                );
            }
            self.toast("Actions reset to their shipped defaults.", false);
        }
        if save {
            self.save_config(draft);
        } else {
            self.settings_draft = Some(draft);
        }
    }

    fn settings_general(
        &mut self,
        ui: &mut egui::Ui,
        draft: &mut Config,
        change_shortcut: &mut bool,
    ) {
        settings_row(ui, "Capture shortcut", |ui| {
            ui.label(
                RichText::new(hotkey::label().replace('+', " + "))
                    .size(11.5)
                    .color(theme::TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let change =
                    egui::Button::new(RichText::new("change").size(10.0).color(theme::DIM))
                        .frame(false);
                if ui.add(change).on_hover_text(&self.hotkey.message).clicked() {
                    *change_shortcut = true;
                }
            });
        });

        let active = draft.active_provider.clone();
        settings_row(ui, "Provider", |ui| {
            egui::ComboBox::from_id_salt("general-provider")
                .selected_text(config::provider_label(&active))
                .icon(combo_chevron)
                .width(359.0)
                .show_ui(ui, |ui| {
                    for id in config::PROVIDER_IDS {
                        ui.selectable_value(
                            &mut draft.active_provider,
                            id.to_string(),
                            config::provider_label(id),
                        );
                    }
                });
        });

        let active = draft.active_provider.clone();
        let is_copilot = active == "copilot";
        let provider = draft.providers.entry(active).or_default();
        settings_row(ui, "Model", |ui| {
            if is_copilot && !self.copilot_models.is_empty() {
                let current = provider.model.clone();
                let selected = self
                    .copilot_models
                    .iter()
                    .find(|model| model.id == current)
                    .map(|model| model.label().to_string())
                    .unwrap_or(current.clone());
                let mut chosen = current.clone();
                egui::ComboBox::from_id_salt("general-model")
                    .selected_text(selected)
                    .icon(combo_chevron)
                    .width(359.0)
                    .show_ui(ui, |ui| {
                        if !current.trim().is_empty()
                            && !self.copilot_models.iter().any(|m| m.id == current)
                        {
                            ui.selectable_value(
                                &mut chosen,
                                current.clone(),
                                format!("{current} · current"),
                            );
                        }
                        for model in &self.copilot_models {
                            ui.selectable_value(&mut chosen, model.id.clone(), model.label());
                        }
                    });
                if chosen != current {
                    provider.model = chosen;
                }
            } else {
                ui.add(
                    TextEdit::singleline(&mut provider.model)
                        .frame(false)
                        .desired_width(330.0),
                );
            }
        });

        let effort = draft.reasoning_effort.clone();
        settings_row(ui, "Reasoning effort", |ui| {
            egui::ComboBox::from_id_salt("general-reasoning")
                .selected_text(reasoning_label(&effort))
                .icon(combo_chevron)
                .width(359.0)
                .show_ui(ui, |ui| {
                    for id in config::REASONING_EFFORTS {
                        ui.selectable_value(
                            &mut draft.reasoning_effort,
                            id.to_string(),
                            reasoning_label(id),
                        );
                    }
                });
        });

        let languages = [
            "English",
            "Spanish",
            "French",
            "German",
            "Portuguese",
            "Italian",
            "Japanese",
            "Chinese",
            "Korean",
            "Russian",
            "Arabic",
            "Hindi",
        ];
        let current_language = draft.language.clone();
        settings_row(ui, "Target language", |ui| {
            egui::ComboBox::from_id_salt("general-language")
                .selected_text(&current_language)
                .icon(combo_chevron)
                .width(359.0)
                .show_ui(ui, |ui| {
                    for language in languages {
                        ui.selectable_value(&mut draft.language, language.to_string(), language);
                    }
                    if !languages.contains(&current_language.as_str()) {
                        ui.selectable_value(
                            &mut draft.language,
                            current_language.clone(),
                            &current_language,
                        );
                    }
                });
        });

        let default_index = prompts::ACTIONS
            .iter()
            .position(|action| action.id == draft.default_action)
            .unwrap_or(0);
        let default_action = draft.action_title(default_index).to_string();
        let action_titles: Vec<String> = (0..prompts::ACTIONS.len())
            .map(|index| draft.action_title(index).to_string())
            .collect();
        settings_row(ui, "Default action", |ui| {
            egui::ComboBox::from_id_salt("general-action")
                .selected_text(&default_action)
                .icon(combo_chevron)
                .width(359.0)
                .show_ui(ui, |ui| {
                    for (action, title) in prompts::ACTIONS.iter().zip(action_titles) {
                        ui.selectable_value(
                            &mut draft.default_action,
                            action.id.to_string(),
                            title,
                        );
                    }
                });
        });

        settings_row(ui, "Start at login", |ui| {
            ui.label(
                RichText::new(if draft.start_at_login {
                    "Opens the panel when you sign in"
                } else {
                    "Only when you start it"
                })
                .size(10.5)
                .color(theme::MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                switch(ui, &mut draft.start_at_login);
            });
        });

        settings_row(ui, "Save sessions", |ui| {
            ui.label(
                RichText::new(if draft.save_sessions {
                    "On — one file per conversation"
                } else {
                    "Off — this conversation is not written to disk"
                })
                .size(10.5)
                .color(theme::MUTED),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                switch(ui, &mut draft.save_sessions);
            });
        });

        settings_row(ui, "Retention", |ui| {
            egui::ComboBox::from_id_salt("general-retention")
                .selected_text("Forever")
                .icon(combo_chevron)
                .width(359.0)
                .show_ui(ui, |ui| {
                    let _ = ui.selectable_label(true, "Forever");
                });
        });

        ui.add_space(10.0);
        ui.label(
            RichText::new("Custom system prompt")
                .size(11.5)
                .color(Color32::from_rgb(153, 164, 175)),
        );
        ui.label(
            RichText::new(
                "Added to the built-in instructions for every conversation and every action.",
            )
            .size(10.0)
            .color(theme::DIM),
        );
        ui.add_space(6.0);
        Frame::new()
            .fill(theme::INK)
            .stroke(Stroke::new(1.0_f32, theme::BORDER))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.add_sized(
                    [ui.available_width(), 78.0],
                    TextEdit::multiline(&mut draft.system_prompt)
                        .frame(false)
                        .hint_text(
                            "Example: Answer in bullet points. Always name the source of a fact.",
                        ),
                );
            });
    }

    fn settings_actions(&mut self, ui: &mut egui::Ui, draft: &mut Config) {
        for (index, action) in prompts::ACTIONS.iter().enumerate() {
            let is_default = draft.default_action == action.id;
            let entry = draft
                .actions
                .entry(action.id.to_string())
                .or_insert_with(|| config::ActionConfig {
                    title: action.title.into(),
                    prompt: action.prompt.into(),
                });
            let mut reset_done = false;
            ui.label(
                RichText::new(format!(
                    "ACTION {} · KEY {}{}",
                    index + 1,
                    index + 1,
                    if is_default {
                        " · DEFAULT ON ENTER"
                    } else {
                        ""
                    }
                ))
                .font(FontId::monospace(8.5))
                .color(theme::DIM),
            );
            Frame::new()
                .fill(Color32::from_rgb(18, 22, 29))
                .stroke(Stroke::new(1.0_f32, theme::BORDER))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(3),
                            Color32::from_rgb(action.color.0, action.color.1, action.color.2),
                        );
                        ui.label(
                            RichText::new("Title")
                                .size(10.5)
                                .strong()
                                .color(theme::TEXT),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let reset = egui::Button::new(
                                RichText::new("Reset to default")
                                    .size(9.0)
                                    .color(theme::MUTED),
                            )
                            .fill(Color32::TRANSPARENT)
                            .stroke(Stroke::new(1.0_f32, theme::BORDER))
                            .corner_radius(CornerRadius::same(4))
                            .min_size(Vec2::new(78.0, 20.0));
                            if ui.add(reset).clicked() {
                                entry.title = action.title.into();
                                entry.prompt = action.prompt.into();
                                reset_done = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    Frame::new()
                        .fill(theme::INK)
                        .stroke(Stroke::new(1.0_f32, theme::BORDER))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                TextEdit::singleline(&mut entry.title)
                                    .frame(false)
                                    .margin(egui::Margin::ZERO)
                                    .desired_width(ui.available_width())
                                    .char_limit(18)
                                    .font(FontId::proportional(11.5))
                                    .text_color(theme::TEXT),
                            );
                        });
                    ui.add_space(5.0);
                    Frame::new()
                        .fill(theme::INK)
                        .stroke(Stroke::new(1.0_f32, theme::BORDER))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin {
                            left: 9,
                            right: 9,
                            top: 4,
                            bottom: 4,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let rows = entry.prompt.lines().count().clamp(1, 6);
                            ui.add(
                                TextEdit::multiline(&mut entry.prompt)
                                    .frame(false)
                                    .margin(egui::Margin::ZERO)
                                    .desired_rows(rows)
                                    .desired_width(ui.available_width())
                                    .font(FontId::monospace(10.5))
                                    .text_color(Color32::from_rgb(180, 188, 204)),
                            );
                        });
                    ui.add_space(1.0);
                });
            if reset_done {
                self.toast(
                    format!("{} reset to its shipped default.", action.title),
                    false,
                );
            }
            ui.add_space(5.0);
        }

        ui.add(
            egui::Label::new(
                RichText::new(
                    "Variables: {language}, {level}, {text}, {sources}. Edits are saved with Settings; Reset restores the shipped prompt.",
                )
                .size(9.5)
                .color(theme::DIM),
            )
            .wrap(),
        );
    }

    fn settings_providers(&mut self, ui: &mut egui::Ui, draft: &mut Config) {
        ui.spacing_mut().item_spacing.y = 0.0;
        settings_section(ui, "PROVIDER");
        ui.add_space(6.0);
        let ids = config::PROVIDER_IDS;
        let gap = 8.0;
        let width = ((ui.available_width() - gap) / 2.0).max(120.0);
        let rows = ids.len().div_ceil(2);
        for row in 0..rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for column in 0..2 {
                    let Some(id) = ids.get(row * 2 + column) else {
                        continue;
                    };
                    let selected = draft.active_provider == *id;
                    if provider_card(ui, draft, id, selected, width).clicked() {
                        draft.active_provider = id.to_string();
                    }
                }
            });
            if row + 1 < rows {
                ui.add_space(8.0);
            }
        }

        ui.add_space(10.0);
        let active = draft.active_provider.clone();
        let custom = active == "custom";
        if active != "copilot" {
            self.copilot_model_open = false;
        }
        if active == "copilot" {
            let saved = draft.copilot_github_token.clone();
            self.ensure_copilot_models(&saved);
            self.copilot_provider_detail(ui, draft);
        } else {
            settings_section(
                ui,
                if custom {
                    "CUSTOM ENDPOINT"
                } else {
                    "ENDPOINT"
                },
            );
            ui.add_space(5.0);
            let env_url = if custom {
                config::env_value("LLM_BASE_URL")
            } else {
                None
            };
            let env_model = if custom {
                config::env_value("LLM_MODEL")
            } else {
                None
            };
            let env_key = config::env_value(config::env_key_name(&active));
            let provider = draft.providers.entry(active.clone()).or_default();
            let base_label = if custom { "LLM_BASE_URL" } else { "BASE URL" };
            let model_label = if custom { "LLM_MODEL" } else { "MODEL" };
            let key_label = if custom { "LLM_API_KEY" } else { "API KEY" };
            endpoint_row(
                ui,
                base_label,
                &mut provider.base_url,
                false,
                if env_url.is_some() {
                    "read from .env"
                } else {
                    "editable"
                },
            );
            endpoint_row(
                ui,
                model_label,
                &mut provider.model,
                false,
                if env_model.is_some() {
                    "read from .env"
                } else {
                    "editable"
                },
            );
            let key_hint = if env_key.is_some() {
                "environment"
            } else if !provider.api_key.trim().is_empty() {
                "settings"
            } else {
                "missing"
            };
            endpoint_row(ui, key_label, &mut provider.api_key, true, key_hint);
            ui.add_space(2.0);

            ui.label(
                RichText::new(
                    "Any OpenAI-compatible gateway works: vLLM, LM Studio, Ollama (/v1), Groq. Base URL, model and key are all it needs.",
                )
                .size(9.5)
                .color(theme::DIM),
            );
        }
        ui.add_space(12.0);
        if active == "copilot"
            && matches!(self.copilot_auth, Some(CopilotAuthState::Pending { .. }))
        {
            return;
        }

        let ready = draft.ready();
        let detail = if ready {
            format!("{} · vision", draft.model())
        } else {
            draft
                .problem()
                .unwrap_or_else(|| "Finish the endpoint above.".into())
        };
        Frame::new()
            .fill(theme::INK)
            .stroke(Stroke::new(
                1.0_f32,
                if ready {
                    Color32::from_rgb(47, 74, 55)
                } else {
                    theme::RED.gamma_multiply(0.35)
                },
            ))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(egui::Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                    let center = rect.center();
                    if ready {
                        let stroke = Stroke::new(1.5_f32, theme::GREEN);
                        ui.painter().line_segment(
                            [center + Vec2::new(-4.0, 0.0), center + Vec2::new(-1.0, 3.0)],
                            stroke,
                        );
                        ui.painter().line_segment(
                            [center + Vec2::new(-1.0, 3.0), center + Vec2::new(4.0, -4.0)],
                            stroke,
                        );
                    } else {
                        ui.painter().text(
                            center,
                            Align2::CENTER_CENTER,
                            "!",
                            FontId::proportional(11.0),
                            theme::RED,
                        );
                    }
                    ui.label(
                        RichText::new(if ready {
                            "Connection OK"
                        } else {
                            "Needs setup"
                        })
                        .size(11.0)
                        .color(theme::TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(detail).size(10.0).color(theme::MUTED));
                    });
                });
            });
    }

    fn copilot_provider_detail(&mut self, ui: &mut egui::Ui, draft: &mut Config) {
        let models = self.copilot_models.clone();
        let models_loading = self.copilot_models_rx.is_some();
        let models_error = self.copilot_models_error.clone();
        let mut models_open = self.copilot_model_open;
        settings_section(ui, "GITHUB COPILOT");
        ui.add_space(10.0);
        {
            let provider = draft.providers.entry("copilot".into()).or_default();
            copilot_model_row(
                ui,
                &mut provider.model,
                &models,
                models_loading,
                models_error.as_deref(),
                &mut models_open,
            );
        }
        self.copilot_model_open = models_open;
        ui.add_space(6.0);

        let pending = match &self.copilot_auth {
            Some(CopilotAuthState::Pending { device, .. }) => Some(device.clone()),
            _ => None,
        };
        let waiting = pending.is_some();
        let failed = match &self.copilot_auth {
            Some(CopilotAuthState::Failed(error)) => Some(error.clone()),
            _ => None,
        };
        let saved = !draft.copilot_github_token.trim().is_empty();
        let from_environment = !saved && !draft.api_key().is_empty();
        let login = draft.copilot_login.trim().to_string();
        let mut sign_in = false;
        let mut sign_out = false;
        let mut cancel = false;

        Frame::new()
            .fill(theme::INK)
            .stroke(Stroke::new(1.0_f32, theme::BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(device) = pending {
                    ui.label(
                        RichText::new("Finish signing in in your browser")
                            .size(11.5)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&device.user_code)
                            .monospace()
                            .size(24.0)
                            .strong()
                            .color(theme::ACCENT),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("Enter it at {}", device.verification_uri))
                            .size(10.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Waiting for GitHub to confirm the code…")
                            .size(9.5)
                            .color(theme::DIM),
                    );
                    if ui.add(theme::ghost_button("Cancel")).clicked() {
                        cancel = true;
                    }
                } else {
                    let row_width = ui.available_width();
                    ui.allocate_ui_with_layout(
                        Vec2::new(row_width, 30.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
                            ui.painter().circle_filled(
                                rect.center(),
                                4.0,
                                if saved || from_environment {
                                    theme::GREEN
                                } else {
                                    theme::ACCENT
                                },
                            );
                            let label = if saved {
                                if login.is_empty() {
                                    "Signed in to GitHub".to_string()
                                } else {
                                    format!("Signed in as {login}")
                                }
                            } else if from_environment {
                                "Using a GitHub token from the environment".to_string()
                            } else {
                                "Not signed in".to_string()
                            };
                            ui.label(RichText::new(label).size(11.5).color(theme::TEXT));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if saved {
                                    if ui.add(theme::ghost_button("Sign out")).clicked() {
                                        sign_out = true;
                                    }
                                } else if ui
                                    .add(
                                        theme::primary_button("Sign in with GitHub")
                                            .small()
                                            .min_size(Vec2::new(0.0, 30.0)),
                                    )
                                    .clicked()
                                {
                                    sign_in = true;
                                }
                            });
                        },
                    );
                }
            });

        if !waiting {
            ui.add_space(5.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "No API key. One GitHub device sign-in authorizes your Copilot subscription; the app then exchanges it for short-lived Copilot tokens.",
                    )
                    .size(9.5)
                    .color(theme::DIM),
                )
                .wrap(),
            );
        }
        if let Some(error) = failed {
            ui.add_space(3.0);
            ui.label(RichText::new(error).size(9.5).color(theme::RED));
        }

        if sign_in {
            self.start_copilot_login();
        }
        if sign_out {
            draft.copilot_github_token.clear();
            draft.copilot_login.clear();
            self.sign_out_copilot();
        }
        if cancel {
            self.copilot_auth = None;
        }
    }

    fn settings_web(&mut self, ui: &mut egui::Ui) {
        settings_section(ui, "WEB SEARCH");
        Frame::new()
            .fill(theme::SURFACE_ALT)
            .stroke(Stroke::new(1.0_f32, theme::BORDER))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(12, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Web search").size(11.5).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        switch(ui, &mut self.web_search);
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "When this is on, the agent may call the web search tool while answering. The switch belongs to this conversation; new conversations start with it off.",
                    )
                    .size(10.0)
                    .color(theme::DIM),
                );
            });

        settings_section(ui, "SCOPE");
        settings_row(ui, "Image source", |ui| {
            ui.label(
                RichText::new("System clipboard")
                    .size(11.0)
                    .color(theme::TEXT),
            );
        });
        settings_row(ui, "Providers", |ui| {
            ui.label(
                RichText::new("OpenAI · Anthropic · OpenRouter · Copilot · custom")
                    .size(10.5)
                    .color(theme::MUTED),
            );
        });
        settings_row(ui, "Tool calls", |ui| {
            ui.label(
                RichText::new("The agent decides when a search is needed")
                    .size(10.5)
                    .color(theme::MUTED),
            );
        });
    }

    fn settings_data(&mut self, ui: &mut egui::Ui, draft: &mut Config, clear: &mut bool) {
        settings_section(ui, "LIMITS");
        let levels = ["A1", "A2", "B1", "B2", "C1", "C2"];
        let current_level = draft.level.clone();
        settings_row(ui, "Explain level", |ui| {
            egui::ComboBox::from_id_salt("data-level")
                .selected_text(&current_level)
                .icon(combo_chevron)
                .width(359.0)
                .show_ui(ui, |ui| {
                    for level in levels {
                        ui.selectable_value(&mut draft.level, level.to_string(), level);
                    }
                    if !levels.contains(&current_level.as_str()) {
                        ui.selectable_value(
                            &mut draft.level,
                            current_level.clone(),
                            &current_level,
                        );
                    }
                });
        });
        settings_row(ui, "Max image side", |ui| {
            ui.add(
                egui::DragValue::new(&mut draft.max_side)
                    .range(320..=4096)
                    .speed(10.0)
                    .suffix(" px"),
            );
        });
        settings_row(ui, "Max answer tokens", |ui| {
            ui.add(
                egui::DragValue::new(&mut draft.max_tokens)
                    .range(256..=131_072)
                    .speed(64.0),
            );
            ui.label(RichText::new("Anthropic only").size(10.0).color(theme::DIM));
        });

        settings_section(ui, "STORAGE");
        settings_row(ui, "Sessions folder", |ui| {
            ui.label(
                RichText::new(config::sessions_dir().display().to_string())
                    .size(10.0)
                    .color(theme::MUTED),
            );
        });
        settings_row(ui, "Sessions", |ui| {
            ui.label(
                RichText::new(if draft.save_sessions {
                    "On — one file per conversation"
                } else {
                    "Off — nothing is written to disk"
                })
                .size(10.5)
                .color(theme::MUTED),
            );
        });
        settings_row(ui, "Shortcut", |ui| {
            ui.label(
                RichText::new(hotkey::label().replace('+', " + "))
                    .size(11.5)
                    .color(theme::TEXT),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (state, color) = if self.hotkey.native {
                    ("system-wide", theme::GREEN)
                } else if self.shortcut_installed {
                    ("GNOME shortcut", theme::GREEN)
                } else {
                    ("not installed", theme::ACCENT)
                };
                ui.label(RichText::new(state).size(10.0).color(color));
            });
        });

        ui.add_space(12.0);
        settings_section(ui, "THIS CONVERSATION");
        if self.clear_armed {
            ui.label(
                RichText::new("Delete this conversation and its saved images?")
                    .size(11.0)
                    .color(theme::MUTED),
            );
            ui.horizontal(|ui| {
                if ui.add(theme::danger_button("Yes, clear")).clicked() {
                    *clear = true;
                }
                if ui.add(theme::ghost_button("Keep")).clicked() {
                    self.clear_armed = false;
                }
            });
        } else if ui.add(theme::danger_button("Clear conversation")).clicked() {
            self.clear_armed = true;
        }
    }

    fn history_ui(&mut self, ctx: &egui::Context) {
        if !self.history_open {
            return;
        }
        let mut open = true;
        let mut load: Option<String> = None;
        let mut delete: Option<String> = None;
        let mut new_chat = false;

        egui::Window::new("Sessions")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .fade_in(false)
            .default_width(380.0)
            .min_width(380.0)
            .max_width(380.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(356.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("{} saved", self.history.len()))
                            .size(10.0)
                            .color(theme::DIM),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(theme::ghost_button("New session")).clicked() {
                            new_chat = true;
                        }
                    });
                });
                ui.add_space(6.0);
                if self.history.is_empty() {
                    ui.label(
                        RichText::new("No saved chats yet. Your next answer will appear here.")
                            .size(12.0)
                            .color(theme::MUTED),
                    );
                    return;
                }
                ScrollArea::vertical()
                    .max_height(420.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for summary in &self.history {
                            Frame::new()
                                .fill(theme::SURFACE_ALT)
                                .stroke(Stroke::new(1.0_f32, theme::BORDER))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            let current = summary.id == self.session.id;
                                            ui.label(
                                                RichText::new(&summary.title)
                                                    .size(12.5)
                                                    .strong()
                                                    .color(if current {
                                                        theme::ACCENT
                                                    } else {
                                                        theme::TEXT
                                                    }),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {} messages{}",
                                                    session::format_time(summary.updated_at),
                                                    summary.message_count,
                                                    if current { " · open" } else { "" }
                                                ))
                                                .size(10.0)
                                                .color(theme::DIM),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui.add(theme::danger_button("Delete")).clicked()
                                                {
                                                    delete = Some(summary.id.clone());
                                                }
                                                if ui.add(theme::ghost_button("Open")).clicked() {
                                                    load = Some(summary.id.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(6.0);
                        }
                    });
            });

        if !open {
            self.history_open = false;
            return;
        }
        if new_chat {
            self.new_chat();
            return;
        }
        if let Some(id) = delete {
            self.delete_session(&id);
        } else if let Some(id) = load {
            self.load_session(&id);
        }
    }

    // --------------------------------------------------------------- demo mode

    #[cfg(feature = "screenshot")]
    fn seed_demo(&mut self, ctx: &egui::Context) {
        self.demo = true;
        ctx.style_mut(|style| style.animation_time = 0.0);
        self.messages.clear();
        let width = 860u32;
        let height = 520u32;
        let mut rgba = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let index = ((y * width + x) * 4) as usize;
                let gradient = (y as f32 / height as f32 * 18.0) as u8;
                rgba[index] = 24 + gradient;
                rgba[index + 1] = 30 + gradient;
                rgba[index + 2] = 44 + gradient;
                rgba[index + 3] = 255;
            }
        }
        let mut rect = |x: u32, y: u32, w: u32, h: u32, color: [u8; 3]| {
            for yy in y..(y + h).min(height) {
                for xx in x..(x + w).min(width) {
                    let index = ((yy * width + xx) * 4) as usize;
                    rgba[index] = color[0];
                    rgba[index + 1] = color[1];
                    rgba[index + 2] = color[2];
                }
            }
        };
        rect(40, 36, 780, 44, [44, 52, 70]);
        rect(40, 80, 780, 404, [30, 35, 48]);
        rect(70, 110, 420, 12, [110, 122, 148]);
        rect(70, 134, 620, 9, [62, 71, 91]);
        rect(70, 150, 560, 9, [62, 71, 91]);
        rect(70, 178, 700, 9, [62, 71, 91]);
        rect(70, 194, 640, 9, [62, 71, 91]);
        rect(70, 222, 300, 14, [240, 180, 41]);
        rect(70, 244, 680, 9, [62, 71, 91]);
        rect(70, 260, 540, 9, [62, 71, 91]);
        rect(70, 290, 240, 9, [76, 141, 255]);
        rect(70, 306, 600, 9, [62, 71, 91]);
        rect(70, 322, 500, 9, [62, 71, 91]);
        rect(70, 352, 680, 9, [62, 71, 91]);
        rect(70, 368, 430, 9, [62, 71, 91]);
        rect(70, 398, 120, 26, [52, 211, 153]);
        let asset = ImageAsset::from_rgba(width, height, &rgba, 1400).unwrap();
        let texture = self.make_texture(ctx, &asset, "demo");
        let demo_title = self.config.action_title(0).to_string();
        self.messages.push(Message {
            role: Role::User,
            at: session::now_ms(),
            text: prompts::render_prompt(
                self.config.action_prompt(0),
                &self.config.language,
                &self.config.level,
            ),
            display: Some(demo_title),
            images: vec![Attachment { asset, texture }],
        });
        self.messages.push(Message {
            role: Role::Assistant,
            at: session::now_ms(),
            text: "**Configuración avanzada**\n\nEl panel muestra las opciones de la aplicación. \
Los elementos resaltados pertenecen a la sección de red y puedes cambiarlos cuando quieras.\n\n\
1. Revisa la dirección del servidor.\n2. Guarda los cambios antes de cerrar.\n3. Reinicia la \
aplicación para aplicar la nueva configuración."
                .into(),
            display: None,
            images: Vec::new(),
        });
        self.session.title = "Translate the settings panel".into();
        self.focus_composer = false;
        if std::env::var("CHINCHILLA_DEMO")
            .as_deref()
            .is_ok_and(|mode| mode.starts_with("settings"))
        {
            self.open_settings();
            self.settings_tab = match std::env::var("CHINCHILLA_DEMO").as_deref() {
                Ok("settings-actions") => SettingsTab::Actions,
                Ok("settings-providers") => SettingsTab::Providers,
                Ok("settings-web") => SettingsTab::Web,
                Ok("settings-data") => SettingsTab::Data,
                _ => SettingsTab::General,
            };
            #[cfg(feature = "screenshot")]
            if self.settings_tab == SettingsTab::Providers
                && std::env::var("CHINCHILLA_DEMO_AUTH").as_deref() == Ok("pending")
            {
                let (tx, rx) = mpsc::channel();
                // Keep the sender alive so the demo stays in the waiting state.
                std::mem::forget(tx);
                self.copilot_auth = Some(CopilotAuthState::Pending {
                    device: copilot::DeviceCode {
                        device_code: "demo".into(),
                        user_code: "1E13-FD59".into(),
                        verification_uri: "https://github.com/login/device".into(),
                        interval: 5,
                        expires_in: 900,
                    },
                    rx,
                });
            }
            #[cfg(feature = "screenshot")]
            if matches!(
                self.settings_tab,
                SettingsTab::Providers | SettingsTab::General
            ) && std::env::var("CHINCHILLA_DEMO_AUTH").as_deref() == Ok("signed")
            {
                self.config.active_provider = "copilot".into();
                self.config.copilot_github_token = "demo".into();
                self.config.copilot_login = "octocat".into();
                self.copilot_models = vec![
                    copilot::CopilotModel {
                        id: "claude-sonnet-5.5".into(),
                        name: "Claude Sonnet 5.5".into(),
                    },
                    copilot::CopilotModel {
                        id: "claude-haiku-4.5".into(),
                        name: "Claude Haiku 4.5".into(),
                    },
                    copilot::CopilotModel {
                        id: "gemini-4-neon".into(),
                        name: "Gemini 4 Neon".into(),
                    },
                    copilot::CopilotModel {
                        id: "mai-code-2".into(),
                        name: "MAI Code 2".into(),
                    },
                ];
                self.copilot_models_requested = true;
                if let Some(draft) = self.settings_draft.as_mut() {
                    draft.active_provider = "copilot".into();
                    draft.copilot_github_token = "demo".into();
                    draft.copilot_login = "octocat".into();
                    draft.providers.entry("copilot".into()).or_default().model =
                        "claude-sonnet-5.5".into();
                }
                self.config
                    .providers
                    .entry("copilot".into())
                    .or_default()
                    .model = "claude-sonnet-5.5".into();
            }
            #[cfg(feature = "screenshot")]
            if matches!(
                self.settings_tab,
                SettingsTab::Providers | SettingsTab::General
            ) && std::env::var_os("CHINCHILLA_DEMO_LIVE_MODELS").is_some()
            {
                let saved = self.config.copilot_github_token.clone();
                if let Ok(session) = copilot::access_token(&saved) {
                    if let Ok(models) = copilot::list_models(&session) {
                        self.copilot_models = models;
                        self.copilot_models_requested = true;
                    }
                }
            }
            self.set_window_mode(true);
        } else if std::env::var("CHINCHILLA_DEMO").as_deref() == Ok("history") {
            let now = session::now_ms();
            self.history = vec![
                SessionSummary {
                    id: self.session.id.clone(),
                    title: "Translate the settings panel".into(),
                    updated_at: now,
                    message_count: 6,
                },
                SessionSummary {
                    id: "demo-older".into(),
                    title: "Explain this compiler error".into(),
                    updated_at: now.saturating_sub(1000 * 60 * 42),
                    message_count: 4,
                },
                SessionSummary {
                    id: "demo-oldest".into(),
                    title: "Fix the grammar of this email".into(),
                    updated_at: now.saturating_sub(1000 * 60 * 60 * 26),
                    message_count: 2,
                },
            ];
            self.history_open = true;
        }
    }
}

impl App {
    /// The panel is frameless, so the window manager has no border to grab.
    /// Draw a small grip and turn edge drags into a native resize request.
    fn resize_panel(&mut self, ctx: &egui::Context) {
        if self.settings_open || !self.panel_shown {
            return;
        }
        let rect = ctx.content_rect();
        let frame_size = rect.size();
        if self.resize_drag.is_none()
            && frame_size.x >= PANEL_MIN_SIZE.x
            && frame_size.y >= PANEL_MIN_SIZE.y
        {
            self.panel_size = frame_size;
        }
        if self.resize_drag.is_none() && ctx.input(|input| input.pointer.any_released()) {
            self.save_panel_size();
        }

        if let Some(drag) = self.resize_drag {
            ctx.request_repaint_after(Duration::from_millis(16));
            let Some((global_x, global_y, down)) = platform::pointer_state() else {
                self.resize_drag = None;
                self.save_panel_size();
                return;
            };
            if !down {
                self.resize_drag = None;
                self.save_panel_size();
                return;
            }
            let scale = ctx.pixels_per_point();
            let pointer = egui::pos2(global_x / scale, global_y / scale);
            let delta = pointer - drag.start_pointer;
            let mut width = drag.start_size.x;
            let mut height = drag.start_size.y;
            match drag.direction {
                ResizeDirection::East | ResizeDirection::NorthEast | ResizeDirection::SouthEast => {
                    width += delta.x
                }
                ResizeDirection::West | ResizeDirection::NorthWest | ResizeDirection::SouthWest => {
                    width -= delta.x
                }
                _ => {}
            }
            match drag.direction {
                ResizeDirection::South
                | ResizeDirection::SouthEast
                | ResizeDirection::SouthWest => height += delta.y,
                ResizeDirection::North
                | ResizeDirection::NorthEast
                | ResizeDirection::NorthWest => height -= delta.y,
                _ => {}
            }
            width = width.clamp(PANEL_MIN_SIZE.x, (self.screen_width - 48.0).max(320.0));
            height = height.clamp(PANEL_MIN_SIZE.y, (self.screen_height - 84.0).max(420.0));
            let size = egui::vec2(width.round(), height.round());
            if size != self.panel_size {
                self.panel_size = size;
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
                if width.round() != drag.start_size.x.round() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(anchored_position(
                        size.x,
                        self.screen_width,
                    )));
                }
            }
            return;
        }

        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("panel-resize-grip"),
        ));
        for step in 0..3 {
            let offset = 5.0 + step as f32 * 4.0;
            painter.line_segment(
                [
                    egui::pos2(rect.right() - offset, rect.bottom() - 1.0),
                    egui::pos2(rect.right() - 1.0, rect.bottom() - offset),
                ],
                Stroke::new(1.2_f32, Color32::from_rgb(92, 104, 120)),
            );
        }

        let (Some(pointer), true) = (
            ctx.input(|input| input.pointer.hover_pos()),
            frame_size.x >= PANEL_MIN_SIZE.x && frame_size.y >= PANEL_MIN_SIZE.y,
        ) else {
            return;
        };

        let near_left = pointer.x <= rect.left() + RESIZE_EDGE;
        let near_right = pointer.x >= rect.right() - RESIZE_EDGE;
        let near_bottom = pointer.y >= rect.bottom() - RESIZE_EDGE;
        let grip_right =
            pointer.x >= rect.right() - RESIZE_GRIP && pointer.y >= rect.bottom() - RESIZE_GRIP;
        let grip_left =
            pointer.x <= rect.left() + RESIZE_GRIP && pointer.y >= rect.bottom() - RESIZE_GRIP;

        let direction = if grip_right {
            Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe))
        } else if grip_left {
            Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw))
        } else {
            match (near_left, near_right, near_bottom) {
                (true, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
                (_, true, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
                (true, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
                (_, true, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
                (_, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
                _ => None,
            }
        };

        if let Some((direction, cursor)) = direction {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|input| input.pointer.primary_pressed()) {
                if let Some((global_x, global_y, _)) = platform::pointer_state() {
                    let scale = ctx.pixels_per_point();
                    self.resize_drag = Some(ResizeDrag {
                        direction,
                        start_pointer: egui::pos2(global_x / scale, global_y / scale),
                        start_size: self.panel_size,
                    });
                } else {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
                }
            }
        }
    }

    fn save_panel_size(&mut self) {
        let width = self.panel_size.x.round() as u32;
        let height = self.panel_size.y.round() as u32;
        if self.config.panel_width == width && self.config.panel_height == height {
            return;
        }
        self.config.panel_width = width;
        self.config.panel_height = height;
        let _ = self.config.save();
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.positioned {
            if let Some(size) = ctx.input(|input| input.viewport().monitor_size) {
                self.screen_width = size.x;
                self.positioned = true;
                let width = if self.settings_open {
                    settings_window_size(self.settings_tab).x
                } else {
                    self.panel_size.x
                };
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(anchored_position(
                    width,
                    self.screen_width,
                )));
            }
        }
        self.poll_clipboard(ctx);
        self.handle_shortcuts();
        self.handle_hotkey_events();
        self.poll_copilot_auth();
        self.poll_copilot_models();
        self.poll_stream();
        self.resize_panel(ctx);

        if self
            .toast
            .as_ref()
            .map(|toast| toast.at.elapsed() > Duration::from_secs(4))
            .unwrap_or(false)
        {
            self.toast = None;
        }

        if self.settings_open {
            self.settings_ui(ctx);
        } else {
            self.header(ctx);
            self.tools(ctx);
            self.actions(ctx);
            self.composer(ctx);

            egui::CentralPanel::default()
                .frame(
                    Frame::new()
                        .fill(theme::SURFACE)
                        .inner_margin(egui::Margin::symmetric(12, 4)),
                )
                .show(ctx, |ui| {
                    self.thread(ui);
                });
        }

        self.history_ui(ctx);

        if ctx.input(|input| input.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.hide_window();
        }

        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        if self.toast.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if matches!(self.copilot_auth, Some(CopilotAuthState::Pending { .. })) {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if !self.panel_shown {
            // A one-pixel window can be treated as occluded by the compositor,
            // which otherwise parks the event loop until the next input event.
            // Keep polling the IPC socket so the global shortcut never goes
            // silent after the panel is hidden.
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_panel_size();
        self.save_session();
    }
}

// ---------------------------------------------------------------- rendering

enum EmptyAction {
    None,
    Paste,
    Settings,
}

fn short_provider(id: &str) -> String {
    match id {
        "openai" => "openai".into(),
        "anthropic" => "anthropic".into(),
        "openrouter" => "openrouter".into(),
        "copilot" => "copilot".into(),
        "custom" => "custom".into(),
        other => other.into(),
    }
}

fn thumbnail(
    ui: &mut egui::Ui,
    thumb: Option<(egui::TextureId, u32, u32)>,
    size: Vec2,
    count: usize,
) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    for offset in [Vec2::new(-3.0, -3.0), Vec2::new(2.0, 2.0)] {
        painter.rect_filled(
            rect.translate(offset),
            CornerRadius::same(5),
            if offset.x < 0.0 {
                theme::INK
            } else {
                theme::SURFACE_RAISED
            },
        );
    }
    painter.rect_filled(rect, CornerRadius::same(5), theme::INK);
    if let Some((texture, _, _)) = thumb {
        painter.image(
            texture,
            rect.shrink(1.0),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "CROP",
            FontId::monospace(8.0),
            theme::DIM,
        );
    }
    painter.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0_f32, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    if count > 0 {
        let badge = egui::Rect::from_min_size(
            rect.right_bottom() + Vec2::new(-8.0, -8.0),
            Vec2::new(16.0, 13.0),
        );
        painter.rect_filled(badge, CornerRadius::same(4), theme::SURFACE_RAISED);
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            count.min(99).to_string(),
            FontId::monospace(8.0),
            theme::TEXT,
        );
    }
    if let Some((_, width, height)) = thumb {
        response.on_hover_text(format!("{width} × {height}"));
    }
}

fn gear_button(ui: &mut egui::Ui, alert: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), theme::SURFACE_RAISED);
    }
    let center = rect.center();
    let color = if alert {
        theme::RED
    } else if response.hovered() {
        theme::TEXT
    } else {
        theme::MUTED
    };
    let painter = ui.painter();
    painter.circle_stroke(center, 4.0, Stroke::new(1.1_f32, color));
    painter.circle_filled(center, 1.2, color);
    for step in 0..8 {
        let angle = step as f32 * std::f32::consts::TAU / 8.0;
        let direction = Vec2::new(angle.cos(), angle.sin());
        painter.line_segment(
            [center + direction * 4.5, center + direction * 6.6],
            Stroke::new(1.3_f32, color),
        );
    }
    response.on_hover_text("Settings")
}

#[cfg(target_os = "linux")]
fn focus_process(window: u32, repeat: u32) {
    use std::process::{Command, Stdio};
    if let Ok(executable) = std::env::current_exe() {
        let mut command = Command::new(executable);
        // The panel inherits an activation environment from the desktop that
        // makes Mutter reject focus changes requested by its children. A clean
        // environment makes the helper behave like a normal X11 client.
        command
            .env_clear()
            .arg("_focus")
            .arg(window.to_string())
            .arg(repeat.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in [
            "DISPLAY",
            "XAUTHORITY",
            "HOME",
            "PATH",
            "LD_LIBRARY_PATH",
            "XDG_RUNTIME_DIR",
        ] {
            if let Ok(value) = std::env::var(key) {
                command.env(key, value);
            }
        }
        if let Ok(mut child) = command.spawn() {
            // The helper is short lived. Reap it off the UI thread so repeated
            // focus attempts cannot accumulate `<defunct>` children.
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn focus_process(_window: u32, _repeat: u32) {}

fn spawn_clipboard(
    max_side: u32,
    ctx: egui::Context,
) -> (mpsc::Sender<ClipboardRequest>, Receiver<ClipboardEvent>) {
    let (request_tx, request_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    std::thread::spawn(move || {
        // Poll in the background so a screenshot copied before the panel opens
        // is already cached when it appears. Image reads are deduplicated by
        // content, so the worker does not decode the same picture every tick.
        let mut last_hash: Option<u64> = None;
        let mut had_image = false;
        let mut wait = Duration::from_millis(50);
        loop {
            let request = request_rx.recv_timeout(wait);
            wait = Duration::from_millis(800);
            let loud = match request {
                Ok(ClipboardRequest::Read { loud }) => loud,
                Err(mpsc::RecvTimeoutError::Timeout) => false,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            match clipboard::paste(max_side) {
                Paste::Image(asset) => {
                    let hash = image_hash(&asset.png);
                    if loud || last_hash != Some(hash) {
                        last_hash = Some(hash);
                        had_image = true;
                        let _ = event_tx.send(ClipboardEvent::Image(asset, loud));
                        ctx.request_repaint();
                    }
                }
                Paste::Empty => {
                    last_hash = None;
                    if loud || had_image {
                        had_image = false;
                        let _ = event_tx.send(ClipboardEvent::Empty { loud });
                        ctx.request_repaint();
                    }
                }
                Paste::Error(message) => {
                    if loud {
                        let _ = event_tx.send(ClipboardEvent::Error(message));
                        ctx.request_repaint();
                    }
                }
            }
        }
    });
    (request_tx, event_rx)
}

fn image_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn anchored_position(width: f32, screen_width: f32) -> Pos2 {
    Pos2::new((screen_width - width - 24.0).max(0.0), 60.0)
}

fn settings_row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal(|ui| {
        let (label_rect, _) = ui.allocate_exact_size(Vec2::new(138.0, 30.0), Sense::hover());
        ui.painter().text(
            label_rect.left_center() + Vec2::new(2.0, 0.0),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(11.5),
            Color32::from_rgb(153, 164, 175),
        );
        Frame::new()
            .fill(theme::INK)
            .stroke(Stroke::new(1.0_f32, theme::BORDER))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(egui::Margin::symmetric(10, 3))
            .show(ui, |ui| {
                ui.set_width(360.0);
                ui.set_height(22.0);
                ui.spacing_mut().button_padding = Vec2::ZERO;
                ui.style_mut()
                    .text_styles
                    .insert(egui::TextStyle::Button, FontId::proportional(11.0));
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.hovered.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.active.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.open.weak_bg_fill = Color32::TRANSPARENT;
                ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
                ui.visuals_mut().widgets.hovered.bg_stroke = Stroke::NONE;
                ui.visuals_mut().widgets.active.bg_stroke = Stroke::NONE;
                ui.visuals_mut().widgets.open.bg_stroke = Stroke::NONE;
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.set_max_width(360.0);
                    add(ui);
                });
            });
    });
    ui.add_space(3.0);
}

fn combo_chevron(
    ui: &egui::Ui,
    rect: egui::Rect,
    visuals: &egui::style::WidgetVisuals,
    _open: bool,
) {
    let center = rect.center();
    let color = visuals.fg_stroke.color;
    let stroke = Stroke::new(1.1_f32, color);
    let painter = ui.painter();
    painter.line_segment(
        [
            Pos2::new(center.x - 2.5, center.y - 1.0),
            Pos2::new(center.x, center.y + 1.5),
        ],
        stroke,
    );
    painter.line_segment(
        [
            Pos2::new(center.x, center.y + 1.5),
            Pos2::new(center.x + 2.5, center.y - 1.0),
        ],
        stroke,
    );
}

fn model_choice(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    if selected {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            theme::ACCENT.gamma_multiply(0.35),
        );
    } else if response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(4),
            theme::SURFACE_RAISED.gamma_multiply(0.6),
        );
    }
    ui.painter().text(
        rect.left_center() + Vec2::new(6.0, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::monospace(10.5),
        if selected { theme::TEXT } else { theme::DIM },
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn settings_section(ui: &mut egui::Ui, label: &str) {
    ui.add_space(2.0);
    ui.label(
        RichText::new(label)
            .size(10.0)
            .strong()
            .color(theme::DIM)
            .extra_letter_spacing(0.8),
    );
    ui.add_space(3.0);
}

fn switch(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut response) = ui.allocate_exact_size(Vec2::new(30.0, 17.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let fill = if *on {
        theme::ACCENT
    } else {
        theme::SURFACE_RAISED
    };
    ui.painter().rect_filled(rect, CornerRadius::same(9), fill);
    let knob_x = if *on {
        rect.right() - 8.5
    } else {
        rect.left() + 8.5
    };
    ui.painter()
        .circle_filled(Pos2::new(knob_x, rect.center().y), 6.5, Color32::WHITE);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn default_model(id: &str) -> &'static str {
    match id {
        "openai" => "gpt-4o-mini",
        "anthropic" => "claude-sonnet-4",
        "openrouter" => "any routed model",
        "copilot" => "gpt-4.1",
        _ => "OpenAI-compatible",
    }
}

fn provider_badge(id: &str) -> Color32 {
    match id {
        "anthropic" => Color32::from_rgb(212, 162, 127),
        "openrouter" => Color32::from_rgb(139, 147, 163),
        "copilot" => Color32::from_rgb(174, 190, 214),
        "custom" => theme::ACCENT,
        _ => Color32::from_rgb(230, 237, 239),
    }
}

fn reasoning_label(id: &str) -> &'static str {
    match id {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Xhigh",
        _ => "Default (provider)",
    }
}

fn provider_status(config: &Config, id: &str) -> (&'static str, Color32) {
    if id == "copilot" {
        let saved = !config.copilot_github_token.trim().is_empty();
        let env = copilot::github_token("").is_some()
            || config::env_value("GITHUB_COPILOT_API_TOKEN")
                .map(|value| !value.is_empty())
                .unwrap_or(false);
        return if saved || env {
            ("signed in", theme::GREEN)
        } else {
            ("sign in", theme::ACCENT)
        };
    }
    let provider = config.providers.get(id);
    let saved = provider
        .map(|provider| !provider.api_key.trim().is_empty())
        .unwrap_or(false);
    let env = config::env_value(config::env_key_name(id))
        .map(|value| !value.is_empty())
        .unwrap_or(false);
    let local = provider
        .map(|provider| config::is_local_endpoint(&provider.base_url))
        .unwrap_or(false);
    if id == "custom" && (env || config::env_value("LLM_BASE_URL").is_some()) {
        (".env", theme::GREEN)
    } else if saved || env || local {
        ("key set", theme::GREEN)
    } else {
        ("no key", theme::ACCENT)
    }
}

fn provider_card(
    ui: &mut egui::Ui,
    config: &Config,
    id: &str,
    selected: bool,
    width: f32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 51.0), Sense::click());
    let hovered = response.hovered();
    let fill = if selected {
        Color32::from_rgb(21, 29, 43)
    } else if hovered {
        theme::SURFACE_RAISED
    } else {
        Color32::from_rgb(18, 22, 29)
    };
    let stroke = Stroke::new(
        if selected { 2.0_f32 } else { 1.0_f32 },
        if selected {
            theme::BLUE
        } else {
            theme::CARD_BORDER
        },
    );
    ui.painter().rect(
        rect,
        CornerRadius::same(8),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );

    let painter = ui.painter().with_clip_rect(rect.shrink(1.0));
    let provider = config.providers.get(id);
    let model = provider
        .map(|provider| provider.model.trim())
        .filter(|model| !model.is_empty())
        .unwrap_or_else(|| default_model(id));
    let subtitle = match id {
        "openai" | "anthropic" => format!("{model} · vision"),
        "openrouter" => model.to_string(),
        "copilot" => format!("{model} · Copilot"),
        _ => {
            if config::env_value("LLM_MODEL").is_some() {
                format!("from .env · {model}")
            } else {
                "OpenAI-compatible".to_string()
            }
        }
    };
    let subtitle = if subtitle.chars().count() > 28 {
        format!("{}…", subtitle.chars().take(27).collect::<String>())
    } else {
        subtitle
    };
    let (status, status_color) = provider_status(config, id);

    let badge = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 19.0, rect.center().y),
        Vec2::splat(18.0),
    );
    painter.rect_filled(badge, CornerRadius::same(4), provider_badge(id));
    let initials = match id {
        "openai" => "OA",
        "anthropic" => "AN",
        "openrouter" => "OR",
        "copilot" => "GH",
        _ => "CU",
    };
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        initials,
        FontId::proportional(8.0),
        theme::INK,
    );
    painter.text(
        rect.min + Vec2::new(36.0, 9.0),
        Align2::LEFT_TOP,
        config::provider_label(id),
        FontId::proportional(11.5),
        theme::TEXT,
    );
    painter.text(
        rect.min + Vec2::new(36.0, 27.0),
        Align2::LEFT_TOP,
        subtitle,
        FontId::proportional(9.0),
        theme::DIM,
    );
    painter.text(
        egui::pos2(rect.right() - 12.0, rect.center().y),
        Align2::RIGHT_CENTER,
        status,
        FontId::proportional(9.0),
        status_color,
    );

    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("Use {}", config::provider_label(id)))
}
fn copilot_model_row(
    ui: &mut egui::Ui,
    value: &mut String,
    models: &[copilot::CopilotModel],
    loading: bool,
    error: Option<&str>,
    open: &mut bool,
) {
    let hint = if loading {
        "loading…".to_string()
    } else if error.is_some() {
        "unavailable".to_string()
    } else if models.is_empty() {
        "editable".to_string()
    } else {
        format!("{} models", models.len())
    };
    let current_missing =
        !value.trim().is_empty() && !models.iter().any(|model| model.id == *value);
    Frame::new()
        .fill(theme::INK)
        .stroke(Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (label_rect, _) = ui.allocate_exact_size(Vec2::new(88.0, 20.0), Sense::hover());
                let format = egui::TextFormat {
                    font_id: FontId::monospace(11.0),
                    color: theme::TEXT,
                    extra_letter_spacing: 0.9,
                    ..Default::default()
                };
                let job = egui::text::LayoutJob::single_section("MODEL".to_string(), format);
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    label_rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
                    galley,
                    theme::TEXT,
                );
                let input_width = (ui.available_width() - 90.0).max(80.0);
                if models.is_empty() {
                    ui.add_sized(
                        Vec2::new(input_width, 20.0),
                        TextEdit::singleline(value)
                            .frame(false)
                            .font(FontId::monospace(10.0))
                            .text_color(theme::DIM)
                            .desired_width(input_width),
                    );
                } else {
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::new(input_width, 20.0), Sense::click());
                    if response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(4),
                            theme::SURFACE_RAISED.gamma_multiply(0.6),
                        );
                    }
                    let selected = models
                        .iter()
                        .find(|model| model.id == *value)
                        .map(copilot::CopilotModel::label)
                        .unwrap_or(value.as_str());
                    ui.painter()
                        .with_clip_rect(rect.shrink2(Vec2::new(2.0, 0.0)))
                        .text(
                            rect.left_center() + Vec2::new(2.0, 0.0),
                            Align2::LEFT_CENTER,
                            selected,
                            FontId::monospace(10.0),
                            theme::DIM,
                        );
                    let arrow = Rect::from_center_size(
                        Pos2::new(rect.right() - 8.0, rect.center().y),
                        Vec2::splat(12.0),
                    );
                    let visuals = ui.style().interact(&response);
                    combo_chevron(ui, arrow, visuals, false);
                    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                    let selector_clicked = response.clicked();
                    if selector_clicked {
                        *open = !*open;
                    }
                    #[cfg(feature = "screenshot")]
                    let force_open = std::env::var_os("CHINCHILLA_DEMO_COPILOT_OPEN").is_some();
                    #[cfg(not(feature = "screenshot"))]
                    let force_open = false;
                    if *open || force_open {
                        let area = egui::Area::new(egui::Id::new("copilot-model-list"))
                            .order(egui::Order::Tooltip)
                            .fixed_pos(rect.left_bottom() + Vec2::new(0.0, 3.0))
                            .show(ui.ctx(), |ui| {
                                Frame::new()
                                    .fill(theme::SURFACE_ALT)
                                    .stroke(Stroke::new(1.0_f32, theme::BORDER))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(egui::Margin::symmetric(6, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(input_width);
                                        ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
                                        ScrollArea::vertical()
                                            .max_height(150.0)
                                            .scroll_bar_visibility(
                                                egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                                            )
                                            .show(ui, |ui| {
                                                if current_missing
                                                    && model_choice(
                                                        ui,
                                                        &format!("{}  ·  current", value),
                                                        true,
                                                    )
                                                    .clicked()
                                                {
                                                    *open = false;
                                                }
                                                for model in models {
                                                    let label =
                                                        format!("{}  ·  {}", model.label(), model.id);
                                                    if model_choice(
                                                        ui,
                                                        &label,
                                                        model.id == *value,
                                                    )
                                                    .clicked()
                                                    {
                                                        *value = model.id.clone();
                                                        *open = false;
                                                    }
                                                }
                                            });
                                        if models.len() + usize::from(current_missing) > 5 {
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new("scroll for more")
                                                    .size(9.0)
                                                    .color(theme::DIM),
                                            );
                                        }
                                    });
                            });
                        if !force_open
                            && (area.response.clicked_elsewhere()
                                || ui.input(|input| input.key_pressed(Key::Escape)))
                            && !selector_clicked
                        {
                            *open = false;
                        }
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let response = ui.label(RichText::new(hint).size(10.0).color(theme::DIM));
                    if let Some(error) = error {
                        response.on_hover_text(error);
                    }
                });
            });
        });
    ui.add_space(6.0);
}

fn endpoint_row(ui: &mut egui::Ui, label: &str, value: &mut String, password: bool, hint: &str) {
    Frame::new()
        .fill(theme::INK)
        .stroke(Stroke::new(1.0_f32, theme::BORDER))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(egui::Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (label_rect, _) = ui.allocate_exact_size(Vec2::new(88.0, 20.0), Sense::hover());
                let format = egui::TextFormat {
                    font_id: FontId::monospace(11.0),
                    color: theme::TEXT,
                    extra_letter_spacing: 0.9,
                    ..Default::default()
                };
                let job = egui::text::LayoutJob::single_section(label.to_string(), format);
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(
                    label_rect.left_center() - Vec2::new(0.0, galley.size().y / 2.0),
                    galley,
                    theme::TEXT,
                );
                let placeholder = if password && hint.contains(".env") {
                    "••••••••••••"
                } else if password {
                    "not set"
                } else {
                    ""
                };
                let input_width = (ui.available_width() - 90.0).max(80.0);
                ui.add_sized(
                    Vec2::new(input_width, 20.0),
                    TextEdit::singleline(value)
                        .frame(false)
                        .font(FontId::monospace(10.0))
                        .text_color(theme::DIM)
                        .password(password)
                        .hint_text(placeholder)
                        .desired_width(input_width),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(hint).size(10.0).color(theme::DIM));
                });
            });
        });
    ui.add_space(6.0);
}
fn close_button(ui: &mut egui::Ui) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), theme::SURFACE_RAISED);
    }
    let center = rect.center();
    let color = if response.hovered() {
        theme::TEXT
    } else {
        theme::MUTED
    };
    let painter = ui.painter();
    for direction in [-1.0_f32, 1.0] {
        let offset = Vec2::new(direction * 4.0, 4.0);
        painter.line_segment(
            [center - offset, center + offset],
            Stroke::new(1.3_f32, color),
        );
    }
    if cfg!(target_os = "linux") && platform::is_wayland() {
        response.on_hover_text("Close · Ctrl+Alt+A opens it again")
    } else {
        response.on_hover_text("Hide · Ctrl+W")
    }
}

fn send_button(ui: &mut egui::Ui, busy: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
    let fill = if busy {
        theme::RED
    } else if response.hovered() {
        theme::ACCENT.gamma_multiply(1.1)
    } else {
        theme::ACCENT
    };
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(7), fill);
    let center = rect.center();
    if busy {
        painter.rect_filled(
            egui::Rect::from_center_size(center, Vec2::splat(8.0)),
            CornerRadius::same(1),
            Color32::WHITE,
        );
    } else {
        let ink = Stroke::new(1.6_f32, theme::INK);
        painter.line_segment(
            [center + Vec2::new(0.0, 4.0), center + Vec2::new(0.0, -4.0)],
            ink,
        );
        painter.line_segment(
            [
                center + Vec2::new(-3.0, -0.5),
                center + Vec2::new(0.0, -4.0),
            ],
            ink,
        );
        painter.line_segment(
            [center + Vec2::new(4.0, -0.5), center + Vec2::new(0.0, -5.0)],
            ink,
        );
    }
    response.on_hover_text(if busy { "Stop" } else { "Send · Enter" })
}

fn avatar(ui: &mut egui::Ui, letter: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(5), theme::tint(color, 30));
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter,
        FontId::proportional(9.5),
        color,
    );
}

fn capture_thumb(ui: &mut egui::Ui, attachment: &Attachment) {
    let size = fit_display(attachment.asset.width, attachment.asset.height, 88.0, 58.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), theme::INK);
    painter.image(
        attachment.texture.id(),
        rect.shrink(1.0),
        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
        Color32::WHITE,
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, theme::BORDER),
        egui::StrokeKind::Inside,
    );

    let label = format!("{} × {}", attachment.asset.width, attachment.asset.height);
    let width = (label.len() as f32 * 5.0 + 8.0).min(rect.width() - 4.0);
    let badge = egui::Rect::from_min_size(
        rect.left_bottom() + Vec2::new(3.0, -15.0),
        Vec2::new(width, 12.0),
    );
    painter.rect(
        badge,
        CornerRadius::same(3),
        Color32::from_rgba_unmultiplied(20, 23, 29, 235),
        Stroke::new(1.0_f32, theme::BORDER),
        egui::StrokeKind::Inside,
    );
    painter.text(
        badge.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::monospace(7.5),
        theme::MUTED,
    );
}

fn empty_state(
    ui: &mut egui::Ui,
    has_capture: bool,
    ready: bool,
    problem: Option<&str>,
) -> EmptyAction {
    let mut action = EmptyAction::None;
    ui.add_space(46.0);
    ui.vertical_centered(|ui| {
        let title = if !ready {
            "Model not configured"
        } else if has_capture {
            "Screenshot ready"
        } else {
            "No screenshot yet"
        };
        ui.label(RichText::new(title).size(15.0).strong().color(theme::TEXT));
        ui.add_space(5.0);
        let text = if !ready {
            problem.unwrap_or("Open Settings and add a provider, model and key.")
        } else if has_capture {
            "Pick an action above, or ask in your own words."
        } else {
            "Copy a screenshot with your system tool, then press Ctrl+Alt+A."
        };
        ui.add(
            egui::Label::new(RichText::new(text).size(11.5).color(theme::MUTED))
                .wrap()
                .selectable(false),
        );
        if !has_capture {
            ui.add_space(2.0);
            ui.label(
                RichText::new(hotkey::screenshot_hint())
                    .size(9.5)
                    .color(theme::DIM),
            );
        }
        ui.add_space(12.0);
        if !ready {
            if ui.add(theme::primary_button("Open settings")).clicked() {
                action = EmptyAction::Settings;
            }
        } else if !has_capture {
            let paste =
                egui::Button::new(RichText::new("Paste image").size(11.0).color(theme::TEXT))
                    .fill(theme::SURFACE_RAISED)
                    .stroke(Stroke::new(1.0_f32, theme::BORDER_SOFT))
                    .corner_radius(CornerRadius::same(6));
            if ui.add(paste).clicked() {
                action = EmptyAction::Paste;
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new("or press Ctrl+V to paste another capture")
                    .size(9.5)
                    .color(theme::DIM),
            );
        } else {
            ui.label(
                RichText::new("Ctrl+V replaces the capture · Enter sends")
                    .size(9.5)
                    .color(theme::DIM),
            );
        }
    });
    ui.add_space(40.0);
    action
}

fn render_message(ui: &mut egui::Ui, message: &Message, streaming: bool) {
    let user = message.role == Role::User;
    let label_color = if user { theme::BLUE } else { theme::MUTED };
    let label = if user {
        message.display.as_deref().unwrap_or("YOU").to_uppercase()
    } else {
        "ASSISTANT".to_string()
    };
    ui.horizontal(|ui| {
        avatar(
            ui,
            if user { "Y" } else { "C" },
            if user { theme::MUTED } else { theme::ACCENT },
        );
        ui.add_space(1.0);
        ui.label(RichText::new(label).size(9.5).strong().color(label_color));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if streaming {
                ui.label(RichText::new("streaming…").size(9.0).color(theme::DIM));
            } else if message.at > 0 {
                ui.label(
                    RichText::new(session::format_time(message.at))
                        .size(9.0)
                        .color(theme::DIM),
                );
            }
        });
    });

    let indent = 34.0;
    if !message.images.is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(5.0, 5.0);
                    for attachment in &message.images {
                        capture_thumb(ui, attachment);
                    }
                });
            });
        });
    }

    if !(user && message.display.is_some()) {
        ui.horizontal(|ui| {
            ui.add_space(indent);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                if user {
                    markdown(ui, &message.text, 12.5);
                } else if message.text.is_empty() {
                    ui.label(
                        RichText::new("Thinking…")
                            .size(11.5)
                            .italics()
                            .color(theme::MUTED),
                    );
                } else {
                    markdown(ui, &message.text, 12.5);
                    if streaming {
                        ui.add_space(2.0);
                        ui.label(RichText::new("▍").size(11.0).color(theme::ACCENT));
                    }
                }
            });
        });
    }
}

fn markdown(ui: &mut egui::Ui, text: &str, size: f32) {
    ui.spacing_mut().item_spacing.y = 5.0;
    let mut code: Vec<&str> = Vec::new();
    let mut in_code = false;
    let mut last_blank = true;

    for line in text.lines() {
        let start = line.trim_start();
        if start.starts_with("```") {
            if in_code {
                flush_code(ui, &code);
                code.clear();
                in_code = false;
            } else {
                in_code = true;
            }
            last_blank = false;
            continue;
        }
        if in_code {
            code.push(line);
            continue;
        }

        let line = line.trim_end();
        if line.trim().is_empty() {
            if !last_blank {
                ui.add_space(4.0);
            }
            last_blank = true;
            continue;
        }
        last_blank = false;

        if let Some(rest) = line.strip_prefix("### ") {
            heading(ui, rest, 13.0);
        } else if let Some(rest) = line.strip_prefix("## ") {
            heading(ui, rest, 14.5);
        } else if let Some(rest) = line.strip_prefix("# ") {
            heading(ui, rest, 16.0);
        } else if line == "---" || line == "***" || line == "___" {
            ui.separator();
        } else if let Some(rest) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("• "))
        {
            list_item(ui, "•", rest, size);
        } else if let Some((marker, rest)) = ordered_marker(line) {
            list_item(ui, marker, rest, size);
        } else if let Some(rest) = line.strip_prefix("> ") {
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(2.0, 16.0), Sense::hover());
                ui.painter()
                    .rect_filled(rect, CornerRadius::same(0), theme::ACCENT);
                ui.add_space(6.0);
                let mut job = inline_job(rest, size, theme::MUTED);
                job.wrap.max_width = ui.available_width();
                ui.add(egui::Label::new(job).wrap());
            });
        } else {
            let mut job = inline_job(line, size, theme::TEXT);
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job).wrap().selectable(true));
        }
    }

    if in_code {
        flush_code(ui, &code);
    }
}

fn heading(ui: &mut egui::Ui, text: &str, size: f32) {
    let clean = text.replace("**", "").replace('`', "");
    ui.add(egui::Label::new(RichText::new(clean).size(size).strong().color(theme::TEXT)).wrap());
    ui.add_space(2.0);
}

fn list_item(ui: &mut egui::Ui, marker: &str, text: &str, size: f32) {
    ui.horizontal(|ui| {
        ui.add_space(3.0);
        ui.label(
            RichText::new(marker)
                .size(size - 1.0)
                .monospace()
                .color(theme::ACCENT),
        );
        ui.add_space(2.0);
        let mut job = inline_job(text, size, theme::TEXT);
        job.wrap.max_width = (ui.available_width() - 2.0).max(80.0);
        ui.add(egui::Label::new(job).wrap().selectable(true));
    });
}

fn ordered_marker(line: &str) -> Option<(&str, &str)> {
    let digits = line
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let rest = &line[digits..];
    let rest = rest.strip_prefix(". ")?;
    Some((&line[..=digits], rest))
}

fn flush_code(ui: &mut egui::Ui, lines: &[&str]) {
    if lines.is_empty() {
        return;
    }
    let code = lines.join("\n");
    Frame::new()
        .fill(theme::INK)
        .stroke(Stroke::new(1.0_f32, theme::BORDER_SOFT))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(code.as_str())
                        .monospace()
                        .size(11.5)
                        .color(theme::TEXT),
                )
                .wrap()
                .selectable(true),
            );
        });
    ui.add_space(4.0);
}

fn inline_job(text: &str, size: f32, base: Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut bold = false;
    let mut italic = false;
    let mut code = false;
    let mut start = 0usize;
    let mut index = 0usize;

    while index < text.len() {
        let rest = &text[index..];
        let marker = if code {
            rest.starts_with('`').then_some(("`", 1usize, 1u8))
        } else if rest.starts_with("**") {
            Some(("**", 2, 0))
        } else if rest.starts_with('`') {
            Some(("`", 1, 1))
        } else if rest.starts_with('*') {
            Some(("*", 1, 2))
        } else {
            None
        };

        let Some((needle, length, kind)) = marker else {
            index += rest.chars().next().map(char::len_utf8).unwrap_or(1);
            continue;
        };

        let already_open = match kind {
            0 => bold,
            1 => code,
            _ => italic,
        };
        if !already_open && !rest[length..].contains(needle) {
            index += length;
            continue;
        }

        push_span(
            &mut job,
            &text[start..index],
            size,
            base,
            bold,
            italic,
            code,
        );
        match kind {
            0 => bold = !bold,
            1 => code = !code,
            _ => italic = !italic,
        }
        index += length;
        start = index;
    }

    push_span(&mut job, &text[start..], size, base, bold, italic, code);
    job
}

fn push_span(
    job: &mut LayoutJob,
    text: &str,
    size: f32,
    base: Color32,
    bold: bool,
    italic: bool,
    code: bool,
) {
    if text.is_empty() {
        return;
    }
    let font_id = if code {
        FontId::monospace(size - 0.3)
    } else {
        FontId::proportional(if bold { size + 0.3 } else { size })
    };
    let color = if code {
        theme::BLUE
    } else if bold {
        Color32::from_rgb(247, 248, 251)
    } else {
        base
    };
    job.append(
        text,
        0.0,
        TextFormat {
            font_id,
            color,
            background: if code {
                theme::SURFACE_RAISED
            } else {
                Color32::TRANSPARENT
            },
            italics: italic && !code,
            ..Default::default()
        },
    );
}

fn fit_display(width: u32, height: u32, max_width: f32, max_height: f32) -> Vec2 {
    let width = width.max(1) as f32;
    let height = height.max(1) as f32;
    let scale = (max_width / width).min(max_height / height).min(1.0);
    Vec2::new((width * scale).max(1.0), (height * scale).max(1.0))
}

fn restore_messages(ctx: &egui::Context, session: &StoredSession) -> Vec<Message> {
    let mut messages = Vec::new();
    for (message_index, stored) in session.messages.iter().enumerate() {
        let mut images = Vec::new();
        for (image_index, stored_image) in stored.images.iter().enumerate() {
            let Some(png) = session::load_asset(&session.id, &stored_image.file) else {
                continue;
            };
            let Ok(asset) = ImageAsset::from_png(png) else {
                continue;
            };
            let texture = ctx.load_texture(
                format!(
                    "restore-{}-{}-{}-{}",
                    session.id, message_index, image_index, asset.width
                ),
                egui::ColorImage::from_rgb(
                    [asset.width as usize, asset.height as usize],
                    &asset.rgb,
                ),
                egui::TextureOptions::LINEAR,
            );
            images.push(Attachment { asset, texture });
        }
        messages.push(Message {
            role: stored.role,
            at: stored.at,
            text: stored.text.clone(),
            display: stored.display.clone(),
            images,
        });
    }
    messages
}

fn spawn_hotkey_events(ctx: egui::Context) -> Receiver<GlobalHotKeyEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let receiver = GlobalHotKeyEvent::receiver();
        while let Ok(event) = receiver.recv() {
            if tx.send(event).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    rx
}
