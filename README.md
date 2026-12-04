# Chinchilla

A clipboard-first screenshot chat for a vision model. Copy a screenshot with
your operating system's own tool, press **Ctrl+Alt+A**, and ask a question or
pick **Translate**, **Explain**, or **Fix grammar**. The reply streams into a
compact floating panel.

- **No overlay.** The app never draws on top of the screen or asks you to drag a
  selection rectangle.
- **No capture backend.** There is no `grim`/`scrot`/portal/GNOME Shell chain to
  install or debug. The clipboard *is* the capture API.
- **No screen-recording permission on macOS.** The system screenshot tool owns
  the capture; Chinchilla only reads the resulting clipboard image.
- **One small Rust binary** built with [egui](https://github.com/emilk/egui).
  Icons are drawn from shapes and characters, not image assets.

![The panel with a screenshot and answer](docs/screenshots/panel.png)

## Quick start

1. **Install the program.** Pick one:
   - Use the npx installer (Node 18+): `npx chinchilla-vision`. It downloads
     the matching prebuilt binary from its GitHub Release and launches it. See
     [Run with npx](#run-with-npx).
   - [Install a prebuilt release](#install-a-prebuilt-release) if an archive
     exists for your OS and CPU. No Rust toolchain is needed.
   - [Build from source](#build-from-source) if there is no archive for your
     platform.

   In a source checkout, `./scripts/install.sh` (Linux/macOS) or
   `.\scripts\install.ps1` (Windows) performs the build-and-install step for
   you.

   Then check that the command is on your `PATH` (or use
   `npx chinchilla-vision version`):

   ```sh
   chinchilla version
   ```

   If that says `command not found`, see
   [Make `chinchilla` available on your PATH](#make-chinchilla-available-on-your-path).
2. **Configure the provider.** Run `chinchilla` (or
   `npx chinchilla-vision run`), open **Settings**, choose the provider, model
   and key, then press **Save**. For GitHub Copilot, use **Sign in with
   GitHub** instead of a key. A local OpenAI-compatible server needs no key.
   `chinchilla doctor` prints the resolved provider and paths.
3. **Install the desktop shortcut** (Linux/GNOME only, once):

   ```sh
   chinchilla shortcut install
   ```

   With the npx installer, use `npx chinchilla-vision shortcut install`. On
   other desktops, bind `chinchilla toggle` in the keyboard settings.
4. **Take a screenshot** with your desktop tool and choose **Copy**
   (GNOME: `Shift+PrintScreen`, select an area, click the copy button), then
   press **Ctrl+Alt+A**. Click **Translate**, **Explain** or **Fix grammar**,
   or type a question and press **Send**.

The app starts in the top-right corner and remembers its size.

**Ctrl+Alt+A** toggles the panel. It stays above other windows on Windows,
macOS, and X11; on a Wayland desktop with XWayland the Linux build switches to
the XWayland backend automatically (see [Window behaviour](#window-behaviour)).
`Ctrl+W` hides the panel and **Ctrl+Alt+A** brings it back with the
conversation restored. On a Wayland desktop without XWayland, hiding closes the
panel and the shortcut starts it again. `Ctrl+Q` quits. If the panel says a key
is missing, open **Settings** and check the provider, model, base URL, and key.

## How it works

1. Take a screenshot with the OS tool and copy it to the clipboard.
2. Press `Ctrl+Alt+A` (or run `chinchilla toggle`) to show the window.
3. Chinchilla reads the clipboard image, scales its long side to 1400 px, and
   shows a preview.
4. Pick a quick action or type a question. The request streams back token by
   token.
5. The conversation is saved locally. Click the title in the header (or press
   `Ctrl+N` for a new one) to reopen saved sessions.

Chinchilla watches the clipboard while it runs, so a copied screenshot appears
without pressing **Paste**. The newest image replaces the previous one; if the
clipboard becomes empty (for example after the screenshot tool exits), the
selected image stays in the panel. `Ctrl+V` re-reads it on demand.

![Settings, in the same panel instead of a dialog](docs/screenshots/settings.png)

## Requirements

- **Prebuilt release:** no Rust toolchain is needed.
- **Build from source:** Rust **1.88+** (edition 2021).
- **Linux**: Wayland or X11. A working OpenGL/EGL driver and `libxkbcommon`.
  For an X11 session, or a non-x86-64 build, `libxkbcommon-x11` is also needed.
  The Linux x86-64 binary embeds the two keymap libraries used when it switches
  a Wayland session to XWayland. On Debian/Ubuntu:

  ```sh
  sudo apt install libxkbcommon0 libxkbcommon-x11-0 libgl1 libegl1
  ```

  Fedora: `sudo dnf install libxkbcommon libxkbcommon-x11 mesa-libGL mesa-libEGL`.
  Arch: `sudo pacman -S libxkbcommon libxkbcommon-x11 mesa`.

- **macOS 11+** (Apple Silicon or Intel). No extra runtime.
- **Windows 10+** (x64). No extra runtime.

## Install

There are three ways to install Chinchilla: the npx installer, a prebuilt
archive, or a source build. Use a prebuilt archive when one is available for
your OS and CPU; otherwise build from source. Installing means putting the
`chinchilla` binary in a directory on your `PATH`, not just downloading or
building it.

### Run with npx

The repository contains a zero-dependency Node.js installer in
[`installer/`](installer/README.md). It downloads the release archive for the
current platform, verifies the SHA-256 checksum when the release provides
`SHA256SUMS`, installs the binary under `~/.chinchilla`, and launches the
desktop app. Node.js 18 or newer is required; the app itself is still the Rust
binary.

The npm package name is `chinchilla-vision` because the plain `chinchilla` name
is already taken on npm. The `release` workflow publishes it automatically. The
installer downloads the platform archive from the matching GitHub Release, so
that release must exist before `npx` can install a binary.

Once the matching GitHub Release exists:

```sh
npx chinchilla-vision                  # install + launch
npx chinchilla-vision install          # download the binary only
npx chinchilla-vision run              # launch the installed app
npx chinchilla-vision toggle           # show/focus the window (Linux/macOS)
npx chinchilla-vision doctor           # configuration and clipboard check
npx chinchilla-vision shortcut install # GNOME: Ctrl+Alt+A
```

The installer stores its binary in `~/.chinchilla/bin`. It does not modify
shell startup files; use the printed path, or run `npx chinchilla-vision ...`
each time. `npx chinchilla-vision uninstall` removes only `~/.chinchilla` and
keeps settings and chats.

### Install and uninstall scripts

Inside a source checkout:

| System | Install | Uninstall |
| --- | --- | --- |
| Ubuntu / other Linux / macOS | `./scripts/install.sh` | `./scripts/uninstall.sh` |
| Windows | `.\scripts\install.ps1` | `.\scripts\uninstall.ps1` |

The Unix script detects Ubuntu/Debian, Fedora, Arch, other Linux distributions,
and macOS, and prints the matching build packages if `pkg-config` is missing. It
rejects a Windows shell and says to use `install.ps1` instead. The PowerShell
scripts check that they are running on Windows. For a normal Windows install,
use PowerShell rather than Git Bash or WSL.

On Linux or macOS:

```sh
./scripts/install.sh
./scripts/uninstall.sh
```

On Windows, from PowerShell:

```powershell
.\scripts\install.ps1
.\scripts\uninstall.ps1
```

If PowerShell blocks local scripts, run the same scripts with a one-process
execution-policy bypass:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\install.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\uninstall.ps1
```

Both installers check for Rust, build with
`cargo install --locked --path . --force`, verify the installed binary, and
report the `PATH` line to add if the install directory is missing. They do not
create the GNOME keyboard shortcut automatically; on GNOME, run:

```sh
chinchilla shortcut install
```

The uninstallers stop the app, remove the desktop integration (GNOME shortcut
and start-at-login entry on Unix), and remove the installed `chinchilla`
command. Settings, saved chats, and provider credentials are kept by default.
To delete them as well:

```sh
./scripts/uninstall.sh --purge
```

```powershell
.\scripts\uninstall.ps1 -Purge
```

Use `--dry-run` first to see exactly what the uninstaller would remove:

```sh
./scripts/uninstall.sh --dry-run
./scripts/uninstall.sh --purge --dry-run
```

```powershell
.\scripts\uninstall.ps1 -DryRun
.\scripts\uninstall.ps1 -Purge -DryRun
```

The scripts are for a source checkout. A prebuilt release has no `Cargo.toml`
to build from; use the archive commands below instead.

### Build from source

Get the source first:

```sh
git clone https://github.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant.git
cd chinchilla-vision-desk-assistant
```

Building from source needs a C toolchain (`build-essential`/Xcode command line
tools/MSVC Build Tools). On Debian/Ubuntu also install the development headers:

```sh
sudo apt install build-essential pkg-config \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libgl1-mesa-dev libegl1-mesa-dev
```

On Fedora: `sudo dnf install gcc pkgconf-pkg-config libxkbcommon-devel
libxkbcommon-x11-devel wayland-devel mesa-libGL-devel mesa-libEGL-devel`.
On Arch: `sudo pacman -S base-devel libxkbcommon libxkbcommon-x11 wayland mesa`.

On macOS, install the Xcode command line tools once with
`xcode-select --install`. On Windows, install the **Desktop development with
C++** workload from Visual Studio Build Tools and use the default MSVC Rust
toolchain. Then install the binary, which works the same on every platform:

```sh
cargo install --locked --path .
chinchilla version
```

`cargo install` copies the binary to `~/.cargo/bin` (usually already on `PATH`
when Rust was installed with rustup). `cargo build` only writes
`target/release/chinchilla`; it does **not** install the command.
To replace an earlier `cargo install`, add `--force`.

Or build it without installing, and run it from the checkout:

```sh
cargo build --release
./target/release/chinchilla
```

### Install a prebuilt release

Tagged releases are built by `.github/workflows/release.yml` and attached to the
[Releases page](https://github.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant/releases).
Pick the archive that matches the target machine, because a binary built for one
OS/CPU does not run on another:

| Platform | Archive |
| --- | --- |
| Linux x86-64 | `chinchilla-linux-x86_64.tar.gz` |
| macOS Apple Silicon | `chinchilla-macos-aarch64.tar.gz` |
| macOS Intel | `chinchilla-macos-x86_64.tar.gz` |
| Windows x64 | `chinchilla-windows-x86_64.zip` |

If the Releases page does not have an archive yet, build from source with the
steps above. A release is produced from **Actions > release > Run workflow**
with `version: v0.1.4` (or
`gh workflow run release.yml -f version=v0.1.4`). The workflow creates the tag
and also publishes the npm installer for a new package version. It attaches a
`SHA256SUMS` file; to verify a download:

```sh
sha256sum -c SHA256SUMS --ignore-missing   # Linux
shasum -a 256 -c SHA256SUMS                # macOS
```

Linux or macOS:

```sh
tar -xzf chinchilla-linux-x86_64.tar.gz     # use the archive you downloaded
mkdir -p "$HOME/.local/bin"
install -m 755 chinchilla "$HOME/.local/bin/chinchilla"
export PATH="$HOME/.local/bin:$PATH"        # add this to ~/.profile to persist
chinchilla version
```

On Linux, install the runtime packages from [Requirements](#requirements)
before running it.

Windows PowerShell:

```powershell
Expand-Archive chinchilla-windows-x86_64.zip -DestinationPath .
$dest = "$env:LOCALAPPDATA\chinchilla"
New-Item -ItemType Directory -Force $dest | Out-Null
Move-Item .\chinchilla.exe $dest -Force
$env:Path = "$dest;$env:Path"
chinchilla version
```

To keep `chinchilla` available in new terminals, add
`%LOCALAPPDATA%\chinchilla` to your user `Path` in the Windows environment
variables. The release archive is not an installer; it is the binary plus this
README and the license.

The Linux archive targets Ubuntu 22.04-compatible glibc. On an older
distribution, build from source on that machine. A downloaded macOS binary is
unsigned; if Gatekeeper blocks it, allow it in **System Settings > Privacy &
Security**, or remove the quarantine flag with
`xattr -d com.apple.quarantine ./chinchilla` before installing it.

### Make `chinchilla` available on your PATH

The app only responds to `chinchilla` when its directory is on `PATH`. Check:

```sh
command -v chinchilla
chinchilla version
```

If `command -v` prints nothing, the install directory is missing or not on
`PATH`. Add the one you used:

```sh
# if you installed with cargo install
export PATH="$HOME/.cargo/bin:$PATH"

# if you installed a release archive
export PATH="$HOME/.local/bin:$PATH"
```

Put the matching line in `~/.profile` (or `~/.zshrc` for zsh), then open a new
terminal. On Windows, add the folder containing `chinchilla.exe` under
**Settings > System > About > Advanced system settings > Environment
Variables**, then open a new PowerShell.

Running the binary from the checkout with `./target/release/chinchilla` works
without installing, but that path is only valid inside this checkout and is not
the `chinchilla` command.

The commands under [Command line](#command-line) are alternative forms; run one
at a time. They all need the binary on `PATH`.

### First run

```sh
chinchilla doctor     # paths, provider, key source, hotkey, clipboard
chinchilla            # open the panel
```

On GNOME, install the desktop shortcut once with `chinchilla shortcut install`.
After that, take a screenshot, choose **Copy** in the screenshot tool, and
press **Ctrl+Alt+A**.

The first launch with no configuration shows a setup hint. Open **Settings** to
choose a provider, or set the environment variables below. A local
OpenAI-compatible server needs no API key.

## Capturing with your desktop

Use whatever your OS already provides, and choose **Copy** rather than **Save**:

| Platform | Shortcut | Notes |
| --- | --- | --- |
| macOS | `Cmd+Ctrl+Shift+4` | Region to clipboard. `Cmd+Ctrl+Shift+3` is the whole screen. |
| Windows | `Win+Shift+S` | Snipping Tool region capture; the result is copied automatically. |
| GNOME | `Shift+PrintScreen` | Region capture. `PrintScreen` is the whole screen. |
| KDE Plasma | Spectacle shortcut | Capture a region, then click **Copy**. |
| Sway / Hyprland | `grim -g "$(slurp)" - \| wl-copy --type image/png` | Requires `grim`, `slurp`, and `wl-clipboard`. |
| Any X11 desktop | Your screenshot tool | Make sure it puts a PNG on the clipboard, not only a file. |

If a tool only saves a file, copy that file into the clipboard with your
desktop's file manager or `wl-copy --type image/png < shot.png` /
`xclip -selection clipboard -t image/png -i shot.png`.

## Window behaviour

The app is one frameless panel and asks the window manager to keep it above
other windows. It opens 404 px wide and 780 px tall, and you can drag its left,
right or bottom edge (or the bottom-right grip) to resize it; the size is saved
and restored on the next start. `Ctrl+Shift+Arrow keys` also resize it, which is
handy when a compositor does not deliver edge drags. The panel opens at the **top-right** of the
screen, and returns there after hiding. Settings opens as a 560 px window for
most tabs and a 700 px window for Providers and Actions, keeping the right edge
in place.

Native GNOME Wayland has no generic always-on-top protocol for normal windows.
On a Wayland session with XWayland, the Linux x86-64 build therefore restarts
once under the X11 backend (the small keymap libraries are embedded, so no
extra package is needed). The panel then uses normal EWMH above/below states:
it is above other windows, and hiding shrinks it to one pixel below everything
else and returns keyboard focus. The event loop stays alive, so the shortcut
never dies after the first press. On Windows and macOS hiding minimises the
window; on Linux X11 the one-pixel hide above is used. Set `CHINCHILLA_PIN=0`
to stay on native Wayland.

If XWayland is not available, native Wayland cannot pin or unminimise a window;
the X button (and `Ctrl+W`) closes the panel instead. **Ctrl+Alt+A reopens
it**, restores the latest session, and reads the clipboard again.

## The hotkey

On Windows, macOS, and X11, Chinchilla registers the global hotkey
`Ctrl+Alt+A` itself. On Wayland a client cannot register global hotkeys, so use
one of these:

- **GNOME**: install a desktop shortcut that runs `chinchilla toggle`:

  ```sh
  chinchilla shortcut install   # binds <Control><Alt>a
  chinchilla shortcut status
  chinchilla shortcut remove
  ```

  The same actions are in **Settings**.

- **Other Wayland desktops**: bind `chinchilla toggle` in the compositor's
  keyboard settings.

`chinchilla toggle` toggles the running window. If the app is not running it
starts it. On Unix, a second launch detects the first instance over a local
socket instead of opening a duplicate window.

The hotkey is not user-configurable yet; use the compositor binding if you need
a different chord.

## Providers

Pick a provider in **Settings**, or let the environment choose one on first run.

| Provider | Default model | Base URL | Key variable |
| --- | --- | --- | --- |
| `openai` | `gpt-4o-mini` | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| `anthropic` | `claude-sonnet-4-5` | `https://api.anthropic.com` | `ANTHROPIC_API_KEY` |
| `openrouter` | `openai/gpt-4o-mini` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `copilot` | `gpt-4.1` | `https://api.githubcopilot.com` | GitHub sign-in |
| `custom` | `LLM_MODEL` | `LLM_BASE_URL` | `LLM_API_KEY` |

- **Custom** is any OpenAI-compatible endpoint: vLLM, LM Studio, Ollama,
  llama.cpp, LiteLLM, or a gateway. It is selected automatically on first run
  when both `LLM_BASE_URL` and `LLM_MODEL` are set.
- Local endpoints (`localhost`, `127.0.0.1`, `[::1]`, `*.local`) need no key.
- **GitHub Copilot** needs no API key. Open **Settings > Providers**, select
  Copilot and press **Sign in with GitHub**: the app shows a one-time device
  code, opens GitHub in the browser, then exchanges the GitHub login for
  short-lived Copilot API tokens. The same OAuth device flow and request
  headers are used by the Copilot SDK/CLI. A `COPILOT_GITHUB_TOKEN`, `GH_TOKEN`
  or authenticated `gh` CLI is picked up automatically too. The returned OAuth
  token is stored in `config.json` with mode `0600`; it is never shown again.
  The same sign-in works without the window:

  ```sh
  chinchilla copilot login
  chinchilla copilot status
  chinchilla copilot models
  chinchilla copilot use gpt-4.1
  chinchilla copilot logout
  ```

  `models` lists the chat models your Copilot subscription exposes, and `use`
  saves one as the active provider.
- The model must accept images. A text-only model will return an API error.
- Anthropic uses the native Messages API; the other providers, including
  Copilot, use the OpenAI chat-completions API.
- `CHINCHILLA_MAX_TOKENS` only affects Anthropic. OpenAI-compatible requests
  deliberately omit `max_tokens` because newer models and small local servers
  disagree about that field.

Copilot uses the endpoints of the official editor plugins, not a documented
public API, so GitHub can change them. The published Copilot SDK drives a
downloaded Copilot CLI runtime over JSON-RPC; it is not used here because this
provider streams straight into the panel with no extra runtime to install.

### Settings

The **Settings** window has five tabs. **General** holds the shortcut, provider,
model, reasoning effort, target language, default action, start-at-login,
session saving, retention, and a custom system prompt. The custom prompt is
appended to the built-in instructions for every conversation and quick action,
so it is the place for global behavior such as "answer in bullet points" or
"always mention the source". It is empty by default because it is not the
built-in prompt; the built-in identity and screenshot rules stay in the binary
and the field only adds to them. Reasoning effort offers `Default`, `Low`,
`Medium`, `High` and `Xhigh`; it is sent as `reasoning_effort` to OpenAI-compatible
providers and as an instruction to Anthropic. If a Copilot model refuses the
requested effort, the reply is retried once without it. **Actions** lets you
edit the title and prompt of each quick action; titles are limited to 18
characters, and **Reset to default** restores one action or all three.
**Providers**
uses the wide 700 px layout for the five provider cards, the active endpoint, and
whether it is ready; Copilot gets a device sign-in block instead of a key field.
When Copilot is signed in, its MODEL row becomes a list of the chat models the
subscription offers; choose one from the list and press Save. The same list is
available from the **Model** row on General, so either screen can change it.
**Web** controls whether the agent may call the web search
tool for the current conversation. Web search is a tool the model can invoke
while answering, not a separate search window, and every new conversation starts
with it off. **Data** holds the image limit, answer-token limit, session folder,
and the clear-conversation action.

Web search runs the same stdio MCP server as the original build
(`npx -y dsh-google-chrome-search mcp`). It needs Node with `npx` and a local
Chrome/Chromium; the first search downloads the server package, then every
answer can use its `search`, `fetch` and `search_and_fetch` tools. The agent
gets at most six tool calls and 150 seconds per turn, and the answer lists the
pages it opened. Override the launch details with `WEBSEARCH_MCP_COMMAND`,
`WEBSEARCH_MCP_ARGS`, `CHROME_PATH` or `GSEARCH_PROFILE`; if Node or Chrome is
missing, the panel says web search is unavailable and answers without it.

![Settings: providers](docs/screenshots/settings-providers.png)

![Settings: GitHub Copilot](docs/screenshots/settings-copilot.png)

![Choosing a Copilot model](docs/screenshots/settings-copilot-models.png)

![Settings: actions](docs/screenshots/settings-actions.png)

A saved key is stored in `config.json` with mode `0600` on Unix. If you would
rather keep secrets out of the file, leave the key field empty and use an
environment variable; the app shows which source it is using.

Default paths:

| Platform | Config | Data (chat history) | State (socket) |
| --- | --- | --- | --- |
| Linux | `~/.config/chinchilla/config.json` | `~/.local/share/chinchilla` | `~/.local/state/chinchilla` |
| macOS | `~/Library/Application Support/chinchilla/config.json` | `~/Library/Application Support/chinchilla` | `~/Library/Application Support/chinchilla` |
| Windows | `%APPDATA%\chinchilla\config.json` | `%APPDATA%\chinchilla` | `%APPDATA%\chinchilla` |

Override them with absolute paths in `CHINCHILLA_CONFIG_DIR`,
`CHINCHILLA_DATA_DIR`, and `CHINCHILLA_STATE_DIR` (`~` is not expanded).

### Environment variables

Real environment variables win over `.env` files. `.env` is read from the config
directory and then from the current working directory. The saved `config.json`
wins for fields it contains; the environment is used for first-run defaults and
for keys that were not saved.

| Variable | Meaning |
| --- | --- |
| `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, `LLM_API_KEY` | API keys |
| `COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN`, `GITHUB_COPILOT_API_TOKEN` | GitHub / Copilot credentials for the Copilot provider |
| `OPENAI_MODEL`, `ANTHROPIC_MODEL`, `OPENROUTER_MODEL`, `COPILOT_MODEL`, `LLM_MODEL` | Model names |
| `LLM_BASE_URL` | Base URL for the custom provider |
| `COPILOT_API_URL` | Override the Copilot API base URL (enterprise or proxy) |
| `CHINCHILLA_PROVIDER` | `openai`, `anthropic`, `openrouter`, `copilot`, or `custom` |
| `CHINCHILLA_LANGUAGE` | Answer language (default `Spanish`) |
| `CHINCHILLA_LEVEL` | Explain level (default `B1`) |
| `CHINCHILLA_MAX_SIDE` | Longest image side in pixels, 320–4096 (default `1400`) |
| `CHINCHILLA_MAX_TOKENS` | Anthropic output limit, 256–131072 (default `4096`) |
| `CHINCHILLA_PIN` | Set `0` to disable the automatic XWayland switch on Wayland |
| `CHINCHILLA_CONFIG_DIR`, `CHINCHILLA_DATA_DIR`, `CHINCHILLA_STATE_DIR` | Path overrides |

See [`.env.example`](.env.example) for a copy-ready template. Never commit a real
`.env`.

## Command line

```text
chinchilla                 open the window (default)
chinchilla toggle          show/focus the running window, or start it
chinchilla doctor          check configuration, hotkey, and clipboard
chinchilla config          print config, data, and state paths
chinchilla copilot         login | status | models | use <model> | logout
chinchilla shortcut install | status | remove
                           GNOME Wayland fallback shortcut (Ctrl+Alt+A)
chinchilla version
```

Run one form at a time. In the Copilot line, `|` means "one of these
subcommands", not a shell pipe.

`doctor` is the first thing to run when something does not work. It prints the
resolved paths, provider, model, key source, hotkey status, and whether the
clipboard currently holds an image.

`chinchilla copilot login` runs the GitHub device flow in the terminal and
prints the one-time code; the other subcommands inspect the saved login, list
chat models, choose a model, or sign out. Run it before opening the window, or
restart the panel afterwards, so the saved login is loaded.

## Data and privacy

Chats live under the data directory:

```text
sessions/<id>/session.json
sessions/<id>/assets/<content-hash>.png
```

Images are normalized to PNG and content-addressed, so saving the same screenshot
twice in one chat does not duplicate it. Directories are created `0700` and
files `0600` on Unix. Nothing is sent anywhere except the provider endpoint you configure; there
is no telemetry, analytics, or bundled search service.

**New chat** archives the current conversation and starts a fresh one. **Clear
conversation** deletes the current chat after a confirmation. Click the title
in the header to reopen or delete saved sessions. Delete the data directory to
remove everything.

## Troubleshooting

**`chinchilla: command not found`**
The binary is not installed in a directory on your `PATH`. See
[Make `chinchilla` available on your PATH](#make-chinchilla-available-on-your-path).
`cargo build` is not an install; either run `cargo install --locked --path .`
or use the full path `./target/release/chinchilla`.

**`Library libxkbcommon-x11.so could not be loaded` (X11)**
Install the X11 variant of libxkbcommon (`libxkbcommon-x11-0` on Debian/Ubuntu,
`libxkbcommon-x11` on Fedora) or run the app under Wayland.

**Blank or black window / GL errors**
Update Mesa or your GPU driver. As a quick check, force software rendering:

```sh
LIBGL_ALWAYS_SOFTWARE=1 chinchilla
```

**The hotkey does nothing on Wayland**
This is expected: Wayland does not allow global hotkeys. Install the GNOME
shortcut or bind `chinchilla toggle` in your compositor. `chinchilla doctor`
shows whether the GNOME shortcut is registered.

**“There is no image on the clipboard”**
The screenshot tool probably saved a file instead of copying it. Use the tool's
**Copy** action, or copy the file as an image. Check with `chinchilla doctor`.

**The clipboard image is not visible under Wayland**
Chinchilla reads the clipboard through the `wlr-data-control` protocol. GNOME,
KDE, and wlroots compositors support it; a few minimal compositors do not. Try
the X11 session, or copy the image with `wl-copy --type image/png < shot.png`.

**“Cannot reach GitHub” or certificate errors behind a corporate proxy**
Networks that inspect TLS re-sign traffic with their own root certificate.
Chinchilla trusts the operating system's certificate store (macOS Keychain,
Windows certificate store, `/etc/ssl/certs` on Linux) in addition to its bundled
roots, so install the organization's root CA in the system store. An
`UnknownIssuer` error means that root is missing there.

**401, 403, or “model not found”**
Run `chinchilla doctor`, then check the provider, model, base URL, and key in
**Settings**. For OpenAI-compatible servers the base URL usually ends in `/v1`.
For Anthropic the base URL is the host only (`https://api.anthropic.com`); the
app appends `/v1/messages`.

**The model answers without looking at the image**
Use a vision-capable model. The request includes the image as a PNG data URL
(OpenAI-compatible) or an Anthropic image block; a text-only model may ignore it
or reject the request.

**macOS blocks the hotkey**
Allow the app under **System Settings → Privacy & Security → Accessibility**, or
bind `chinchilla toggle` with Shortcuts/Automator instead.

**Windows SmartScreen warns about an unsigned binary**
The release binary is not code-signed. Use **More info → Run anyway**, or build
it yourself with `cargo build --release`.

## Development

```sh
cargo fmt
cargo clippy --all-targets
cargo test
cargo build --release
npm test --prefix installer
```

The code is deliberately split by responsibility:

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | CLI, window options, single-instance startup, `doctor` |
| `src/app.rs` | egui UI, actions, streaming state, sessions, shortcuts |
| `src/config.rs` | providers, environment and `.env`, paths, config file |
| `src/clipboard.rs` | clipboard image read, scaling, PNG encoding, textures |
| `src/llm.rs` | request bodies, streaming SSE, cancellation |
| `src/session.rs` | chat files and content-addressed image assets |
| `src/hotkey.rs` | native global hotkey |
| `src/platform.rs` | Wayland/GNOME shortcut helpers and Unix IPC |
| `src/x11_pin.rs` | one-time XWayland switch on Wayland sessions (embedded libs) |
| `src/prompts.rs` | system prompt and the three quick actions |
| `src/theme.rs` | colors, frames, buttons, fonts |

For UI work there is a screenshot mode:

```sh
LIBGL_ALWAYS_SOFTWARE=1 EFRAME_SCREENSHOT_TO=/tmp/ui.png \
  cargo run --features screenshot
```

Set `CHINCHILLA_DEMO=1` for a sample conversation, `CHINCHILLA_DEMO=settings`
to open Settings, or `CHINCHILLA_DEMO=history` for the Sessions window. Demo mode
never writes sessions. Use `CHINCHILLA_CONFIG_DIR` and `CHINCHILLA_DATA_DIR` to
keep test runs away from your real chats.

The release profile uses `opt-level = "z"`, LTO, one codegen unit, and strips
symbols. There are no icon assets: the chinchilla mark and clipboard glyph are
painted from circles, rectangles, and paths.

## License

MIT. See [LICENSE](LICENSE).
