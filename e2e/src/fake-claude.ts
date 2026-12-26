import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import path from 'node:path'
import { createInterface } from 'node:readline'
import type { SteerFault, Step } from './agent.ts'

type Event = Record<string, unknown>
type Rpc = { id?: number; method?: string; params?: any; result?: any; error?: any }

const control = process.env.ORX_E2E_AGENT
const log = process.env.ORX_E2E_AGENT_LOG
const args = process.argv.slice(2)
const option = (name: string) => {
  const index = args.indexOf(name)
  return index < 0 ? undefined : args[index + 1]
}
const note = (line: string) => log && appendFileSync(log, `claude ${process.pid} ${line}\n`)

const settings = option('--settings')
const overrides = settings && JSON.parse(settings)
const apiKey = overrides?.env?.ANTHROPIC_API_KEY ?? process.env.ANTHROPIC_API_KEY
const endpoint = overrides?.env?.ANTHROPIC_BASE_URL ?? process.env.ANTHROPIC_BASE_URL
const signedOut = path.join(homedir(), '.claude-signed-out')
if (args.includes('auth') && args.includes('status')) {
  if (existsSync(signedOut)) {
    console.log(JSON.stringify({ loggedIn: false, authMethod: 'none', apiProvider: 'firstParty' }))
    process.exit(1)
  }
  console.log(JSON.stringify({ loggedIn: true, authMethod: apiKey ? 'api_key' : 'claude.ai', apiProvider: 'firstParty', subscriptionType: apiKey ? null : 'max' }))
  process.exit(0)
}

let model = option('--model') ?? 'claude-e2e'
const resumed = option('--resume')
const sessionId = resumed && !args.includes('--fork-session') ? resumed : crypto.randomUUID()
const usage = { input_tokens: 1200, cache_creation_input_tokens: 0, cache_read_input_tokens: 0, output_tokens: 300 }
let nextId = 0
let busy = false

function emit(event: Event) {
  const line = JSON.stringify(event)
  note(`→ ${line}`)
  process.stdout.write(`${line}\n`)
}

const userText = (message: any) => (message.message.content as { text?: string }[]).map((block) => block.text ?? '').join('\n')

function remember(text: string) {
  const home = process.env.CLAUDE_CONFIG_DIR
  if (!home) return
  const dir = path.join(home, 'projects', process.cwd().replace(/[^a-zA-Z0-9]/g, '-'))
  mkdirSync(dir, { recursive: true })
  appendFileSync(path.join(dir, `${sessionId}.jsonl`), `${JSON.stringify({ type: 'user', sessionId, message: { role: 'user', content: text } })}\n`)
}

function assistant(content: object[]) {
  emit({ type: 'assistant', uuid: crypto.randomUUID(), session_id: sessionId, message: { id: `msg_${nextId++}`, type: 'message', role: 'assistant', model, content, usage } })
}

function stream(kind: 'text' | 'thinking', text: string) {
  const id = `msg_${nextId++}`
  const event = (inner: object) => emit({ type: 'stream_event', uuid: crypto.randomUUID(), session_id: sessionId, event: inner })
  event({ type: 'message_start', message: { id, type: 'message', role: 'assistant', model, content: [], usage } })
  event({ type: 'content_block_start', index: 0, content_block: kind === 'text' ? { type: 'text', text: '' } : { type: 'thinking', thinking: '' } })
  event({ type: 'content_block_delta', index: 0, delta: kind === 'text' ? { type: 'text_delta', text } : { type: 'thinking_delta', thinking: text } })
  event({ type: 'content_block_stop', index: 0 })
  event({ type: 'message_delta', delta: { stop_reason: kind === 'text' ? 'end_turn' : null }, usage })
  emit({
    type: 'assistant',
    uuid: crypto.randomUUID(),
    session_id: sessionId,
    message: { id, type: 'message', role: 'assistant', model, content: [kind === 'text' ? { type: 'text', text } : { type: 'thinking', thinking: text }], usage },
  })
}

function toolResult(toolUseId: string, content: string, isError: boolean) {
  emit({ type: 'user', uuid: crypto.randomUUID(), session_id: sessionId, message: { role: 'user', content: [{ type: 'tool_result', tool_use_id: toolUseId, content, is_error: isError }] } })
}

async function bash(command: string) {
  const id = `toolu_${nextId++}`
  assistant([{ type: 'tool_use', id, name: 'Bash', input: { command } }])
  const child = spawn('/bin/sh', ['-c', command], { stdio: ['ignore', 'pipe', 'pipe'] })
  let output = ''
  child.stdout.on('data', (chunk) => (output += chunk))
  child.stderr.on('data', (chunk) => (output += chunk))
  const code = await new Promise<number>((resolve) => child.once('close', (exit) => resolve(exit ?? 1)))
  toolResult(id, output, code !== 0)
}

let bridge: Promise<(method: string, params: object) => Promise<Rpc>> | undefined

function startBridge() {
  const config = JSON.parse(readFileSync(option('--mcp-config')!, 'utf8')).mcpServers.orx
  const server = spawn(config.command, config.args, { env: { ...process.env, ...config.env }, stdio: ['pipe', 'pipe', 'inherit'] })
  const waiting = new Map<number, (message: Rpc) => void>()
  let id = 0
  createInterface({ input: server.stdout }).on('line', (line) => {
    note(`mcp ← ${line}`)
    const message = JSON.parse(line) as Rpc
    waiting.get(message.id!)?.(message)
    waiting.delete(message.id!)
  })
  const write = (message: Rpc) => {
    const line = JSON.stringify({ jsonrpc: '2.0', ...message })
    note(`mcp → ${line}`)
    server.stdin.write(`${line}\n`)
  }
  const call = (method: string, params: object) => {
    const request = id++
    write({ id: request, method, params })
    return new Promise<Rpc>((resolve) => waiting.set(request, resolve))
  }
  return call('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'claude-code', version: '2.1.250' } }).then(() => {
    write({ method: 'notifications/initialized' })
    return call
  })
}

async function permission(name: string, input: object) {
  const id = `toolu_${nextId++}`
  assistant([{ type: 'tool_use', id, name, input }])
  if (option('--permission-prompt-tool') !== 'mcp__orx__approve') return toolResult(id, 'approved', false)
  bridge ??= startBridge()
  const call = await bridge
  const answer = await call('tools/call', { name: 'approve', arguments: { tool_name: name, input, tool_use_id: id } })
  const decision = JSON.parse(answer.result.content[0].text) as { behavior: string; message?: string; updatedInput?: { answers?: object } }
  if (decision.behavior !== 'allow') toolResult(id, decision.message ?? 'denied', true)
  else toolResult(id, decision.updatedInput?.answers ? JSON.stringify(decision.updatedInput.answers) : 'approved', false)
}

function init() {
  emit({ type: 'system', subtype: 'init', session_id: sessionId, apiKeySource: apiKey ? 'ANTHROPIC_API_KEY' : 'none', cwd: process.cwd(), model, permissionMode: option('--permission-mode') ?? 'default', tools: ['Bash'], mcp_servers: [] })
}

function result(last: string) {
  emit({
    type: 'result',
    subtype: 'success',
    is_error: false,
    session_id: sessionId,
    result: last,
    num_turns: 1,
    duration_ms: 10,
    usage,
    modelUsage: { [model]: { inputTokens: 1200, outputTokens: 300, cacheReadInputTokens: 0, cacheCreationInputTokens: 0, contextWindow: 200000, costUSD: 0.01 } },
    permission_denials: [],
  })
}

let shell: { id: string; move: () => void; ready: Promise<void>; refuse?: boolean; backgroundedFalse?: boolean; backgroundDelay?: string } | undefined

async function background(name: string, foreground?: Extract<Step, { foreground: string }>) {
  const task = { task_id: `task_${nextId++}`, task_type: 'local_bash', description: name, tool_use_id: `toolu_${nextId++}` }
  const system = (event: object) => emit({ type: 'system', session_id: sessionId, ...event })
  if (foreground) {
    const id = task.tool_use_id
    const moved = Promise.withResolvers<void>()
    shell = { id, move: moved.resolve, ready: moved.promise, refuse: foreground.refuseBackground, backgroundedFalse: foreground.backgroundedFalse, backgroundDelay: foreground.backgroundDelay }
    assistant([{ type: 'tool_use', id, name: 'Bash', input: { command: name } }])
    if (foreground.registration) await fetch(`${control}/hold/${foreground.registration}`, { method: 'POST' })
    system({ subtype: 'task_started', ...task, is_backgrounded: false })
    const finished = fetch(`${control}/hold/${encodeURIComponent(name)}`, { method: 'POST' })
    const promoted = await Promise.race([moved.promise.then(() => true), finished.then(() => false)])
    shell = undefined
    if (!promoted) {
      system({ subtype: 'task_notification', task_id: task.task_id, status: 'completed' })
      toolResult(id, 'Done', false)
      moved.resolve()
      return
    }
    system({ subtype: 'background_tasks_changed', tasks: [task] })
    system({ subtype: 'task_updated', task_id: task.task_id, patch: { is_backgrounded: true } })
    toolResult(id, 'Command running in background', false)
    void finished.then(finish)
    return
  }
  system({ subtype: 'background_tasks_changed', tasks: [task] })
  system({ subtype: 'task_started', ...task, is_backgrounded: true })
  await fetch(`${control}/hold/${encodeURIComponent(name)}`, { method: 'POST' })
  finish()
  function finish() {
    system({ subtype: 'task_notification', task_id: task.task_id, status: 'completed' })
    system({ subtype: 'background_tasks_changed', tasks: [] })
    init()
    stream('text', `Finished: ${name}.`)
    result(`Finished: ${name}.`)
  }
}

async function turn(uuid: string, text: string) {
  busy = true
  emit({ type: 'command_lifecycle', state: 'started', command_uuid: uuid })
  init()
  emit({ type: 'user', uuid, session_id: sessionId, isReplay: true, message: { role: 'user', content: [{ type: 'text', text }] } })
  remember(text)
  const steps = control ? ((await (await fetch(`${control}/turn`, { method: 'POST', body: JSON.stringify({ text }) })).json()) as Step[]) : []
  let last = ''
  for (const step of steps) {
    if ('usageLimit' in step) {
      const credits = step.usageLimit === 'credits'
      const resetsAt = Math.ceil(Date.now() / 1000) + 3600
      const scoped = step.usageLimit === 'fable'
      const unifiedWindows = scoped
        ? { seven_day: { status: 'allowed', resetsAt }, seven_day_overage_included: { status: 'rejected', resetsAt } }
        : { five_hour: { status: 'rejected', resetsAt } }
      const rateLimitType = scoped ? 'seven_day' : credits ? 'overage' : 'seven_day_overage_included'
      const info = { status: 'rejected', rateLimitType, resetsAt: resetsAt + 3600, unifiedWindows }
      const rejection = { type: 'rate_limit_event', rate_limit_info: info, session_id: sessionId }
      emit(rejection)
      const text = credits ? 'Fable requires usage credits' : 'Fable limit reached'
      emit({
        type: 'assistant', session_id: sessionId, error: 'rate_limit', api_error: credits ? 'model_requires_usage_credits' : undefined,
        api_error_params: { rate_limit_info: info }, message: { content: [{ type: 'text', text }] },
      })
      if (credits) emit(rejection)
      busy = false
      emit({ type: 'result', subtype: 'error_during_execution', is_error: true, session_id: sessionId })
      return
    }
    if ('fail' in step) {
      busy = false
      emit({ type: 'result', subtype: 'error_during_execution', is_error: true, session_id: sessionId, result: step.fail })
      await fetch(`${control}/hold/${encodeURIComponent(step.wake)}`, { method: 'POST' })
      return turn(crypto.randomUUID(), step.wake)
    }
    if ('signOut' in step) {
      writeFileSync(signedOut, '')
      const text = 'Failed to authenticate: OAuth token revoked. Log in again.'
      emit({
        type: 'assistant', session_id: sessionId, error: 'authentication_failed', api_error: 'token_revoked', api_error_status: 401,
        message: { id: `msg_${nextId++}`, type: 'message', role: 'assistant', model: '<synthetic>', content: [{ type: 'text', text }] },
      })
      busy = false
      emit({ type: 'result', subtype: 'success', is_error: true, api_error_status: 401, session_id: sessionId, result: text })
      return
    }
    if ('background' in step) void background(step.background)
    else if ('foreground' in step) await background(step.foreground, step)
    else if ('say' in step) {
      stream('text', step.say)
      last = step.say
    } else if ('think' in step) stream('thinking', step.think)
    else if ('run' in step) await bash(step.run)
    else if ('permission' in step) await permission('Bash', { command: step.permission })
    else if ('plan' in step) await permission('ExitPlanMode', { plan: step.plan })
    else if ('question' in step || 'questions' in step) {
      const asked = 'questions' in step ? step.questions : [step]
      await permission('AskUserQuestion', { questions: asked.map(({ question, options }) => ({ question, header: 'Question', options: options.map((label) => ({ label })), multiSelect: false })) })
    }
    else if ('hold' in step) await fetch(`${control}/hold/${encodeURIComponent(step.hold)}`, { method: 'POST' })
    else if ('exit' in step) process.exit(step.exit)
  }
  busy = false
  result(last)
}

async function steer(uuid: string, text: string) {
  const waiting = shell?.ready
  const fault: SteerFault = control ? await (await fetch(`${control}/steer`, { method: 'POST', body: JSON.stringify({ text }) })).json() : {}
  if (waiting) await waiting
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  if (!busy) return turn(uuid, text)
  emit({ type: 'command_lifecycle', state: 'started', command_uuid: uuid })
  if (!fault.quiet) stream('text', `Steer received: ${text.split('\n').at(-1)}`)
}

const models = {
  models: [
    { value: 'claude-fable-5-2[1m]', displayName: 'Fable 5.2' },
    { value: 'claude-sonnet-4-6', displayName: 'Sonnet 4.6' },
    { value: 'default', displayName: 'Default', description: 'Claude E2E · Recommended', resolvedModel: 'claude-e2e' },
    { value: 'claude-e2e', displayName: 'Claude E2E', description: 'Claude E2E · For end-to-end tests', supportedEffortLevels: ['low', 'medium', 'high'], contextWindow: 200000 },
  ],
}

async function answer(request: { request_id: string; request: { subtype: string; model?: string; tool_use_id?: string } }) {
  const success = (response: object) => emit({ type: 'control_response', response: { subtype: 'success', request_id: request.request_id, response } })
  switch (request.request.subtype) {
    case 'background_tasks':
      const activeShell = shell
      if (!activeShell || activeShell.id !== request.request.tool_use_id) return success({ backgrounded: false })
      if (activeShell.backgroundDelay) {
        const delay = activeShell.backgroundDelay
        activeShell.backgroundDelay = undefined
        await fetch(`${control}/hold/${encodeURIComponent(delay)}`, { method: 'POST' })
      }
      if (shell !== activeShell) return success({ backgrounded: false })
      if (activeShell.refuse) {
        activeShell.refuse = false
        return emit({ type: 'control_response', response: { subtype: 'error', request_id: request.request_id, error: 'Background tasks disabled' } })
      }
      if (activeShell.backgroundedFalse) {
        activeShell.backgroundedFalse = false
        return success({ backgrounded: false })
      }
      activeShell.move()
      return success({ backgrounded: true })
    case 'list_models':
      return success(models)
    case 'get_usage': {
      if (apiKey || endpoint) return success({ rate_limits_available: false })
      const resets_at = new Date(Date.now() + 4 * 86_400_000).toISOString()
      const seven_day = { utilization: 20, resets_at }
      const model_scoped = [{ display_name: 'Fable', utilization: 37, resets_at }]
      return success({ rate_limits_available: true, rate_limits: { seven_day, model_scoped } })
    }
    case 'get_context_usage':
      return success({ isAutoCompactEnabled: true, autoCompactThreshold: 180000 })
    case 'set_model':
      if (existsSync(path.join(homedir(), 'refuse-model'))) return emit({ type: 'control_response', response: { subtype: 'error', request_id: request.request_id, error: 'Model not available' } })
      model = request.request.model ?? 'claude-e2e'
      return success({ model })
    case 'apply_flag_settings':
    case 'stop_task':
      return success({})
    case 'get_task_output':
      return success({ output: 'Progress <b>42%</b>', total_bytes: 19 })
    default:
      emit({ type: 'control_response', response: { subtype: 'error', request_id: request.request_id, error: `Unsupported control request subtype: ${request.request.subtype}` } })
  }
}

async function oneShot() {
  const text = option('-p') ?? ''
  const reply: { say?: string } = control ? await (await fetch(`${control}/one-shot`, { method: 'POST', body: JSON.stringify({ text }) })).json() : {}
  const say = reply.say ?? ''
  if (option('--output-format') === 'json') process.stdout.write(JSON.stringify({ type: 'result', subtype: 'success', is_error: false, result: say, usage }))
  else process.stdout.write(say)
}

note(`argv ${JSON.stringify(args)}`)
if (args.includes('-p')) await oneShot()
else {
  const input = createInterface({ input: process.stdin })
  input.on('line', (line) => {
    note(`← ${line}`)
    const message = JSON.parse(line)
    if (message.type === 'control_request') return answer(message)
    if (message.type !== 'user') return
    if (busy) return void steer(message.uuid, userText(message))
    void turn(message.uuid, userText(message))
  })
  input.on('close', () => process.exit(0))
}
