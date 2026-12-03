//! Chinchilla: a clipboard-first screenshot chat.
//!
//! The operating system takes the screenshot (`⌘⌃⇧4`, `Win+Shift+S`, or any
//! Linux tool that copies to the clipboard). This app only reads that image,
//! shows a normal window and talks to a vision model.

mod app;
mod clipboard;
mod config;
mod copilot;
mod hotkey;
mod llm;
mod platform;
mod prompts;
mod session;
mod theme;
mod websearch;
mod x11_pin;

#[cfg(unix)]
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("run");
    match command {
        "run" | "" => {
            x11_pin::maybe_pin(&args);
            run();
        }
        "toggle" => toggle(),
        "_focus" => {
            if let Some(id) = args.get(1).and_then(|arg| arg.parse::<u32>().ok()) {
                let repeat = args
                    .get(2)
                    .and_then(|arg| arg.parse::<u32>().ok())
                    .unwrap_or(1)
                    .clamp(1, 20);
                platform::focus_window_repeated(id, repeat);
            }
        }
        "version" | "--version" | "-V" => {
            println!("chinchilla {}", env!("CARGO_PKG_VERSION"));
        }
        "doctor" => doctor(),
        "config" | "paths" => print_paths(),
        "shortcut" => shortcut(args.get(1).map(String::as_str)),
        "copilot" => copilot_command(
            args.get(1).map(String::as_str),
            args.get(2).map(String::as_str),
        ),
        "help" | "--help" | "-h" => usage(),
        other => {
            eprintln!("chinchilla: unknown command `{other}`");
            usage();
            std::process::exit(2);
        }
    }
}

fn usage() {
    println!(
        "chinchilla {version}
Clipboard-first screenshot chat with a vision model.

Usage:
  chinchilla                 open the window (default)
  chinchilla toggle          show/focus the running window, or start it
  chinchilla doctor          check the configuration and the clipboard
  chinchilla config          print the config, data and state paths
  chinchilla copilot login | status | models | use <model> | logout
                             GitHub Copilot sign-in and model list
  chinchilla shortcut install | status | remove
                             GNOME shortcut for Ctrl+Alt+A
  chinchilla version

Environment:
  OPENAI_API_KEY, ANTHROPIC_API_KEY, OPENROUTER_API_KEY, LLM_API_KEY
  COPILOT_GITHUB_TOKEN, GITHUB_COPILOT_API_TOKEN
  OPENAI_MODEL, ANTHROPIC_MODEL, OPENROUTER_MODEL, COPILOT_MODEL
  LLM_BASE_URL, LLM_MODEL, CHINCHILLA_PROVIDER
  CHINCHILLA_LANGUAGE, CHINCHILLA_LEVEL
  CHINCHILLA_SYSTEM_PROMPT, CHINCHILLA_REASONING_EFFORT
  CHINCHILLA_MAX_SIDE, CHINCHILLA_MAX_TOKENS
  CHINCHILLA_PIN=0 to stay on native Wayland (no automatic XWayland)
  CHINCHILLA_CONFIG_DIR, CHINCHILLA_DATA_DIR, CHINCHILLA_STATE_DIR

The app never captures the screen itself: copy a screenshot to the clipboard
with your desktop's own tool, then press {hotkey}.",
        version = env!("CARGO_PKG_VERSION"),
        hotkey = hotkey::label()
    );
}

fn run() {
    let demo = std::env::var("CHINCHILLA_DEMO").ok();
    let settings_demo = demo
        .as_deref()
        .is_some_and(|mode| mode.starts_with("settings"));
    let (screen_width, screen_height) = platform::screen_size().unwrap_or((1920, 1080));
    let size = if settings_demo {
        match demo.as_deref() {
            Some("settings-actions") => [700.0, 668.0],
            Some("settings-providers") => [700.0, 525.0],
            Some("settings-web") => [560.0, 500.0],
            Some("settings-data") => [560.0, 600.0],
            _ => [560.0, 620.0],
        }
    } else {
        let saved = config::Config::load();
        [
            (saved.panel_width as f32).min(f32::from(screen_width) - 48.0),
            (saved.panel_height as f32).min(f32::from(screen_height) - 84.0),
        ]
    };
    let left = (f32::from(screen_width) - size[0] - 24.0).max(0.0);
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Chinchilla")
            .with_app_id("chinchilla")
            .with_inner_size(size)
            .with_position([left, 60.0])
            .with_min_inner_size([1.0, 1.0])
            .with_decorations(false)
            .with_resizable(true)
            .with_always_on_top(),
        ..Default::default()
    };

    #[cfg(unix)]
    let listener = match platform::ipc::claim() {
        platform::ipc::Claim::Primary(listener) => Some(listener),
        platform::ipc::Claim::AlreadyRunning => {
            println!("Chinchilla is already running; its window was toggled.");
            return;
        }
        platform::ipc::Claim::Disabled(reason) => {
            eprintln!("chinchilla: {reason}");
            None
        }
    };

    let startup_window = platform::active_window();
    let result = eframe::run_native(
        "Chinchilla",
        options,
        Box::new(move |cc| {
            #[allow(unused_mut)]
            let mut app = app::App::new(cc, startup_window);
            #[cfg(unix)]
            if let Some(listener) = listener {
                app.attach_ipc(listener);
            }
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    );

    if let Err(error) = result {
        eprintln!("chinchilla: cannot open the window: {error}");
        std::process::exit(1);
    }
}

fn toggle() {
    #[cfg(unix)]
    {
        if platform::ipc::send_toggle() {
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                eprintln!("chinchilla: cannot find the executable: {error}");
                std::process::exit(1);
            }
        };
        match Command::new(exe)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
        {
            Ok(_) => {}
            Err(error) => {
                eprintln!("chinchilla: cannot start the window: {error}");
                std::process::exit(1);
            }
        }
    }
    #[cfg(not(unix))]
    {
        eprintln!(
            "chinchilla: `toggle` is the Wayland/Linux fallback. Use the global hotkey on this platform."
        );
        std::process::exit(1);
    }
}

fn doctor() {
    let config = config::Config::load();
    let mut ok = true;

    println!("chinchilla {} (rust)", env!("CARGO_PKG_VERSION"));
    println!(
        "platform        {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("config          {}", config::config_path().display());
    println!(
        "                {}",
        if config::config_path().is_file() {
            "present"
        } else {
            "not created yet (defaults from the environment)"
        }
    );
    println!("data            {}", config::data_dir().display());
    println!("sessions        {}", config::sessions_dir().display());
    println!(
        "provider        {} ({})",
        config.provider_label(),
        config.active_provider
    );
    println!("model           {}", or_unset(&config.model()));
    println!("base url        {}", or_unset(&config.base_url()));
    println!("api key         {}", config.key_source().label());

    if let Some(problem) = config.problem() {
        println!("status          needs attention: {problem}");
        ok = false;
    } else {
        println!("status          ready");
    }

    println!(
        "hotkey          {} ({})",
        hotkey::label(),
        if cfg!(target_os = "linux") && platform::is_wayland() {
            if platform::gnome_shortcut_installed() {
                "GNOME shortcut installed"
            } else {
                "Wayland: install the GNOME fallback with `chinchilla shortcut install`"
            }
        } else {
            "native"
        }
    );
    if cfg!(target_os = "linux") {
        println!(
            "gnome shortcut  {}",
            if platform::gnome_shortcut_installed() {
                "installed"
            } else {
                "not installed"
            }
        );
    }

    match clipboard::paste(config.max_side) {
        clipboard::Paste::Image(image) => {
            println!("clipboard       image {}x{}", image.width, image.height);
        }
        clipboard::Paste::Empty => {
            println!("clipboard       no image (copy a screenshot first)");
        }
        clipboard::Paste::Error(error) => {
            println!("clipboard       error: {error}");
            ok = false;
        }
    }

    if cfg!(target_os = "linux") && platform::is_wayland() && platform::is_gnome() {
        println!(
            "wayland         {}",
            if platform::can_install_gnome_shortcut() {
                "GNOME detected: `chinchilla shortcut install` works"
            } else {
                "GNOME detected, but gsettings is unavailable"
            }
        );
    }

    if !ok {
        std::process::exit(1);
    }
}

fn or_unset(value: &str) -> &str {
    if value.trim().is_empty() {
        "(unset)"
    } else {
        value
    }
}

fn print_paths() {
    println!("config   {}", config::config_path().display());
    println!("data     {}", config::data_dir().display());
    println!("sessions {}", config::sessions_dir().display());
    println!("state    {}", config::state_dir().display());
}

fn shortcut(command: Option<&str>) {
    if !cfg!(target_os = "linux") {
        eprintln!("chinchilla: the GNOME shortcut helper only exists on Linux.");
        std::process::exit(1);
    }
    match command {
        Some("install") => match platform::install_gnome_shortcut() {
            Ok(message) => println!("{message}"),
            Err(error) => {
                eprintln!("chinchilla: {error}");
                std::process::exit(1);
            }
        },
        Some("status") => {
            if platform::gnome_shortcut_installed() {
                println!("installed: Ctrl+Alt+A -> chinchilla toggle");
            } else {
                println!("not installed");
            }
        }
        Some("remove") => match platform::remove_gnome_shortcut() {
            Ok(()) => println!("removed"),
            Err(error) => {
                eprintln!("chinchilla: {error}");
                std::process::exit(1);
            }
        },
        _ => {
            eprintln!("usage: chinchilla shortcut install|status|remove");
            std::process::exit(2);
        }
    }
}

fn copilot_command(action: Option<&str>, model: Option<&str>) {
    let action = action.unwrap_or("status");
    let mut config = config::Config::load();
    match action {
        "logout" => {
            config.copilot_github_token.clear();
            config.copilot_login.clear();
            if let Err(error) = config.save() {
                eprintln!("chinchilla: {error}");
                std::process::exit(1);
            }
            println!("signed out of GitHub Copilot");
        }
        "status" => {
            let saved = config.copilot_github_token.clone();
            let login = config.copilot_login.trim().to_string();
            if copilot::github_token(&saved).is_none() {
                println!("github copilot: not signed in");
                println!("run: chinchilla copilot login");
                std::process::exit(1);
            }
            let token = match copilot::access_token(&saved) {
                Ok(token) => token,
                Err(error) => {
                    eprintln!("github copilot: {error}");
                    std::process::exit(1);
                }
            };
            if login.is_empty() {
                println!("github copilot: signed in");
            } else {
                println!("github copilot: signed in as {login}");
            }
            println!("api: {}", token.api);
            let model = config
                .providers
                .get("copilot")
                .map(|provider| provider.model.as_str())
                .unwrap_or("");
            println!("model: {model}");
            println!("use `chinchilla copilot models` to list chat models");
        }
        "models" => {
            let saved = config.copilot_github_token.clone();
            let token = match copilot::access_token(&saved) {
                Ok(token) => token,
                Err(error) => {
                    eprintln!("chinchilla: {error}");
                    std::process::exit(1);
                }
            };
            match copilot::list_models(&token) {
                Ok(models) => {
                    for model in models {
                        println!("{}\t{}", model.id, model.label());
                    }
                }
                Err(error) => {
                    eprintln!("chinchilla: {error}");
                    std::process::exit(1);
                }
            }
        }
        "use" => {
            let Some(model) = model.map(str::trim).filter(|model| !model.is_empty()) else {
                eprintln!("usage: chinchilla copilot use <model>");
                std::process::exit(2);
            };
            config.active_provider = "copilot".into();
            config.providers.entry("copilot".into()).or_default().model = model.into();
            if let Err(error) = config.save() {
                eprintln!("chinchilla: {error}");
                std::process::exit(1);
            }
            println!("GitHub Copilot model set to {model}");
        }
        "login" => {
            let device = match copilot::start_device_flow() {
                Ok(device) => device,
                Err(error) => {
                    eprintln!("chinchilla: {error}");
                    std::process::exit(1);
                }
            };
            println!(
                "Enter code {} at {}",
                device.user_code, device.verification_uri
            );
            let _ = platform::open_url(&device.verification_uri);
            println!("waiting for the GitHub login (Ctrl+C to cancel)…");
            let login = match copilot::wait_for_login(&device) {
                Ok(login) => login,
                Err(error) => {
                    eprintln!("chinchilla: {error}");
                    std::process::exit(1);
                }
            };
            config.active_provider = "copilot".into();
            config.copilot_github_token = login.token;
            config.copilot_login = login.login.clone();
            if let Err(error) = config.save() {
                eprintln!("chinchilla: {error}");
                std::process::exit(1);
            }
            println!("signed in to GitHub Copilot as {}", login.login);
        }
        _ => {
            eprintln!("usage: chinchilla copilot login|status|models|use <model>|logout");
            std::process::exit(2);
        }
    }
}
