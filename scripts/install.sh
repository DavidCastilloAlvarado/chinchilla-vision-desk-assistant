#!/usr/bin/env sh
# Build and install Chinchilla from this checkout.
set -eu

usage() {
    cat <<'EOF'
Usage: ./scripts/install.sh

Detects Ubuntu/Debian, Fedora, Arch, other Linux, or macOS, then builds this
checkout with Cargo and installs the chinchilla command into ~/.cargo/bin
(or $CARGO_HOME/bin). On Windows, run scripts/install.ps1 instead.

It does not install the GNOME keyboard shortcut; run
`chinchilla shortcut install` afterwards on GNOME.
EOF
}

case "${1:-}" in
    -h|--help)
        usage
        exit 0
        ;;
    "")
        ;;
    *)
        printf 'error: unknown option: %s\n\n' "$1" >&2
        usage >&2
        exit 2
        ;;
esac

if [ "$(id -u)" -eq 0 ]; then
    printf '%s\n' 'error: run this script as your normal user, not with sudo/root.' >&2
    exit 1
fi

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$script_dir/.." && pwd)

if [ ! -f "$root/Cargo.toml" ]; then
    printf 'error: %s does not look like the Chinchilla checkout.\n' "$root" >&2
    exit 1
fi

system=$(uname -s)
case "$system" in
    MINGW*|MSYS*|CYGWIN*)
        printf '%s\n' 'error: this is Windows; run the PowerShell installer instead:' >&2
        printf '%s\n' '  powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1' >&2
        exit 1
        ;;
esac

if ! command -v cargo >/dev/null 2>&1; then
    cat >&2 <<'EOF'
error: cargo is not installed.

Install Rust 1.88 or newer from https://rustup.rs, then run this script again:
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
EOF
    exit 1
fi

if ! command -v rustc >/dev/null 2>&1; then
    printf '%s\n' 'error: rustc is not installed; install Rust from https://rustup.rs.' >&2
    exit 1
fi

rust_version=$(rustc --version 2>/dev/null | awk '{print $2}')
rust_major=${rust_version%%.*}
rust_rest=${rust_version#*.}
rust_minor=${rust_rest%%.*}
if [ -z "$rust_version" ] || [ "$rust_major" -lt 1 ] ||
    { [ "$rust_major" -eq 1 ] && [ "$rust_minor" -lt 88 ]; }; then
    printf 'error: Rust 1.88 or newer is required (found %s).\n' "${rust_version:-unknown}" >&2
    printf '%s\n' 'Update with: rustup update stable' >&2
    exit 1
fi

case "$system" in
    Linux)
        linux_id=
        linux_like=
        linux_name=
        if [ -r /etc/os-release ]; then
            linux_id=$(sed -n 's/^ID=//p' /etc/os-release | tr -d '"' | head -n 1)
            linux_like=$(sed -n 's/^ID_LIKE=//p' /etc/os-release | tr -d '"' | head -n 1)
            linux_name=$(sed -n 's/^PRETTY_NAME=//p' /etc/os-release | tr -d '"' | head -n 1)
        fi
        printf 'Detected: %s\n' "${linux_name:-Linux}"
        case " $linux_id $linux_like " in
            *ubuntu*|*debian*)
                if ! command -v pkg-config >/dev/null 2>&1; then
                    cat >&2 <<'EOF'
Ubuntu/Debian build prerequisites:

  sudo apt install build-essential pkg-config \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
    libgl1-mesa-dev libegl1-mesa-dev
EOF
                fi
                ;;
            *fedora*)
                if ! command -v pkg-config >/dev/null 2>&1; then
                    printf '%s\n' 'Fedora build prerequisites:' >&2
                    printf '%s\n' '  sudo dnf install gcc pkgconf-pkg-config libxkbcommon-devel libxkbcommon-x11-devel wayland-devel mesa-libGL-devel mesa-libEGL-devel' >&2
                fi
                ;;
            *arch*)
                if ! command -v pkg-config >/dev/null 2>&1; then
                    printf '%s\n' 'Arch build prerequisites:' >&2
                    printf '%s\n' '  sudo pacman -S base-devel libxkbcommon libxkbcommon-x11 wayland mesa' >&2
                fi
                ;;
            *)
                if ! command -v pkg-config >/dev/null 2>&1; then
                    printf '%s\n' 'note: install the Rust build prerequisites for your distribution (see README Requirements).' >&2
                fi
                ;;
        esac
        ;;
    Darwin)
        if command -v sw_vers >/dev/null 2>&1; then
            printf 'Detected: macOS %s\n' "$(sw_vers -productVersion)"
        else
            printf '%s\n' 'Detected: macOS'
        fi
        if ! xcode-select -p >/dev/null 2>&1; then
            printf '%s\n' 'note: install the Xcode command line tools first: xcode-select --install' >&2
        fi
        ;;
    *)
        printf 'error: unsupported operating system: %s\n' "$system" >&2
        printf '%s\n' 'This script supports Ubuntu/Debian, Fedora, Arch, other Linux, and macOS.' >&2
        printf '%s\n' 'On Windows, use scripts/install.ps1.' >&2
        exit 1
        ;;
esac

printf 'Building and installing from %s\n' "$root"
cargo install --locked --path "$root" --force

if [ -n "${CARGO_INSTALL_ROOT:-}" ]; then
    bin_dir=${CARGO_INSTALL_ROOT%/}/bin
else
    bin_dir=${CARGO_HOME:-"$HOME/.cargo"}/bin
fi
bin="$bin_dir/chinchilla"

if [ ! -x "$bin" ]; then
    printf 'error: cargo finished, but %s was not created.\n' "$bin" >&2
    exit 1
fi

"$bin" version

case ":$PATH:" in
    *":$bin_dir:"*)
        ;;
    *)
        cat >&2 <<EOF

warning: $bin_dir is not on PATH in this shell.
Add it permanently (for bash/zsh):

  echo 'export PATH="$bin_dir:\$PATH"' >> "\$HOME/.profile"
  export PATH="$bin_dir:\$PATH"
EOF
        ;;
esac

resolved=$(command -v chinchilla 2>/dev/null || true)
if [ -n "$resolved" ] && [ "$resolved" != "$bin" ]; then
    printf '\nwarning: chinchilla currently resolves to %s, not %s.\n' "$resolved" "$bin" >&2
    printf '%s\n' 'Put the directory above first in PATH, or remove the older copy.' >&2
fi

cat <<EOF

Installed: $bin

Next steps:
  chinchilla doctor
  chinchilla
  chinchilla shortcut install    # GNOME only; creates Ctrl+Alt+A
EOF
