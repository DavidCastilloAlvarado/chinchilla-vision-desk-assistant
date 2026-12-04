'use strict';

const assert = require('node:assert/strict');
const test = require('node:test');

const { target, normalizeArch } = require('../lib/platform');
const { normalizeVersion, assetUrl, releaseBase } = require('../lib/download');
const { pathsFor } = require('../lib/paths');

test('maps Linux x64 to the release archive', () => {
  assert.deepEqual(target('linux', 'x64'), {
    os: 'linux',
    asset: 'chinchilla-linux-x86_64.tar.gz',
    kind: 'tar.gz',
    binary: 'chinchilla',
    key: 'linux-x64',
  });
});

test('maps Apple Silicon and Intel archives separately', () => {
  assert.equal(target('darwin', 'arm64').asset, 'chinchilla-macos-aarch64.tar.gz');
  assert.equal(target('darwin', 'x64').asset, 'chinchilla-macos-x86_64.tar.gz');
});

test('maps Windows x64 to the zip archive', () => {
  assert.equal(target('win32', 'x64').asset, 'chinchilla-windows-x86_64.zip');
  assert.equal(target('win32', 'x64').binary, 'chinchilla.exe');
});

test('rejects platforms without a prebuilt archive', () => {
  assert.throws(() => target('linux', 'arm64'), /no prebuilt Chinchilla binary/);
  assert.throws(() => target('freebsd', 'x64'), /no prebuilt Chinchilla binary/);
});

test('normalizes architecture and version spellings', () => {
  assert.equal(normalizeArch('amd64'), 'x64');
  assert.equal(normalizeArch('aarch64'), 'arm64');
  assert.equal(normalizeVersion('v0.2.0'), '0.2.0');
  assert.equal(normalizeVersion('0.2.0'), '0.2.0');
});

test('builds the pinned GitHub release URL', () => {
  const oldBase = process.env.CHINCHILLA_RELEASE_BASE;
  delete process.env.CHINCHILLA_RELEASE_BASE;
  try {
    assert.match(releaseBase(), /github\.com\/DavidCastilloAlvarado\/chinchilla-vision-desk-assistant$/);
    assert.equal(
      assetUrl('0.1.0', target('linux', 'x64')),
      'https://github.com/DavidCastilloAlvarado/chinchilla-vision-desk-assistant/releases/download/v0.1.0/chinchilla-linux-x86_64.tar.gz'
    );
  } finally {
    if (oldBase === undefined) delete process.env.CHINCHILLA_RELEASE_BASE;
    else process.env.CHINCHILLA_RELEASE_BASE = oldBase;
  }
});

test('paths stay inside the install root', () => {
  const paths = pathsFor('/tmp/chinchilla-test');
  assert.equal(paths.root, '/tmp/chinchilla-test');
  assert.equal(paths.binDir, '/tmp/chinchilla-test/bin');
  assert.equal(paths.versionFile, '/tmp/chinchilla-test/version.json');
});
