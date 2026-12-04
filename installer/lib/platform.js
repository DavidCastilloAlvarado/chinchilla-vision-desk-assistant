// Map the current Node platform to the archive produced by the release workflow.
'use strict';

const TARGETS = Object.freeze({
  'linux-x64': {
    os: 'linux',
    asset: 'chinchilla-linux-x86_64.tar.gz',
    kind: 'tar.gz',
    binary: 'chinchilla',
  },
  'darwin-arm64': {
    os: 'macos',
    asset: 'chinchilla-macos-aarch64.tar.gz',
    kind: 'tar.gz',
    binary: 'chinchilla',
  },
  'darwin-x64': {
    os: 'macos',
    asset: 'chinchilla-macos-x86_64.tar.gz',
    kind: 'tar.gz',
    binary: 'chinchilla',
  },
  'win32-x64': {
    os: 'windows',
    asset: 'chinchilla-windows-x86_64.zip',
    kind: 'zip',
    binary: 'chinchilla.exe',
  },
});

function normalizeArch(arch) {
  if (arch === 'x64' || arch === 'amd64') return 'x64';
  if (arch === 'arm64' || arch === 'aarch64') return 'arm64';
  return arch;
}

function target(platform = process.platform, arch = process.arch) {
  const key = `${platform}-${normalizeArch(arch)}`;
  const entry = TARGETS[key];
  if (!entry) {
    throw new Error(
      `no prebuilt Chinchilla binary for ${platform}/${arch}. ` +
        'Supported: Linux x64, macOS arm64, macOS x64, Windows x64. ' +
        'Build from source for any other platform.'
    );
  }
  return { ...entry, key };
}

module.exports = { TARGETS, target, normalizeArch };
