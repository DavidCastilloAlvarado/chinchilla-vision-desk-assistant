//! Linux-only XWayland pin.
//!
//! GNOME Wayland does not implement a generic "always on top" request for
//! native Wayland clients. XWayland windows, however, use normal EWMH, where
//! `_NET_WM_STATE_ABOVE` is honoured. When the desktop is a Wayland session
//! with XWayland available, restart the UI once under the X11 backend. The
//! small keymap libraries winit needs for X11 are embedded in the binary so
//! this does not require a package the user may not have.

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod imp {
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const LIBXKBCOMMON_X11: &[u8] = include_bytes!("../vendor/linux-x86_64/libxkbcommon-x11.so.0");
    const LIBXCB_XKB: &[u8] = include_bytes!("../vendor/linux-x86_64/libxcb-xkb.so.1");

    pub fn maybe_pin(args: &[String]) {
        if std::env::var_os("CHINCHILLA_X11_CHILD").is_some() {
            return;
        }
        if std::env::var("CHINCHILLA_PIN").ok().as_deref() == Some("0") {
            return;
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_none() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        if !x11_socket_available() {
            return;
        }
        if std::env::var("XDG_SESSION_TYPE").ok().as_deref() != Some("wayland") {
            return;
        }

        let directory = crate::config::data_dir().join("x11");
        if write_library(&directory, "libxkbcommon-x11.so.0", LIBXKBCOMMON_X11).is_err()
            || write_library(&directory, "libxcb-xkb.so.1", LIBXCB_XKB).is_err()
        {
            return;
        }
        let Ok(executable) = std::env::current_exe() else {
            return;
        };

        let mut search = vec![directory.clone()];
        if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH") {
            search.extend(std::env::split_paths(&existing));
        }
        let Ok(search) = std::env::join_paths(search) else {
            return;
        };

        let mut command = Command::new(executable);
        command
            .args(args)
            .env("LD_LIBRARY_PATH", search)
            .env("CHINCHILLA_X11_CHILD", "1")
            // The GNOME custom shortcut remains the global hotkey; avoiding a
            // second X11 grab prevents a double toggle.
            .env_remove("WAYLAND_DISPLAY");

        let error = command.exec();
        eprintln!("chinchilla: XWayland unavailable ({error}); using Wayland");
    }

    fn write_library(directory: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
        std::fs::create_dir_all(directory)?;
        let _ = std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700));
        let path: PathBuf = directory.join(name);
        std::fs::write(&path, bytes)?;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        Ok(())
    }

    fn x11_socket_available() -> bool {
        let Ok(display) = std::env::var("DISPLAY") else {
            return false;
        };
        let Some(rest) = display.strip_prefix(':') else {
            return false;
        };
        let number = rest.split('.').next().unwrap_or_default();
        !number.is_empty() && Path::new(&format!("/tmp/.X11-unix/X{number}")).exists()
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
mod imp {
    pub fn maybe_pin(_args: &[String]) {}
}

pub use imp::maybe_pin;
