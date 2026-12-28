import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import type { Fault, SteerFault, Step } from './agent.ts'

type Id = number | string
export type Message = { id?: Id; method?: string; params?: object; result?: { decision?: string; thread?: { id: string } }; error?: object }
type Input = { text?: string }[]
type Params = {
  'thread/start': { cwd: string; config?: { features?: { apps?: boolean }; apps?: object } }
  'thread/resume': { threadId: string; cwd: string }
  'thread/read': { threadId: string }
  'thread/compact/start': { threadId: string }
  'turn/start': { threadId: string; input: Input; sandboxPolicy: { type: string }; collaborationMode?: { mode: string } }
  'turn/steer': { input: Input; expectedTurnId: string }
  'turn/interrupt': { turnId: string }
}
export type Method = keyof Params
export type Request<M extends Method> = { id: Id; method: M; params: Params[M] }
type Item = { id: string; type: string; [key: string]: unknown }
type Turn = { id: string; threadId: string; items: Item[]; abort: AbortController; onCancel?: 'exit' }

const control = process.env.ORX_E2E_AGENT
const log = process.env.ORX_E2E_AGENT_LOG
const reverse = new Map<string, (message: Message) => void>()
const folders = new Map<string, string>()
const turns = new Map<string, Turn>()
let nextId = 0
let active: Turn | undefined
let weeklyReset: number | undefined

function send(message: object) {
  const line = JSON.stringify(message)
  if (log) appendFileSync(log, `codex ${process.pid} → ${line}\n`)
  process.stdout.write(`${line}\n`)
}

const notify = (method: string, params: object) => send({ method, params })

function ask(method: string, params: object): Promise<Message> {
  const id = nextId++
  send({ id, method, params })
  return new Promise((resolve) => reverse.set(String(id), resolve))
}

function started(turn: Turn, item: Item) {
  notify('item/started', { threadId: turn.threadId, turnId: turn.id, item })
}

function completed(turn: Turn, item: Item) {
  turn.items.push(item)
  notify('item/completed', { threadId: turn.threadId, turnId: turn.id, item })
}

function stream(turn: Turn, type: 'agentMessage' | 'reasoning', text: string) {
  const id = `${type}-${nextId++}`
  started(turn, type === 'agentMessage' ? { id, type, text: '' } : { id, type, summary: [], content: [] })
  const delta = type === 'agentMessage' ? 'item/agentMessage/delta' : 'item/reasoning/summaryTextDelta'
  notify(delta, { threadId: turn.threadId, turnId: turn.id, itemId: id, delta: text })
  completed(turn, type === 'agentMessage' ? { id, type, text } : { id, type, summary: [text], content: [] })
}

async function command(turn: Turn, line: string) {
  const id = `command-${nextId++}`
  started(turn, { id, type: 'commandExecution', command: line, status: 'inProgress' })
  const child = spawn('/bin/sh', ['-c', line], { cwd: folders.get(turn.threadId), stdio: ['ignore', 'pipe', 'pipe'] })
  let output = ''
  child.stdout.on('data', (chunk) => {
    output += chunk
    notify('item/commandExecution/outputDelta', { threadId: turn.threadId, turnId: turn.id, itemId: id, delta: String(chunk) })
  })
  child.stderr.on('data', (chunk) => (output += chunk))
  const exitCode = await new Promise<number>((resolve) => child.once('close', (code) => resolve(code ?? 1)))
  completed(turn, { id, type: 'commandExecution', command: line, status: exitCode === 0 ? 'completed' : 'failed', exitCode, aggregatedOutput: output })
}

async function approval(turn: Turn, line: string) {
  const itemId = `approval-${nextId}`
  started(turn, { id: itemId, type: 'commandExecution', command: line, status: 'inProgress' })
  const requestId = nextId
  const answer = await ask('item/commandExecution/requestApproval', { threadId: turn.threadId, turnId: turn.id, itemId, command: line, reason: 'E2E approval' })
  notify('serverRequest/resolved', { threadId: turn.threadId, requestId })
  const accepted = answer.result?.decision === 'accept'
  if (answer.result?.decision === 'cancel') {
    completed(turn, { id: itemId, type: 'commandExecution', command: line, status: 'declined', exitCode: 1, aggregatedOutput: '' })
    turn.abort.abort()
    finish(turn, 'interrupted')
    return
  }
  completed(turn, { id: itemId, type: 'commandExecution', command: line, status: accepted ? 'completed' : 'declined', exitCode: accepted ? 0 : 1, aggregatedOutput: accepted ? 'approved' : '' })
}

function finish(turn: Turn, status: 'completed' | 'interrupted') {
  if (active === turn) active = undefined
  notify('thread/tokenUsage/updated', {
    threadId: turn.threadId,
    turnId: turn.id,
    tokenUsage: {
      total: { inputTokens: 1200, outputTokens: 300, cachedInputTokens: 0, reasoningOutputTokens: 40 },
      last: { inputTokens: 1200, outputTokens: 300, cachedInputTokens: 0, reasoningOutputTokens: 40 },
      modelContextWindow: 200000,
    },
  })
  notify('turn/completed', { threadId: turn.threadId, turn: { id: turn.id, status, items: [] } })
}

async function play(turn: Turn, text: string) {
  const steps = control ? ((await (await fetch(`${control}/turn`, { method: 'POST', body: JSON.stringify({ text }) })).json()) as Step[]) : []
  try {
    for (const step of steps) {
      if ('usageLimit' in step) {
        const delay = existsSync(`${process.env.HOME}/hold-reset`) ? 7200 : 3600
        const resetsAt = Math.ceil(Date.now() / 1000) + delay
        if (step.usageLimit === 'weekly') weeklyReset = resetsAt
        const primary = { usedPercent: 100, windowDurationMins: weeklyReset ? 10080 : 300, resetsAt }
        if (step.usageLimit === 'model') {
          const other = { ...primary, resetsAt: resetsAt + 3600 }
          notify('account/rateLimits/updated', { rateLimits: { limitId: 'codex_other', normalModelSlug: 'gpt-other', primary: other } })
          notify('account/rateLimits/updated', { rateLimits: { limitId: 'codex_gpt_e2e', limitName: 'GPT E2E', normalModelSlug: model.id, primary } })
        } else if (step.usageLimit !== 'unknown') notify('account/rateLimits/updated', { rateLimits: { limitId: 'codex', primary } })
        const error = { message: 'You hit your usage limit.', codexErrorInfo: 'usageLimitExceeded' }
        active = undefined
        notify('turn/completed', { threadId: turn.threadId, turn: { id: turn.id, status: 'failed', error, items: [] } })
        return
      }
      if ('subagent' in step) {
        const threadId = `thread-sub-${nextId++}`
        const subTurn = `turn-${nextId++}`
        completed(turn, { id: `spawn-${nextId++}`, type: 'collabAgentToolCall', tool: 'spawnAgent', receiverThreadIds: [threadId], status: 'inProgress' })
        finish(turn, 'completed')
        notify('turn/started', { threadId, turn: { id: subTurn, status: 'inProgress', items: [] } })
        await fetch(`${control}/hold/${encodeURIComponent(step.subagent)}`, { method: 'POST' })
        const id = `agentMessage-${nextId++}`
        const item = { id, type: 'agentMessage', text: 'The sub-agent finished reading.' }
        notify('item/started', { threadId, turnId: subTurn, item: { ...item, text: '' } })
        notify('item/completed', { threadId, turnId: subTurn, item })
        notify('turn/completed', { threadId, turn: { id: subTurn, status: 'completed', items: [] } })
        return
      }
      if ('nativeRetry' in step) {
        notify('error', { threadId: turn.threadId, turnId: turn.id, error: { message: 'Reconnecting... 1/5' }, willRetry: true })
        await fetch(`${control}/hold/${encodeURIComponent(step.nativeRetry)}`, { method: 'POST', signal: turn.abort.signal })
      } else if ('denied' in step) notify('item/autoApprovalReview/completed', { threadId: turn.threadId, turnId: turn.id, review: { status: 'denied', rationale: step.denied } })
      else if ('say' in step) stream(turn, 'agentMessage', step.say)
      else if ('think' in step) stream(turn, 'reasoning', step.think)
      else if ('plan' in step) {
        const id = `plan-${nextId++}`
        started(turn, { id, type: 'plan', text: '' })
        notify('item/plan/delta', { threadId: turn.threadId, turnId: turn.id, itemId: id, delta: step.plan })
        completed(turn, { id, type: 'plan', text: step.plan })
      } else if ('run' in step) await command(turn, step.run)
      else if ('permission' in step) {
        await approval(turn, step.permission)
        if (turn.abort.signal.aborted) return
      }
      else if ('hold' in step) {
        turn.onCancel = step.onCancel
        await fetch(`${control}/hold/${encodeURIComponent(step.hold)}`, { method: 'POST', signal: turn.abort.signal })
      } else if ('exit' in step) process.exit(step.exit)
    }
    finish(turn, 'completed')
  } catch (error) {
    if (!turn.abort.signal.aborted) throw error
  }
}

async function startTurn(request: Request<'turn/start'>) {
  const fault = await faultFor('turn/start')
  if (fault.error) { send({ id: request.id, error: fault.error }); return }
  const { threadId, input } = request.params
  const text = input.map((block) => block.text ?? '').join('\n')
  const turn: Turn = { id: `turn-${nextId++}`, threadId, items: [], abort: new AbortController() }
  turns.set(turn.id, turn)
  active = turn
  send({ id: request.id, result: { turn: { id: turn.id, status: 'inProgress', items: [] } } })
  notify('turn/started', { threadId, turn: { id: turn.id, status: 'inProgress', items: [] } })
  void play(turn, text)
}

async function steer(request: Request<'turn/steer'>) {
  const text = request.params.input.map((block) => block.text ?? '').join('\n')
  const fault: SteerFault = control ? ((await (await fetch(`${control}/steer`, { method: 'POST', body: JSON.stringify({ text }) })).json()) as SteerFault) : {}
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  const turn = turns.get(request.params.expectedTurnId)
  if (fault.reject || !turn || turn !== active) {
    send({ id: request.id, error: { code: -32600, message: fault.reject ?? 'no active turn to steer' } })
    return
  }
  send({ id: request.id, result: { turnId: turn.id } })
  stream(turn, 'agentMessage', `Steer received: ${text.split('\n').at(-1)}`)
}

async function faultFor(method: string): Promise<Fault> {
  if (!control) return {}
  const fault = (await (await fetch(`${control}/fault`, { method: 'POST', body: JSON.stringify({ method }) })).json()) as Fault
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  return fault
}

function interrupt(request: Request<'turn/interrupt'>) {
  const turn = turns.get(request.params.turnId)
  send({ id: request.id, result: {} })
  if (!turn || turn !== active) return
  if (turn.onCancel === 'exit') process.exit(0)
  turn.abort.abort()
  finish(turn, 'interrupted')
}

async function compact(request: Request<'thread/compact/start'>) {
  const { threadId } = request.params
  const id = `turn-${nextId++}`
  send({ id: request.id, result: {} })
  notify('turn/started', { threadId, turn: { id, status: 'inProgress', items: [] } })
  if (control) {
    const { hold } = (await (await fetch(`${control}/session`, { method: 'POST' })).json()) as { hold?: string }
    if (hold) await fetch(`${control}/hold/${encodeURIComponent(hold)}`, { method: 'POST' })
  }
  notify('turn/completed', { threadId, turn: { id, status: 'completed', items: [] } })
}

const model = { id: 'gpt-e2e', model: 'gpt-e2e', displayName: 'GPT E2E', description: 'E2E model', isDefault: true, contextWindow: 200000 }

async function handle(message: Message) {
  if (message.method === undefined) {
    reverse.get(String(message.id))?.(message)
    reverse.delete(String(message.id))
    return
  }
  const reply = (result: object) => send({ id: message.id, result })
  switch (message.method) {
    case 'initialize':
      reply({ userAgent: 'codex-e2e/0.150.0' })
      return
    case 'initialized':
      return
    case 'model/list':
      reply({ data: [model] })
      return
    case 'account/rateLimits/read': {
      const held = existsSync(`${process.env.HOME}/hold-reset`)
      const reset = held || existsSync(`${process.env.HOME}/reset`)
      if (held) await fetch(`${control}/hold/usage-report`, { method: 'POST' })
      if (weeklyReset) {
        const primary = { usedPercent: 5, windowDurationMins: 10080, resetsAt: reset ? weeklyReset : weeklyReset + 3600 }
        reply({ rateLimits: { limitId: 'codex', primary } })
        return
      }
      const window = { usedPercent: 5, resetsAt: Math.ceil(Date.now() / 1000) + 3600 }
      const primary = { ...window, windowDurationMins: 300 }
      const secondary = reset ? { ...window, windowDurationMins: 10080 } : undefined
      reply({ rateLimits: { limitId: 'codex', planType: 'pro', primary, secondary } })
      return
    }
    case 'config/read':
      reply({ config: { model_provider: null, openai_base_url: null } })
      return
    case 'thread/start': {
      const { cwd } = (message as Request<'thread/start'>).params
      const id = `thread-${crypto.randomUUID()}`
      const dir = `${process.env.CODEX_HOME}/sessions`
      mkdirSync(dir, { recursive: true })
      writeFileSync(`${dir}/rollout-${id}.jsonl`, `${JSON.stringify({ type: 'session_meta', payload: { id, cwd } })}\n`)
      folders.set(id, cwd)
      reply({ thread: { id }, model: model.model })
      return
    }
    case 'thread/resume': {
      const { threadId, cwd } = (message as Request<'thread/resume'>).params
      folders.set(threadId, cwd)
      reply({ thread: { id: threadId }, model: model.model })
      return
    }
    case 'thread/read': {
      const { threadId } = (message as Request<'thread/read'>).params
      const owned = [...turns.values()].filter((turn) => turn.threadId === threadId)
      reply({ thread: { id: threadId, turns: owned.map((turn) => ({ id: turn.id, items: turn.items })) } })
      return
    }
    case 'thread/compact/start':
      return void compact(message as Request<'thread/compact/start'>)
    case 'turn/start':
      return void startTurn(message as Request<'turn/start'>)
    case 'turn/steer':
      return void steer(message as Request<'turn/steer'>)
    case 'turn/interrupt':
      interrupt(message as Request<'turn/interrupt'>)
      return
    default:
      if (message.id !== undefined) send({ id: message.id, error: { code: -32601, message: `${message.method} is not scripted` } })
  }
}

const input = createInterface({ input: process.stdin })
input.on('line', (line) => {
  if (log) appendFileSync(log, `codex ${process.pid} ← ${line}\n`)
  void handle(JSON.parse(line) as Message)
})
input.on('close', () => process.exit(0))
