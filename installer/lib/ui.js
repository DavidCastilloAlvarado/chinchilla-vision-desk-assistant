// Small terminal helpers. Colors are disabled for pipes and NO_COLOR.
'use strict';

const isTTY = Boolean(process.stdout.isTTY);
const noColor = Boolean(process.env.NO_COLOR) || !isTTY;

function wrap(code) {
  return (value) => (noColor ? String(value) : `\x1b[${code}m${value}\x1b[0m`);
}

const c = {
  bold: wrap('1'),
  dim: wrap('2'),
  red: wrap('31'),
  green: wrap('32'),
  yellow: wrap('33'),
  cyan: wrap('36'),
  gray: wrap('90'),
};

function spinner(label) {
  const frames = ['-', '\\', '|', '/'];
  let index = 0;
  let text = label;
  let timer = null;

  if (isTTY) {
    timer = setInterval(() => {
      process.stdout.write(`\r\x1b[2K${c.cyan(frames[(index = (index + 1) % frames.length)])} ${text}`);
    }, 90);
  } else {
    process.stdout.write(`${label} ... `);
  }

  return {
    set(value) {
      text = value;
    },
    stop() {
      if (timer) clearInterval(timer);
      if (isTTY) process.stdout.write('\r\x1b[2K');
      else process.stdout.write('done\n');
    },
  };
}

function ok(message) {
  console.log(`  ${c.green('OK')} ${message}`);
}

function info(message) {
  console.log(`  ${c.gray('-')} ${message}`);
}

function warn(message) {
  console.log(`  ${c.yellow('!')} ${message}`);
}

function fail(message) {
  console.error(`  ${c.red('x')} ${message}`);
}

module.exports = { c, spinner, ok, info, warn, fail };
