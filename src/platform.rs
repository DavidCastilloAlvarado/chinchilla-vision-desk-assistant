//! Desktop integration: Wayland detection, the GNOME fallback shortcut and the
//! single-instance socket used by `chinchilla toggle`.

use std::process::Command;

pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// Open a URL in the user's browser. Failure is not fatal: the settings screen
/// always shows the URL and code so they can be copied by hand.
pub fn open_url(url: &str) -> bool {
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url]);
        command
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

/// Size of the primary screen. The panel positions itself against the right
/// edge; on platforms without a cheap synchronous query the caller falls back
/// to a sane 1920-wide layout.
#[cfg(target_os = "linux")]
pub fn screen_size() -> Option<(u16, u16)> {
    use x11rb::connection::Connection;
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?;
    Some((root.width_in_pixels, root.height_in_pixels))
}

/// Global pointer position and primary-button state.
///
/// Used while dragging the frameless panel's resize edges: once the pointer
/// leaves the window, egui no longer receives motion events, so a resize has
/// to keep polling the X server until the button is released.
#[cfg(target_os = "linux")]
pub fn pointer_state() -> Option<(f32, f32, bool)> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt as _;

    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    let pointer = connection.query_pointer(root).ok()?.reply().ok()?;
    Some((
        f32::from(pointer.root_x),
        f32::from(pointer.root_y),
        pointer
            .mask
            .contains(x11rb::protocol::xproto::KeyButMask::BUTTON1),
    ))
}

#[cfg(not(target_os = "linux"))]
pub fn pointer_state() -> Option<(f32, f32, bool)> {
    None
}

#[cfg(not(target_os = "linux"))]
pub fn screen_size() -> Option<(u16, u16)> {
    None
}

/// The XDG autostart entry used by the "Start at login" switch.
#[cfg(target_os = "linux")]
fn autostart_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .map(|home| home.join(".config"))
        })?;
    Some(base.join("autostart").join("chinchilla.desktop"))
}

#[cfg(target_os = "linux")]
pub fn autostart_enabled() -> bool {
    autostart_file().map(|path| path.is_file()).unwrap_or(false)
}

#[cfg(target_os = "linux")]
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let path = autostart_file().ok_or_else(|| "Cannot find the config directory.".to_string())?;
    if !enabled {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Cannot remove {}: {error}", path.display())),
        };
    }
    let exe =
        std::env::current_exe().map_err(|error| format!("Cannot find the executable: {error}"))?;
    let exe = exe.display().to_string();
    if exe.contains('\n') {
        return Err("The executable path contains a newline.".into());
    }
    let escaped = exe.replace('\\', "\\\\").replace('"', "\\\"");
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Chinchilla\nComment=Clipboard screenshot assistant\nExec=\"{escaped}\"\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    );
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
    }
    std::fs::write(&path, entry)
        .map_err(|error| format!("Cannot write {}: {error}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644));
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn autostart_enabled() -> bool {
    false
}

#[cfg(not(target_os = "linux"))]
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if enabled {
        Err("Start at login is not implemented on this platform yet.".into())
    } else {
        Ok(())
    }
}

pub fn desktop() -> String {
    std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
}

pub fn is_gnome() -> bool {
    desktop().to_ascii_lowercase().contains("gnome")
}

pub fn has_gsettings() -> bool {
    Command::new("gsettings")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

/// The Wayland fallback only makes sense on GNOME, which is the desktop this
/// project was originally built for.
pub fn can_install_gnome_shortcut() -> bool {
    cfg!(target_os = "linux") && is_wayland() && is_gnome() && has_gsettings() && !channel_is_snap()
}

fn channel_is_snap() -> bool {
    std::env::var_os("SNAP").is_some()
}

const MEDIA_KEYS: &str = "org.gnome.settings-daemon.plugins.media-keys";
const SLOT: &str = "chinchilla";
const BASE: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/chinchilla/";

fn gsettings(args: &[&str]) -> Result<String, String> {
    let output = Command::new("gsettings")
        .args(args)
        .output()
        .map_err(|error| format!("cannot run gsettings: {error}"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn quoted_paths(raw: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut current = String::new();
    let mut inside = false;
    for character in raw.chars() {
        match character {
            '\'' if inside => {
                paths.push(std::mem::take(&mut current));
                inside = false;
            }
            '\'' => inside = true,
            _ if inside => current.push(character),
            _ => {}
        }
    }
    paths
}

fn binding_paths() -> Result<Vec<String>, String> {
    let raw = gsettings(&["get", MEDIA_KEYS, "custom-keybindings"])?;
    Ok(quoted_paths(&raw))
}

pub fn gnome_shortcut_installed() -> bool {
    if !cfg!(target_os = "linux") || !has_gsettings() {
        return false;
    }
    binding_paths()
        .map(|paths| paths.iter().any(|path| path == BASE))
        .unwrap_or(false)
}

/// Install `Ctrl+Alt+A -> <this binary> toggle` as a GNOME custom keybinding.
pub fn install_gnome_shortcut() -> Result<String, String> {
    if !cfg!(target_os = "linux") {
        return Err("The GNOME shortcut helper only runs on Linux.".into());
    }
    if !is_gnome() {
        return Err("Not running on GNOME.".into());
    }
    if !has_gsettings() {
        return Err("gsettings is not installed.".into());
    }

    let exe =
        std::env::current_exe().map_err(|error| format!("cannot find the executable: {error}"))?;
    let exe = exe.display().to_string();
    if exe.contains('\n') {
        return Err("The executable path contains a newline.".into());
    }
    // GVariant string: the outer quotes are parsed by gsettings, the inner
    // double quotes protect a path with spaces when GIO runs the command.
    let command = format!("\"{exe}\" toggle");
    let mut variant = String::with_capacity(command.len() + 2);
    variant.push('\'');
    for character in command.chars() {
        if character == '\'' || character == '\\' {
            variant.push('\\');
        }
        variant.push(character);
    }
    variant.push('\'');

    let mut paths = binding_paths()?;
    if !paths.iter().any(|path| path == BASE) {
        paths.push(BASE.into());
        let list = format!(
            "[{}]",
            paths
                .iter()
                .map(|path| format!("'{path}'"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        gsettings(&["set", MEDIA_KEYS, "custom-keybindings", &list])?;
    }
    let schema = format!("{MEDIA_KEYS}.custom-keybinding:{BASE}");
    gsettings(&["set", &schema, "name", "'Chinchilla'"])?;
    gsettings(&["set", &schema, "binding", "'<Control><Alt>a'"])?;
    gsettings(&["set", &schema, "command", &variant])?;
    Ok(format!(
        "Ctrl+Alt+A → chinchilla toggle (GNOME custom shortcut, slot {SLOT})"
    ))
}

pub fn remove_gnome_shortcut() -> Result<(), String> {
    if !cfg!(target_os = "linux") || !has_gsettings() {
        return Err("gsettings is not available.".into());
    }
    let paths = binding_paths()?;
    if !paths.iter().any(|path| path == BASE) {
        return Ok(());
    }
    let list = format!(
        "[{}]",
        paths
            .iter()
            .filter(|path| path.as_str() != BASE)
            .map(|path| format!("'{path}'"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    gsettings(&["set", MEDIA_KEYS, "custom-keybindings", &list])?;
    Ok(())
}

/// The X11 window this process currently owns, identified by `_NET_WM_PID`.
#[cfg(target_os = "linux")]
pub fn own_window_id() -> Option<u32> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots[screen].root;
    let atom = |name: &[u8]| {
        connection
            .intern_atom(false, name)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|reply| reply.atom)
    };
    let clients: Vec<u32> = connection
        .get_property(
            false,
            root,
            atom(b"_NET_CLIENT_LIST")?,
            AtomEnum::WINDOW,
            0,
            u32::MAX,
        )
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().map(|values| values.collect()))?;
    let pid_atom = atom(b"_NET_WM_PID")?;
    clients.into_iter().find(|window| {
        connection
            .get_property(false, *window, pid_atom, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| reply.value32().and_then(|mut values| values.next()))
            == Some(std::process::id())
    })
}

#[cfg(not(target_os = "linux"))]
pub fn own_window_id() -> Option<u32> {
    None
}

/// The window EWMH currently reports as active (on XWayland this can be the
/// compositor's focus proxy rather than a real client window).
#[cfg(target_os = "linux")]
pub fn active_window() -> Option<u32> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots[screen].root;
    let atom = connection
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()
        .and_then(|cookie| cookie.reply().ok())?
        .atom;
    connection
        .get_property(false, root, atom, AtomEnum::WINDOW, 0, 1)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().and_then(|mut values| values.next()))
}

#[cfg(not(target_os = "linux"))]
pub fn active_window() -> Option<u32> {
    None
}

/// Keep a single X11 connection alive while repeating the focus request.
#[cfg(target_os = "linux")]
pub fn focus_window_repeated(window: u32, repeat: u32) {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, InputFocus};

    let Ok((connection, _screen)) = x11rb::connect(None) else {
        return;
    };
    for _ in 0..repeat {
        let _ = connection.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME);
        let _ = connection.flush();
        std::thread::sleep(std::time::Duration::from_millis(120));
    }
}

#[cfg(not(target_os = "linux"))]
pub fn focus_window_repeated(_window: u32, _repeat: u32) {}

// ------------------------------------------------------------------ socket

#[cfg(unix)]
pub mod ipc {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    use crate::config;

    pub enum Claim {
        /// This process owns the window; serve `toggle` messages on the socket.
        Primary(UnixListener),
        /// Another instance is already running and has been asked to show.
        AlreadyRunning,
        /// Sockets are unavailable; run without single-instance support.
        Disabled(String),
    }

    pub fn socket_path() -> PathBuf {
        config::state_dir().join("control.sock")
    }

    pub fn claim() -> Claim {
        let path = socket_path();
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                return Claim::Disabled(format!("cannot create {}: {error}", parent.display()));
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        match bind_private(&path) {
            Ok(listener) => Claim::Primary(listener),
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                if send_toggle() {
                    Claim::AlreadyRunning
                } else {
                    // Stale socket from a previous crash.
                    let _ = std::fs::remove_file(&path);
                    match bind_private(&path) {
                        Ok(listener) => Claim::Primary(listener),
                        Err(error) => {
                            Claim::Disabled(format!("cannot bind {}: {error}", path.display()))
                        }
                    }
                }
            }
            Err(error) => Claim::Disabled(format!("cannot bind {}: {error}", path.display())),
        }
    }

    fn bind_private(path: &std::path::Path) -> std::io::Result<UnixListener> {
        let listener = UnixListener::bind(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(listener)
    }

    pub fn serve(listener: UnixListener, on_toggle: impl Fn() + Send + 'static) {
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else {
                    continue;
                };
                let mut buffer = [0u8; 32];
                let _ = stream.read(&mut buffer);
                on_toggle();
                let _ = stream.write_all(b"ok");
            }
        });
    }

    pub fn send_toggle() -> bool {
        let path = socket_path();
        let Ok(mut stream) = UnixStream::connect(&path) else {
            return false;
        };
        stream.write_all(b"toggle").is_ok()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn parses_gsettings_lists() {
        let paths = quoted_paths(
            "['/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/custom0/', \
             '/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/chinchilla/']",
        );
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[1], BASE);
    }

    #[test]
    fn set_commands_parse_on_a_private_backend() {
        // Do not touch the user's real dconf database.
        let command = format!("\"{}\" toggle", "/tmp/with space/chinchilla");
        let variant = format!("'{}'", command.replace('\'', "\\'"));
        let output = std::process::Command::new("gsettings")
            .env("GSETTINGS_BACKEND", "memory")
            .args(["set", "org.gnome.desktop.interface", "font-name", &variant])
            .output();
        let Ok(output) = output else {
            return; // gsettings is optional in test environments
        };
        assert!(
            output.status.success(),
            "gsettings rejected the quoted command: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
