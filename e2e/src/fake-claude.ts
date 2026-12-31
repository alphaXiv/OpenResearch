import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { askTest, control, fillIn } from './control.ts'
import { claudeAny, claudeMessages, type ClaudeControl, type ClaudeUser, oneShotReply, steerFault, type SteerFault, steps as stepList } from './messages.ts'
import { array, type Checked, checked, nullish, number, object, optional, parse, present, record, string } from './shape.ts'

type Event = Record<string, unknown>
type Rpc = Checked<typeof rpc>

const rpc = object({ id: optional(number), method: optional(string), params: optional(object({})), result: optional(object({})) })
const mcpConfig = object({ mcpServers: object({ orx: object({ command: string, args: array(string), env: optional(record(string)) }) }) })
const approval = object({ result: object({ content: array(object({ text: string })) }) })
const verdict = object({ behavior: string, message: nullish(string), updatedInput: nullish(object({ answers: nullish(object({})) })) })
const remembered = object({ message: object({ content: string }), toolUseResult: optional(string) })
const log = process.env.ORX_E2E_AGENT_LOG
const args = process.argv.slice(2)
const option = (name: string) => {
  const index = args.indexOf(name)
  return index < 0 ? undefined : args[index + 1]
}
const note = (line: string) => log && appendFileSync(log, `claude ${process.pid} ${line}\n`)

const settings = option('--settings')
const overrides = settings ? parse(object({ env: optional(object({ ANTHROPIC_API_KEY: optional(string), ANTHROPIC_BASE_URL: optional(string) })) }), settings) : undefined
const apiKey = overrides?.env?.ANTHROPIC_API_KEY ?? process.env.ANTHROPIC_API_KEY
const endpoint = overrides?.env?.ANTHROPIC_BASE_URL ?? process.env.ANTHROPIC_BASE_URL
const signedOut = path.join(homedir(), '.claude-signed-out')
if (args.includes('auth') && args.includes('status')) {
  if (existsSync(signedOut)) {
    process.stdout.write(`${JSON.stringify({ loggedIn: false, authMethod: 'none', apiProvider: 'firstParty' })}\n`)
    process.exit(1)
  }
  process.stdout.write(`${JSON.stringify({ loggedIn: true, authMethod: apiKey ? 'api_key' : 'claude.ai', apiProvider: 'firstParty', subscriptionType: apiKey ? null : 'max' })}\n`)
  process.exit(0)
}

let model = option('--model') ?? 'claude-e2e'
const resumed = option('--resume')
const sessionId = resumed && !args.includes('--fork-session') ? resumed : crypto.randomUUID()
const usage = { input_tokens: 1200, cache_creation_input_tokens: 0, cache_read_input_tokens: 0, output_tokens: 300 }
let nextId = 0
let busy = false
let prompts = 0

function emit(event: Event) {
  const line = JSON.stringify(event)
  note(`→ ${line}`)
  process.stdout.write(`${line}\n`)
}

const userText = (message: ClaudeUser) => message.message.content.map((block) => block.text ?? '').join('\n')

const transcript = path.join(process.env.CLAUDE_CONFIG_DIR ?? path.join(homedir(), '.claude'), 'projects', process.cwd().replace(/[^a-zA-Z0-9]/g, '-'), `${sessionId}.jsonl`)

function facts() {
  const lines = readFileSync(transcript, 'utf8').trim().split('\n').map((line) => parse(remembered, line))
  return {
    model,
    mode: option('--permission-mode') ?? 'default',
    login: apiKey ? 'an API key' : 'a subscription',
    prompts: String(prompts),
    answered: lines.findLast(({ toolUseResult }) => toolUseResult != null)?.toolUseResult ?? 'nothing',
    earlier: lines.filter(({ toolUseResult }) => toolUseResult == null).slice(0, -1).map(({ message }) => message.content.split('\n').at(-1)).join(' ') || 'nothing',
  }
}

function remember(text: string, toolUseResult?: string) {
  mkdirSync(path.dirname(transcript), { recursive: true })
  appendFileSync(transcript, `${JSON.stringify({ type: 'user', sessionId, message: { role: 'user', content: text }, toolUseResult })}\n`)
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
  remember(content, content)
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
  const config = parse(mcpConfig, readFileSync(present(option('--mcp-config'), '--mcp-config'), 'utf8')).mcpServers.orx
  const server = spawn(config.command, config.args, { env: { ...process.env, ...config.env }, stdio: ['pipe', 'pipe', 'inherit'] })
  const waiting = new Map<number, (message: Rpc) => void>()
  let id = 0
  createInterface({ input: server.stdout }).on('line', (line) => {
    note(`mcp ← ${line}`)
    const message = parse(rpc, line)
    if (message.id === undefined) return
    waiting.get(message.id)?.(message)
    waiting.delete(message.id)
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
  if (option('--permission-prompt-tool') !== 'mcp__orx__approve') {
    toolResult(id, 'approved', false)
    return
  }
  bridge ??= startBridge()
  const call = await bridge
  const answer = checked(approval, await call('tools/call', { name: 'approve', arguments: { tool_name: name, input, tool_use_id: id } }))
  const decision = parse(verdict, answer.result.content[0].text)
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

async function background(name: string) {
  const task = { task_id: `task_${nextId++}`, task_type: 'local_bash', description: name }
  const system = (event: object) => emit({ type: 'system', session_id: sessionId, ...event })
  system({ subtype: 'background_tasks_changed', tasks: [task] })
  system({ subtype: 'task_started', ...task, is_backgrounded: true })
  await fetch(`${control}/hold/${encodeURIComponent(name)}`, { method: 'POST' })
  system({ subtype: 'task_notification', task_id: task.task_id, status: 'completed' })
  system({ subtype: 'background_tasks_changed', tasks: [] })
  init()
  stream('text', `Finished: ${name}.`)
  result(`Finished: ${name}.`)
}

async function turn(uuid: string, text: string) {
  busy = true
  emit({ type: 'command_lifecycle', state: 'started', command_uuid: uuid })
  init()
  emit({ type: 'user', uuid, session_id: sessionId, isReplay: true, message: { role: 'user', content: [{ type: 'text', text }] } })
  remember(text)
  const steps = control ? await askTest(stepList, '/turn', { text }) : []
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
    else if ('say' in step) {
      last = fillIn(step.say, facts())
      stream('text', last)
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
  const fault: SteerFault = control ? await askTest(steerFault, '/steer', { text }) : {}
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  if (!busy) return turn(uuid, text)
  emit({ type: 'command_lifecycle', state: 'started', command_uuid: uuid })
  stream('text', `Steer received: ${text.split('\n').at(-1)}`)
}

const models = {
  models: [
    { value: 'claude-fable-5-2[1m]', displayName: 'Fable 5.2' },
    { value: 'claude-sonnet-4-6', displayName: 'Sonnet 4.6' },
    { value: 'default', displayName: 'Default', description: 'Claude E2E · Recommended', resolvedModel: 'claude-e2e' },
    { value: 'claude-e2e', displayName: 'Claude E2E', description: 'Claude E2E · For end-to-end tests', supportedEffortLevels: ['low', 'medium', 'high'], contextWindow: 200000 },
  ],
}

function answer(request: ClaudeControl) {
  const success = (response: object) => emit({ type: 'control_response', response: { subtype: 'success', request_id: request.request_id, response } })
  switch (request.request.subtype) {
    case 'list_models':
      success(models)
      return
    case 'get_usage': {
      if (apiKey || endpoint) { success({ rate_limits_available: false }); return }
      const resets_at = new Date(Date.now() + 4 * 86_400_000).toISOString()
      const seven_day = { utilization: 20, resets_at }
      const model_scoped = [{ display_name: 'Fable', utilization: 37, resets_at }]
      success({ rate_limits_available: true, rate_limits: { seven_day, model_scoped } })
      return
    }
    case 'get_context_usage':
      success({ isAutoCompactEnabled: true, autoCompactThreshold: 180000 })
      return
    case 'set_model':
      if (existsSync(path.join(homedir(), 'refuse-model'))) {
        emit({ type: 'control_response', response: { subtype: 'error', request_id: request.request_id, error: 'Model not available' } })
        return
      }
      model = request.request.model ?? 'claude-e2e'
      success({ model })
      return
    case 'apply_flag_settings':
    case 'stop_task':
      success({})
      return
    default:
      emit({ type: 'control_response', response: { subtype: 'error', request_id: request.request_id, error: `Unsupported control request subtype: ${request.request.subtype}` } })
  }
}

async function oneShot() {
  const text = option('-p') ?? ''
  const reply = control ? await askTest(oneShotReply, '/one-shot', { text }) : {}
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
    const received = parse(claudeAny, line)
    if (received.type === 'control_request') { answer(checked(claudeMessages.control_request, received)); return }
    if (received.type !== 'user') return
    prompts++
    const message = checked(claudeMessages.user, received)
    void (busy ? steer : turn)(message.uuid, userText(message))
  })
  input.on('close', () => process.exit(0))
}
