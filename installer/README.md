# chinchilla-vision

Install and launch [Chinchilla](https://github.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant),
a clipboard-first screenshot chat for a vision model.

This is a zero-dependency Node.js bootstrap (Node >= 18). It downloads the
prebuilt binary for your platform from
[GitHub Releases](https://github.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant/releases),
verifies its SHA-256 checksum when the release publishes `SHA256SUMS`, installs
it under `~/.chinchilla/`, and launches the desktop window. Node is only used
to install and launch the standalone Rust binary.

![Chinchilla's panel with a screenshot, three actions, and a translated answer](https://raw.githubusercontent.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant/main/docs/screenshots/panel.png)

## Quick start

```sh
npx chinchilla-vision
```

The default command installs the current release and launches Chinchilla. The
first launch opens the panel, where you choose a provider and model.

```sh
npx chinchilla-vision install          # download the binary only
npx chinchilla-vision run              # launch the installed app
npx chinchilla-vision run --foreground # keep this terminal attached
npx chinchilla-vision toggle           # show/focus the window (Linux/macOS)
npx chinchilla-vision doctor           # configuration and clipboard check
npx chinchilla-vision version          # installer + installed binary versions
npx chinchilla-vision uninstall        # remove ~/.chinchilla only
```

On Linux/GNOME, install the global shortcut once:

```sh
npx chinchilla-vision shortcut install
```

## What it looks like

Actions are editable prompts. The translated answer stays in the same small
panel, and the follow-up box keeps the conversation going without sending you
back to another window.

![Settings: three editable actions with their prompts](https://raw.githubusercontent.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant/main/docs/screenshots/settings-actions.png)

Choose OpenAI, Anthropic, OpenRouter, GitHub Copilot, or a custom
OpenAI-compatible endpoint. The custom endpoint reads `LLM_BASE_URL`,
`LLM_MODEL`, and `LLM_API_KEY` from `.env` or the environment.

![Settings: provider selection and custom endpoint](https://raw.githubusercontent.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant/main/docs/screenshots/settings-providers.png)

## Commands

| Command | What it does |
| --- | --- |
| `setup` (default) | Install the binary and launch Chinchilla |
| `install` | Download and install the binary only |
| `run` | Launch the installed app; `--foreground` keeps the terminal attached |
| `toggle` | Show/focus the running window (Linux/macOS) |
| `doctor` | Proxy to `chinchilla doctor` |
| `config` / `paths` | Proxy to `chinchilla config` |
| `shortcut ...` | Proxy to `chinchilla shortcut` |
| `copilot ...` | Proxy to `chinchilla copilot` |
| `version` | Print installer and binary versions |
| `uninstall` | Remove the managed `~/.chinchilla` directory |

Flags: `--dir <dir>`, `--version <v>`, `--force`, `--foreground`,
`--release-base <url>`.

Environment: `CHINCHILLA_INSTALL_DIR`, `CHINCHILLA_VERSION`,
`CHINCHILLA_RELEASE_BASE`.

## Supported platforms

| Platform | Archive |
| --- | --- |
| Linux x64 | `chinchilla-linux-x86_64.tar.gz` |
| macOS Apple Silicon | `chinchilla-macos-aarch64.tar.gz` |
| macOS Intel | `chinchilla-macos-x86_64.tar.gz` |
| Windows x64 | `chinchilla-windows-x86_64.zip` |

For any other platform, build from source. The Linux archive needs
Ubuntu 22.04-compatible glibc and the runtime packages listed in the main
README. macOS and Windows binaries are unsigned; macOS Gatekeeper may require
allowing the app under **System Settings > Privacy & Security**.

The npm package name is `chinchilla-vision` because `chinchilla` is already
taken on npm. The main repository and binary are still named `chinchilla`.

## Publishing

The package version must match the release tag (`v0.1.4` -> package version
`0.1.4`). Bump `Cargo.toml`, `installer/package.json`, and its
`chinchilla.version` field together; the `release` workflow runs
`installer/scripts/check-version.js` and fails if they disagree.

The `release` workflow publishes this package automatically after it creates
the GitHub Release. It uses npm Trusted Publishing, so configure the publisher
once:

1. On npm, open the package settings and add a trusted publisher:
   - Publisher: **GitHub Actions**
   - Organization or user: `davidcastilloalvarado`
   - Repository: `chinchilla-vision-desk-assistant`
   - Workflow filename: `release.yml`
   - Environment name: `production`
2. In the GitHub repository, create an environment named `production` if it
   does not exist.
3. Run **Actions > release > Run workflow** with the release tag, for example
   `v0.1.4`.

The npm job tests the installer, checks that `Cargo.toml` and
`installer/package.json` match the release, and publishes only if that exact
version is not already on npm. The job uses Node 24 and npm's OIDC exchange; it
does not need an `NPM_TOKEN` secret.

If the npm package does not exist yet, publish it once by hand before
configuring the trusted publisher:

```sh
cd installer
npm publish --access public
```
