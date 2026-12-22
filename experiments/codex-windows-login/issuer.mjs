import http from 'node:http'
import { fakeLogin, serialOf, startBackend } from './lib.mjs'

// One sign-in per family: a refresh token works once, and access tokens die on demand.
export async function issuer() {
  const inner = await startBackend()
  const state = { inner, families: new Map(), live: new Set(), refreshes: [], reused: [], revoked: [], next: 100, keys: [], hold: null, held: false, last: 0 }
  state.grant = name => {
    const n = state.next++
    const login = JSON.parse(JSON.stringify(fakeLogin(n)))
    if (state.account) {
      const swap = token => { const [a, b, c] = token.split('.'); return [a, Buffer.from(Buffer.from(b, 'base64url').toString().replaceAll('fake-account', state.account)).toString('base64url'), c].join('.') }
      login.tokens = { ...login.tokens, account_id: state.account, id_token: swap(login.tokens.id_token), access_token: swap(login.tokens.access_token) }
    }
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
      if (url === '/api/accounts/deviceauth/token' && state.approval) { state.waiting = true; await state.approval }
      if (url === '/api/accounts/deviceauth/token') return json(200, { authorization_code: 'fake-code', code_challenge: 'c', code_verifier: 'v' })
      if (url === '/oauth/token') {
        if (text.includes('authorization_code')) {
          const { id_token, access_token, refresh_token } = state.grant(state.families.has('orx') ? 'extra' : 'orx').tokens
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
        state.last = Date.now()
        const used = serialOf((req.headers.authorization ?? '').replace('Bearer ', ''))
        const key = /Bearer sk-fake/.test(req.headers.authorization ?? '')
        if (key) state.keys.push(req.headers.authorization.slice(7))
        if (state.hold) { state.held = true; await state.hold }
        if (key ? state.badKeys : !state.live.has(used)) return json(401, { error: { message: 'fake: token expired', code: 'token_expired' } })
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

