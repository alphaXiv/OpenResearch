import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import http from 'node:http'
import path from 'node:path'
import { AppServer, codexEnv, configArgs, fakeLogin, run, serialOf, startBackend } from './lib.mjs'

const [bin, base, rounds = '1'] = process.argv.slice(2)
const rows = []
const check = (round, id, pass, detail = '') => {
  const verdict = pass === null ? 'INFO' : pass ? 'PASS' : 'FAIL'
  rows.push({ id, verdict })
  console.log(`${verdict} | r${round} | ${id} | ${JSON.stringify(detail).replaceAll('\\n', ' ').slice(0, 1200)}`)
}
const serial = file => {
  try { return serialOf(JSON.parse(fs.readFileSync(file, 'utf8')).tokens.access_token) } catch (error) { return error.code ?? error.message }
}
const links = file => { try { return fs.statSync(file).nlink } catch (error) { return error.code } }

// One sign-in per family: a refresh token works once, and access tokens die on demand.
async function issuer() {
  const inner = await startBackend()
  const state = { inner, families: new Map(), live: new Set(), refreshes: [], reused: [], revoked: [], next: 100 }
  state.grant = name => {
    const n = state.next++
    const login = fakeLogin(n)
    state.families.set(name, { refresh: login.tokens.refresh_token, serial: n })
    state.live.add(n)
    return login
  }
  state.expire = name => state.live.delete(state.families.get(name).serial)
  state.alive = name => state.families.has(name)
  const server = http.createServer((req, res) => {
    const chunks = []
    req.on('data', chunk => chunks.push(chunk))
    req.on('end', async () => {
      const body = Buffer.concat(chunks)
      const text = body.toString()
      const url = req.url.split('?')[0]
      const json = (status, value) => { res.writeHead(status, { 'content-type': 'application/json' }); res.end(JSON.stringify(value)) }
      if (url === '/api/accounts/deviceauth/usercode') return json(200, { device_auth_id: 'fake-device', user_code: 'ABCD-1234', interval: '1' })
      if (url === '/api/accounts/deviceauth/token') return json(200, { authorization_code: 'fake-code', code_challenge: 'c', code_verifier: 'v' })
      if (url === '/oauth/token') {
        if (text.includes('authorization_code')) {
          const { id_token, access_token, refresh_token } = state.grant('orx').tokens
          return json(200, { id_token, access_token, refresh_token })
        }
        if (text.includes('token-exchange')) return json(400, { error: 'none' })
        const found = [...state.families].find(([, family]) => text.includes(`"${family.refresh}"`))
        if (!found) { state.reused.push(text.match(/fake-refresh-\d+/)?.[0]); return json(401, { error: { message: 'used', code: 'refresh_token_reused' } }) }
        state.refreshes.push(found[0])
        const { id_token, access_token, refresh_token } = state.grant(found[0]).tokens
        return json(200, { id_token, access_token, refresh_token })
      }
      if (url === '/oauth/revoke') {
        const found = [...state.families].find(([, family]) => text.includes(family.refresh))
        state.revoked.push(found?.[0] ?? 'unknown')
        if (found) { state.live.delete(found[1].serial); state.families.delete(found[0]) }
        return json(200, {})
      }
      if (url.endsWith('/responses')) {
        const used = serialOf((req.headers.authorization ?? '').replace('Bearer ', ''))
        if (!state.live.has(used)) return json(401, { error: { message: 'fake: token expired', code: 'token_expired' } })
      }
      const upstream = http.request(inner.url + req.url, { method: req.method, headers: req.headers }, answer => { res.writeHead(answer.statusCode, answer.headers); answer.pipe(res) })
      upstream.end(body)
    })
  })
  server.on('upgrade', (req, socket) => socket.end('HTTP/1.1 426 Upgrade Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n'))
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  state.url = `http://127.0.0.1:${server.address().port}`
  state.close = () => { server.closeAllConnections(); server.close(); inner.close() }
  return state
}

async function world(name, share) {
  const root = path.join(base, `Jöhn Döe ${name}`)
  const w = { user: path.join(root, '.codex'), orx: path.join(root, 'orx data', 'agents', 'codex'), cwd: path.join(root, 'work') }
  for (const dir of Object.values(w)) fs.mkdirSync(dir, { recursive: true })
  w.auth = path.join(w.user, 'auth.json')
  w.own = path.join(w.orx, 'auth.json')
  w.backend = await issuer()
  fs.writeFileSync(w.auth, JSON.stringify(w.backend.grant('user')))
  if (share === 'hard') fs.linkSync(w.auth, w.own)
  if (share === 'copy') fs.copyFileSync(w.auth, w.own)
  return w
}
const open = async (w, home) => {
  const app = await AppServer.open(bin, w.backend, home)
  const { thread } = await app.call('thread/start', { cwd: w.cwd, model: 'gpt-5.4', sandbox: 'read-only', approvalPolicy: 'never' })
  return { app, thread, turn: text => app.turn(thread.id, `PROBE:${text}`).catch(error => ({ status: error.message })) }
}
const oneTurn = async (w, home, text) => {
  const chat = await open(w, home)
  const turn = await chat.turn(text)
  await chat.app.close()
  return { ...turn, thread: chat.thread }
}
const login = w => run(bin, ['login', '--device-auth', '--experimental_issuer', w.backend.url, ...configArgs(w.backend)], { env: codexEnv(w.backend, w.orx) })
const state = w => ({ user: serial(w.auth), userLinks: links(w.auth), orx: serial(w.own), refreshes: w.backend.refreshes, reused: w.backend.reused, revoked: w.backend.revoked })
const died = turn => ({ status: turn.status, error: turn.error?.message })

const cases = {
  async 'A the bug: hard link'(round, id) {
    const w = await world(`a${round}`, 'hard')
    const chat = await open(w, w.orx)
    w.backend.expire('user')
    const turn = await chat.turn('refresh')
    await chat.app.close()
    w.backend.expire('user')
    const terminal = await oneTurn(w, w.user, 'terminal')
    check(round, `${id}: refresh in orx is not saved and the terminal Codex dies`, w.backend.refreshes.length === 1 && serial(w.auth) === 100 && terminal.status !== 'completed', { ...state(w), orxTurn: died(turn), terminal: died(terminal) })
    return w
  },
  async 'B danger: sign in over the shared name'(round, id) {
    for (const share of ['hard', 'copy']) {
      const w = await world(`b${share}${round}`, share)
      const { code, out } = await login(w)
      check(round, `${id} (${share}) revokes the user's own login`, w.backend.revoked.includes('user'), { ...state(w), code, out: out.slice(-200) })
      w.backend.close()
    }
  },
  async 'C the design'(round, id) {
    const w = await world(`c${round}`, 'hard')
    const before = fs.readFileSync(w.auth, 'utf8')
    fs.unlinkSync(w.own)
    check(round, `${id}: removing orx's name keeps ~/.codex/auth.json whole, one link`, fs.readFileSync(w.auth, 'utf8') === before && links(w.auth) === 1, state(w))
    w.backend.expire('user')
    const terminal = await oneTurn(w, w.user, 'terminal-refresh')
    check(round, `${id}: the terminal Codex refreshes and saves again`, terminal.status === 'completed' && serial(w.auth) === 101, { ...state(w), turn: died(terminal) })
    const { code, out } = await login(w)
    check(round, `${id}: sign in to the orx folder, nothing revoked, user file untouched`, code === 0 && serial(w.own) === 102 && serial(w.auth) === 101 && !w.backend.revoked.length, { ...state(w), code, out: code ? out.slice(-300) : '' })
    const chat = await open(w, w.orx)
    const first = await chat.turn('one')
    w.backend.expire('orx')
    const refreshed = await chat.turn('refresh')
    await chat.app.close()
    check(round, `${id}: forced refresh in orx is saved in orx only`, first.status === 'completed' && refreshed.status === 'completed' && serial(w.own) === 103 && serial(w.auth) === 101 && links(w.own) === 1, { ...state(w), turn: died(refreshed) })
    w.backend.expire('orx')
    const app = await AppServer.open(bin, w.backend, w.orx)
    await app.call('thread/resume', { threadId: chat.thread.id, path: chat.thread.path })
    const resumed = await app.turn(chat.thread.id, 'PROBE:again').catch(error => ({ status: error.message }))
    await app.close()
    check(round, `${id}: after a restart the same chat resumes and refreshes again`, resumed.status === 'completed' && serial(w.own) === 104, { ...state(w), turn: died(resumed) })
    w.backend.expire('orx')
    w.backend.expire('user')
    const both = await Promise.all([oneTurn(w, w.orx, 'orx'), oneTurn(w, w.user, 'user')])
    check(round, `${id}: both logins refresh at the same time and live`, both.every(turn => turn.status === 'completed') && !w.backend.reused.length, { ...state(w), turns: both.map(died) })
    const out1 = await run(bin, ['logout', ...configArgs(w.backend)], { env: codexEnv(w.backend, w.user) })
    const after = await oneTurn(w, w.orx, 'after-terminal-logout')
    check(round, `${id}: terminal logout leaves the orx login alone`, out1.code === 0 && after.status === 'completed' && !w.backend.revoked.includes('orx'), { ...state(w), turn: died(after) })
    const again = await login(w)
    check(round, `${id}: signing in again revokes only the old orx login`, again.code === 0 && w.backend.revoked.filter(name => name === 'user').length === 1, state(w))
    return w
  },
  async 'D a chat kept alive across the change'(round, id) {
    for (const share of ['hard', 'copy']) {
      const w = await world(`d${share}${round}`, share)
      const chat = await open(w, w.orx)
      const loaded = await chat.turn('load')
      fs.unlinkSync(w.own)
      const during = await chat.turn('still-valid')
      w.backend.expire('user')
      const turn = await chat.turn('refresh')
      check(round, `${id} (${share}): never spends the user's refresh token`, loaded.status === 'completed' && !w.backend.refreshes.length && w.backend.alive('user') && serial(w.own) === 'ENOENT', { ...state(w), during: died(during), turn: died(turn) })
      const terminal = await oneTurn(w, w.user, 'terminal')
      check(round, `${id} (${share}): the terminal login still refreshes`, terminal.status === 'completed', { ...state(w), turn: died(terminal) })
      await login(w)
      const picked = await chat.turn('after-sign-in')
      await chat.app.close()
      check(round, `${id} (${share}): the old process after the new sign-in`, null, { ...state(w), turn: died(picked) })
      w.backend.close()
    }
  },
  async 'E signed out process, then sign in'(round, id) {
    const w = await world(`e${round}`)
    const chat = await open(w, w.orx)
    const before = await chat.turn('signed-out')
    await login(w)
    const after = await chat.turn('signed-in')
    await chat.app.close()
    check(round, `${id}: does a running signed-out process pick the login up`, null, { before: died(before), after: died(after) })
    return w
  },
  async 'F an API key in the orx folder'(round, id) {
    const w = await world(`f${round}`)
    fs.writeFileSync(w.auth, JSON.stringify({ auth_mode: 'apikey', OPENAI_API_KEY: 'sk-fake-not-a-key' }))
    fs.linkSync(w.auth, w.own)
    const linked = await login({ ...w, orx: w.user })
    check(round, `${id}: hard linked, a ChatGPT sign in from the terminal fails to save`, null, { ...state(w), code: linked.code, out: linked.out.slice(-250) })
    return w
  },
}

console.log(`codex ${(await run(bin, ['--version'], {})).out.trim()} on ${process.platform}, node ${process.version}`)
for (let round = 1; round <= Number(rounds); round++) {
  for (const [id, job] of Object.entries(cases)) {
    try { (await job(round, id))?.backend.close() } catch (error) { check(round, `${id} stopped early`, false, error.stack) }
  }
}
console.log(`\nSUMMARY ${rows.filter(row => row.verdict === 'PASS').length} pass, ${rows.filter(row => row.verdict === 'FAIL').length} fail`)
process.exit(rows.some(row => row.verdict === 'FAIL') ? 1 : 0)
