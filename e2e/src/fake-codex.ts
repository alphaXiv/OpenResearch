import { appendFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import type { Step } from './agent.ts'

type Message = { id?: number | string; method?: string; params?: any; result?: any; error?: any }
type Turn = { threadId: string; id: string; abort: AbortController; items: object[] }

const control = process.env.ORX_E2E_AGENT
const log = process.env.ORX_E2E_AGENT_LOG
const MODEL = 'gpt-e2e'

if (process.argv[2] === '--version') {
  process.stdout.write('codex-cli 0.144.0\n')
  process.exit(0)
}
if (process.argv[2] !== 'app-server') {
  process.stderr.write(`the e2e Codex does not script \`codex ${process.argv.slice(2).join(' ')}\`\n`)
  process.exit(1)
}

const reverse = new Map<string, (message: Message) => void>()
const turns = new Map<string, Turn>()
const history = new Map<string, { id: string; items: object[] }[]>()
let nextId = 0
let turn: Turn | undefined

function send(message: Message) {
  const line = JSON.stringify(message)
  if (log) appendFileSync(log, `${process.pid} codex → ${line}\n`)
  process.stdout.write(`${line}\n`)
}

const notify = (method: string, params: object) => send({ method, params })

function ask(method: string, params: object): Promise<Message> {
  const id = nextId++
  send({ id, method, params })
  return new Promise((resolve) => reverse.set(String(id), resolve))
}

async function post(route: string, body?: object, signal?: AbortSignal) {
  return fetch(`${control}${route}`, { method: 'POST', body: body && JSON.stringify(body), signal })
}

function item(current: Turn, value: { id: string; type: string; [key: string]: unknown }, delta?: { method: string; text: string }) {
  const scope = { threadId: current.threadId, turnId: current.id }
  notify('item/started', { ...scope, item: { ...value, ...(delta ? { text: '', summary: [] } : {}) } })
  if (delta) notify(delta.method, { ...scope, itemId: value.id, delta: delta.text })
  notify('item/completed', { ...scope, item: value })
  current.items.push(value)
}

async function play(current: Turn, steps: Step[]) {
  for (const step of steps) {
    const id = `item-${nextId++}`
    if ('say' in step) item(current, { id, type: 'agentMessage', text: step.say }, { method: 'item/agentMessage/delta', text: step.say })
    else if ('think' in step) item(current, { id, type: 'reasoning', summary: [step.think], content: [] }, { method: 'item/reasoning/summaryTextDelta', text: step.think })
    else if ('hold' in step) await post(`/hold/${encodeURIComponent(step.hold)}`, undefined, current.abort.signal)
    else if ('permission' in step) {
      const scope = { threadId: current.threadId, turnId: current.id, itemId: id }
      const answer = await ask('item/commandExecution/requestApproval', { ...scope, command: step.permission, cwd: process.cwd() })
      const accepted = answer.result?.decision === 'accept'
      notify('serverRequest/resolved', { threadId: current.threadId, requestId: answer.id })
      item(current, { id, type: 'commandExecution', command: step.permission, cwd: process.cwd(), status: accepted ? 'completed' : 'declined', exitCode: accepted ? 0 : null, aggregatedOutput: '' })
    } else if ('exit' in step) process.exit(step.exit)
    else throw new Error(`the e2e Codex cannot play ${JSON.stringify(step)}`)
  }
}

async function start(request: Message) {
  const { threadId, input } = request.params
  const current: Turn = { threadId, id: `turn-${nextId++}`, abort: new AbortController(), items: [] }
  turn = current
  turns.set(current.id, current)
  send({ id: request.id, result: { turn: { id: current.id, status: 'inProgress', items: [] } } })
  notify('turn/started', { threadId, turn: { id: current.id, status: 'inProgress', items: [] } })
  const text = input.map((block: { text?: string }) => block.text ?? '').join('\n')
  let status = 'completed'
  try {
    const steps = control ? ((await (await post('/turn', { text })).json()) as Step[]) : [{ say: 'ORX_E2E_AGENT is not set' }]
    await play(current, steps)
  } catch (error) {
    if (!current.abort.signal.aborted) throw error
    status = 'interrupted'
  }
  if (turn === current) turn = undefined
  history.get(threadId)?.push({ id: current.id, items: current.items })
  notify('thread/tokenUsage/updated', {
    threadId,
    turnId: current.id,
    tokenUsage: {
      total: { inputTokens: 1200, cachedInputTokens: 0, outputTokens: 80, reasoningOutputTokens: 0, totalTokens: 1280 },
      last: { inputTokens: 1200, cachedInputTokens: 0, outputTokens: 80, reasoningOutputTokens: 0, totalTokens: 1280 },
      modelContextWindow: 200_000,
    },
  })
  notify('turn/completed', { threadId, turn: { id: current.id, status, items: [] } })
}

async function compact(request: Message) {
  const { threadId } = request.params
  send({ id: request.id, result: {} })
  const id = `turn-${nextId++}`
  notify('turn/started', { threadId, turn: { id, status: 'inProgress', items: [] } })
  notify('item/completed', { threadId, turnId: id, item: { id: `item-${nextId++}`, type: 'contextCompaction' } })
  notify('turn/completed', { threadId, turn: { id, status: 'completed', items: [] } })
}

function handle(message: Message) {
  if (message.method === undefined) {
    reverse.get(String(message.id))?.(message)
    reverse.delete(String(message.id))
    return
  }
  const reply = (result: object) => send({ id: message.id, result })
  const params = message.params ?? {}
  switch (message.method) {
    case 'initialize':
      return reply({ userAgent: 'codex-e2e/0.144.0' })
    case 'initialized':
      return
    case 'model/list':
      return reply({
        data: [{
          id: MODEL, model: MODEL, displayName: 'GPT E2E', isDefault: true, contextWindow: 200_000,
          supportedReasoningEfforts: [{ reasoningEffort: 'medium' }], defaultReasoningEffort: 'medium',
        }],
      })
    case 'config/read':
      return reply({ config: { model_provider: null, openai_base_url: null } })
    case 'thread/start': {
      const id = `thread-${crypto.randomUUID()}`
      history.set(id, [])
      return reply({ thread: { id }, model: MODEL })
    }
    case 'thread/resume':
      if (!history.has(params.threadId)) history.set(params.threadId, [])
      return reply({ thread: { id: params.threadId }, model: MODEL })
    case 'thread/read':
      return reply({ thread: { id: params.threadId, turns: [...(history.get(params.threadId) ?? []), ...(turn ? [{ id: turn.id, items: turn.items }] : [])] } })
    case 'turn/start':
      return void start(message)
    case 'turn/steer': {
      if (!turn || params.expectedTurnId !== turn.id) return send({ id: message.id, error: { code: -32600, message: 'no active turn to steer' } })
      const text = params.input.map((block: { text?: string }) => block.text ?? '').join('\n')
      return void post('/steer', { text }).then(() => reply({ turnId: turn?.id }))
    }
    case 'turn/interrupt':
      turns.get(params.turnId)?.abort.abort()
      return reply({})
    case 'thread/compact/start':
      return void compact(message)
    default:
      if (message.id !== undefined) send({ id: message.id, error: { code: -32601, message: `${message.method} is not scripted` } })
  }
}

const input = createInterface({ input: process.stdin })
input.on('line', (line) => {
  if (log) appendFileSync(log, `${process.pid} codex ← ${line}\n`)
  handle(JSON.parse(line))
})
input.on('close', () => process.exit(0))
