import { spawn } from 'node:child_process'
import fs from 'node:fs'
import http from 'node:http'
import path from 'node:path'
import zlib from 'node:zlib'

const b64 = value => Buffer.from(JSON.stringify(value)).toString('base64url')
export const fakeJwt = serial =>
  [
    b64({ alg: 'none', typ: 'JWT' }),
    b64({
      email: 'fake@example.invalid',
      exp: Math.floor(Date.now() / 1000) + 86400 * 9,
      iat: Math.floor(Date.now() / 1000),
      serial,
      'https://api.openai.com/auth': {
        chatgpt_plan_type: 'pro',
        chatgpt_account_id: 'fake-account',
        chatgpt_user_id: 'fake-user',
      },
    }),
    Buffer.from('fake-signature').toString('base64url'),
  ].join('.')

export const fakeLogin = serial => ({
  auth_mode: 'chatgpt',
  OPENAI_API_KEY: null,
  tokens: {
    id_token: fakeJwt(serial),
    access_token: fakeJwt(serial),
    refresh_token: `fake-refresh-${serial}`,
    account_id: 'fake-account',
  },
  last_refresh: new Date().toISOString(),
})

export const serialOf = token => {
  try {
    return JSON.parse(Buffer.from(token.split('.')[1], 'base64url')).serial
  } catch {
    return null
  }
}

const textOf = item =>
  typeof item.content === 'string'
    ? item.content
    : (item.content ?? []).map(part => part.text ?? '').join('\n')

const decode = (raw, encoding) =>
  encoding === 'zstd'
    ? zlib.zstdDecompressSync(raw)
    : encoding === 'gzip'
      ? zlib.gunzipSync(raw)
      : raw

export async function startBackend() {
  const state = {
    valid: null,
    requests: [],
    log: [],
    refreshes: 0,
    reused: 0,
    revokes: 0,
    serial: 100,
    refreshToken: 'fake-refresh-1',
    accounts: {
      accounts: [
        {
          id: 'fake-account',
          workspace_backend_origin: 'https://backend.invalid',
          account_routing_override: 'NO_CONSTRAINT',
        },
      ],
      default_account_id: 'fake-account',
      account_ordering: ['fake-account'],
    },
  }
  let response = 0
  const server = http.createServer((req, res) => {
    const chunks = []
    req.on('data', chunk => chunks.push(chunk))
    req.on('end', () => {
      const url = req.url.split('?')[0]
      const serial = serialOf((req.headers.authorization ?? '').replace('Bearer ', ''))
      state.log.push(`${req.method} ${url} serial=${serial}`)
      const json = (status, body) => {
        res.writeHead(status, { 'content-type': 'application/json' })
        res.end(JSON.stringify(body))
      }
      if (url === '/oauth/token') {
        const offered = Buffer.concat(chunks).toString()
        if (!offered.includes(state.refreshToken)) {
          state.reused++
          return json(401, {
            error: { message: 'fake: refresh token already used', code: 'refresh_token_reused' },
          })
        }
        state.refreshes++
        const next = state.serial++
        state.valid = next
        const { id_token, access_token, refresh_token } = fakeLogin(next).tokens
        state.refreshToken = refresh_token
        return json(200, { id_token, access_token, refresh_token })
      }
      if (url === '/oauth/revoke') {
        state.revokes++
        return json(200, {})
      }
      if (url.endsWith('/accounts/check')) return json(200, state.accounts)
      if (!url.endsWith('/responses')) return json(404, { error: { message: 'fake: none' } })
      if (state.valid !== null && serial !== state.valid) {
        return json(401, { error: { message: 'fake: token expired', code: 'token_expired' } })
      }
      const body = JSON.parse(decode(Buffer.concat(chunks), req.headers['content-encoding']))
      state.requests.push(body)
      const id = `resp_${++response}`
      const input = body.input ?? []
      const lastUser = input.findLastIndex(
        item => item.role === 'user' && /PROBE:/.test(textOf(item)),
      )
      const command = lastUser < 0 ? '' : [...textOf(input[lastUser]).matchAll(/PROBE:([\w-]+)/g)].at(-1)[1]
      const answered = input
        .slice(lastUser + 1)
        .some(item => /function_call_output|custom_tool_call_output/.test(item.type))
      const tools = (body.tools ?? []).flatMap(tool =>
        tool.type === 'namespace'
          ? tool.tools.map(inner => ({ ...inner, namespace: tool.name }))
          : [tool],
      )
      const spawnTool = tools.find(tool => tool.name === 'spawn_agent')
      const item =
        command === 'spawn' && !answered && spawnTool
          ? {
              type: 'function_call',
              id: `fc_${response}`,
              call_id: `call_${response}`,
              name: 'spawn_agent',
              ...(spawnTool.namespace && { namespace: spawnTool.namespace }),
              arguments: JSON.stringify({
                message: 'PROBE:child say hello',
                ...(spawnTool.parameters?.properties?.task_name && { task_name: 'probe_child' }),
              }),
            }
          : {
              type: 'message',
              id: `msg_${response}`,
              role: 'assistant',
              content: [{ type: 'output_text', text: `reply to ${command}`, annotations: [] }],
            }
      res.writeHead(200, { 'content-type': 'text/event-stream' })
      const send = event => res.write(`event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`)
      send({ type: 'response.created', response: { id } })
      send({ type: 'response.output_item.added', output_index: 0, item })
      send({ type: 'response.output_item.done', output_index: 0, item })
      send({
        type: 'response.completed',
        response: {
          id,
          usage: {
            input_tokens: 1,
            input_tokens_details: { cached_tokens: 0 },
            output_tokens: 1,
            output_tokens_details: { reasoning_tokens: 0 },
            total_tokens: 2,
          },
        },
      })
      res.end()
    })
  })
  server.on('upgrade', (req, socket) => {
    state.log.push(`UPGRADE ${req.url}`)
    socket.end('HTTP/1.1 426 Upgrade Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
  })
  await new Promise(done => server.listen(0, '127.0.0.1', done))
  state.url = `http://127.0.0.1:${server.address().port}`
  state.close = () => {
    server.closeAllConnections()
    server.close()
  }
  return state
}

export function files(root, { hidden = false } = {}) {
  const found = []
  const walk = dir => {
    let entries = []
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true })
    } catch {
      return
    }
    for (const entry of entries) {
      const full = path.join(dir, entry.name)
      if (entry.isDirectory()) walk(full)
      else found.push(path.relative(root, full).replaceAll('\\', '/'))
    }
  }
  walk(root)
  return hidden ? found : found.sort()
}

export const configArgs = (backend, extra = []) =>
  [
    `chatgpt_base_url="${backend.url}/backend-api"`,
    `model_providers.fake={name="Fake",base_url="${backend.url}/backend-api/codex",wire_api="responses",requires_openai_auth=true}`,
    'model_provider="fake"',
    'cli_auth_credentials_store="file"',
    'check_for_update_on_startup=false',
    'features.apps=false',
    'features.plugins=false',
    'features.shell_snapshot=false',
    ...extra,
  ].flatMap(value => ['-c', value])

export function codexEnv(backend, home) {
  const env = { ...process.env, CODEX_HOME: home, NO_COLOR: '1' }
  for (const key of Object.keys(env)) {
    if (/^(https?_proxy|all_proxy|OPENAI_API_KEY|CODEX_API_KEY|CODEX_ACCESS_TOKEN)$/i.test(key)) {
      delete env[key]
    }
  }
  env.NO_PROXY = '*'
  env.CODEX_REFRESH_TOKEN_URL_OVERRIDE = `${backend.url}/oauth/token`
  env.CODEX_REVOKE_TOKEN_URL_OVERRIDE = `${backend.url}/oauth/revoke`
  return env
}

const bounded = (promise, label, ms = 45000) => {
  let timer
  return Promise.race([
    promise,
    new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error(`timed out: ${label}`)), ms)
    }),
  ]).finally(() => clearTimeout(timer))
}

export function run(bin, args, options) {
  const child = spawn(bin, args, { stdio: ['ignore', 'pipe', 'pipe'], ...options })
  let out = ''
  child.stdout.on('data', data => (out += data))
  child.stderr.on('data', data => (out += data))
  return bounded(
    new Promise((done, reject) => {
      child.on('error', reject)
      child.on('close', code => done({ code, out }))
    }),
    args.join(' '),
    60000,
  ).finally(() => child.kill())
}

export class AppServer {
  constructor(bin, backend, home, extra = []) {
    this.waiting = new Map()
    this.events = []
    this.listeners = new Set()
    this.next = 1
    this.stderr = ''
    this.child = spawn(bin, ['app-server', ...configArgs(backend, extra)], {
      env: codexEnv(backend, home),
      stdio: ['pipe', 'pipe', 'pipe'],
    })
    this.exited = new Promise(done => this.child.on('close', done))
    this.child.stderr.on('data', data => (this.stderr += data))
    let buffer = ''
    this.child.stdout.on('data', data => {
      buffer += data
      const lines = buffer.split('\n')
      buffer = lines.pop()
      for (const line of lines.filter(Boolean)) this.receive(JSON.parse(line))
    })
  }

  static async open(...args) {
    const server = new AppServer(...args)
    await server.call('initialize', {
      clientInfo: { name: 'openresearch', title: 'probe', version: '0' },
      capabilities: { experimentalApi: true },
    })
    server.send({ method: 'initialized', params: {} })
    return server
  }

  send(message) {
    this.child.stdin.write(`${JSON.stringify(message)}\n`)
  }

  receive(message) {
    const waiter = this.waiting.get(message.id)
    if (waiter && !message.method) {
      this.waiting.delete(message.id)
      if (message.error) waiter.reject(new Error(JSON.stringify(message.error)))
      else waiter.resolve(message.result)
      return
    }
    if (message.id !== undefined) {
      this.send({ id: message.id, error: { code: -32601, message: 'unsupported' } })
    }
    this.events.push(message)
    for (const listener of this.listeners) listener(message)
  }

  call(method, params) {
    const id = this.next++
    const answer = new Promise((resolve, reject) => this.waiting.set(id, { resolve, reject }))
    this.send({ id, method, params })
    return bounded(answer, method)
  }

  event(match, label) {
    const past = this.events.find(match)
    if (past) return Promise.resolve(past)
    let listener
    return bounded(
      new Promise(done => {
        listener = message => match(message) && done(message)
        this.listeners.add(listener)
      }),
      label,
    ).finally(() => this.listeners.delete(listener))
  }

  async turn(threadId, text) {
    const { turn } = await this.call('turn/start', { threadId, input: [{ type: 'text', text }] })
    const done = await this.event(
      event => event.method === 'turn/completed' && event.params.turn.id === turn.id,
      `turn ${text}`,
    )
    return done.params.turn
  }

  async close() {
    this.child.stdin.end()
    await bounded(this.exited, 'app-server exit', 15000).catch(() => this.child.kill())
  }
}
