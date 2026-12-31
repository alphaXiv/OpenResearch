import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { askTest, control, fillIn } from './control.ts'
import { codexLine, codexLogin, codexMessage, type CodexMessage, codexRequest, type CodexRequest, type Fault, requestFault, sessionStart, steerFault, type SteerFault, steps as stepList } from './messages.ts'
import { checked, parse, present } from './shape.ts'

type Item = { id: string; type: string; [key: string]: unknown }
type Turn = { id: string; threadId: string; items: Item[]; abort: AbortController; sandbox: string; onCancel?: 'exit' }
type Thread = { cwd: string; file: string; mode: string; apps: string; decision: string; prompts: string[] }

const log = process.env.ORX_E2E_AGENT_LOG
const reverse = new Map<string, (message: CodexMessage) => void>()
const threads = new Map<string, Thread>()
const login = signedInAs(`${process.env.CODEX_HOME}/auth.json`)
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

function ask(method: string, params: object): Promise<CodexMessage> {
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

function signedInAs(file: string) {
  if (!existsSync(file)) return 'nobody'
  const { OPENAI_API_KEY: key, tokens } = parse(codexLogin, readFileSync(file, 'utf8'))
  return key ?? parse(codexLogin, Buffer.from(present(tokens?.id_token?.split('.')[1], 'the sign-in claims'), 'base64url').toString()).email ?? 'nobody'
}

function openThread(id: string, cwd: string) {
  const file = `${process.env.CODEX_HOME}/sessions/rollout-${id}.jsonl`
  const prompts: string[] = []
  for (const line of existsSync(file) ? readFileSync(file, 'utf8').split('\n').filter(Boolean) : []) {
    const { type, message } = parse(codexLine, line).payload
    if (type === 'user_message') prompts.push(present(message, 'a prompt'))
    if (type === 'turn_aborted') prompts.push(`${prompts.pop()} (interrupted)`)
  }
  const thread = { cwd, file, mode: 'default', apps: 'unset', decision: 'none', prompts }
  threads.set(id, thread)
  return thread
}

const openedThread = (id: string) => present(threads.get(id), 'an open thread')

function remember({ file }: Thread, payload: object) {
  appendFileSync(file, `${JSON.stringify({ type: 'event_msg', payload })}\n`)
}

const lastLine = (text: string) => present(text.replace(/\s*<attached-files>.*<\/attached-files>/s, '').split('\n').at(-1), 'a message')

function facts({ threadId, sandbox }: Turn) {
  const { mode, apps, decision, prompts } = openedThread(threadId)
  return { login, mode, apps, decision, sandbox, earlier: prompts.slice(0, -1).join(', ') || 'nothing' }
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
  const child = spawn('/bin/sh', ['-c', line], { cwd: threads.get(turn.threadId)?.cwd, stdio: ['ignore', 'pipe', 'pipe'] })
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
  openedThread(turn.threadId).decision = String(answer.result?.decision)
  if (turn.abort.signal.aborted) return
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
  if (status === 'interrupted') {
    const thread = openedThread(turn.threadId)
    thread.prompts.push(`${thread.prompts.pop()} (interrupted)`)
    remember(thread, { type: 'turn_aborted', turn_id: turn.id, reason: 'interrupted' })
  }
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
  const steps = control ? await askTest(stepList, '/turn', { text }) : []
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
      else if ('say' in step) stream(turn, 'agentMessage', fillIn(step.say, facts(turn)))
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

async function startTurn(request: CodexRequest<'turn/start'>) {
  const fault = await faultFor('turn/start')
  if (fault.error) { send({ id: request.id, error: fault.error }); return }
  const { threadId, input, sandboxPolicy, collaborationMode } = request.params
  const text = input.map((block) => block.text ?? '').join('\n')
  const turn: Turn = { id: `turn-${nextId++}`, threadId, items: [], abort: new AbortController(), sandbox: sandboxPolicy.type }
  turns.set(turn.id, turn)
  const thread = openedThread(threadId)
  const message = lastLine(text)
  thread.mode = collaborationMode?.mode ?? thread.mode
  thread.prompts.push(message)
  remember(thread, { type: 'user_message', message })
  active = turn
  send({ id: request.id, result: { turn: { id: turn.id, status: 'inProgress', items: [] } } })
  notify('turn/started', { threadId, turn: { id: turn.id, status: 'inProgress', items: [] } })
  void play(turn, text)
}

async function steer(request: CodexRequest<'turn/steer'>) {
  const text = request.params.input.map((block) => block.text ?? '').join('\n')
  const fault: SteerFault = control ? await askTest(steerFault, '/steer', { text }) : {}
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  const turn = turns.get(request.params.expectedTurnId)
  if (fault.reject || !turn || turn !== active) {
    send({ id: request.id, error: { code: -32600, message: fault.reject ?? 'no active turn to steer' } })
    return
  }
  send({ id: request.id, result: { turnId: turn.id } })
  const files = (text.match(/\S*\/chat-attachments\/[^\s"')\]]+/g) ?? []).filter((file) => existsSync(file)).map((file) => path.basename(file))
  stream(turn, 'agentMessage', [`Steer received: ${lastLine(text)}`, ...files.map((file) => `Opened ${file}.`)].join(' '))
}

async function faultFor(method: string): Promise<Fault> {
  if (!control) return {}
  const fault = await askTest(requestFault, '/fault', { method })
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  return fault
}

async function interrupt(request: CodexRequest<'turn/interrupt'>) {
  const fault = await faultFor('turn/interrupt')
  if (fault.error) { send({ id: request.id, error: fault.error }); return }
  const turn = turns.get(request.params.turnId)
  send({ id: request.id, result: {} })
  if (!turn || turn !== active) return
  if (turn.onCancel === 'exit') process.exit(0)
  turn.abort.abort()
  finish(turn, 'interrupted')
}

async function compact(request: CodexRequest<'thread/compact/start'>) {
  const fault = await faultFor('thread/compact/start')
  if (fault.error) {
    send({ id: request.id, error: fault.error })
    return
  }
  const { threadId } = request.params
  const id = `turn-${nextId++}`
  const turn: Turn = { id, threadId, items: [], abort: new AbortController(), sandbox: 'default' }
  turns.set(id, turn)
  active = turn
  send({ id: request.id, result: {} })
  notify('turn/started', { threadId, turn: { id, status: 'inProgress', items: [] } })
  try {
    if (control) {
      const { hold } = await askTest(sessionStart, '/session')
      if (hold) await fetch(`${control}/hold/${encodeURIComponent(hold)}`, { method: 'POST', signal: turn.abort.signal })
    }
    if (!turn.abort.signal.aborted) notify('turn/completed', { threadId, turn: { id, status: 'completed', items: [] } })
  } catch (error) {
    if (!turn.abort.signal.aborted) throw error
  } finally {
    if (active === turn) active = undefined
  }
}

const model = { id: 'gpt-e2e', model: 'gpt-e2e', displayName: 'GPT E2E', description: 'E2E model', isDefault: true, contextWindow: 200000 }

async function handle(message: CodexMessage) {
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
      const { cwd, config } = checked(codexRequest('thread/start'), message).params
      const id = `thread-${crypto.randomUUID()}`
      const dir = `${process.env.CODEX_HOME}/sessions`
      mkdirSync(dir, { recursive: true })
      writeFileSync(`${dir}/rollout-${id}.jsonl`, `${JSON.stringify({ type: 'session_meta', payload: { id, cwd } })}\n`)
      const apps = config?.features?.apps
      if (typeof apps === 'boolean') openThread(id, cwd).apps = apps ? 'on' : 'off'
      else openThread(id, cwd)
      reply({ thread: { id }, model: model.model })
      return
    }
    case 'thread/resume': {
      const { threadId, cwd, excludeTurns } = checked(codexRequest('thread/resume'), message).params
      const thread = threads.get(threadId) ?? openThread(threadId, cwd)
      thread.cwd = cwd
      const { padding = excludeTurns ? 0 : 65 << 20 } = await faultFor('thread/resume')
      const result = { thread: { id: threadId }, model: model.model }
      if (padding) process.stdout.write(`${JSON.stringify({ id: message.id, result, padding: 'x'.repeat(padding) })}\n`)
      else reply(result)
      return
    }
    case 'thread/turns/list': {
      const { threadId, limit } = checked(codexRequest('thread/turns/list'), message).params
      const owned = [...turns.values()].filter((turn) => turn.threadId === threadId)
      reply({ data: owned.reverse().slice(0, limit).map((turn) => ({ id: turn.id, items: turn.items })) })
      return
    }
    case 'thread/compact/start':
      void compact(checked(codexRequest('thread/compact/start'), message))
      return
    case 'turn/start':
      void startTurn(checked(codexRequest('turn/start'), message))
      return
    case 'turn/steer':
      void steer(checked(codexRequest('turn/steer'), message))
      return
    case 'turn/interrupt':
      void interrupt(checked(codexRequest('turn/interrupt'), message))
      return
    default:
      if (message.id !== undefined) send({ id: message.id, error: { code: -32601, message: `${message.method} is not scripted` } })
  }
}

const input = createInterface({ input: process.stdin })
input.on('line', (line) => {
  if (log) appendFileSync(log, `codex ${process.pid} ← ${line}\n`)
  void handle(parse(codexMessage, line))
})
input.on('close', () => process.exit(0))
