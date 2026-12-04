#!/usr/bin/env sh
# Remove the Chinchilla application, shortcut, and startup entry.
set -eu

usage() {
    cat <<'EOF'
Usage: ./scripts/uninstall.sh [--purge] [--dry-run]

Linux and macOS only. Stops Chinchilla, removes the GNOME shortcut and
start-at-login entry, then removes the installed chinchilla command. Settings,
saved chats, and provider credentials are kept unless --purge is given.

On Windows, run scripts/uninstall.ps1 instead.

  --purge    also delete settings, saved sessions, and credentials
  --dry-run  print what would be removed without changing anything
EOF
}

purge=0
dry_run=0
for argument in "$@"; do
    case "$argument" in
        --purge) purge=1 ;;
        --dry-run) dry_run=1 ;;
        -h|--help) usage; exit 0 ;;
        *)
            printf 'error: unknown option: %s\n\n' "$argument" >&2
            usage >&2
            exit 2
            ;;
    esac
done

run() {
    if [ "$dry_run" -eq 1 ]; then
        printf 'would run: %s\n' "$*"
    else
        "$@"
    fi
}

script_dir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
root=$(CDPATH= cd -- "$script_dir/.." && pwd)

system=$(uname -s)
case "$system" in
    Linux|Darwin)
        ;;
    MINGW*|MSYS*|CYGWIN*)
        printf '%s\n' 'error: this is Windows; run the PowerShell uninstaller instead:' >&2
        printf '%s\n' '  powershell -ExecutionPolicy Bypass -File .\scripts\uninstall.ps1' >&2
        exit 1
        ;;
    *)
        printf 'error: unsupported operating system: %s\n' "$system" >&2
        printf '%s\n' 'This script supports Linux and macOS. On Windows, use scripts/uninstall.ps1.' >&2
        exit 1
        ;;
esac

find_binary() {
    if command -v chinchilla >/dev/null 2>&1; then
        command -v chinchilla
        return 0
    fi
    for candidate in \
        "${CARGO_HOME:-$HOME/.cargo}/bin/chinchilla" \
        "$HOME/.local/bin/chinchilla" \
        "$root/target/release/chinchilla"
    do
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    if [ -n "${CARGO_INSTALL_ROOT:-}" ]; then
        candidate="${CARGO_INSTALL_ROOT%/}/bin/chinchilla"
        if [ -x "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    fi
    return 1
}

existing_binary=$(find_binary || true)

# Read the real data paths before removing the binary. This respects the app's
# own path rules, including macOS Application Support locations.
config_path=
data_path=
state_path=
if [ "$purge" -eq 1 ] && [ -n "$existing_binary" ]; then
    config_output=$("$existing_binary" config 2>/dev/null || true)
    config_path=$(printf '%s\n' "$config_output" | sed -n 's/^config[[:space:]]*//p' | head -n 1)
    data_path=$(printf '%s\n' "$config_output" | sed -n 's/^data[[:space:]]*//p' | head -n 1)
    state_path=$(printf '%s\n' "$config_output" | sed -n 's/^state[[:space:]]*//p' | head -n 1)
fi

if [ "$dry_run" -eq 0 ] && command -v pkill >/dev/null 2>&1; then
    pkill -x chinchilla 2>/dev/null || true
elif [ "$dry_run" -eq 1 ]; then
    printf '%s\n' 'would stop: running chinchilla processes'
fi

if [ -n "$existing_binary" ]; then
    if [ "$dry_run" -eq 1 ]; then
        printf 'would run: %s shortcut remove\n' "$existing_binary"
    elif "$existing_binary" shortcut remove >/dev/null 2>&1; then
        printf '%s\n' 'Removed the GNOME shortcut.'
    else
        printf '%s\n' 'Note: no GNOME shortcut was removed (not installed, or gsettings is unavailable).'
    fi
else
    printf '%s\n' 'Note: chinchilla was not found; the GNOME shortcut could not be removed automatically.'
    printf '%s\n' '      Delete Chinchilla under Settings > Keyboard > Keyboard Shortcuts > Custom if it remains.'
fi

if command -v cargo >/dev/null 2>&1; then
    if [ "$dry_run" -eq 1 ]; then
        printf '%s\n' 'would run: cargo uninstall chinchilla'
    elif cargo uninstall chinchilla >/dev/null 2>&1; then
        printf '%s\n' 'Removed the Cargo installation.'
    else
        printf '%s\n' 'No Cargo installation of chinchilla was present.'
    fi
fi

for binary in \
    "${CARGO_HOME:-$HOME/.cargo}/bin/chinchilla" \
    "$HOME/.local/bin/chinchilla"
do
    if [ -f "$binary" ]; then
        if [ "$dry_run" -eq 1 ]; then
            printf 'would remove: %s\n' "$binary"
        else
            printf 'Removing %s\n' "$binary"
        fi
        run rm -f -- "$binary"
    fi
done

if [ -n "${CARGO_INSTALL_ROOT:-}" ]; then
    binary="${CARGO_INSTALL_ROOT%/}/bin/chinchilla"
    if [ -f "$binary" ]; then
        printf 'Removing %s\n' "$binary"
        run rm -f -- "$binary"
    fi
fi

autostart="${XDG_CONFIG_HOME:-$HOME/.config}/autostart/chinchilla.desktop"
if [ -f "$autostart" ]; then
    printf 'Removing %s\n' "$autostart"
    run rm -f -- "$autostart"
fi

if [ "$purge" -eq 1 ]; then
    if [ -z "$config_path$data_path$state_path" ]; then
        case "$(uname -s)" in
            Darwin)
                config_path="$HOME/Library/Application Support/chinchilla"
                data_path="$HOME/Library/Application Support/chinchilla"
                state_path=
                ;;
            *)
                config_path="${XDG_CONFIG_HOME:-$HOME/.config}/chinchilla"
                data_path="${XDG_DATA_HOME:-$HOME/.local/share}/chinchilla"
                state_path="${XDG_STATE_HOME:-$HOME/.local/state}/chinchilla"
                ;;
        esac
    fi

    printf '\nDeleting application data (this cannot be undone):\n'
    for path in "$config_path" "$data_path" "$state_path"; do
        case "$path" in
            ""|"/"|"$HOME"|"$HOME/")
                continue
                ;;
            */chinchilla|*/chinchilla/*)
                printf '  %s\n' "$path"
                run rm -rf -- "$path"
                ;;
            *)
                printf '  skipped unexpected path: %s\n' "$path" >&2
                ;;
        esac
    done
else
    printf '\nSettings, saved chats, and credentials were kept.\n'
    printf '%s\n' 'Run again with --purge to delete them.'
fi

if [ "$dry_run" -eq 0 ]; then
    remaining=$(command -v chinchilla 2>/dev/null || true)
    if [ -n "$remaining" ]; then
        printf '\nwarning: another chinchilla is still on PATH at %s\n' "$remaining" >&2
        printf '%s\n' 'Remove that file manually if it is the same application.' >&2
    fi
fi

if [ "$dry_run" -eq 1 ]; then
    printf '\nDry run complete; nothing was changed.\n'
else
    printf '\nUninstalled Chinchilla.\n'
fi
