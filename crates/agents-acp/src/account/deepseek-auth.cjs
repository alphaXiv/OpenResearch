const { execFileSync } = require('node:child_process');
const { readFileSync, realpathSync, statSync } = require('node:fs');
const { createRequire } = require('node:module');
const { homedir } = require('node:os');
const { dirname, extname, join } = require('node:path');
const { parseEnv } = require('node:util');
const { pathToFileURL } = require('node:url');

/** @type {(value: unknown) => value is Record<string, unknown>} */
const isObject = value => typeof value === 'object' && value !== null;
/** @type {(value: unknown) => value is (...args: unknown[]) => unknown} */
const isFunction = value => typeof value === 'function';
/** @type {(value: unknown, name: string) => unknown} */
const field = (value, name) => isObject(value) ? value[name] : undefined;
/** @type {(target: unknown, name: string, ...args: unknown[]) => unknown} */
function call(target, name, ...args) {
  const method = field(target, name);
  if (!isFunction(method)) throw new TypeError(`${name} is not a function`);
  return method.apply(target, args);
}

/** @param {string} path */
function readOptional(path) {
  try { return readFileSync(path, 'utf8'); }
  catch (error) { if (field(error, 'code') === 'ENOENT') return undefined; throw error; }
}

async function check() {
  const [executable, argumentsJson] = process.argv.slice(1);
  const shim = extname(executable).toLowerCase() === '.cmd'
    ? /"%dp0%\\([^"]+\.[cm]?js)"/.exec(readFileSync(executable, 'utf8'))
    : null;
  const entry = shim ? join(dirname(executable), shim[1]) : executable;
  const vendor = createRequire(realpathSync(entry));
  /** @type {unknown} */
  const launchArguments = JSON.parse(argumentsJson);
  if (!Array.isArray(launchArguments)) throw new TypeError('Expected a list of launch arguments');
  const profile = call(vendor('yaml'), 'parse', execFileSync(process.execPath, [entry, ...launchArguments.map(String), '--dump-config'], {
    encoding: 'utf8', timeout: 10000, stdio: ['ignore', 'pipe', 'ignore'],
  }), { logLevel: 'silent' });
  if (!Array.isArray(profile)) return 'unknown';
  /** @type {unknown} */
  const acp = profile.find(entry => field(entry, 'name') === '@deepseek-ai/dsh-acp');
  /** @type {unknown} */
  const credentials = profile.find(entry => field(entry, 'name') === '@deepseek-ai/dsh-credentials-local');
  if (field(field(acp, 'config'), 'provider') !== 'deepseek-official' || !credentials) return 'unknown';
  const config = field(credentials, 'config');
  const home = field(config, 'dshHome') ?? process.env.DSH_HOME ?? join(homedir(), '.dsh');
  const configuredPath = field(config, 'path');
  if (typeof home !== 'string' || configuredPath !== undefined && typeof configuredPath !== 'string') return 'unknown';
  const path = configuredPath ?? join(home, '.credentials.yaml');
  const stored = readOptional(path);
  let configured = false;
  if (stored !== undefined) {
    if (process.platform !== 'win32' && (statSync(path).mode & 0o077)) return 'unknown';
    /** @type {unknown} */
    const store = await import(pathToFileURL(vendor.resolve('@deepseek-ai/dsh-credentials-local')).href);
    const document = call(store, 'parseCredentialsDocument', call(store, 'renderFlatLayoutMigration', stored) ?? stored, path);
    configured = Boolean(call(field(document, 'refs'), 'get', 'DEEPSEEK_API_KEY'));
  }
  for (const path of [join(process.cwd(), '.env'), join(home, '.env')]) {
    const text = readOptional(path);
    if (text !== undefined) configured ||= Boolean(parseEnv(text).DEEPSEEK_API_KEY);
  }
  configured ||= Boolean(process.env.DEEPSEEK_API_KEY);
  return configured ? 'configured' : 'missing';
}

// Never forward provider configuration, credentials, or vendor error text.
check().then(status => process.stdout.write(status)).catch(() => process.stdout.write('unknown'));
