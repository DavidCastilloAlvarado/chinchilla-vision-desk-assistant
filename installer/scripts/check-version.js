// Release guard: the tag, Cargo.toml, and npm package must agree.
'use strict';

const fs = require('node:fs');
const path = require('node:path');

const root = path.resolve(__dirname, '..', '..');
const wanted = String(process.env.BIN_VERSION || '').replace(/^v/, '');
const packagePath = path.join(root, 'installer', 'package.json');
const cargoPath = path.join(root, 'Cargo.toml');
const pkg = JSON.parse(fs.readFileSync(packagePath, 'utf8'));
const cargo = fs.readFileSync(cargoPath, 'utf8');
const cargoVersion = cargo.match(/^version\s*=\s*"([^"]+)"/m);
const errors = [];

if (!wanted) {
  errors.push('BIN_VERSION is empty; pass the release version without the leading v');
}
if (pkg.version !== wanted) {
  errors.push(`installer/package.json version is ${pkg.version}, expected ${wanted}`);
}
if (!pkg.chinchilla || pkg.chinchilla.version !== wanted) {
  errors.push(
    `installer/package.json chinchilla.version is ${pkg.chinchilla && pkg.chinchilla.version}, expected ${wanted}`
  );
}
if (!cargoVersion) {
  errors.push('could not read the version from Cargo.toml');
} else if (cargoVersion[1] !== wanted) {
  errors.push(`Cargo.toml version is ${cargoVersion[1]}, expected ${wanted}`);
}

if (errors.length) {
  for (const error of errors) console.error(`::error::${error}`);
  process.exit(1);
}
console.log(`versions agree: ${wanted}`);
