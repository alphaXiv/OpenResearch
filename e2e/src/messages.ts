import type { ClientFrame, RemoteSessionInfo, ServerFrame } from '../../ui/src/api/api.gen.ts'
import { anything, array, boolean, type Check, type Checked, either, literal, nothing, nullish, number, object, optional, record, string } from './shape.ts'

const id = either(number, string)
const fault = object({ code: number, message: string })

const delegate = object({ task: string, title: optional(string), review: optional(boolean), notify: optional(boolean), worktree: optional(literal('own')) })
const question = object({ question: string, options: array(string) })
const step = either(
  object({ say: string }),
  object({ think: string }),
  object({ plan: string }),
  object({ hold: string, onCancel: optional(literal('exit')), tool: optional(literal(true)) }),
  object({ run: string }),
  object({ shell: string }),
  object({ delegate: either(delegate, array(delegate)) }),
  object({ exit: number }),
  object({ permission: string, kind: optional(string), grant: optional(literal('allow_once', 'allow_always', 'none')) }),
  object({ permissionAfterReply: string }),
  question,
  object({ questions: array(question) }),
  object({ usageLimit: literal('fable', 'credits', 'both', 'account', 'weekly', 'model', 'unknown') }),
  object({ signOut: literal(true) }),
  object({ background: string }),
  object({ nativeRetry: string }),
  object({ denied: string }),
  object({ fail: string, wake: string }),
  object({ subagent: string }),
)
export const steps = array(step)
export const steerFault = object({ hold: optional(string), unread: optional(string), reject: optional(string), quiet: optional(boolean), fail: optional(literal('admitted', 'lost')) })
export const requestFault = object({ hold: optional(string), error: optional(fault), padding: optional(number) })
export const oneShotReply = object({ say: optional(string) })
export const sessionStart = object({ hold: optional(string) })
export type Delegate = Checked<typeof delegate>
export type Step = Checked<typeof step>
export type SteerFault = Checked<typeof steerFault>
export type Fault = Checked<typeof requestFault>

const runStep = either(
  object({ out: string }),
  object({ log: string }),
  object({ err: string }),
  object({ orx: record(anything) }),
  object({ write: object({ path: string, content: string, encoding: optional(literal('utf8', 'base64')) }) }),
  object({ hold: string }),
  object({ exit: number }),
)
export const runSteps = array(runStep)
export type RunStep = Checked<typeof runStep>

const blocks = array(object({ text: nullish(string) }))

export const codexMessage = object({
  id: optional(id),
  method: optional(string),
  params: nullish(object({})),
  result: nullish(object({ decision: anything, thread: nullish(object({ id: string })) })),
  error: optional(object({})),
})
const codexParams = {
  'thread/start': object({ cwd: string, config: nullish(object({ features: nullish(object({ apps: nullish(boolean) })), apps: nullish(object({})) })) }),
  'thread/resume': object({ threadId: string, cwd: string, excludeTurns: optional(boolean) }),
  'thread/turns/list': object({ threadId: string, limit: number }),
  'thread/compact/start': object({ threadId: string }),
  'turn/start': object({ threadId: string, serviceTier: nullish(string), input: blocks, sandboxPolicy: object({ type: string }), collaborationMode: nullish(object({ mode: string })) }),
  'turn/steer': object({ input: blocks, expectedTurnId: string }),
  'turn/interrupt': object({ turnId: string }),
}
type CodexParams = { [M in keyof typeof codexParams]: Checked<(typeof codexParams)[M]> }
const codexParamChecks: { [M in keyof CodexParams]: Check<CodexParams[M]> } = codexParams
export type CodexMessage = Checked<typeof codexMessage>
export type CodexMethod = keyof CodexParams
export type CodexRequest<M extends CodexMethod> = { id: number | string; method: M; params: CodexParams[M] }
const codexCall = object({ id, method: string, params: object({}) })
export const codexRequest = <M extends CodexMethod>(method: M) => (value: unknown): value is CodexRequest<M> => {
  const params: Check<CodexParams[M]> = codexParamChecks[method]
  return codexCall(value) && value.method === method && params(value.params)
}

const claudeUser = object({ type: literal('user'), uuid: string, message: object({ content: array(object({ type: string, text: nullish(string), content: nullish(string), is_error: nullish(boolean) })) }) })
const claudeControl = object({ type: literal('control_request'), request_id: string, request: object({ subtype: string, model: nullish(string) }) })
export const claudeMessages = {
  user: claudeUser,
  control_request: claudeControl,
  system: object({ type: literal('system'), subtype: string, session_id: string, apiKeySource: optional(string), model: optional(string), permissionMode: optional(string) }),
  result: object({ type: literal('result'), result: optional(string) }),
  command_lifecycle: object({ type: literal('command_lifecycle') }),
}
export const claudeAny = object({ type: string })
export type ClaudeUser = Checked<typeof claudeUser>
export type ClaudeControl = Checked<typeof claudeControl>
export type ClaudeMessages = { [T in keyof typeof claudeMessages]: Checked<(typeof claudeMessages)[T]> }
export const claudeMessage = <T extends keyof ClaudeMessages>(type: T): Check<ClaudeMessages[T]> => {
  const checks: { [K in keyof ClaudeMessages]: Check<ClaudeMessages[K]> } = claudeMessages
  return checks[type]
}

export const agentMessage = object({
  id: optional(id),
  method: optional(string),
  params: nullish(object({ sessionId: nullish(string), cwd: nullish(string), mcpServers: nullish(array(object({}))), modelId: nullish(string) })),
  result: nullish(object({ exitCode: nullish(number), outcome: nullish(object({ outcome: string, optionId: nullish(string) })) })),
})
export const agentPrompt = object({ id, params: object({ sessionId: string, prompt: blocks }) })
export const agentOpen = object({
  id,
  params: object({ cwd: string, mcpServers: nullish(array(object({}))), _meta: nullish(object({ antigravity: object({ systemPrompt: object({ append: string }) }) })) }),
})
export type AgentMessage = Checked<typeof agentMessage>
export type AgentPrompt = Checked<typeof agentPrompt>
export type AgentOpen = Checked<typeof agentOpen>

export const opencodeBody = object({ id: nullish(string), text: nullish(string), prompt: nullish(string), decision: nullish(string), location: nullish(object({ directory: nullish(string) })) })
export type OpencodeBody = Checked<typeof opencodeBody>

export const sshEvents = {
  any: object({ event: string, pid: number }),
  channel: object({ pid: number, args: array(string), forward: optional(string), controlPath: optional(string) }),
  control: object({ pid: number, operation: string }),
  record: object({ pid: number, line: string }),
  jump: object({ pid: number, seconds: nullish(number), controlPath: string }),
}

const headers = record(string)
export const serverFrame: Check<ServerFrame> = either(
  object({ type: literal('hello'), requests: optional(boolean) }),
  object({ type: literal('ready', 'down'), id: number }),
  object({ type: literal('event'), id: number, event: string, data: anything }),
  object({ type: literal('progress'), id: number, loaded: number }),
  object({ type: literal('response'), id: number, status: number, headers }),
)
export const clientFrame: Check<ClientFrame> = either(
  object({ type: literal('hello') }),
  object({ type: literal('subscribe'), id: number, machine: string }),
  object({ type: literal('request'), id: number, method: string, path: string, headers, body: nullish(string), keep: optional(boolean), upload: nullish(string) }),
  object({ type: literal('unsubscribe'), id: number }),
)

const nullable = <T>(check: Check<T>) => either(check, nothing)
export const remoteSession: Check<RemoteSessionInfo> = object({
  id: string,
  host: string,
  user: nullable(string),
  status: literal('connecting', 'needsInstall', 'needsUpdate', 'needsLocalUpdate', 'applying', 'connected', 'reconnecting', 'restarting', 'disconnected'),
  version: nullable(string),
  buildId: nullable(string),
  gatewayUrl: string,
  error: nullable(string),
  repairCommand: nullable(string),
  needsUser: nullable(literal('signIn', 'hostKeyChanged')),
  installPaths: nullable(object({ binary: string, database: string, cache: string })),
  uiPreferences: object({ theme: nullish(string), locale: nullish(string) }),
  canStartNewHost: boolean,
  canUpdate: boolean,
  connections: number,
})
