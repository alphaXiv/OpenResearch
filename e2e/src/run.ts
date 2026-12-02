/** The test's side of a scripted local experiment run: emits signals and holds at named points. @module */
import { createServer, type ServerResponse } from 'node:http'
import type { AddressInfo } from 'node:net'
import path from 'node:path'

export type RunStep =
  | { out: string }
  | { log: string }
  | { err: string }
  | { orx: Record<string, unknown> }
  | { write: { path: string; content: string; encoding?: 'utf8' | 'base64' } }
  | { hold: string }
  | { exit: number }

type Hold = { reached: PromiseWithResolvers<void>; responses: ServerResponse[]; pendingReleases: number }

const FAKE_RUN = path.join(import.meta.dirname, 'fake-run.ts')

export type Runs = Awaited<ReturnType<typeof startRunScripts>>

export async function startRunScripts() {
  const scripts = new Map<string, { steps: RunStep[]; used: boolean }>()
  const holds = new Map<string, Hold>()
  const activeResponses = new Set<ServerResponse>()
  let nextId = 0

  const hold = (name: string) => {
    let entry = holds.get(name)
    if (!entry) holds.set(name, (entry = { reached: Promise.withResolvers(), responses: [], pendingReleases: 0 }))
    return entry
  }

  const endHold = (response: ServerResponse, statusCode: number) => {
    activeResponses.delete(response)
    if (!response.writableEnded) {
      response.statusCode = statusCode
      response.end()
    }
  }

  const server = createServer((request, response) => {
    const pathname = request.url ?? ''
    if (pathname.startsWith('/run/')) {
      const id = decodeURIComponent(pathname.slice('/run/'.length))
      const entry = scripts.get(id)
      if (!entry) {
        response.statusCode = 404
        response.end()
        return
      }
      entry.used = true
      response.setHeader('content-type', 'application/json').end(JSON.stringify(entry.steps))
      return
    }
    if (pathname.startsWith('/hold/')) {
      const rest = pathname.slice('/hold/'.length)
      const slash = rest.indexOf('/')
      if (slash < 0) {
        response.statusCode = 404
        response.end()
        return
      }
      const id = decodeURIComponent(rest.slice(0, slash))
      const name = decodeURIComponent(rest.slice(slash + 1))
      // Reject holds from runs whose test already finished so late processes exit cleanly.
      if (!scripts.has(id)) {
        response.statusCode = 410
        response.end()
        return
      }
      const entry = hold(name)
      entry.reached.resolve()
      if (entry.pendingReleases > 0) {
        entry.pendingReleases -= 1
        endHold(response, 200)
        if (entry.responses.length === 0 && entry.pendingReleases === 0) holds.delete(name)
        return
      }
      activeResponses.add(response)
      entry.responses.push(response)
      response.once('close', () => {
        activeResponses.delete(response)
        const index = entry.responses.indexOf(response)
        if (index >= 0) entry.responses.splice(index, 1)
      })
      return
    }
    response.statusCode = 404
    response.end()
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}`

  return {
    url,
    /** Registers a scripted run and returns the shell command to pass to `orx create-experiment --run-command`. */
    script(steps: RunStep[]) {
      const id = String(++nextId)
      scripts.set(id, { steps, used: false })
      return `"${process.execPath}" "${FAKE_RUN}" ${url} ${id}`
    },
    /** Resolves once a run stops at `{ hold: name }`. */
    reached(name: string) {
      return hold(name).reached.promise
    },
    /** Lets one run proceed past `{ hold: name }`; safe to call before or after the run arrives. */
    release(name: string) {
      const entry = hold(name)
      const waiting = entry.responses.shift()
      if (waiting) {
        endHold(waiting, 200)
        if (entry.responses.length === 0 && entry.pendingReleases === 0) holds.delete(name)
      } else {
        entry.pendingReleases += 1
      }
    },
    /** Ends any still-held runs with 410 and reports unused scripts or unreached releases. */
    finish() {
      const problems: string[] = []
      for (const [id, entry] of scripts) {
        if (!entry.used) problems.push(`No run executed scripted run #${id}`)
      }
      for (const [name, entry] of holds) {
        if (entry.pendingReleases > 0) {
          problems.push(`No run reached released hold ${JSON.stringify(name)}`)
        }
      }
      for (const response of [...activeResponses]) endHold(response, 410)
      scripts.clear()
      holds.clear()
      return problems
    },
    close() {
      for (const response of [...activeResponses]) endHold(response, 410)
      server.closeAllConnections()
      return new Promise((resolve) => server.close(resolve))
    },
  }
}
