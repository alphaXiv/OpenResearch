const {readFileSync, realpathSync} = require('node:fs');
const {dirname, join} = require('node:path');
const {pathToFileURL} = require('node:url');

/** @type {(value: unknown) => value is Record<string, unknown>} */
const isObject = value => typeof value === 'object' && value !== null || typeof value === 'function';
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
/** @type {(value: unknown) => unknown[]} */
const list = value => Array.isArray(value) ? value : [];
/** @type {(value: unknown) => string | number | undefined} */
const identifier = value => typeof value === 'string' || typeof value === 'number' ? value || undefined : undefined;
/** @type {(error: unknown) => string} */
const messageOf = error => error instanceof Error ? error.message : String(error);

/** @type {(store: unknown, selection: unknown) => {providerId: string, modelId: string, token: string, identity: unknown, expired: boolean} | null} */
function oauthAccount(store, selection) {
  const providerId = 'account:zai-individual-coding-plan';
  const modelId = field(selection, 'modelId');
  if (field(selection, 'providerId') !== providerId || typeof modelId !== 'string' || !modelId) return null;
  if (!isObject(store)) throw new TypeError('ZCode returned no credential store');
  const token = store['oauth:zai:access_token'];
  const identity = store[`account-provider:${providerId}:identity`];
  const source = store[`account-provider:${providerId}:auth-source`];
  if (typeof token !== 'string' || !token || !identity || source !== 'oauth') return null;
  /** @type {unknown} */
  let expires;
  try { expires = field(JSON.parse(Buffer.from(token.split('.')[1], 'base64url').toString()), 'exp'); } catch {}
  return {providerId, modelId, token, identity,
    expired: typeof expires === 'number' && expires * 1000 <= Date.now()};
}

/** @param {{token: string, expired: boolean}} account */
async function requestAuth(account, request = fetch) {
  if (account.expired) throw new Error('Z.ai sign-in has expired. Sign in again in OpenResearch.');
  const origin = 'https://api.z.ai';
  /** @type {(path: string, method: string, token: string | null, body?: object) => Promise<unknown>} */
  async function json(path, method, token, body) {
    const response = await request(origin + path, {
      method, redirect: 'error', signal: AbortSignal.timeout(15000),
      headers: {'Content-Type': 'application/json', ...(token ? {Authorization: `Bearer ${token}`} : {})},
      ...(body ? {body: JSON.stringify(body)} : {}),
    });
    /** @type {unknown} */
    let result;
    try { result = await response.json(); }
    catch { throw new Error('Z.ai returned an invalid authorization response.'); }
    const code = field(result, 'code');
    if (!response.ok || ![0, 200, '0', '200'].some(accepted => accepted === code)) {
      throw new Error(response.status === 401 ? 'Z.ai sign-in has expired. Sign in again in OpenResearch.' : 'Z.ai could not authorize ZCode model access. Check your Z.ai account and model plan.');
    }
    return field(result, 'data');
  }
  const login = await json('/api/auth/z/login', 'POST', null, {token: account.token});
  const businessToken = field(login, 'access_token') ?? field(login, 'accessToken');
  if (typeof businessToken !== 'string' || !businessToken) throw new Error('Z.ai did not return model authorization. Sign in again.');
  const customer = await json('/api/biz/customer/getCustomerInfo', 'GET', businessToken);
  /** @type {(items: unknown[], key: string, text: string) => unknown} */
  const preferred = (items, key, text) => items.find(item => {
    const name = field(item, key);
    return typeof name === 'string' && name.includes(text);
  }) ?? items[0];
  const organization = preferred(list(field(customer, 'organizations')), 'organizationName', '默认机构');
  const project = preferred(list(field(organization, 'projects')), 'projectName', '默认项目');
  const organizationId = identifier(field(organization, 'organizationId'));
  const projectId = identifier(field(project, 'projectId'));
  if (!organizationId || !projectId) throw new Error('Z.ai has no model project available. Configure model access in your Z.ai account.');
  const keysPath = `/api/biz/v1/organization/${encodeURIComponent(organizationId)}/projects/${encodeURIComponent(projectId)}/api_keys`;
  const keys = await json(keysPath, 'GET', businessToken);
  if (!Array.isArray(keys)) throw new Error('Z.ai returned an invalid model-project response.');
  const key = list(keys).find(item => field(item, 'name') === 'zcode-api-key') ?? await json(keysPath, 'POST', businessToken, {name: 'zcode-api-key', usageScene: 1});
  const apiKeyId = identifier(field(key, 'apiKey'));
  if (!apiKeyId) throw new Error('Z.ai did not return ZCode model credentials.');
  const access = await json(`${keysPath}/${encodeURIComponent(apiKeyId)}/access_tokens`, 'POST', businessToken, {clientType: 'zcode', clientVersion: '0.16.9'});
  const token = field(access, 'accessToken') ?? field(access, 'access_token') ?? field(access, 'token');
  if (!token || field(access, 'enable') === false) throw new Error('Z.ai model access is disabled. Check your Z.ai model plan.');
  return {apiKey: token, apiKeyId};
}

/** @param {string} executable */
function adapterEntry(executable) {
  if (!/\.(cmd|ps1)$/i.test(executable)) return realpathSync(executable);
  const root = join(dirname(executable), 'node_modules', 'zcode-acp-server');
  const declared = field(JSON.parse(readFileSync(join(root, 'package.json'), 'utf8')), 'bin');
  const bin = typeof declared === 'string' ? declared : field(declared, 'zcode-acp-server');
  if (typeof bin !== 'string' || !bin) throw new Error('ZCode ACP adapter has no JavaScript launcher. Reinstall the adapter.');
  return join(root, bin);
}

/** @param {string} executable */
async function launch(executable) {
  const entry = adapterEntry(executable);
  const dist = dirname(entry);
  /** @type {unknown} */
  const pkg = JSON.parse(readFileSync(join(dist, '..', 'package.json'), 'utf8'));
  const version = field(pkg, 'version');
  if (field(pkg, 'name') !== 'zcode-acp-server' || version !== '0.69.2' && version !== '0.69.3') {
    const child = require('node:child_process').spawn(process.execPath, [entry], {stdio: 'inherit'});
    child.on('exit', code => { process.exitCode = code ?? 1; });
    return;
  }
  /** @type {(path: string) => Promise<unknown>} */
  const load = path => import(pathToFileURL(join(dist, path)).href);
  const credentials = await load('backend/credential-store.js');
  const utils = await load('utils.js');
  /** @type {unknown} */
  let selection;
  try {
    const path = call(utils, 'zcodePersonalProviderPath');
    if (typeof path !== 'string') throw new TypeError('ZCode returned no provider settings path');
    selection = field(field(JSON.parse(readFileSync(path, 'utf8')), 'config'), 'defaultModelSelection');
  } catch (error) { if (field(error, 'code') !== 'ENOENT') throw error; }
  const readAccount = () => oauthAccount(call(credentials, 'readCredentialStoreSync'), selection);
  const account = readAccount();
  if (account && !process.env.ZCODE_PROVIDER && !process.env.ZCODE_MODEL) {
    process.env.ZCODE_PROVIDER = account.providerId;
    process.env.ZCODE_MODEL = account.modelId;
  }
  if (account) {
    const prototype = field(field(await load('server.js'), 'ZcodeAcpServer'), 'prototype');
    const original = field(prototype, 'ensureBackend');
    if (!isObject(prototype) || !isFunction(original)) throw new TypeError('ZcodeAcpServer has no ensureBackend');
    const wrapped = new WeakSet();
    // These adapter releases predate the CLI's standalone OAuth credential pair.
    /** @this {unknown} */
    prototype.ensureBackend = async function () {
      const backend = await original.call(this);
      if (!isObject(backend) || wrapped.has(backend)) return backend;
      wrapped.add(backend);
      const {request, providerRuntimeHeadersResponder: respond} = backend;
      if (!isFunction(request)) throw new TypeError('The ZCode backend has no request method');
      /** @type {(id: unknown, method: unknown, params: unknown, ...rest: unknown[]) => unknown} */
      backend.request = (id, method, params, ...rest) => {
        const current = method === 'provider/updateAccountConfig' ? readAccount() : null;
        if (!current || !isObject(params)) return request.call(backend, id, method, params, ...rest);
        const providers = isObject(params.providers) ? params.providers : {};
        const provider = providers[current.providerId];
        const states = isObject(params.states) ? params.states : {};
        return request.call(backend, id, method, {...params, providers: {...providers,
          [current.providerId]: {...(isObject(provider) ? provider : {}), access: {type: 'zhipu-account', entitled: !current.expired}}},
          states: {...states, [current.providerId]: {availability: current.expired ? 'unavailable' : 'available', entitled: !current.expired, current: true}}}, ...rest);
      };
      /** @type {(id: unknown, params: unknown) => unknown} */
      backend.providerRuntimeHeadersResponder = (id, params) => {
        const current = readAccount();
        const providerId = field(field(params, 'modelSelection'), 'providerId') ?? field(params, 'providerId');
        if (providerId !== account.providerId) return isFunction(respond) ? respond(id, params) ?? false : false;
        if (!current) {
          call(backend, 'sendReply', id, {headersApplied: false, errorMessage: 'Z.ai sign-in is missing. Sign in again in OpenResearch.'});
          return true;
        }
        requestAuth(current).then(auth => {
          const confirmed = readAccount();
          if (confirmed?.token !== current.token || confirmed.identity !== current.identity) throw new Error('Z.ai account changed during authorization. Send a new message after signing in.');
          call(backend, 'sendReply', id, {headersApplied: true, requestAuth: auth});
        }).catch(
          error => call(backend, 'sendReply', id, {headersApplied: false, errorMessage: messageOf(error)}));
        return true;
      };
      return backend;
    };
  }
  await call(await load('index.js'), 'main');
}

module.exports = {oauthAccount, requestAuth, adapterEntry};
if (process.argv[2] === '--orx-launch') launch(process.argv[1]).catch(error => {
  process.stderr.write(`ZCode ACP startup failed: ${messageOf(error)}\n`);
  process.exitCode = 1;
});
