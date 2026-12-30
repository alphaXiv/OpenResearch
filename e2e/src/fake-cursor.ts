import { spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { text } from 'node:stream/consumers'
import { askTest, control } from './control.ts'
import { oneShotReply, steps as stepList } from './messages.ts'

const log = process.env.ORX_E2E_AGENT_LOG
const args = process.argv.slice(2)
const option = (name: string) => {
  const index = args.indexOf(name)
  return index < 0 ? undefined : args[index + 1]
}
const note = (line: string) => log && appendFileSync(log, `cursor ${process.pid} ${line}\n`)

const model = option('--model') ?? 'auto'
const sessionId = option('--resume') ?? crypto.randomUUID()
let nextId = 0

function emit(event: object) {
  const line = JSON.stringify({ ...event, session_id: sessionId })
  note(`→ ${line}`)
  process.stdout.write(`${line}\n`)
}

function say(content: string) {
  const message = { role: 'assistant', content: [{ type: 'text', text: content }] }
  emit({ type: 'assistant', message, timestamp_ms: Date.now() })
  emit({ type: 'assistant', message })
}

async function shell(command: string) {
  const callId = `call_${nextId++}`
  const call = (result?: object) => ({ shellToolCall: { args: { command }, ...(result && { result }) } })
  emit({ type: 'tool_call', subtype: 'started', call_id: callId, tool_call: call() })
  if (!args.includes('--force')) {
    emit({ type: 'tool_call', subtype: 'completed', call_id: callId, tool_call: call({ rejected: { command, reason: 'Not approved' } }) })
    return
  }
  const child = spawn('/bin/sh', ['-c', command], { stdio: ['ignore', 'pipe', 'pipe'] })
  const [stdout, stderr, exitCode] = await Promise.all([text(child.stdout), text(child.stderr), new Promise<number>((resolve) => child.once('close', (code) => resolve(code ?? 1)))])
  const outcome = exitCode === 0 ? { success: { command, exitCode, stdout, stderr } } : { error: { message: stderr || `exit ${exitCode}` } }
  emit({ type: 'tool_call', subtype: 'completed', call_id: callId, tool_call: call(outcome) })
}

async function turn(prompt: string) {
  const home = process.env.CURSOR_CONFIG_DIR
  let earlier = 'nothing'
  if (home) {
    const chat = path.join(home, 'chats', 'e2e', sessionId)
    const history = path.join(chat, 'last-prompt')
    if (existsSync(history)) earlier = readFileSync(history, 'utf8').trim().split('\n').at(-1) ?? earlier
    mkdirSync(chat, { recursive: true })
    writeFileSync(history, prompt)
  }
  emit({ type: 'system', subtype: 'init', model, cwd: option('--workspace'), permissionMode: args.includes('--force') ? 'force' : 'default' })
  emit({ type: 'user', message: { role: 'user', content: [{ type: 'text', text: prompt }] } })
  const steps = control ? await askTest(stepList, '/turn', { text: prompt }) : []
  let last = ''
  for (const step of steps) {
    if ('say' in step) {
      const content = step.say.replace('{model}', model).replace('{earlier}', earlier)
      say(content)
      last += content
    } else if ('think' in step) {
      emit({ type: 'thinking', subtype: 'delta', text: step.think })
      emit({ type: 'thinking', subtype: 'completed' })
    } else if ('plan' in step) {
      const callId = `call_${nextId++}`
      const call = (result?: object) => ({ createPlanToolCall: { args: { plan: step.plan }, ...(result && { result }) } })
      emit({ type: 'tool_call', subtype: 'started', call_id: callId, tool_call: call() })
      emit({ type: 'tool_call', subtype: 'completed', call_id: callId, tool_call: call({ success: {} }) })
    } else if ('run' in step) await shell(step.run)
    else if ('hold' in step) await fetch(`${control}/hold/${encodeURIComponent(step.hold)}`, { method: 'POST' })
    else if ('exit' in step) process.exit(step.exit)
  }
  emit({ type: 'result', subtype: 'success', is_error: false, duration_ms: 10, result: last, usage: { inputTokens: 1200, outputTokens: 300, cacheReadTokens: 0, cacheWriteTokens: 0 } })
}

note(`argv ${JSON.stringify(args)}`)
const prompt = await text(process.stdin)
note(`← ${prompt}`)
if (!args.includes('--trust')) {
  process.stderr.write('Workspace Trust Required\n')
  process.exitCode = 1
} else if (option('--output-format') === 'stream-json') await turn(prompt)
else {
  const reply = control ? await askTest(oneShotReply, '/one-shot', { text: prompt }) : {}
  process.stdout.write(reply.say ?? '')
}
