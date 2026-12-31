import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { homedir } from 'node:os'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { askTest, control, fillIn } from './control.ts'
import { agentMessage, type AgentMessage, agentPrompt, type AgentPrompt, type Delegate, oneShotReply, requestFault, sessionStart, steerFault, type SteerFault, type Step, steps } from './messages.ts'
import { type Checked, checked, object, parse, present, string } from './shape.ts'

type Id = number | string
type Outgoing = { id?: Id; method?: string; params?: object; result?: object; error?: { code: number; message: string } }
type Turn = { request: AgentPrompt; abort: AbortController; replying: boolean; tool?: Promise<undefined>; onCancel?: 'exit' }

const configOption = object({ configId: string, value: string })
const terminalCreated = object({ result: object({ terminalId: string }) })
const terminalOutput = object({ result: object({ output: string }) })
const log = process.env.ORX_E2E_AGENT_LOG
const reverse = new Map<string, (message: AgentMessage) => void>()
let nextReverse = 0
let turn: Turn | undefined
const oneShots = new Set<string>()
const session = object({ model: string, mode: string, earlier: string, permission: string })
const sessions = new Map<string, Checked<typeof session>>()
const sessionFile = (id: string) => path.join(homedir(), '.e2e-agent', `${id}.json`)

function saveSession(id: string, change: Partial<Checked<typeof session>> = {}) {
  const saved = { model: 'e2e', mode: 'build', earlier: 'nothing', permission: 'nothing', ...sessions.get(id), ...change }
  sessions.set(id, saved)
  const file = sessionFile(id)
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, JSON.stringify(saved))
}

function openSession({ id, params }: AgentMessage) {
  const sessionId = params?.sessionId
  if (sessionId && sessions.has(sessionId)) return sessionId
  send({ id, error: { code: -32002, message: `Session ${sessionId} is not open` } })
  return undefined
}

function load({ id, params }: AgentMessage) {
  const sessionId = params?.sessionId
  if (!sessionId || !existsSync(sessionFile(sessionId))) {
    send({ id, error: { code: -32002, message: `Session ${sessionId} not found` } })
    return
  }
  sessions.set(sessionId, parse(session, readFileSync(sessionFile(sessionId), 'utf8')))
  send({ id, result: {} })
}

function send(message: Outgoing) {
  const line = JSON.stringify({ jsonrpc: '2.0', ...message })
  if (log) appendFileSync(log, `${process.pid} → ${line}\n`)
  process.stdout.write(`${line}\n`)
}

function update(sessionId: string, value: object) {
  send({ method: 'session/update', params: { sessionId, update: value } })
}

function ask(method: string, params: object): Promise<AgentMessage> {
  const id = `agent-${nextReverse++}`
  send({ id, method, params })
  return new Promise((resolve) => reverse.set(id, resolve))
}

async function script(text: string): Promise<Step[]> {
  if (!control) return [{ say: 'ORX_E2E_AGENT is not set' }]
  return askTest(steps, '/turn', { text })
}

async function run(sessionId: string, step: Extract<Step, { run: string } | { shell: string }>) {
  const toolCallId = `run-${nextReverse}`
  const title = 'run' in step ? step.run : step.shell
  update(sessionId, { sessionUpdate: 'tool_call', toolCallId, title, kind: 'execute', status: 'in_progress' })
  const command = 'run' in step ? { command: '/bin/sh', args: ['-c', step.run] } : { command: step.shell }
  const created = checked(terminalCreated, await ask('terminal/create', { sessionId, ...command }))
  const { terminalId } = created.result
  update(sessionId, { sessionUpdate: 'tool_call_update', toolCallId, content: [{ type: 'terminal', terminalId }] })
  const exit = await ask('terminal/wait_for_exit', { sessionId, terminalId })
  const output = checked(terminalOutput, await ask('terminal/output', { sessionId, terminalId }))
  await ask('terminal/release', { sessionId, terminalId })
  const failed = exit.result?.exitCode !== 0
  update(sessionId, {
    sessionUpdate: 'tool_call_update',
    toolCallId,
    status: failed ? 'failed' : 'completed',
    rawOutput: { output: output.result.output, exitCode: exit.result?.exitCode },
  })
}

async function delegate(sessionId: string, request: Delegate) {
  const toolCallId = `delegate-${nextReverse++}`
  const rawInput = request.review ? request : { model: 'e2e', ...request }
  update(sessionId, { sessionUpdate: 'tool_call', toolCallId, title: 'mcp__orx__delegate', kind: 'other', status: 'in_progress', rawInput })
  const response = await fetch(`http://127.0.0.1:${process.env.ORX_UP_PORT}/api/internal/mcp`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({
      sessionId: process.env.ORX_SESSION_ID,
      token: process.env.ORX_AGENT_TOKEN,
      method: 'tools/call',
      params: { name: 'delegate', arguments: rawInput },
    }),
  })
  update(sessionId, { sessionUpdate: 'tool_call_update', toolCallId, status: response.ok ? 'completed' : 'failed', rawOutput: await response.text() })
}

let model = 'e2e'
let effort = 'quick'

function configOptions(sessionId: string) {
  const change = oneShots.has(sessionId) ? undefined : process.env.ORX_E2E_AGENT_EFFORT
  const alternative = change === 'withdraw' ? { value: 'balanced', name: 'Balanced' } : { value: 'deep', name: 'Deep' }
  const options = model === 'e2e'
    ? [{ value: 'quick', name: 'Quick' }, alternative]
    : [{ value: 'balanced', name: 'Balanced' }, { value: 'default', name: 'Automatic' }]
  const controls = [
    { id: 'engine', name: 'Model', category: 'model', type: 'select', currentValue: model,
      options: [{ value: 'e2e', name: 'E2E Model' }, { value: 'other', name: 'Second Model' }] },
    { id: 'budget', name: 'Thinking', category: 'thought_level', type: 'select', currentValue: effort,
      options: [{ group: 'levels', name: 'Levels', options }] },
  ]
  const missing = change === 'missing' || (change === 'model-only' && model === 'other')
  return missing ? controls.filter((option) => option.category !== 'thought_level') : controls
}

async function prompt(request: AgentPrompt) {
  const { sessionId, prompt: blocks } = request.params
  const text = blocks.map((block) => block.text ?? '').join('\n')
  if (oneShots.has(sessionId)) {
    const reply = control ? await askTest(oneShotReply, '/one-shot', { text }) : {}
    if (reply.say) update(sessionId, { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: reply.say } })
    send({ id: request.id, result: { stopReason: 'end_turn' } })
    return
  }
  if (turn) return steer(request, sessionId, text)
  const abort = new AbortController()
  const running: Turn = { request, abort, replying: true }
  turn = running
  const given = present(sessions.get(sessionId), 'an open session')
  saveSession(sessionId, { earlier: text.trim().split('\n').at(-1) })
  try {
    for (const step of await script(text)) {
      if ('say' in step) update(sessionId, { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: fillIn(step.say, { ...given, permission: present(sessions.get(sessionId), 'an open session').permission }) } })
      else if ('effort' in step) {
        effort = step.effort
        update(sessionId, { sessionUpdate: 'config_option_update', configOptions: configOptions(sessionId) })
      }
      else if ('think' in step) update(sessionId, { sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text: step.think } })
      else if ('hold' in step) {
        running.onCancel = step.onCancel
        const finished = Promise.withResolvers<undefined>()
        const tool = { toolCallId: `hold-${step.hold}`, title: step.hold, kind: 'execute' }
        if (step.tool) {
          modelReplied(sessionId)
          running.replying = false
          running.tool = finished.promise
          update(sessionId, { sessionUpdate: 'tool_call', ...tool, status: 'in_progress' })
        }
        await fetch(`${control}/hold/${encodeURIComponent(step.hold)}`, { method: 'POST', signal: abort.signal })
        if (step.tool) {
          update(sessionId, { sessionUpdate: 'tool_call_update', ...tool, status: 'completed' })
          finished.resolve(undefined)
        }
      } else if ('run' in step || 'shell' in step) await run(sessionId, step)
      else if ('plan' in step) {
        const tool = { toolCallId: `plan-${nextReverse++}`, title: 'write_to_file', name: 'write_to_file', kind: 'edit', rawInput: { TargetFile: 'plan.md', Content: step.plan, ArtifactMetadata: { RequestFeedback: true } } }
        update(sessionId, { sessionUpdate: 'tool_call', ...tool, status: 'in_progress' })
        update(sessionId, { sessionUpdate: 'tool_call_update', ...tool, status: 'completed' })
      }
      else if ('delegate' in step) {
        const tasks = Array.isArray(step.delegate) ? step.delegate : [step.delegate]
        await Promise.all(tasks.map((task) => delegate(sessionId, task)))
      } else if ('permissionAfterReply' in step) {
        send({ id: running.request.id, result: { stopReason: 'end_turn' } })
        await ask('session/request_permission', {
          sessionId, toolCall: { toolCallId: 'late-permission', title: step.permissionAfterReply, kind: 'execute' },
          options: [{ optionId: 'late-allow', name: 'Allow late action', kind: 'allow_once' }],
        })
        return
      }
      else if ('permission' in step) {
        const toolCallId = `permission-${nextReverse}`
        const toolCall = { toolCallId, title: step.permission, kind: step.kind ?? 'execute', status: 'pending' }
        update(sessionId, { sessionUpdate: 'tool_call', ...toolCall })
        const grant = step.grant ?? 'allow_once'
        const options = [
          ...(grant === 'none' ? [] : [{ optionId: 'opaque-allow', name: 'Allow this action', kind: grant }]),
          { optionId: 'opaque-reject', name: 'Reject this action', kind: 'reject_once' },
        ]
        const response = await ask('session/request_permission', { sessionId, toolCall, options })
        const selected = response.result?.outcome?.optionId ?? response.result?.outcome?.outcome
        saveSession(sessionId, { permission: selected })
        update(sessionId, { sessionUpdate: 'tool_call_update', toolCallId, status: selected === 'opaque-allow' ? 'completed' : 'failed', rawOutput: selected })
      }
      else if ('exit' in step) process.exit(step.exit)
    }
    send({ id: running.request.id, result: { stopReason: 'end_turn' } })
  } catch (error) {
    if (!abort.signal.aborted) throw error
    send({ id: running.request.id, result: { stopReason: 'cancelled' } })
  } finally {
    turn = undefined
  }
}

function modelReplied(sessionId: string) {
  update(sessionId, { sessionUpdate: 'usage_update', used: 1200, size: 1048576, _meta: { antigravity: { turnUsage: { inputTokens: 1000, outputTokens: 200, totalTokens: 1200 } } } })
}

async function steer(request: AgentPrompt, sessionId: string, text: string) {
  const fault: SteerFault = control ? await askTest(steerFault, '/steer', { text }) : {}
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  if (fault.reject) {
    send({ id: request.id, error: { code: -32602, message: fault.reject } })
    return
  }
  const running = turn
  if (!running) {
    send({ id: request.id, result: { stopReason: 'end_turn' } })
    return
  }
  send({ id: running.request.id, result: { stopReason: 'end_turn' } })
  running.request = request
  if (running.replying) modelReplied(sessionId)
  running.replying = false
  if (fault.unread) await fetch(`${control}/hold/${encodeURIComponent(fault.unread)}`, { method: 'POST' })
  await running.tool
  if (turn !== running) return
  update(sessionId, { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: `Steer received: ${text.split('\n').at(-1)}` } })
  modelReplied(sessionId)
}

async function start(request: AgentMessage) {
  const errorCode = Number(process.argv.find(arg => arg.startsWith('--session-error='))?.split('=')[1])
  if (errorCode) {
    send({ id: request.id, error: { code: errorCode, message: 'Cannot open session' } })
    return
  }
  const sessionId = `e2e-${crypto.randomUUID()}`
  saveSession(sessionId)
  if (!request.params?.mcpServers?.length) oneShots.add(sessionId)
  else if (control) {
    const { hold } = await askTest(sessionStart, '/session')
    if (hold) await fetch(`${control}/hold/${encodeURIComponent(hold)}`, { method: 'POST' })
  }
  if (process.env.ORX_E2E_AGENT_EFFORT) {
    send({ id: request.id, result: { sessionId, configOptions: configOptions(sessionId) } })
    return
  }
  const models = { currentModelId: 'e2e', availableModels: [{ modelId: 'e2e', name: 'E2E Model' }, ...(process.env.ORX_E2E_AGENT_LARGE_MODEL ? [{ modelId: 'e2e-large', name: 'E2E Large' }] : [])] }
  const modes = process.env.ORX_E2E_AGENT_MODES && { currentModeId: 'build', availableModes: [{ id: 'build', name: 'Build' }, { id: 'plan', name: 'Plan' }] }
  send({ id: request.id, result: { sessionId, models, ...(modes && { modes }) } })
}

async function configure(message: AgentMessage, sessionId: string) {
  const fault = control ? await askTest(requestFault, '/fault', { method: 'session/set_config_option' }) : {}
  if (fault.error) {
    send({ id: message.id, error: fault.error })
    return
  }
  const { configId, value } = checked(configOption, message.params)
  if (configId === 'engine') {
    model = value
    effort = model === 'e2e' ? 'quick' : 'balanced'
  } else if (configId === 'budget') effort = value
  send({ id: message.id, result: { configOptions: configOptions(sessionId) } })
}

function handle(message: AgentMessage) {
  if (message.method === undefined) {
    reverse.get(String(message.id))?.(message)
    reverse.delete(String(message.id))
    return
  }
  switch (message.method) {
    case 'initialize':
      send({
        id: message.id,
        result: { protocolVersion: 1, agentInfo: { name: 'orx e2e agent', version: '1.0.0' }, agentCapabilities: { loadSession: true, _meta: { antigravity: { systemPrompt: { append: true } } } } },
      })
      return
    case 'session/new':
      return void start(message)
    case 'session/set_config_option': {
      const sessionId = openSession(message)
      if (sessionId) void configure(message, sessionId)
      return
    }
    case 'session/load':
      load(message)
      return
    case 'session/set_model':
    case 'session/set_mode': {
      const sessionId = openSession(message)
      if (!sessionId) return
      const { modelId, modeId } = message.params ?? {}
      saveSession(sessionId, { ...(modelId && { model: modelId }), ...(modeId && { mode: modeId }) })
      send({ id: message.id, result: {} })
      return
    }
    case 'session/prompt':
      if (openSession(message)) void prompt(checked(agentPrompt, message))
      return
    case 'session/cancel':
      if (turn?.onCancel === 'exit') process.exit(0)
      return turn?.abort.abort()
    default:
      if (message.id !== undefined) send({ id: message.id, error: { code: -32601, message: `${message.method} is not scripted` } })
  }
}

const input = createInterface({ input: process.stdin })
input.on('line', (line) => {
  if (log) appendFileSync(log, `${process.pid} ← ${line}\n`)
  handle(parse(agentMessage, line))
})
input.on('close', () => process.exit(0))
