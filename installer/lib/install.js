// Install the managed binary, launch it, and proxy commands to it.
'use strict';

const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn, spawnSync } = require('node:child_process');

const { target } = require('./platform');
const { pathsFor } = require('./paths');
const dl = require('./download');
const ui = require('./ui');
const pkg = require('../package.json');

function installedVersion(paths) {
  try {
    return JSON.parse(fs.readFileSync(paths.versionFile, 'utf8')).version || null;
  } catch {
    return null;
  }
}

function printPathHint(paths) {
  const parts = (process.env.PATH || '').split(path.delimiter);
  if (parts.includes(paths.binDir)) return;
  const pathVariable = process.platform === 'win32' ? '%PATH%' : '$PATH';
  ui.info(`add to PATH: ${ui.c.cyan(`${paths.binDir}${path.delimiter}${pathVariable}`)}`);
  ui.info(`or run directly: ${ui.c.cyan(paths.bin)}`);
}

async function installBinary({ version, force = false, root } = {}) {
  const paths = pathsFor(root);
  const wanted = dl.resolveVersion(version);
  const installed = installedVersion(paths);

  if (!force && installed === wanted && fs.existsSync(paths.bin)) {
    ui.ok(`Chinchilla ${ui.c.bold(wanted)} is already installed at ${paths.bin}`);
    return { version: wanted, installed: false, paths };
  }

  const entry = target();
  const url = dl.assetUrl(wanted, entry);
  fs.mkdirSync(paths.downloads, { recursive: true });
  const archive = path.join(paths.downloads, entry.asset);

  const progress = ui.spinner(`downloading Chinchilla ${wanted} (${entry.os})`);
  let previous = -1;
  try {
    await dl.download(url, archive, (done, total) => {
      const percent = Math.floor((done / total) * 100);
      if (percent !== previous) {
        previous = percent;
        progress.set(`downloading Chinchilla ${wanted} (${entry.os}) - ${percent}%`);
      }
    });
  } catch (error) {
    progress.stop();
    fs.rmSync(archive, { force: true });
    throw error;
  }
  progress.stop();

  try {
    const checksum = await dl.verifyChecksum(archive, wanted, entry);
    if (checksum.verified) ui.ok(checksum.note);
    else ui.warn(checksum.note);
    dl.extract(archive, entry, paths.bin);
  } finally {
    fs.rmSync(archive, { force: true });
  }
  fs.writeFileSync(
    paths.versionFile,
    `${JSON.stringify({ version: wanted, installedAt: new Date().toISOString(), url }, null, 2)}\n`
  );

  ui.ok(`installed ${ui.c.bold(`Chinchilla ${wanted}`)} -> ${paths.bin}`);
  printPathHint(paths);
  return { version: wanted, installed: true, paths };
}

function ensureInstalled(options) {
  return installBinary(options).then((result) => result.paths);
}

function runBinary(paths, args) {
  if (!fs.existsSync(paths.bin)) {
    throw new Error(`binary not found at ${paths.bin}; run: npx chinchilla-vision install`);
  }
  const result = spawnSync(paths.bin, args, { stdio: 'inherit', windowsHide: false });
  if (result.error) throw result.error;
  if (result.status !== null) process.exitCode = result.status;
}

function launch(paths, { foreground = false, args = [] } = {}) {
  if (!fs.existsSync(paths.bin)) {
    throw new Error(`binary not found at ${paths.bin}; run: npx chinchilla-vision install`);
  }
  if (foreground) {
    runBinary(paths, args);
    return null;
  }

  const child = spawn(paths.bin, args, {
    detached: true,
    stdio: 'ignore',
    windowsHide: true,
  });
  child.on('error', (error) => {
    ui.fail(`could not start ${paths.bin}: ${error.message}`);
  });
  child.unref();
  return child.pid;
}

function uninstallManaged(paths) {
  const resolved = path.resolve(paths.root);
  if (resolved === path.parse(resolved).root || resolved === os.homedir()) {
    throw new Error(`refusing to remove unsafe install directory: ${resolved}`);
  }
  if (!fs.existsSync(paths.versionFile) && !fs.existsSync(paths.bin)) {
    throw new Error(`no managed Chinchilla install at ${resolved}`);
  }
  fs.rmSync(resolved, { recursive: true, force: true });
}

function installerVersion() {
  return pkg.version;
}

module.exports = {
  installBinary,
  ensureInstalled,
  installedVersion,
  printPathHint,
  runBinary,
  launch,
  uninstallManaged,
  installerVersion,
};
