// Download, verify and extract a release archive from GitHub Releases.
'use strict';

const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const os = require('node:os');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const pkg = require('../package.json');

function normalizeVersion(version) {
  return String(version || '').replace(/^v/, '');
}

function resolveVersion(explicit) {
  const value =
    explicit ||
    process.env.CHINCHILLA_VERSION ||
    (pkg.chinchilla && pkg.chinchilla.version) ||
    pkg.version ||
    '0.1.4';
  return normalizeVersion(value);
}

function releaseBase() {
  if (process.env.CHINCHILLA_RELEASE_BASE) {
    return process.env.CHINCHILLA_RELEASE_BASE.replace(/\/+$/, '');
  }
  return `https://github.com/${pkg.chinchilla.repo}`;
}

function assetUrl(version, entry) {
  return `${releaseBase()}/releases/download/v${normalizeVersion(version)}/${entry.asset}`;
}

function checksumUrl(version) {
  return `${releaseBase()}/releases/download/v${normalizeVersion(version)}/SHA256SUMS`;
}

function fetchBuffer(url, redirects = 5) {
  return new Promise((resolve, reject) => {
    const lib = url.startsWith('https:') ? https : http;
    const request = lib.get(
      url,
      { headers: { 'user-agent': `chinchilla-vision/${pkg.version}` } },
      (response) => {
        if ([301, 302, 303, 307, 308].includes(response.statusCode)) {
          response.resume();
          if (redirects <= 0) {
            reject(new Error(`too many redirects for ${url}`));
            return;
          }
          const location = response.headers.location;
          if (!location) {
            reject(new Error(`redirect without location for ${url}`));
            return;
          }
          resolve(fetchBuffer(new URL(location, url).toString(), redirects - 1));
          return;
        }
        const chunks = [];
        response.on('data', (chunk) => chunks.push(chunk));
        response.on('end', () => resolve({ status: response.statusCode, body: Buffer.concat(chunks) }));
        response.on('error', reject);
      }
    );
    request.on('error', reject);
    request.setTimeout(15000, () => request.destroy(new Error(`timeout fetching ${url}`)));
  });
}

function download(url, destination, onProgress) {
  return new Promise((resolve, reject) => {
    const lib = url.startsWith('https:') ? https : http;
    const file = fs.createWriteStream(destination);
    let total = 0;
    let finished = false;

    const cleanup = (error) => {
      if (finished) return;
      finished = true;
      file.destroy();
      fs.rmSync(destination, { force: true });
      reject(error);
    };

    const request = lib.get(
      url,
      { headers: { 'user-agent': `chinchilla-vision/${pkg.version}` } },
      (response) => {
        if ([301, 302, 303, 307, 308].includes(response.statusCode)) {
          response.resume();
          const location = response.headers.location;
          if (!location) {
            cleanup(new Error(`redirect without location for ${url}`));
            return;
          }
          file.close(() => {
            fs.rmSync(destination, { force: true });
            const next = new URL(location, url).toString();
            download(next, destination, onProgress).then(resolve, reject);
          });
          return;
        }
        if (response.statusCode !== 200) {
          response.resume();
          cleanup(new Error(`download failed: HTTP ${response.statusCode} for ${url}`));
          return;
        }

        const length = Number(response.headers['content-length'] || 0);
        response.on('data', (chunk) => {
          total += chunk.length;
          if (onProgress && length) onProgress(total, length);
        });
        response.on('error', cleanup);
        response.pipe(file);
        file.on('finish', () => {
          if (finished) return;
          finished = true;
          file.close(() => resolve(destination));
        });
        file.on('error', cleanup);
      }
    );
    request.on('error', cleanup);
  });
}

async function verifyChecksum(archive, version, entry) {
  let response;
  try {
    response = await fetchBuffer(checksumUrl(version));
  } catch {
    return { verified: false, note: 'SHA256SUMS not available; checksum verification skipped' };
  }
  if (response.status !== 200) {
    return { verified: false, note: 'SHA256SUMS not found; checksum verification skipped' };
  }

  const line = response.body
    .toString('utf8')
    .split(/\r?\n/)
    .find((candidate) => {
      const name = candidate.trim().split(/\s+/).pop().replace(/^\*/, '').replace(/^\.\//, '');
      return name === entry.asset;
    });
  if (!line) {
    return { verified: false, note: `no checksum for ${entry.asset}; verification skipped` };
  }

  const expected = line.trim().split(/\s+/)[0].toLowerCase();
  const actual = crypto.createHash('sha256').update(fs.readFileSync(archive)).digest('hex');
  if (expected !== actual) {
    throw new Error(`checksum mismatch for ${entry.asset}: expected ${expected}, got ${actual}`);
  }
  return { verified: true, note: 'sha256 verified' };
}

function findBinary(directory, name) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const full = path.join(directory, entry.name);
    if (entry.isFile() && entry.name === name) return full;
    if (entry.isDirectory()) {
      const nested = findBinary(full, name);
      if (nested) return nested;
    }
  }
  return null;
}

function extractZip(archive, destination) {
  if (process.platform !== 'win32') {
    execFileSync('unzip', ['-q', archive, '-d', destination], { stdio: 'pipe' });
    return;
  }
  const quotedArchive = archive.replace(/'/g, "''");
  const quotedDestination = destination.replace(/'/g, "''");
  const command =
    `Expand-Archive -LiteralPath '${quotedArchive}' ` +
    `-DestinationPath '${quotedDestination}' -Force`;
  try {
    execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', command], {
      stdio: 'pipe',
    });
  } catch (error) {
    // Windows 10+ also ships bsdtar, which can extract zip files.
    execFileSync('tar', ['-xf', archive, '-C', destination], { stdio: 'pipe' });
  }
}

function extract(archive, entry, destinationBinary) {
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'chinchilla-vision-'));
  try {
    if (entry.kind === 'zip') extractZip(archive, temporary);
    else execFileSync('tar', ['-xzf', archive, '-C', temporary], { stdio: 'pipe' });

    const found = findBinary(temporary, entry.binary);
    if (!found) throw new Error(`${entry.asset} does not contain ${entry.binary}`);

    fs.mkdirSync(path.dirname(destinationBinary), { recursive: true });
    const staged = `${destinationBinary}.new-${process.pid}`;
    fs.copyFileSync(found, staged);
    if (process.platform !== 'win32') fs.chmodSync(staged, 0o755);
    fs.rmSync(destinationBinary, { force: true });
    fs.renameSync(staged, destinationBinary);
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

module.exports = {
  normalizeVersion,
  resolveVersion,
  releaseBase,
  assetUrl,
  checksumUrl,
  fetchBuffer,
  download,
  verifyChecksum,
  extract,
};
