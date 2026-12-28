import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import type { Fault, SteerFault, Step } from './agent.ts'

type Id = number | string
type Message = { id?: Id; method?: string; params?: any; result?: any; error?: any }
type Item = { id: string; type: string; [key: string]: unknown }
type Turn = { id: string; threadId: string; items: Item[]; abort: AbortController; onCancel?: 'exit' }

const control = process.env.ORX_E2E_AGENT
const log = process.env.ORX_E2E_AGENT_LOG
const reverse = new Map<string, (message: Message) => void>()
const folders = new Map<string, string>()
const turns = new Map<string, Turn>()
const backgroundTerminals = new Map<string, Map<string, { itemId: string; processId: string; command: string; cwd: string; terminated?: boolean }>>()
let nextId = 0
let active: Turn | undefined
let weeklyReset: number | undefined

function send(message: Message) {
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

async function backgroundCommand(turn: Turn, line: string, hold: string) {
  const id = `command-${nextId++}`
  const processId = `process-${nextId++}`
  const terminals = backgroundTerminals.get(turn.threadId) ?? new Map()
  backgroundTerminals.set(turn.threadId, terminals)
  const terminal: { itemId: string; processId: string; command: string; cwd: string; terminated?: boolean } = { itemId: id, processId, command: line, cwd: process.cwd() }
  terminals.set(processId, terminal)
  started(turn, { id, type: 'commandExecution', command: line, processId, status: 'inProgress' })
  notify('item/commandExecution/outputDelta', { threadId: turn.threadId, turnId: turn.id, itemId: id, delta: 'Started once; continuing in the background.\n' })
  if (control) await fetch(`${control}/hold/${encodeURIComponent(hold)}`, { signal: turn.abort.signal })
  terminals.delete(processId)
  const exitCode = terminal.terminated ? 143 : 0
  const output = terminal.terminated ? 'Terminated.\n' : 'Finished.\n'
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
        const delay = existsSync(process.env.HOME + '/hold-reset') ? 7200 : 3600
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
      else if ('background' in step) await backgroundCommand(turn, step.background, step.background)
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

async function startTurn(request: Message) {
  const fault = await faultFor('turn/start')
  if (fault.error) return send({ id: request.id, error: fault.error })
  const { threadId, input } = request.params
  const text = (input as { text?: string }[]).map((block) => block.text ?? '').join('\n')
  const turn: Turn = { id: `turn-${nextId++}`, threadId, items: [], abort: new AbortController() }
  turns.set(turn.id, turn)
  active = turn
  send({ id: request.id, result: { turn: { id: turn.id, status: 'inProgress', items: [] } } })
  notify('turn/started', { threadId, turn: { id: turn.id, status: 'inProgress', items: [] } })
  void play(turn, text)
}

async function steer(request: Message) {
  const text = (request.params.input as { text?: string }[]).map((block) => block.text ?? '').join('\n')
  const fault: SteerFault = control ? await (await fetch(`${control}/steer`, { method: 'POST', body: JSON.stringify({ text }) })).json() : {}
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  const turn = turns.get(request.params.expectedTurnId)
  if (fault.reject || !turn || turn !== active) return send({ id: request.id, error: { code: -32600, message: fault.reject ?? 'no active turn to steer' } })
  send({ id: request.id, result: { turnId: turn.id } })
  stream(turn, 'agentMessage', `Steer received: ${text.split('\n').at(-1)}`)
}

async function faultFor(method: string): Promise<Fault> {
  if (!control) return {}
  const fault: Fault = await (await fetch(`${control}/fault`, { method: 'POST', body: JSON.stringify({ method }) })).json()
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  return fault
}

function interrupt(request: Message) {
  const turn = turns.get(request.params.turnId)
  send({ id: request.id, result: {} })
  if (!turn || turn !== active) return
  if (turn.onCancel === 'exit') process.exit(0)
  turn.abort.abort()
  finish(turn, 'interrupted')
}

async function compact(request: Message) {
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
      return reply({ userAgent: 'codex-e2e/0.150.0' })
    case 'initialized':
      return
    case 'model/list':
      return reply({ data: [model] })
    case 'account/rateLimits/read': {
      const held = existsSync(process.env.HOME + '/hold-reset')
      const reset = held || existsSync(process.env.HOME + '/reset')
      if (held) await fetch(`${control}/hold/usage-report`, { method: 'POST' })
      if (weeklyReset) {
        const primary = { usedPercent: 5, windowDurationMins: 10080, resetsAt: reset ? weeklyReset : weeklyReset + 3600 }
        return reply({ rateLimits: { limitId: 'codex', primary } })
      }
      const window = { usedPercent: 5, resetsAt: Math.ceil(Date.now() / 1000) + 3600 }
      const primary = { ...window, windowDurationMins: 300 }
      const secondary = reset ? { ...window, windowDurationMins: 10080 } : undefined
      return reply({ rateLimits: { limitId: 'codex', planType: 'pro', primary, secondary } })
    }
    case 'config/read':
      return reply({ config: { model_provider: null, openai_base_url: null } })
    case 'thread/start': {
      const id = `thread-${crypto.randomUUID()}`
      const dir = process.env.CODEX_HOME + '/sessions'
      mkdirSync(dir, { recursive: true })
      writeFileSync(`${dir}/rollout-${id}.jsonl`, JSON.stringify({ type: 'session_meta', payload: { id, cwd: message.params.cwd } }) + '\n')
      folders.set(id, message.params.cwd)
      return reply({ thread: { id }, model: model.model })
    }
    case 'thread/resume':
      folders.set(message.params.threadId, message.params.cwd)
      return reply({ thread: { id: message.params.threadId }, model: model.model })
    case 'thread/read': {
      const owned = [...turns.values()].filter((turn) => turn.threadId === message.params.threadId)
      return reply({ thread: { id: message.params.threadId, turns: owned.map((turn) => ({ id: turn.id, items: turn.items })) } })
    }
    case 'thread/backgroundTerminals/list':
      return reply({ data: [...(backgroundTerminals.get(message.params.threadId)?.values() ?? [])], nextCursor: null })
    case 'thread/backgroundTerminals/terminate': {
      const terminals = backgroundTerminals.get(message.params.threadId)
      const terminal = terminals?.get(message.params.processId)
      if (terminal) {
        terminal.terminated = true
        terminals?.delete(message.params.processId)
      }
      const terminated = terminal !== undefined
      return reply({ terminated })
    }
    case 'thread/compact/start':
      return void compact(message)
    case 'turn/start':
      return void startTurn(message)
    case 'turn/steer':
      return void steer(message)
    case 'turn/interrupt':
      return interrupt(message)
    default:
      if (message.id !== undefined) send({ id: message.id, error: { code: -32601, message: `${message.method} is not scripted` } })
  }
}

const input = createInterface({ input: process.stdin })
input.on('line', (line) => {
  if (log) appendFileSync(log, `codex ${process.pid} ← ${line}\n`)
  void handle(JSON.parse(line))
})
input.on('close', () => process.exit(0))
