// Install layout:
//   <root>/bin/chinchilla[.exe]  managed binary
//   <root>/downloads/            temporary archives
//   <root>/version.json          installed release version
'use strict';

const os = require('node:os');
const path = require('node:path');

function rootDir(override) {
  if (override) return path.resolve(override);
  if (process.env.CHINCHILLA_INSTALL_DIR) return path.resolve(process.env.CHINCHILLA_INSTALL_DIR);
  if (process.env.CHINCHILLA_HOME) return path.resolve(process.env.CHINCHILLA_HOME);
  return path.join(os.homedir(), '.chinchilla');
}

function pathsFor(root) {
  const base = rootDir(root);
  const binary = process.platform === 'win32' ? 'chinchilla.exe' : 'chinchilla';
  return {
    root: base,
    binDir: path.join(base, 'bin'),
    bin: path.join(base, 'bin', binary),
    downloads: path.join(base, 'downloads'),
    versionFile: path.join(base, 'version.json'),
  };
}

module.exports = { rootDir, pathsFor };
