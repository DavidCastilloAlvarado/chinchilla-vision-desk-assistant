#!/usr/bin/env node
// chinchilla-vision - install and launch Chinchilla from GitHub Releases.
'use strict';

const fs = require('node:fs');

const ui = require('../lib/ui');
const inst = require('../lib/install');
const { pathsFor } = require('../lib/paths');
const pkg = require('../package.json');

const HELP = `
chinchilla-vision - install and launch Chinchilla

Usage:
  npx chinchilla-vision                  install and launch
  npx chinchilla-vision install          install the binary only
  npx chinchilla-vision run              launch the desktop app
  npx chinchilla-vision run --foreground keep this terminal attached
  npx chinchilla-vision toggle           show/focus the running window (Linux/macOS)
  npx chinchilla-vision doctor           check configuration and clipboard
  npx chinchilla-vision config           print config, data and state paths
  npx chinchilla-vision shortcut ...     install/status/remove the GNOME shortcut
  npx chinchilla-vision copilot ...      GitHub Copilot sign-in and models
  npx chinchilla-vision version          show installer and binary versions
  npx chinchilla-vision uninstall        remove the managed binary

Flags:
  --dir <dir>              install root (default: ~/.chinchilla)
  --version <v>            release version to install (default: pinned in package.json)
  --force                  reinstall even when the version is already installed
  --foreground             with run: keep the terminal attached
  --release-base <url>     alternate release download base (self-hosted)
  -v, --version-flag       show installer + installed binary versions
  -h, --help               show this help

Environment:
  CHINCHILLA_INSTALL_DIR   install root override
  CHINCHILLA_VERSION       release version override
  CHINCHILLA_RELEASE_BASE  release download base override
`;

function parseArgs(argv) {
  const flags = { args: [] };
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    const next = () => {
      const value = argv[++index];
      if (value === undefined) throw new Error(`flag ${argument} needs a value`);
      return value;
    };
    switch (argument) {
      case '-h':
      case '--help':
        flags.help = true;
        break;
      case '-v':
      case '--version-flag':
        flags.versionFlag = true;
        break;
      case '--dir':
        flags.dir = next();
        break;
      case '--version':
        flags.version = next();
        break;
      case '--force':
        flags.force = true;
        break;
      case '--foreground':
        flags.foreground = true;
        break;
      case '--release-base':
        flags.releaseBase = next();
        break;
      default:
        if (argument.startsWith('--version=')) flags.version = argument.slice('--version='.length);
        else if (argument.startsWith('-') && argument.length > 1) {
          throw new Error(`unknown flag: ${argument} (see --help)`);
        } else flags.args.push(argument);
    }
  }
  flags.command = flags.args[0] || 'setup';
  return flags;
}

function printVersion(paths) {
  console.log(`chinchilla-vision ${inst.installerVersion()} (installer)`);
  const installed = inst.installedVersion(paths);
  console.log(
    installed
      ? `chinchilla ${installed} (installed at ${paths.bin})`
      : 'chinchilla is not installed yet'
  );
}

async function main() {
  const flags = parseArgs(process.argv.slice(2));
  if (flags.releaseBase) process.env.CHINCHILLA_RELEASE_BASE = flags.releaseBase;
  const paths = pathsFor(flags.dir);

  if (flags.help) {
    console.log(HELP);
    return;
  }
  if (flags.versionFlag) {
    printVersion(paths);
    return;
  }

  const command = flags.command;
  const rest = flags.args.slice(1);
  const installOptions = { version: flags.version, force: flags.force, root: flags.dir };

  switch (command) {
    case 'version':
      printVersion(paths);
      return;

    case 'install': {
      await inst.installBinary(installOptions);
      return;
    }

    case 'setup': {
      const result = await inst.installBinary(installOptions);
      const launched = inst.launch(result.paths, {
        args: process.platform === 'win32' ? [] : ['toggle'],
      });
      ui.ok(
        launched
          ? `Chinchilla started (pid ${launched}); press Ctrl+Alt+A to toggle.`
          : 'Chinchilla is running; press Ctrl+Alt+A to toggle.'
      );
      return;
    }

    case 'run': {
      const installed = await inst.ensureInstalled(installOptions);
      const launched = inst.launch(installed, { foreground: flags.foreground, args: [] });
      if (!flags.foreground) ui.ok(`Chinchilla started${launched ? ` (pid ${launched})` : ''}.`);
      return;
    }

    case 'toggle': {
      if (process.platform === 'win32') {
        throw new Error('toggle is not available on Windows; use `run` or the Ctrl+Alt+A hotkey.');
      }
      const installed = await inst.ensureInstalled(installOptions);
      inst.runBinary(installed, ['toggle']);
      return;
    }

    case 'doctor':
    case 'config':
    case 'paths':
    case 'shortcut':
    case 'copilot': {
      const installed = await inst.ensureInstalled(installOptions);
      inst.runBinary(installed, [command, ...rest]);
      return;
    }

    case 'uninstall': {
      if (!fs.existsSync(paths.root)) {
        ui.info(`nothing to remove at ${paths.root}`);
        return;
      }
      inst.uninstallManaged(paths);
      ui.ok(`removed ${paths.root}`);
      return;
    }

    default:
      throw new Error(`unknown command: ${command} (see --help)`);
  }
}

main().catch((error) => {
  ui.fail(error.message);
  process.exitCode = 1;
});
