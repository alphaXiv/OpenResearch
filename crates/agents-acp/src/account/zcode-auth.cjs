const {readFileSync} = require('node:fs');
const {dirname, join} = require('node:path');
const {pathToFileURL} = require('node:url');
/** @type {unknown} */
const runtime = module.exports;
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
/** @type {(path: unknown) => unknown} */
function readJson(path) {
  if (typeof path !== 'string') throw new TypeError('ZCode returned no file path');
  return JSON.parse(readFileSync(path, 'utf8'));
}
async function check() {
  const entry = call(runtime, 'adapterEntry', process.argv[1]);
  if (typeof entry !== 'string') throw new TypeError('ZCode ACP adapter has no entry');
  const dist = dirname(entry);
  /** @type {(path: string) => Promise<unknown>} */
  const load = path => import(pathToFileURL(join(dist, path)).href);
  const utils = await load('utils.js');
  for (const path of [field(utils, 'ZCODE_CREDS_PATH'), call(utils, 'zcodePersonalProviderPath')]) {
    try { readJson(path); }
    catch (error) { if (field(error, 'code') !== 'ENOENT') throw error; }
  }
  const options = await load('config/options.js');
  const account = await load('config/account-provider.js');
  const credentials = await load('backend/credential-store.js');
  /** @type {unknown} */
  let selection;
  try { selection = field(field(readJson(call(utils, 'zcodePersonalProviderPath')), 'config'), 'defaultModelSelection'); }
  catch (error) { if (field(error, 'code') !== 'ENOENT') throw error; }
  const oauth = call(runtime, 'oauthAccount', call(credentials, 'readCredentialStoreSync'), selection);
  if (oauth) return field(oauth, 'expired') ? 'expired' : 'configured';
  const models = call(options, 'loadAllModels');
  if (!Array.isArray(models)) throw new TypeError('ZCode returned no model list');
  /** @type {unknown} */
  const selected = models[0];
  if (!selected) return 'missing';
  const providerId = field(selected, 'providerId');
  if (typeof providerId !== 'string') return 'unknown';
  if (call(options, 'isBuiltinProvider', providerId) || providerId.startsWith('account:')) {
    const id = call(account, 'accountProviderIdFor', providerId);
    const state = field(field(call(account, 'buildAccountProviderConfig'), 'states'), String(id));
    const availability = field(state, 'availability');
    if (availability === 'unavailable') return call(account, 'codingPlanRequestAuthFor', id) ? 'blocked' : 'missing';
    if (availability !== 'available') return 'unknown';
    return call(account, 'codingPlanRequestAuthFor', id) ? 'configured' : 'missing';
  }
  const providerOptions = field(call(options, 'findProviderConfig', providerId), 'options');
  if (field(providerOptions, 'apiKey') || field(providerOptions, 'apiKeyRequired') === false) return 'configured';
  const personal = readJson(call(utils, 'zcodePersonalProviderPath'));
  const rules = field(field(field(personal, 'config'), 'providerConfigRules'), 'providerRules');
  /** @type {unknown} */
  const rule = Array.isArray(rules) ? rules.find(rule => field(rule, 'providerId') === providerId && field(rule, 'enabled') !== false) : undefined;
  return field(field(field(rule, 'config'), 'access'), 'apiKey') ? 'configured' : 'missing';
}
// The adapter decrypts its own credentials; only a status leaves this process.
check().then(status => process.stdout.write(status)).catch(() => process.stdout.write('unknown'));
