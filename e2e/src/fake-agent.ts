import { appendFileSync } from 'node:fs'
import { createInterface } from 'node:readline'
import type { Delegate, Fault, SteerFault, Step } from './agent.ts'

type Message = { jsonrpc: '2.0'; id?: number | string; method?: string; params?: any; result?: any; error?: any }
type Turn = { request: Message; abort: AbortController; replying: boolean; tool?: Promise<void>; onCancel?: 'exit' }

const control = process.env.ORX_E2E_AGENT
const log = process.env.ORX_E2E_AGENT_LOG
const reverse = new Map<string, (message: Message) => void>()
let nextReverse = 0
let turn: Turn | undefined
const oneShots = new Set<string>()

function send(message: Omit<Message, 'jsonrpc'>) {
  const line = JSON.stringify({ jsonrpc: '2.0', ...message })
  if (log) appendFileSync(log, `${process.pid} → ${line}\n`)
  process.stdout.write(`${line}\n`)
}

function update(sessionId: string, value: object) {
  send({ method: 'session/update', params: { sessionId, update: value } })
}

function ask(method: string, params: object): Promise<Message> {
  const id = `agent-${nextReverse++}`
  send({ id, method, params })
  return new Promise((resolve) => reverse.set(id, resolve))
}

async function script(text: string): Promise<Step[]> {
  if (!control) return [{ say: 'ORX_E2E_AGENT is not set' }]
  const response = await fetch(`${control}/turn`, { method: 'POST', body: JSON.stringify({ text }) })
  return (await response.json()) as Step[]
}

async function run(sessionId: string, step: Extract<Step, { run: string } | { shell: string }>) {
  const toolCallId = `run-${nextReverse}`
  const title = 'run' in step ? step.run : step.shell
  update(sessionId, { sessionUpdate: 'tool_call', toolCallId, title, kind: 'execute', status: 'in_progress' })
  const command = 'run' in step ? { command: '/bin/sh', args: ['-c', step.run] } : { command: step.shell }
  const created = await ask('terminal/create', { sessionId, ...command })
  const terminalId = created.result.terminalId
  update(sessionId, { sessionUpdate: 'tool_call_update', toolCallId, content: [{ type: 'terminal', terminalId }] })
  const exit = await ask('terminal/wait_for_exit', { sessionId, terminalId })
  const output = await ask('terminal/output', { sessionId, terminalId })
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

async function prompt(request: Message) {
  const { sessionId, prompt: blocks } = request.params
  const text = blocks.map((block: { text?: string }) => block.text ?? '').join('\n')
  if (oneShots.has(sessionId)) {
    const reply: { say?: string } = control ? await (await fetch(`${control}/one-shot`, { method: 'POST', body: JSON.stringify({ text }) })).json() : {}
    if (reply.say) update(sessionId, { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: reply.say } })
    return send({ id: request.id, result: { stopReason: 'end_turn' } })
  }
  if (turn) return steer(request, sessionId, text)
  const abort = new AbortController()
  const running: Turn = { request, abort, replying: true }
  turn = running
  try {
    for (const step of await script(text)) {
      if ('say' in step) update(sessionId, { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: step.say } })
      else if ('effort' in step) {
        effort = step.effort
        update(sessionId, { sessionUpdate: 'config_option_update', configOptions: configOptions(sessionId) })
      }
      else if ('think' in step) update(sessionId, { sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text: step.think } })
      else if ('hold' in step) {
        running.onCancel = step.onCancel
        const finished = Promise.withResolvers<void>()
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
          finished.resolve()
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

async function steer(request: Message, sessionId: string, text: string) {
  const fault: SteerFault = control ? await (await fetch(`${control}/steer`, { method: 'POST', body: JSON.stringify({ text }) })).json() : {}
  if (fault.hold) await fetch(`${control}/hold/${encodeURIComponent(fault.hold)}`, { method: 'POST' })
  if (fault.reject) return send({ id: request.id, error: { code: -32602, message: fault.reject } })
  const running = turn
  if (!running) return send({ id: request.id, result: { stopReason: 'end_turn' } })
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

async function start(request: Message) {
  const errorCode = Number(process.argv.find(arg => arg.startsWith('--session-error='))?.split('=')[1])
  if (errorCode) return send({ id: request.id, error: { code: errorCode, message: 'Cannot open session' } })
  const sessionId = `e2e-${crypto.randomUUID()}`
  if (!request.params?.mcpServers?.length) oneShots.add(sessionId)
  else if (control) {
    const { hold } = (await (await fetch(`${control}/session`, { method: 'POST' })).json()) as { hold?: string }
    if (hold) await fetch(`${control}/hold/${encodeURIComponent(hold)}`, { method: 'POST' })
  }
  if (process.env.ORX_E2E_AGENT_EFFORT) {
    return send({ id: request.id, result: { sessionId, configOptions: configOptions(sessionId) } })
  }
  const models = { currentModelId: 'e2e', availableModels: [{ modelId: 'e2e', name: 'E2E Model' }, ...(process.env.ORX_E2E_AGENT_LARGE_MODEL ? [{ modelId: 'e2e-large', name: 'E2E Large' }] : [])] }
  const modes = process.env.ORX_E2E_AGENT_MODES && { currentModeId: 'build', availableModes: [{ id: 'build', name: 'Build' }, { id: 'plan', name: 'Plan' }] }
  send({ id: request.id, result: { sessionId, models, ...(modes && { modes }) } })
}

async function configure(message: Message) {
  const fault: Fault = control ? await (await fetch(`${control}/fault`, { method: 'POST', body: JSON.stringify({ method: message.method }) })).json() : {}
  if (fault.error) return send({ id: message.id, error: fault.error })
  if (message.params.configId === 'engine') {
    model = message.params.value
    effort = model === 'e2e' ? 'quick' : 'balanced'
  } else if (message.params.configId === 'budget') effort = message.params.value
  return send({ id: message.id, result: { configOptions: configOptions(message.params.sessionId) } })
}

function handle(message: Message) {
  if (message.method === undefined) {
    reverse.get(String(message.id))?.(message)
    reverse.delete(String(message.id))
    return
  }
  switch (message.method) {
    case 'initialize':
      return send({
        id: message.id,
        result: { protocolVersion: 1, agentInfo: { name: 'orx e2e agent', version: '1.0.0' }, agentCapabilities: { loadSession: true, _meta: { antigravity: { systemPrompt: { append: !process.env.ORX_E2E_AGENT_NO_SYSTEM_PROMPT } } } } },
      })
    case 'session/new':
      return void start(message)
    case 'session/set_config_option':
      return void configure(message)
    case 'session/load':
    case 'session/set_model':
    case 'session/set_mode':
      return send({ id: message.id, result: {} })
    case 'session/prompt':
      return void prompt(message)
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
  handle(JSON.parse(line))
})
input.on('close', () => process.exit(0))
