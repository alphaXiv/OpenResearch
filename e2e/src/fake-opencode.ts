import { appendFileSync } from 'node:fs'
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http'
import type { AddressInfo } from 'node:net'
import { DatabaseSync } from 'node:sqlite'
import type { Fault, SteerFault, Step } from './agent.ts'

type Message = { id: string; type: 'user' | 'assistant'; text?: string; content?: object[]; time?: { created: number; completed: number | null }; error?: object }
type Permission = { id: string; action: string; message: string; resources: string[]; metadata: { input: object }; answer: (decision: string) => void }
type Session = {
  id: string
  messages: Message[]
  inbox: { id: string; text: string; held?: boolean }[]
  permissions: Permission[]
  running?: AbortController
  outcome: string | null
  compaction?: { id: string; status: string; error?: string }
}

const control = process.env.ORX_E2E_AGENT
const log = process.env.ORX_E2E_AGENT_LOG
const database = new DatabaseSync(process.env.OPENCODE_DB ?? ':memory:')
database.exec(`
  PRAGMA busy_timeout = 5000;
  BEGIN IMMEDIATE;
  CREATE TABLE IF NOT EXISTS session_v2 (id TEXT PRIMARY KEY, directory TEXT, parent_id TEXT, time_updated INTEGER);
  CREATE TABLE IF NOT EXISTS session_message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT);
  CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT);
  CREATE TABLE IF NOT EXISTS migration (id TEXT PRIMARY KEY, time_completed INTEGER);
  INSERT OR IGNORE INTO migration (id, time_completed) VALUES ('20260910120000_clear_v1_session_permission', 1);
  COMMIT;
`)
const sessions = new Map<string, Session>()
const listeners = new Set<ServerResponse>()
let nextId = 0

const note = (line: string) => log && appendFileSync(log, `opencode ${process.pid} ${line}\n`)
const id = (prefix: string) => `${prefix}_${process.pid}${String(nextId++).padStart(6, '0')}`

function emit(type: string, data: object, durable?: boolean) {
  const line = JSON.stringify({ type, data, ...(durable ? { durable: true } : {}) })
  note(`event ${line}`)
  for (const listener of listeners) listener.write(`data: ${line}\n\n`)
}

async function post<T>(route: string, body: object): Promise<T> {
  const response = await fetch(`${control}${route}`, { method: 'POST', body: JSON.stringify(body) })
  if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
  return (await response.json()) as T
}

async function hold(name: string, signal?: AbortSignal) {
  await fetch(`${control}/hold/${encodeURIComponent(name)}`, { method: 'POST', signal })
}

async function fault(method: string): Promise<Fault> {
  if (!control) return {}
  const found = await post<Fault>('/fault', { method })
  if (found.hold) await hold(found.hold)
  return found
}

function session(id: string) {
  let found = sessions.get(id)
  if (!found && database.prepare('SELECT 1 FROM session_v2 WHERE id = ?').get(id)) {
    found = { id, messages: [], inbox: [], permissions: [], outcome: null }
    sessions.set(id, found)
  }
  return found
}

function say(chat: Session, text: string, messageId = id('msg')) {
  const sessionID = chat.id
  emit('session.step.started', { sessionID, assistantMessageID: messageId, agent: 'build', model: { providerID: 'e2e', id: 'e2e-model' } })
  emit('session.text.started', { sessionID, assistantMessageID: messageId })
  emit('session.text.delta', { sessionID, assistantMessageID: messageId, ordinal: 0, delta: text })
  emit('session.text.ended', { sessionID, assistantMessageID: messageId, ordinal: 0, text })
  chat.messages = chat.messages.filter((message) => message.id !== messageId)
  chat.messages.push({ id: messageId, type: 'assistant', content: [{ type: 'text', text }], time: { created: Date.now(), completed: Date.now() } })
  emit('session.step.ended', { sessionID, assistantMessageID: messageId }, true)
}

function deliver(chat: Session, item: { id: string; text: string }, announce = true) {
  chat.inbox = chat.inbox.filter((waiting) => waiting.id !== item.id)
  chat.messages.push({ id: item.id, type: 'user', text: item.text, time: { created: Date.now(), completed: Date.now() } })
  if (announce) emit('session.inbox.delivered', { sessionID: chat.id, inboxID: item.id }, true)
}

async function permission(chat: Session, command: string, signal: AbortSignal) {
  const request = { id: id('per'), action: 'shell', message: `Run ${command}`, resources: [command], metadata: { input: { command } } }
  const decision = await new Promise<string>((resolve, reject) => {
    chat.permissions.push({ ...request, answer: resolve })
    signal.addEventListener('abort', () => reject(signal.reason))
    emit('permission.asked', { sessionID: chat.id, id: request.id })
  })
  chat.permissions = chat.permissions.filter((waiting) => waiting.id !== request.id)
  emit('permission.replied', { sessionID: chat.id, id: request.id, decision })
  const messageId = id('msg')
  const tool = { type: 'tool', id: id('call'), name: 'bash', state: { status: decision === 'reject' ? 'error' : 'completed', input: { command }, content: [{ type: 'text', text: decision === 'reject' ? 'denied' : 'approved' }] } }
  chat.messages.push({ id: messageId, type: 'assistant', content: [tool], time: { created: Date.now(), completed: Date.now() } })
  emit('session.step.ended', { sessionID: chat.id, assistantMessageID: messageId }, true)
}

async function execute(chat: Session, first: { id: string; text: string }) {
  const abort = new AbortController()
  chat.running = abort
  chat.outcome = null
  deliver(chat, first)
  const steps = control ? await post<Step[]>('/turn', { text: first.text }) : []
  try {
    for (const step of steps) {
      if ('say' in step) say(chat, step.say)
      else if ('hold' in step) await hold(step.hold, abort.signal)
      else if ('permission' in step) await permission(chat, step.permission, abort.signal)
      else if ('nativeRetry' in step) {
        const messageId = id('msg')
        const error = { message: 'Provider is overloaded' }
        emit('session.retry.scheduled', { sessionID: chat.id, assistantMessageID: messageId, attempt: 1, at: Date.now() + 60_000, error })
        await hold(step.nativeRetry, abort.signal)
        say(chat, 'Retried the request.', messageId)
      } else if ('exit' in step) process.exit(step.exit)
    }
  } catch (error) {
    if (!abort.signal.aborted) throw error
    return
  }
  chat.running = undefined
  chat.outcome = 'succeeded'
  emit('session.execution.succeeded', { sessionID: chat.id }, true)
  const next = chat.inbox.find((item) => !item.held)
  if (next) void execute(chat, next)
}

async function steer(chat: Session, item: { id: string; text: string }, response: ServerResponse) {
  const found: SteerFault = control ? await post<SteerFault>('/steer', { text: item.text }) : {}
  if (found.reject) return reply(response, 400, { error: found.reject })
  if (found.fail !== 'lost') chat.inbox.push({ ...item, held: !!found.hold })
  if (found.fail) reply(response, 500, { error: 'OpenCode failed while admitting the message' })
  else reply(response, 200, { data: { id: item.id } })
  if (found.fail === 'lost') return
  if (found.hold) await hold(found.hold)
  const waiting = chat.inbox.find((entry) => entry.id === item.id)
  if (!waiting) return
  waiting.held = false
  if (!chat.running) return void execute(chat, item)
  deliver(chat, item, !found.quiet)
  if (!found.quiet) say(chat, `Steer received: ${item.text.split('\n').at(-1)}`)
}

function interrupt(chat: Session) {
  const running = chat.running
  if (!running) return
  chat.running = undefined
  chat.permissions = []
  running.abort(new Error('interrupted'))
  chat.outcome = 'interrupted'
  emit('session.execution.interrupted', { sessionID: chat.id }, true)
}

function reply(response: ServerResponse, status: number, body: unknown) {
  note(`→ ${status} ${JSON.stringify(body)}`)
  response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body))
}

async function failed(response: ServerResponse, method: string) {
  const found = await fault(method)
  if (!found.error) return false
  reply(response, found.error.code, { error: found.error.message })
  return true
}

async function handle(request: IncomingMessage, response: ServerResponse) {
  let raw = ''
  for await (const chunk of request) raw += chunk
  const body = raw ? JSON.parse(raw) : {}
  const route = new URL(request.url!, 'http://localhost').pathname
  note(`← ${request.method} ${route} ${raw}`)
  const match = /^\/api(?:\/experimental)?\/session\/([^/]+)(?:\/(.*))?$/.exec(route)
  const get = request.method === 'GET'
  if (get && route === '/api/info') return reply(response, 200, { version: '2.0.6' })
  if (get && route === '/api/plugin') return reply(response, 200, { data: [{ id: 'e2e' }] })
  if (get && route === '/api/model') {
    const model = { id: 'e2e-model', providerID: 'e2e', name: 'OpenCode E2E', enabled: true, capabilities: { input: ['text'] } }
    return reply(response, 200, { data: [model] })
  }
  if (get && route === '/api/integration') return reply(response, 200, { data: [{ id: 'e2e', connections: [{ type: 'api' }] }] })
  if (get && route === '/api/experimental/migration/v1') return reply(response, 200, { status: 'completed' })
  if (get && route === '/api/agent') return reply(response, 200, { data: [{ id: 'build' }] })
  if (route === '/api/experimental/generate') {
    const answer = control ? await post<{ say?: string }>('/one-shot', { text: body.prompt }) : {}
    return reply(response, 200, { data: { text: answer.say ?? '' } })
  }
  if (get && route === '/api/event') {
    response.writeHead(200, { 'content-type': 'text/event-stream' })
    response.write(`data: ${JSON.stringify({ type: 'server.connected', data: {} })}\n\n`)
    listeners.add(response)
    request.socket.once('close', () => listeners.delete(response))
    return
  }
  if (get && route === '/api/session/active') {
    const active = Object.fromEntries([...sessions.values()].filter((chat) => chat.running).map((chat) => [chat.id, {}]))
    return reply(response, 200, { data: active })
  }
  if (request.method === 'POST' && route === '/api/session') {
    const created = id('ses')
    database.prepare('INSERT INTO session_v2 (id, directory, parent_id, time_updated) VALUES (?, ?, NULL, ?)').run(created, body.location?.directory ?? '', Date.now())
    sessions.set(created, { id: created, messages: [], inbox: [], permissions: [], outcome: null })
    return reply(response, 200, { data: { id: created } })
  }
  const chat = match && session(match[1]!)
  if (!match || !chat) return reply(response, 404, { error: `Not found: ${request.method} ${route}` })
  const rest = match[2] ?? ''
  if (get && rest === '') return reply(response, 200, { data: { id: chat.id } })
  if (get && rest === 'export') {
    if (await failed(response, 'export')) return
    return reply(response, 200, { data: { info: { id: chat.id, outcome: chat.outcome, parentID: null }, messages: chat.messages } })
  }
  if (request.method === 'POST' && rest === 'compact') {
    const compactionId = id('compact')
    chat.compaction = { id: compactionId, status: 'running' }
    reply(response, 200, { data: { id: compactionId } })
    if (control) {
      const found = await post<Fault>('/fault', { method: 'compact' })
      if (found.hold) await hold(found.hold)
      if (found.error) {
        chat.compaction.status = 'failed'
        chat.compaction.error = found.error.message
      } else {
        chat.compaction.status = 'completed'
      }
    } else {
      chat.compaction.status = 'completed'
    }
    return
  }
  const compactionMessage = /^message\/(.+)$/.exec(rest)
  if (get && compactionMessage) {
    const compaction = chat.compaction
    if (!compaction || compaction.id !== compactionMessage[1]) {
      return reply(response, 404, { error: 'not found' })
    }
    return reply(response, 200, {
      data: {
        status: compaction.status,
        ...(compaction.error ? { error: { message: compaction.error } } : {}),
      },
    })
  }
  if (rest === 'agent' || rest === 'model') return reply(response, 200, {})
  if (request.method === 'POST' && rest === 'prompt') {
    const item = { id: body.id as string, text: body.text as string }
    if (chat.running) return void steer(chat, item, response)
    reply(response, 200, { data: { id: item.id } })
    chat.inbox.push(item)
    return void execute(chat, item)
  }
  if (get && rest === 'inbox') {
    if (await failed(response, 'inbox.read')) return
    return reply(response, 200, { data: chat.inbox.map(({ id }) => ({ id })) })
  }
  const inbox = /^inbox\/(.+)$/.exec(rest)
  if (request.method === 'DELETE' && inbox) {
    if (await failed(response, 'inbox.delete')) return
    if (!chat.inbox.some((item) => item.id === inbox[1])) return reply(response, 404, { error: 'not in the inbox' })
    chat.inbox = chat.inbox.filter((item) => item.id !== inbox[1])
    return reply(response, 200, {})
  }
  if (request.method === 'POST' && rest === 'interrupt') {
    interrupt(chat)
    return reply(response, 200, {})
  }
  if (get && rest === 'permission') return reply(response, 200, { data: chat.permissions.map(({ answer: _, ...permission }) => permission) })
  const answered = /^permission\/([^/]+)\/reply$/.exec(rest)
  if (request.method === 'POST' && answered) {
    const waiting = chat.permissions.find((permission) => permission.id === answered[1])
    if (!waiting) return reply(response, 404, { error: 'no such permission' })
    waiting.answer(body.decision)
    return reply(response, 200, {})
  }
  if (get && rest === 'form') return reply(response, 200, { data: [] })
  reply(response, 404, { error: `Not scripted: ${request.method} ${route}` })
}

const server = createServer((request, response) => void handle(request, response))
server.listen(0, '127.0.0.1', () => {
  const { port } = server.address() as AddressInfo
  process.stdout.write(`${JSON.stringify({ type: 'ready', url: `http://127.0.0.1:${port}` })}\n`)
})
