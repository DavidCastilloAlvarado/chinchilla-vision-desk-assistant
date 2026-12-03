//! Global hotkey registration.
//!
//! Windows, macOS and X11 support system-wide key grabs. Wayland deliberately
//! does not, so on Wayland the app uses a desktop shortcut that runs
//! `chinchilla toggle` instead (see [`crate::platform`]).

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::GlobalHotKeyManager;

pub struct Hotkey {
    pub _manager: Option<GlobalHotKeyManager>,
    pub id: Option<u32>,
    pub native: bool,
    pub message: String,
}

impl Hotkey {
    pub fn register() -> Self {
        if std::env::var("CHINCHILLA_NATIVE_HOTKEY").ok().as_deref() == Some("0") {
            return Self {
                _manager: None,
                id: None,
                native: false,
                message: "GNOME shortcut: Ctrl+Alt+A opens this window.".into(),
            };
        }
        if cfg!(target_os = "linux") && crate::platform::is_wayland() {
            return Self {
                _manager: None,
                id: None,
                native: false,
                message: "Wayland: use a desktop shortcut for `chinchilla toggle`.".into(),
            };
        }
        // A GNOME custom shortcut and a native X11 grab would both fire, so
        // the desktop owns the chord whenever its shortcut is installed.
        if crate::platform::gnome_shortcut_installed() {
            return Self {
                _manager: None,
                id: None,
                native: false,
                message: "GNOME shortcut: Ctrl+Alt+A opens this window.".into(),
            };
        }

        let manager = match GlobalHotKeyManager::new() {
            Ok(manager) => manager,
            Err(error) => {
                return Self {
                    _manager: None,
                    id: None,
                    native: false,
                    message: format!("Global hotkey unavailable: {error}"),
                }
            }
        };
        let hotkey = HotKey::new(Some(modifiers()), Code::KeyA);
        let id = hotkey.id();
        match manager.register(hotkey) {
            Ok(()) => Self {
                _manager: Some(manager),
                id: Some(id),
                native: true,
                message: format!("{} opens this window from anywhere.", label()),
            },
            Err(error) => Self {
                _manager: Some(manager),
                id: None,
                native: false,
                message: format!("Global hotkey unavailable: {error}"),
            },
        }
    }
}

fn modifiers() -> Modifiers {
    Modifiers::CONTROL | Modifiers::ALT
}

pub fn label() -> &'static str {
    // Readable on every platform; on macOS this is Control+Option+A.
    "Ctrl+Alt+A"
}

/// The screenshot chord of the operating system, shown in the empty state.
pub fn screenshot_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd+Ctrl+Shift+4, select an area."
    } else if cfg!(target_os = "windows") {
        "Win+Shift+S, select an area."
    } else {
        "PrintScreen (or your screenshot tool), then Copy."
    }
}
