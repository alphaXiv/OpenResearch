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
  const env = { ...codexEnv(w.backend, w.user), ORX_DATA_DIR: w.data, XDG_CONFIG_HOME: path.join(w.root, 'config'), ORX_CACHE_DIR: path.join(w.root, 'cache'), ORX_SKIP_DEMO_PREWARM: '1', ORX_NO_UPDATE_CHECK: '1', REAL_CODEX: bin, FAKE_ISSUER: w.backend.url, NO_PROXY: '*', no_proxy: '*' }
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
  o.state = async () => { const h = await o.codex(); return { auth: h.authState, ready: h.agentReady, account: h.account, method: h.authMethod, note: h.agentNote } }
  o.chat = async profile => {
    const projects = w.project ? null : await api('/api/projects', { name: w.name, path: path.join(w.root, 'projects', 'p'), createFolder: true, requireNewFolder: true, initializeGit: true })
    if (projects) w.project = projects.project.id
    const harness = await until('codex lists a model', async () => { const h = (await api('/api/harnesses')).harnesses.find(h => h.id === 'codex' && h.profile?.id === profile); return h?.defaultModel && h })
    const { session } = await api('/api/chat/sessions', { projectId: w.project, harness: 'codex', profile, model: harness.defaultModel })
    return session.id
  }
  o.send = (id, text) => api(`/api/chat/sessions/${id}/message`, { text: `PROBE:${text}` })
  o.outcome = (id, text) => until(`turn ${text}`, async () => {
    const { messages } = await api(`/api/chat/sessions/${id}/messages`)
    const at = messages.findLastIndex(message => message.role === 'user' && JSON.stringify(message.parts).includes(`PROBE:${text}`))
    const reply = messages.slice(at + 1).findLast(message => message.role === 'assistant')
    const failure = reply?.parts.find(part => part.id === 'turn-recovery')
    if (at < 0 || !(reply?.completedAt || failure)) return null
    return { ok: !failure && JSON.stringify(reply.parts).includes(`reply to ${text}`), kind: failure?.state?.input?.errorKind, cause: failure?.state?.input?.cause, error: failure?.state?.error?.slice(0, 160), said: reply.parts.map(part => part.text).join(' ').slice(0, 80) }
  }, 90000)
  o.turn = async (id, text) => { await o.send(id, text); return o.outcome(id, text) }
  o.login = profile => new Promise((done, reject) => {
    const socket = new WebSocket(`${url.replace('http', 'ws')}/api/harnesses/setup?harness=codex&action=login${profile ? `&profile=${profile}` : ''}`, { headers: { origin: url } })
    socket.binaryType = 'arraybuffer'
    let shown = ''
    const timer = setTimeout(() => reject(new Error(`sign in timed out: ${JSON.stringify(shown.slice(-400))}`)), 60000)
    socket.onmessage = event => { if (typeof event.data !== 'string') { const text = Buffer.from(event.data).toString(); shown += text; if (text.includes('\x1b[6n')) socket.send(Buffer.from('\x1b[1;1R')); return } let value; try { value = JSON.parse(event.data) } catch { return } if (['complete', 'error'].includes(value.type)) { clearTimeout(timer); socket.close(); done(value) } }
    socket.onerror = event => { clearTimeout(timer); reject(new Error(`socket: ${event.message}`)) }
  })
  o.stop = async (signal = 'SIGTERM') => {
    if (child.exitCode !== null) return
    const gone = new Promise(done => child.once('exit', done))
    if (windows) spawnSync('taskkill', ['/PID', String(child.pid), '/F']); else child.kill(signal)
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
  check(`${id}: signed out, and not sent to the terminal`, state.auth === 'needsLogin' && !/codex login/.test(state.note ?? ''), state)
  const bytes = fs.existsSync(w.auth) && fs.readFileSync(w.auth, 'utf8')
  const revoked = w.backend.revoked.length
  const login = await o.login()
  const after = await o.state()
  check(`${id}: signs in from the app, ~/.codex untouched`, login.type === 'complete' && after.auth === 'ready' && current(w, 'orx', w.own) && links(w.own) === 1 && w.backend.revoked.length === revoked && (fs.existsSync(w.auth) && fs.readFileSync(w.auth, 'utf8')) === bytes, { login, after, ...facts(w) })
  w.chat ??= await o.chat()
}
const chatRuns = async (w, o, id) => { const turn = await o.turn(w.chat, 'after-sign-in'); check(`${id}: the chat runs`, turn.ok, turn) }

async function lock(file) {
  if (windows) {
    const holder = spawn('powershell', ['-NoProfile', '-Command', `$f = [IO.File]::Open('${file}', 'Open', 'Read', 'ReadWrite'); 'held'; [Console]::In.ReadLine()`], { stdio: ['pipe', 'pipe', 'inherit'] })
    await new Promise(done => holder.stdout.once('data', done))
    return () => new Promise(done => { holder.once('exit', done); holder.stdin.end('\n') })
  } else {
    spawnSync('chattr', ['+i', file])
    return () => spawnSync('chattr', ['-i', file])
  }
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
    await signedInChat(w, o, 'upgrade, dead shared login')
    await chatRuns(w, o, 'upgrade, dead shared login')
    check('upgrade, dead shared login: ~/.codex has one name again', links(w.auth) === 1, facts(w))
    await o.stop()
  },
  async upgrade() {
    const w = await world('upgrade')
    const before = await upgradeState(w)
    const bytes = fs.readFileSync(w.auth, 'utf8')
    await w.oldServer?.stop()
    let o = await up(w, neu)
    const state = await o.state()
    check('upgrade, live login: link gone at start, ~/.codex whole with one name', links(w.auth) === 1 && fs.readFileSync(w.auth, 'utf8') === bytes && !fs.existsSync(w.own) && !fs.existsSync(`${w.own}.orx-managed-link`), { before, state, ...facts(w) })
    w.backend.expire('user')
    const alive = await terminal(w, 'terminal')
    check('upgrade, live login: the terminal refreshes and saves', alive.status === 'completed' && current(w, 'user', w.auth), { status: alive.status, ...facts(w) })
    await signedInChat(w, o, 'upgrade, live login')
    await chatRuns(w, o, 'upgrade, live login')
    w.backend.expire('orx')
    const refreshed = await o.turn(w.chat, 'refresh')
    check('forced refresh is saved in orx only', refreshed.ok && current(w, 'orx', w.own) && current(w, 'user', w.auth) && !w.backend.reused.length, { refreshed, ...facts(w) })
    await o.stop()
    w.backend.expire('orx')
    o = await up(w, neu)
    const restarted = await o.turn(w.chat, 'restarted')
    check('after a restart the same chat goes on and refreshes', restarted.ok && current(w, 'orx', w.own) && current(w, 'user', w.auth), { restarted, ...facts(w) })
    const out = await run(bin, ['logout', ...configArgs(w.backend)], { env: codexEnv(w.backend, w.user) })
    const lone = await o.turn(w.chat, 'terminal-logged-out')
    fs.writeFileSync(w.auth, JSON.stringify(w.backend.grant('user2')))
    const both = await o.turn(w.chat, 'terminal-back')
    check('terminal logout and login leave orx alone', out.code === 0 && lone.ok && both.ok && links(w.auth) === 1 && current(w, 'user2', w.auth) && current(w, 'orx', w.own), { lone, both, ...facts(w) })
    const { id: profile } = await o.api('/api/agent-profiles', { harness: 'codex', name: 'Second' })
    const second = path.join(w.data, 'agents', 'profiles', profile, 'auth.json')
    const own = fs.readFileSync(w.own, 'utf8')
    const login = await o.login(profile)
    check('an extra account signs in on its own; the first and the terminal are untouched', login.type === 'complete' && serial(second) > 0 && fs.readFileSync(w.own, 'utf8') === own && current(w, 'user2', w.auth), { login, second: serial(second), ...facts(w) })
    const chat = await o.chat(profile)
    const extra = await o.turn(chat, 'extra')
    const first = await o.turn(w.chat, 'first')
    check('both accounts run chats', extra.ok && first.ok, { extra, first })
    await o.stop()
    if (!main) return
    const older = await up(w, main)
    const back = await older.turn(w.chat, 'older-build').catch(error => ({ error: error.message }))
    await older.stop()
    const linked = links(w.auth)
    o = await up(w, neu)
    const returned = await o.state()
    check('older build and back: link removed again, ~/.codex whole', links(w.auth) === 1 && current(w, 'user2', w.auth) && returned.auth === 'needsLogin', { back, linked, returned, ...facts(w) })
    await o.stop()
  },
  async alive() {
    for (const account of ['fake-account', 'other-account']) {
      const id = `turn running across the update, then ${account === 'fake-account' ? 'the same' : 'another'} account`
      const w = await world(`alive-${account}`)
      await upgradeState(w)
      if (!hasOld) return
      let release
      w.backend.hold = new Promise(done => (release = done))
      w.backend.held = false
      await w.oldServer.send(w.chat, 'held')
      await until('the turn reaches the backend', () => w.backend.held)
      await w.oldServer.stop()
      const o = await up(w, neu)
      await o.state()
      w.backend.hold = null
      release()
      const held = await o.outcome(w.chat, 'held').catch(error => ({ error: error.message }))
      w.backend.expire('user')
      const expired = await o.turn(w.chat, 'expired')
      check(`${id}: the terminal login is never spent`, !w.backend.refreshes.length && links(w.auth) === 1 && w.backend.alive('user'), { held, expired, ...facts(w) })
      w.backend.account = account
      await signedInChat(w, o, id)
      const tries = [await o.turn(w.chat, 'try1'), await o.turn(w.chat, 'try2'), await o.turn(w.chat, 'try3')]
      check(`${id}: every message after signing in works`, tries.every(turn => turn.ok), tries)
      await o.stop()
      const again = await up(w, neu)
      const restarted = await again.turn(w.chat, 'restarted')
      check(`${id}: a restart of orx clears it`, restarted.ok, restarted)
      await again.stop()
    }
  },
  async copy() {
    const w = await world('copy')
    await upgradeState(w, { copy: true })
    const o = await up(w, neu)
    await o.state()
    check('marked copy: removed, ~/.codex whole', !fs.existsSync(w.own) && links(w.auth) === 1 && current(w, 'user', w.auth), facts(w))
    await signedInChat(w, o, 'marked copy')
    await chatRuns(w, o, 'marked copy')
    await o.stop()
  },
  async fresh() {
    const w = await world('fresh', { auth: null })
    const o = await up(w, neu)
    await signedInChat(w, o, 'no sign-in at all')
    await chatRuns(w, o, 'no sign-in at all')
    check('no sign-in at all: nothing written to ~/.codex/auth.json', !fs.existsSync(w.auth), facts(w))
    await o.stop()
  },
  async key() {
    const w = await world('key', { auth: 'key' })
    await upgradeState(w)
    await w.oldServer?.stop()
    const o = await up(w, neu)
    await signedInChat(w, o, 'API key only')
    await chatRuns(w, o, 'API key only')
    const { id: profile } = await o.api('/api/agent-profiles', { harness: 'codex', name: 'Key' })
    await o.api(`/api/agent-profiles/${profile}/key`, { apiKey: 'sk-fake-three' }, 'PUT')
    const turn = await o.turn(await o.chat(profile), 'with-key')
    const able = (await o.api('/api/harnesses')).harnesses.filter(h => h.id === 'codex').map(h => Boolean(h.canSetApiKey))
    check('the first and the added account both say they accept a key', able.length === 2 && able.every(Boolean), able)
    check('API key only: a key works as an added account', turn.ok && w.backend.keys.at(-1) === 'sk-fake-three', turn)
    await o.stop()
  },
  async firstkey() {
    const w = await world('firstkey', { auth: 'key' })
    await upgradeState(w)
    await w.oldServer?.stop()
    const o = await up(w, neu)
    await o.state()
    const bytes = fs.readFileSync(w.auth, 'utf8')
    await o.api('/api/agent-profiles/codex/key', { apiKey: 'sk-fake-first' }, 'PUT')
    const state = await o.state()
    w.chat ??= await o.chat()
    const turn = await o.turn(w.chat, 'first-key')
    await o.api('/api/agent-profiles/codex/key', { apiKey: 'sk-fake-second' }, 'PUT')
    const next = await o.turn(w.chat, 'second-key')
    await o.stop()
    const leaked = fs.readdirSync(w.data, { recursive: true }).filter(file => /\.log$/.test(file)).some(file => fs.readFileSync(path.join(w.data, file), 'utf8').includes('sk-fake-')) || o.text().includes('sk-fake-')
    check('a key on the first account: works, can be replaced, ~/.codex untouched, not in the logs', state.auth === 'ready' && state.method === 'apiKey' && turn.ok && next.ok && w.backend.keys.at(-1) === 'sk-fake-second' && fs.readFileSync(w.auth, 'utf8') === bytes && !leaked, { state, turn, next, leaked, keys: w.backend.keys, untouched: fs.readFileSync(w.auth, 'utf8') === bytes })
  },
  async refuse() {
    const w = await world('refuse', { auth: 'chatgpt' })
    const before = fs.readFileSync(w.auth, 'utf8')
    const o = await up(w, neu)
    const own = (await o.codex()).canSetApiKey
    const answer = await o.api('/api/agent-profiles/codex/key', { apiKey: 'sk-fake-refused' }, 'PUT').catch(error => error.message)
    const { id: profile } = await o.api('/api/agent-profiles', { harness: 'codex', name: 'Second' })
    await o.codex()
    const able = (await o.api('/api/harnesses')).harnesses.filter(h => h.id === 'codex').map(h => [Boolean(h.profile), Boolean(h.canSetApiKey)])
    check('not Windows: only the added account says it accepts a key', JSON.stringify(able.sort()) === '[[false,false],[true,true]]', able)
    check('not Windows: the first account refuses a key, ~/.codex untouched', !own && /400.*add another Codex account/.test(answer) && fs.readFileSync(w.auth, 'utf8') === before && !w.backend.revoked.length, { own, answer })
    await o.stop()
  },
  async shots() {
    const { chromium } = (await import('node:module')).createRequire(import.meta.url)('playwright')
    const w = await world('shots')
    const o = await up(w, neu)
    await o.state()
    await o.api('/api/ui-state').catch(() => {})
    const browser = await chromium.launch()
    for (const [name, scheme] of [['light', 'light'], ['dark', 'dark']]) {
      const page = await (await browser.newContext({ colorScheme: scheme, deviceScaleFactor: 2, viewport: { width: 1100, height: 760 } })).newPage()
      page.setDefaultTimeout(12000)
      await page.goto(o.url + (process.env.SHOT_PATH || '/settings'))
      await page.getByRole('tab', { name: 'Agents' }).click().catch(() => {})
      await page.getByRole('button', { name: /^OpenAI Codex/ }).first().click().catch(error => console.log(error.message.slice(0, 200)))
      await page.getByRole('button', { name: 'API key', exact: true }).scrollIntoViewIfNeeded().catch(() => {})
      await page.waitForTimeout(500)
      await page.screenshot({ path: `${base}/open-${name}.png` })
    }
    await browser.close()
    await o.stop()
  },
  async busy() {
    for (const [name, account, restart] of [['the same account', 'fake-account'], ['another account', 'other-account'], ['another account, orx restarted after it', 'other-account', true], ['an API key', null]]) {
      const w = await world(`busy-${account}${restart ? '-restart' : ''}`)
      const made = await terminal(w, 'mine')
      const terminalLogin = fs.readFileSync(w.auth, 'utf8')
      let o = await up(w, neu)
      await o.login()
      w.chat = await o.chat()
      const idle = await o.chat()
      await o.turn(idle, 'idle')
      const { id: profile } = await o.api('/api/agent-profiles', { harness: 'codex', name: 'Second' })
      await o.login(profile)
      const extra = await o.chat(profile)
      const { session: imported } = await o.api('/api/chat/native-sessions/import', { projectId: w.project, harness: 'codex', nativeId: made.thread.id, title: 'mine' })
      let release
      w.backend.hold = new Promise(done => (release = done))
      for (const [chat, text] of [[w.chat, 'busy'], [extra, 'extra-busy'], [imported.id, 'imported-busy']]) {
        w.backend.held = false
        await o.send(chat, text)
        await until(`${text} reaches the backend`, () => w.backend.held)
      }
      await o.send(w.chat, 'queued')
      w.backend.account = account ?? 'fake-account'
      const started = Date.now()
      const login = account ? await o.login() : await o.api('/api/agent-profiles/codex/key', { apiKey: 'sk-fake-busy' }, 'PUT').then(() => ({ type: 'complete' }))
      const took = Date.now() - started
      const busy = await o.outcome(w.chat, 'busy')
      w.backend.hold = null
      release()
      const kept = [await o.outcome(extra, 'extra-busy'), await o.outcome(imported.id, 'imported-busy')]
      check(`sign-in with ${name} mid-reply: the chat says why it stopped`, login.type === 'complete' && !busy.ok && busy.error?.includes('Codex stopped because its sign-in changed') && !busy.cause, { busy, took })
      check(`sign-in with ${name} mid-reply: an added account and an imported chat keep running`, kept.every(turn => turn.ok), kept)
      const queued = await o.outcome(w.chat, 'queued').catch(error => ({ error: error.message }))
      check(`sign-in with ${name} mid-reply: a queued message still runs`, queued.ok, queued)
      if (restart) { await o.stop('SIGKILL'); o = await up(w, neu) }
      const tries = [await o.turn(idle, 'idle-after'), await o.turn(w.chat, 'next1'), await o.turn(w.chat, 'next2')]
      check(`sign-in with ${name} mid-reply: the next messages work, terminal login untouched`, tries.every(turn => turn.ok) && fs.readFileSync(w.auth, 'utf8') === terminalLogin && links(w.auth) === 1 && !w.backend.reused.length && (account || w.backend.keys.at(-1) === 'sk-fake-busy'), { tries, ...facts(w) })
      await o.stop()
    }
  },
  async locked() {
    for (const copy of [false, true]) {
      const id = `startup can't delete the ${copy ? 'marked copy' : 'hard link'}`
      const w = await world(`locked-${copy ? 'copy' : 'link'}`)
      await upgradeState(w, { copy })
      await w.oldServer?.stop()
      const bytes = fs.readFileSync(w.auth, 'utf8')
      const unlock = await lock(w.own)
      let o = await up(w, neu)
      const state = await o.state()
      const login = await o.login()
      const key = await o.api('/api/agent-profiles/codex/key', { apiKey: 'sk-fake-locked' }, 'PUT').catch(error => error.message)
      const turn = w.chat && await o.turn(w.chat, 'locked').catch(error => ({ ok: false, error: error.message }))
      const said = text => /could not remove .*auth\.json/.test(text ?? '')
      check(`${id}: Codex does not sign in or run, and says why`, !state.ready && said(state.note) && login.type === 'error' && said(JSON.stringify(login)) && said(key) && !turn?.ok, { state, login, key, turn })
      check(`${id}: the terminal login is untouched`, fs.readFileSync(w.auth, 'utf8') === bytes && w.backend.alive('user') && !w.backend.refreshes.length && !w.backend.revoked.length, facts(w))
      await o.stop()
      await unlock()
      o = await up(w, neu)
      await signedInChat(w, o, `${id}, then a later start`)
      await chatRuns(w, o, `${id}, then a later start`)
      await o.stop()
    }
  },
  async lockedalive() {
    const id = "startup can't delete the shared login while a Codex from before is mid-reply"
    const w = await world('lockedalive')
    let o = await up(w, neu)
    await o.login()
    w.chat = await o.chat()
    await o.turn(w.chat, 'first')
    await until('the title one-shot ends', () => Date.now() - w.backend.last > 4000)
    let release
    w.backend.hold = new Promise(done => (release = done))
    w.backend.held = false
    await o.send(w.chat, 'held')
    await until('the turn reaches the backend', () => w.backend.held)
    await o.stop('SIGKILL')
    fs.rmSync(w.own)
    fs.linkSync(w.auth, w.own)
    fs.writeFileSync(`${w.own}.orx-managed-link`, sha(fs.readFileSync(w.auth)))
    const unlock = await lock(w.own)
    const bytes = fs.readFileSync(w.auth, 'utf8')
    o = await up(w, neu)
    const state = await o.state()
    const held = await o.outcome(w.chat, 'held')
    w.backend.expire('user')
    w.backend.expire('orx')
    w.backend.families.delete('orx')
    w.backend.hold = null
    release()
    const next = await o.turn(w.chat, 'locked')
    check(`${id}: Settings does not call Codex ready, and says why`, !state.ready && /could not remove/.test(state.note), state)
    check(`${id}: that Codex is stopped, the chat says so, the terminal login is untouched`, !held.ok && !next.ok && /could not remove/.test(next.error) && !w.backend.refreshes.length && fs.readFileSync(w.auth, 'utf8') === bytes, { held, next, log: o.text().match(/.*could not remove.*/gi)?.map(line => line.slice(0, 200)), ...facts(w) })
    await o.stop()
    await unlock()
    o = await up(w, neu)
    await signedInChat(w, o, `${id}, then a later start`)
    await chatRuns(w, o, `${id}, then a later start`)
    await o.stop()
  },
  async handover() {
    const w = await world('handover')
    const made = await terminal(w, 'mine')
    let o = await up(w, old)
    await o.login()
    w.chat = await o.chat()
    const { session } = await o.api('/api/chat/native-sessions/import', { projectId: w.project, harness: 'codex', nativeId: made.thread.id, title: 'mine' })
    const before = [await o.turn(w.chat, 'a'), await o.turn(session.id, 'b')]
    const servers = () => fs.readdirSync('/proc').filter(id => /^\d+$/.test(id)).filter(id => { try { return fs.readFileSync(`/proc/${id}/cmdline`, 'utf8').includes('app-server') && fs.readFileSync(`/proc/${id}/environ`, 'utf8').includes(w.root) } catch { return false } }).sort()
    const first = servers()
    await o.stop('SIGKILL')
    o = await up(w, neu)
    const after = [await o.turn(w.chat, 'c'), await o.turn(session.id, 'd')]
    const second = servers()
    check('chats started by one build go on in the other, in the same Codex processes', [...before, ...after].every(turn => turn.ok) && first.length >= 2 && first.join() === second.join(), { before, after, first, second })
    await o.stop()
  },
  async drive() {
    if (drive === '-') return
    const w = await world('drive', { data: path.join(drive, 'orx-data') })
    const o = await up(w, neu)
    await signedInChat(w, o, 'data dir on another drive')
    await chatRuns(w, o, 'data dir on another drive')
    const config = path.join(w.user, 'config.toml'), copy = path.join(w.orx, 'config.toml')
    const same = fs.readFileSync(copy, 'utf8') === fs.readFileSync(config, 'utf8') && links(config) === 1
    const kept = fs.statSync(copy).ino
    await o.chat().then(id => o.turn(id, 'unchanged'))
    const untouched = fs.statSync(copy).ino === kept
    fs.appendFileSync(config, '\n# changed by the user\n')
    const next = await o.turn(await o.chat(), 'changed')
    check('data dir on another drive: settings are copied and follow the user\'s later changes', same && untouched && next.ok && fs.readFileSync(copy, 'utf8').includes('# changed by the user') && current(w, 'user', w.auth), { same, untouched, next, ...facts(w) })
    await o.stop()
  },
  async imported() {
    const w = await world('imported')
    const made = await terminal(w, 'mine')
    const o = await up(w, neu)
    await signedInChat(w, o, 'imported')
    const { session } = await o.api('/api/chat/native-sessions/import', { projectId: w.project, harness: 'codex', nativeId: made.thread.id, title: 'mine' })
    const own = serial(w.own)
    w.backend.expire('user')
    const turn = await o.turn(session.id, 'imported')
    check('imported chat: runs and refreshes on the terminal login', turn.ok && current(w, 'user', w.auth) && serial(w.own) === own, { turn, ...facts(w) })
    await o.stop()
  },
  async linked() {
    const w = await world('linked')
    await upgradeState(w)
    await w.oldServer?.stop()
    if (!hasOld) { fs.rmSync(w.own); fs.symlinkSync(w.auth, w.own) }
    check('soft links allowed: the released build left a soft link', fs.lstatSync(w.own).isSymbolicLink())
    const o = await up(w, neu)
    await o.state()
    check('soft links allowed: only the link is removed', !fs.existsSync(w.own) && current(w, 'user', w.auth), facts(w))
    await signedInChat(w, o, 'soft links allowed')
    await chatRuns(w, o, 'soft links allowed')
    await o.stop()
  },
}

const groups = { all: ['bug', 'upgrade', 'alive', 'copy', 'fresh', 'key', 'firstkey', 'busy', 'locked', 'lockedalive', 'drive', 'imported'], admin: ['linked'] }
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
