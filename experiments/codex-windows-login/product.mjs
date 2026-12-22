import { spawn, spawnSync } from 'node:child_process'
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { issuer } from './issuer.mjs'
import { AppServer, codexEnv, configArgs, run, serialOf } from './lib.mjs'

// product.mjs <new orx> <old orx or -> <real codex> <wrapper dir> <base> <other drive or -> <mode>
const [neu, old, bin, wrapper, base, drive, mode = 'all', main] = process.argv.slice(2)
const windows = process.platform === 'win32'
const hasOld = old !== '-'
const rows = []
const check = (id, pass, detail = '') => {
  const verdict = pass === null ? 'INFO' : pass ? 'PASS' : 'FAIL'
  rows.push(verdict)
  console.log(`${verdict} | ${id} | ${JSON.stringify(detail).slice(0, 900)}`)
}
const pause = ms => new Promise(done => setTimeout(done, ms))
const until = async (label, probe, ms = 60000) => {
  const end = Date.now() + ms
  for (;;) {
    const value = await probe()
    if (value) return value
    if (Date.now() > end) throw new Error(`timed out: ${label}`)
    await pause(250)
  }
}
const serial = file => { try { return serialOf(JSON.parse(fs.readFileSync(file, 'utf8')).tokens.access_token) } catch (error) { return error.code ?? 'no token' } }
const links = file => { try { return fs.statSync(file).nlink } catch (error) { return error.code } }
const sha = text => crypto.createHash('sha256').update(text).digest('hex')

async function world(name, { auth = 'chatgpt', data } = {}) {
  const root = path.join(base, name)
  const w = { name, root, user: path.join(root, '.codex'), data: data ?? path.join(root, 'share', 'openresearch'), backend: await issuer() }
  w.orx = path.join(w.data, 'agents', 'codex')
  w.auth = path.join(w.user, 'auth.json')
  w.own = path.join(w.orx, 'auth.json')
  for (const dir of [w.user, path.join(root, 'projects'), path.join(root, 'config')]) fs.mkdirSync(dir, { recursive: true })
  const config = configArgs(w.backend).filter((_, i) => i % 2)
  fs.writeFileSync(path.join(w.user, 'config.toml'), ['chatgpt_base_url', 'model_provider=', 'cli_auth', 'check_for'].map(key => config.find(line => line.startsWith(key))).join('\n') + `\n[model_providers.fake]\nname="Fake"\nbase_url="${w.backend.url}/backend-api/codex"\nwire_api="responses"\nrequires_openai_auth=true\n`)
  if (auth === 'chatgpt') fs.writeFileSync(w.auth, JSON.stringify(w.backend.grant('user')))
  if (auth === 'key') fs.writeFileSync(w.auth, JSON.stringify({ auth_mode: 'apikey', OPENAI_API_KEY: 'sk-fake-one' }))
  return w
}

const running = new Set()
async function up(w, binary) {
  const env = { ...codexEnv(w.backend, w.user), ORX_DATA_DIR: w.data, XDG_CONFIG_HOME: path.join(w.root, 'config'), ORX_CACHE_DIR: path.join(w.root, 'cache'), ORX_SKIP_DEMO_PREWARM: '1', REAL_CODEX: bin, FAKE_ISSUER: w.backend.url, NO_PROXY: '*', no_proxy: '*' }
  const key = Object.keys(env).find(name => name.toUpperCase() === 'PATH')
  env[key] = wrapper + path.delimiter + env[key]
  const log = fs.openSync(path.join(w.root, 'orx.log'), 'a')
  const from = fs.fstatSync(log).size
  const child = spawn(binary, ['--no-telemetry', 'up', '--no-browser', '--port', '0'], { env, stdio: ['ignore', log, log] })
  running.add(child)
  const text = () => fs.readFileSync(path.join(w.root, 'orx.log')).subarray(from).toString()
  const url = await until('orx serves', () => {
    if (child.exitCode !== null) throw new Error(`orx exited: ${text().slice(-600)}`)
    return text().match(/dashboard on (http:\/\/127\.0\.0\.1:\d+)/)?.[1]
  })
  const api = async (route, body, method = body ? 'POST' : 'GET') => {
    const answer = await fetch(url + route, { method, headers: { 'content-type': 'application/json', origin: url }, body: body && JSON.stringify(body) })
    const said = await answer.text()
    if (!answer.ok) throw new Error(`${route}: ${answer.status} ${said.slice(0, 300)}`)
    return said ? JSON.parse(said) : null
  }
  const o = { url, api, text }
  o.codex = async () => (await api('/api/harnesses?refresh=1&harness=codex')).harnesses.find(h => h.id === 'codex' && !h.profile)
  o.state = async () => { const h = await o.codex(); return { auth: h.authState, own: h.ownSignIn, ready: h.agentReady, account: h.account, method: h.authMethod, note: h.agentNote } }
  o.chat = async () => {
    const projects = w.project ? null : await api('/api/projects', { name: w.name, path: path.join(w.root, 'projects', 'p'), createFolder: true, requireNewFolder: true, initializeGit: true })
    if (projects) w.project = projects.project.id
    const harness = await until('codex lists a model', async () => { const h = await o.codex(); return h.defaultModel && h })
    const { session } = await api('/api/chat/sessions', { projectId: w.project, harness: 'codex', model: harness.defaultModel })
    return session.id
  }
  o.send = (id, text) => api(`/api/chat/sessions/${id}/message`, { text: `PROBE:${text}` })
  o.outcome = (id, text) => until(`turn ${text}`, async () => {
    const { messages } = await api(`/api/chat/sessions/${id}/messages`)
    const at = messages.findLastIndex(message => message.role === 'user' && JSON.stringify(message.parts).includes(`PROBE:${text}`))
    const reply = messages.slice(at + 1).findLast(message => message.role === 'assistant')
    if (at < 0 || !reply?.completedAt) return null
    const failure = reply.parts.find(part => part.id === 'turn-recovery')
    return { ok: !failure && JSON.stringify(reply.parts).includes(`reply to ${text}`), kind: failure?.state?.input?.errorKind, cause: failure?.state?.input?.cause, error: failure?.state?.error?.slice(0, 160), said: reply.parts.map(part => part.text).join(' ').slice(0, 80) }
  }, 90000)
  o.turn = async (id, text) => { await o.send(id, text); return o.outcome(id, text) }
  o.login = () => new Promise((done, reject) => {
    const socket = new WebSocket(`${url.replace('http', 'ws')}/api/harnesses/setup?harness=codex&action=login`, { headers: { origin: url } })
    socket.binaryType = 'arraybuffer'
    let shown = ''
    const timer = setTimeout(() => reject(new Error(`sign in timed out: ${JSON.stringify(shown.slice(-400))}`)), 60000)
    socket.onmessage = event => { if (typeof event.data !== 'string') { const text = Buffer.from(event.data).toString(); shown += text; if (text.includes('\x1b[6n')) socket.send(Buffer.from('\x1b[1;1R')); return } let value; try { value = JSON.parse(event.data) } catch { return } if (['complete', 'error'].includes(value.type)) { clearTimeout(timer); socket.close(); done(value) } }
    socket.onerror = event => { clearTimeout(timer); reject(new Error(`socket: ${event.message}`)) }
  })
  o.stop = async () => {
    if (child.exitCode !== null) return
    const gone = new Promise(done => child.once('exit', done))
    if (windows) spawnSync('taskkill', ['/PID', String(child.pid), '/F']); else child.kill('SIGTERM')
    await gone
  }
  return o
}
const terminal = async (w, text) => {
  const app = await AppServer.open(bin, w.backend, w.user)
  const { thread } = await app.call('thread/start', { cwd: w.root, model: 'gpt-5.4', sandbox: 'read-only', approvalPolicy: 'never' })
  const turn = await app.turn(thread.id, `PROBE:${text}`).catch(error => ({ status: error.message }))
  await app.close()
  return { status: turn.status, error: turn.error?.message?.slice(0, 120), thread }
}
const facts = w => ({ user: serial(w.auth), userLinks: links(w.auth), own: serial(w.own), refreshes: w.backend.refreshes, reused: w.backend.reused.length, revoked: w.backend.revoked })
const current = (w, name, file) => serial(file) === w.backend.families.get(name)?.serial
// The state an older build leaves, made by that build where there is one.
async function upgradeState(w, { copy = false } = {}) {
  if (hasOld && !copy) {
    const o = await up(w, old)
    w.chat = await o.chat()
    const turn = await o.turn(w.chat, 'from-old')
    w.oldServer = o
    return turn
  }
  fs.mkdirSync(w.orx, { recursive: true })
  if (copy) fs.copyFileSync(w.auth, w.own); else fs.linkSync(w.auth, w.own)
  fs.writeFileSync(`${w.own}.orx-managed-link`, sha(fs.readFileSync(w.auth)))
}
const signedInChat = async (w, o, id) => {
  const state = await o.state()
  check(`${id}: says it needs its own sign-in`, state.auth === 'needsLogin' && state.own === true, state)
  const login = await o.login()
  const after = await o.state()
  check(`${id}: signs in from the app, ~/.codex untouched`, login.type === 'complete' && after.auth === 'ready' && after.own === true && current(w, 'orx', w.own) && links(w.own) === 1 && !w.backend.revoked.includes('user'), { login, after, ...facts(w) })
  w.chat ??= await o.chat()
  const turn = await o.turn(w.chat, 'after-sign-in')
  check(`${id}: the chat runs`, turn.ok, turn)
}

const cases = {
  async bug() {
    if (!hasOld) return
    const w = await world('bug')
    const first = await upgradeState(w)
    check('bug: the released build hard-links the sign-in', first.ok && links(w.auth) === 2, { first, ...facts(w) })
    w.backend.expire('user')
    const turn = await w.oldServer.turn(w.chat, 'expired')
    await w.oldServer.stop()
    const dead = await terminal(w, 'terminal')
    check('bug: a refresh in the released build kills the login in the terminal too', dead.status !== 'completed', { turn, dead: dead.error, ...facts(w) })
    const o = await up(w, neu)
    await signedInChat(w, o, 'upgrade with a dead shared login')
    check('upgrade with a dead shared login: ~/.codex has one name again', links(w.auth) === 1, facts(w))
    await o.stop()
  },
  async upgrade() {
    const w = await world('upgrade')
    const before = await upgradeState(w)
    const bytes = fs.readFileSync(w.auth, 'utf8')
    await w.oldServer?.stop()
    let o = await up(w, neu)
    const state = await o.state()
    check('upgrade, live login: link gone, ~/.codex whole with one name', links(w.auth) === 1 && fs.readFileSync(w.auth, 'utf8') === bytes && !fs.existsSync(w.own) && !fs.existsSync(`${w.own}.orx-managed-link`), { before, state, ...facts(w) })
    w.backend.expire('user')
    const alive = await terminal(w, 'terminal')
    check('upgrade, live login: the terminal refreshes and saves', alive.status === 'completed' && current(w, 'user', w.auth), { status: alive.status, error: alive.error, ...facts(w) })
    await signedInChat(w, o, 'upgrade, live login')
    w.backend.expire('orx')
    const refreshed = await o.turn(w.chat, 'refresh')
    check('forced refresh is saved in orx only', refreshed.ok && current(w, 'orx', w.own) && current(w, 'user', w.auth) && w.backend.reused.length === 0, { refreshed, ...facts(w) })
    await o.stop()
    w.backend.expire('orx')
    o = await up(w, neu)
    const restarted = await o.turn(w.chat, 'restarted')
    check('after a restart the same chat goes on', restarted.ok && current(w, 'orx', w.own), { restarted, ...facts(w) })
    const out = await run(bin, ['logout', ...configArgs(w.backend)], { env: codexEnv(w.backend, w.user) })
    const lone = await o.turn(w.chat, 'terminal-logged-out')
    check('terminal logout leaves orx signed in', out.code === 0 && lone.ok && (await o.state()).auth === 'ready', { lone, ...facts(w) })
    fs.writeFileSync(w.auth, JSON.stringify(w.backend.grant('user2')))
    const both = await o.turn(w.chat, 'terminal-back')
    check('terminal login leaves orx signed in', both.ok && links(w.auth) === 1 && current(w, 'user2', w.auth) && current(w, 'orx', w.own), { both, ...facts(w) })
    const again = await o.login()
    const next = await o.turn(w.chat, 'signed-in-again')
    check('signing in again: a running chat goes on', again.type === 'complete' && next.ok && !w.backend.revoked.includes('user2'), { again, next, ...facts(w) })
    await o.api('/api/harnesses/codex/sign-in', undefined, 'DELETE')
    const gone = await o.state()
    check('sign out: only orx is signed out', gone.auth === 'needsLogin' && gone.own && !fs.existsSync(w.own) && current(w, 'user2', w.auth), { gone, ...facts(w) })
    await o.login()
    const back = await o.turn(w.chat, 'back')
    check('sign in after sign out: the chat goes on', back.ok, back)
    await o.stop()
    fs.writeFileSync(path.join(w.root, 'expected.json'), JSON.stringify({ own: fs.readFileSync(w.own, 'utf8') }))
    if (!main) return
    const older = await up(w, main)
    const chat = await older.turn(w.chat, 'older-build').catch(error => ({ error: error.message }))
    await older.stop()
    const linked = links(w.auth)
    o = await up(w, neu)
    const returned = await o.state()
    check('older build and back: link removed again, ~/.codex whole', links(w.auth) === 1 && current(w, 'user2', w.auth), { chat, linked, returned, files: fs.readdirSync(w.orx).filter(name => name.startsWith('auth')), ...facts(w) })
    await signedInChat(w, o, 'older build and back')
    await o.stop()
  },
  async alive() {
    const w = await world('alive')
    await upgradeState(w)
    let o = w.oldServer ?? (await up(w, neu))
    if (!hasOld) { await o.stop(); return }
    let release
    w.backend.hold = new Promise(done => (release = done))
    w.backend.held = false
    await o.send(w.chat, 'held')
    await until('the turn reaches the backend', () => w.backend.held)
    await o.stop()
    o = await up(w, neu)
    await o.state()
    w.backend.hold = null
    release()
    const held = await o.outcome(w.chat, 'held').catch(error => ({ error: error.message }))
    check('a turn alive across the update', null, { held, adopted: /adopt|resum|kept/i.test(o.text()), ...facts(w) })
    check('a turn alive across the update never spends the shared login', !w.backend.refreshes.length && links(w.auth) === 1, facts(w))
    await signedInChat(w, o, 'chat alive across the update')
    await o.stop()
  },
  async copy() {
    const w = await world('copy')
    await upgradeState(w, { copy: true })
    const o = await up(w, neu)
    await o.state()
    check('plain copy with a marker: removed, ~/.codex whole', !fs.existsSync(w.own) && links(w.auth) === 1 && current(w, 'user', w.auth), facts(w))
    await signedInChat(w, o, 'plain copy')
    await o.stop()
  },
  async fresh() {
    const w = await world('fresh', { auth: null })
    const o = await up(w, neu)
    await signedInChat(w, o, 'no sign-in at all')
    check('no sign-in at all: nothing written to ~/.codex/auth.json', !fs.existsSync(w.auth), facts(w))
    await o.stop()
  },
  async key() {
    const w = await world('key', { auth: 'key' })
    if (!hasOld) await upgradeState(w)
    else { await upgradeState(w); await w.oldServer.stop() }
    const linked = links(w.auth)
    const o = await up(w, neu)
    const state = await o.state()
    w.chat ??= await o.chat()
    const turn = await o.turn(w.chat, 'with-key')
    check('API key only: still signed in, no link left', state.auth === 'ready' && !state.own && turn.ok && links(w.auth) === 1, { linked, state, turn, ...facts(w) })
    fs.writeFileSync(w.auth, JSON.stringify({ auth_mode: 'apikey', OPENAI_API_KEY: 'sk-fake-two' }))
    const other = await o.chat()
    const rotated = await o.turn(other, 'new-key')
    check('API key only: a new key in the terminal is followed', rotated.ok && w.backend.keys.at(-1) === 'sk-fake-two', { rotated, keys: [...new Set(w.backend.keys)] })
    fs.writeFileSync(w.auth, JSON.stringify(w.backend.grant('user')))
    const switched = await o.state()
    check('API key only: a ChatGPT login in the terminal then asks for a sign-in here', switched.auth === 'needsLogin' && switched.own && links(w.auth) === 1, { switched, ...facts(w) })
    await o.stop()
  },
  async during() {
    const w = await world('during')
    const o = await up(w, neu)
    await signedInChat(w, o, 'during')
    let approve
    w.backend.approval = new Promise(done => (approve = done))
    const login = o.login()
    await until('the sign-in waits for the browser', () => w.backend.waiting)
    const meanwhile = await o.turn(w.chat, 'meanwhile')
    approve()
    const done = await login
    const after = await o.turn(w.chat, 'afterwards')
    check('a chat used while signing in again works once signed in', done.type === 'complete' && after.ok, { meanwhile, done, after, ...facts(w) })
    await o.stop()
  },
  async badkey() {
    const w = await world('badkey', { auth: 'key' })
    const bytes = fs.readFileSync(w.auth, 'utf8')
    const o = await up(w, neu)
    w.chat = await o.chat()
    w.backend.badKeys = true
    const failed = await o.turn(w.chat, 'rejected')
    const login = await o.login()
    const after = await o.state()
    const turn = await o.turn(w.chat, 'after-sign-in')
    check('a rejected API key: one sign-in from the app, the user\'s key file untouched', !failed.ok && login.type === 'complete' && after.own && after.auth === 'ready' && turn.ok && fs.readFileSync(w.auth, 'utf8') === bytes && !w.backend.revoked.length, { failed, login, after, turn, ...facts(w) })
    await o.stop()
  },
  async imported() {
    const w = await world('imported')
    const made = await terminal(w, 'mine')
    const o = await up(w, neu)
    await signedInChat(w, o, 'imported')
    const { session } = await o.api('/api/chat/native-sessions/import', { projectId: w.project, harness: 'codex', nativeId: made.thread.id, title: 'mine' })
    const works = await o.turn(session.id, 'imported')
    const own = serial(w.own)
    w.backend.expire('user')
    const refreshed = await o.turn(session.id, 'imported-refresh')
    check('imported chat: runs and refreshes on the terminal login', works.ok && refreshed.ok && current(w, 'user', w.auth) && serial(w.own) === own, { works, refreshed, ...facts(w) })
    w.backend.expire('user')
    w.backend.families.delete('user')
    const failed = await o.turn(session.id, 'imported-dead')
    check('imported chat: a dead terminal login is named as such', failed.kind === 'codex_cli_terminal' && failed.cause === 'sign_in', failed)
    const usual = await o.turn(w.chat, 'usual')
    check('imported chat: orx chats are unaffected', usual.ok, usual)
    await o.stop()
  },
  async drive() {
    if (drive === '-') return
    const w = await world('drive', { data: path.join(drive, 'orx-data') })
    const before = await upgradeState(w)
    const marker = fs.existsSync(`${w.own}.orx-managed-link`)
    const linked = links(w.auth)
    await w.oldServer?.stop()
    const o = await up(w, neu)
    await o.state()
    check('data dir on another drive: the copy is removed, ~/.codex whole', !fs.existsSync(w.own) && links(w.auth) === 1 && current(w, 'user', w.auth), { before, marker, linked, ...facts(w) })
    await signedInChat(w, o, 'data dir on another drive')
    await o.stop()
  },
  // Run later by an administrator, who may create soft links, over what a standard user left.
  async elevated() {
    const w = await world('elevated')
    const source = path.join(base, 'upgrade')
    w.data = path.join(source, 'share', 'openresearch'); w.orx = path.join(w.data, 'agents', 'codex'); w.own = path.join(w.orx, 'auth.json')
    const before = fs.readFileSync(w.own, 'utf8')
    const o = await up(w, neu)
    const state = await o.state()
    await o.stop()
    check('soft links possible afterwards: the private login stays', state.own && state.auth === 'ready' && fs.readFileSync(w.own, 'utf8') === before && !fs.lstatSync(w.own).isSymbolicLink(), state)
  },
  async shared() {
    const w = await world('shared')
    await upgradeState(w)
    await w.oldServer?.stop()
    if (hasOld && links(w.auth) === 1) check('released build where soft links work: a soft link', fs.lstatSync(w.own).isSymbolicLink())
    if (fs.existsSync(w.own)) fs.rmSync(w.own)
    fs.linkSync(w.auth, w.own)
    fs.writeFileSync(`${w.own}.orx-managed-link`, sha(fs.readFileSync(w.auth)))
    const o = await up(w, neu)
    const state = await o.state()
    w.chat ??= await o.chat()
    const turn = await o.turn(w.chat, 'shared')
    w.backend.expire('user')
    const refreshed = await o.turn(w.chat, 'shared-refresh')
    check('where soft links work: shared as before, an old hard link becomes a soft link, refresh saved', !state.own && state.auth === 'ready' && turn.ok && refreshed.ok && fs.lstatSync(w.own).isSymbolicLink() && links(w.auth) === 1 && current(w, 'user', w.auth), { state, turn, refreshed, ...facts(w) })
    await o.stop()
  },
}

const groups = { all: ['bug', 'upgrade', 'alive', 'copy', 'fresh', 'key', 'imported', 'during', 'badkey', 'drive'], admin: ['shared'], after: ['elevated'] }
const picked = groups[mode] ?? mode.split(',')
await Promise.all(picked.map(async name => {
  const started = Date.now()
  await cases[name]().catch(error => {
    let log = ''
    try { log = fs.readFileSync(path.join(base, name, 'orx.log'), 'utf8').slice(-700) } catch {}
    check(`${name} stopped early`, false, `${error.message} ${error.stack.split('\n').find(line => /cases|Object\./.test(line))} ${log}`)
  })
  console.log(`time | ${name} | ${Date.now() - started}ms`)
}))
for (const child of running) if (child.exitCode === null) { if (windows) spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F']); else child.kill('SIGKILL') }
console.log(`\nSUMMARY ${mode}: ${rows.filter(row => row === 'PASS').length} pass, ${rows.filter(row => row === 'FAIL').length} fail`)
process.exit(rows.includes('FAIL') ? 1 : 0)
