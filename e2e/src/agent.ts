import { createServer, type ServerResponse } from 'node:http'
import type { AddressInfo } from 'node:net'

export type Delegate = { task: string; title?: string; review?: boolean; notify?: boolean; worktree?: 'own' }

export type Step = { say: string } | { think: string } | { plan: string } | { hold: string; onCancel?: 'exit'; tool?: true } | { run: string } | { shell: string } | { delegate: Delegate | Delegate[] } | { exit: number }
  | { permission: string; kind?: string; grant?: 'allow_once' | 'allow_always' | 'none' }
  | { permissionAfterReply: string }
  | { question: string; options: string[] }
  | { questions: { question: string; options: string[] }[] }
  | { usageLimit: 'fable' | 'credits' | 'both' | 'account' | 'weekly' | 'model' | 'unknown' }
  | { signOut: true }
  | { background: string }
  | { nativeRetry: string }
  | { denied: string }
  | { fail: string; wake: string }
  | { subagent: string }

export type SteerFault = { hold?: string; unread?: string; reject?: string; quiet?: boolean; fail?: 'admitted' | 'lost' }
export type Fault = { hold?: string; error?: { code: number; message: string } }

type Hold = { reached: PromiseWithResolvers<void>; response?: ServerResponse }

export type Agent = Awaited<ReturnType<typeof startAgentScripts>>

export async function startAgentScripts() {
  const scripts: { match: string | RegExp; steps: Step[] }[] = []
  const answers: { match: string | RegExp; say: string | ((text: string) => string) }[] = []
  const holds = new Map<string, Hold>()
  const unclaimed: string[] = []
  const starts: string[] = []
  const steers: string[] = []
  const steerFaults: SteerFault[] = []
  const faults: { method: string; fault: Fault }[] = []
  const hold = (name: string) => {
    let entry = holds.get(name)
    if (!entry) holds.set(name, (entry = { reached: Promise.withResolvers() }))
    return entry
  }

  const server = createServer(async (request, response) => {
    let body = ''
    for await (const chunk of request) body += chunk
    if (request.url === '/turn') {
      const { text } = JSON.parse(body) as { text: string }
      const index = scripts.findIndex(({ match }) => (typeof match === 'string' ? text.includes(match) : match.test(text)))
      if (index < 0) unclaimed.push(text)
      const steps = index < 0 ? [{ say: 'No e2e script matched this prompt.' }] : scripts.splice(index, 1)[0]!.steps
      response.setHeader('content-type', 'application/json').end(JSON.stringify(steps))
      return
    }
    if (request.url === '/one-shot') {
      const { text } = JSON.parse(body) as { text: string }
      const faultIndex = text.includes('<orx-transcript>')
        ? faults.findIndex(({ method }) => method === 'one-shot')
        : -1
      if (faultIndex >= 0) {
        const { hold: name, error } = faults.splice(faultIndex, 1)[0]!.fault
        if (error) {
          response.writeHead(error.code, { 'content-type': 'application/json' }).end(JSON.stringify({ error: error.message }))
          return
        }
        if (name) {
          const entry = hold(name)
          entry.response = response
          entry.reached.resolve()
          return
        }
      }
      const index = answers.findIndex(({ match }) => (typeof match === 'string' ? text.includes(match) : match.test(text)))
      const say = answers[index]?.say
      if (typeof say === 'string') answers.splice(index, 1)
      response.setHeader('content-type', 'application/json').end(JSON.stringify({ say: typeof say === 'function' ? say(text) : say }))
      return
    }
    if (request.url === '/steer') {
      steers.push((JSON.parse(body) as { text: string }).text)
      response.setHeader('content-type', 'application/json').end(JSON.stringify(steerFaults.shift() ?? {}))
      return
    }
    if (request.url === '/fault') {
      const { method } = JSON.parse(body) as { method: string }
      const index = faults.findIndex((entry) => entry.method === method)
      response.setHeader('content-type', 'application/json').end(JSON.stringify(index < 0 ? {} : faults.splice(index, 1)[0]!.fault))
      return
    }
    if (request.url === '/session') {
      response.setHeader('content-type', 'application/json').end(JSON.stringify({ hold: starts.shift() }))
      return
    }
    const name = decodeURIComponent(request.url!.slice('/hold/'.length))
    const entry = hold(name)
    entry.response = response
    entry.reached.resolve()
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))

  return {
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
    script(match: string | RegExp, steps: Step[]) {
      scripts.push({ match, steps })
    },
    answerOneShot(match: string | RegExp, say: string | ((text: string) => string)) {
      answers.push({ match, say })
    },
    steers() {
      return [...steers]
    },
    holdStart(name: string) {
      starts.push(name)
    },
    onSteer(fault: SteerFault) {
      steerFaults.push(fault)
    },
    fault(method: string, fault: Fault) {
      faults.push({ method, fault })
    },
    reached(name: string) {
      return hold(name).reached.promise
    },
    release(name: string) {
      const entry = holds.get(name)
      if (!entry?.response) throw new Error(`No turn is held at ${name}`)
      entry.response.end()
      holds.delete(name)
    },
    finish() {
      const problems = [
        ...scripts.map(({ match }) => `No prompt used the script for ${typeof match === 'string' ? JSON.stringify(match) : match}`),
        ...unclaimed.map((text) => `No script matched the prompt ${JSON.stringify(text.slice(-200))}`),
        ...answers.filter(({ say }) => typeof say === 'string').map(({ match }) => `No one-shot request used the answer for ${typeof match === 'string' ? JSON.stringify(match) : match}`),
        ...starts.map((name) => `No session started to stop at ${JSON.stringify(name)}`),
        ...steerFaults.map((fault) => `No steer used ${JSON.stringify(fault)}`),
        ...faults.map(({ method, fault }) => `No ${method} request used ${JSON.stringify(fault)}`),
      ]
      scripts.length = 0
      answers.length = 0
      unclaimed.length = 0
      starts.length = 0
      steers.length = 0
      steerFaults.length = 0
      faults.length = 0
      for (const entry of holds.values()) entry.response?.end()
      holds.clear()
      return problems
    },
    close() {
      server.closeAllConnections()
      return new Promise((resolve) => server.close(resolve))
    },
  }
}
