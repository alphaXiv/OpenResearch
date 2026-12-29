import { spawn } from 'node:child_process'
import { EventEmitter, once } from 'node:events'
import { constants } from 'node:os'

export type Job = ReturnType<typeof startJob>
export type Exit = [code: number | null, signal: NodeJS.Signals | null]

const QUEUED_MS = 500

export const exitCode = ([code, signal]: Exit) => code ?? 128 + constants.signals[signal!]

export function startJob(command: string[], cwd: string, env: Record<string, string> = {}) {
  const child = spawn('bash', ['-c', 'exec "$@" 2>&1', 'bash', ...command], {
    cwd,
    env: { PATH: process.env.PATH, HOME: cwd, ...env },
    detached: true,
    stdio: ['ignore', 'pipe', 'inherit'],
  })
  let output = ''
  let unfinished = ''
  const lines: { at: string; text: string }[] = []
  const changes = new EventEmitter()
  changes.setMaxListeners(0)
  const addLines = (texts: string[]) => {
    lines.push(...texts.map((text) => ({ at: new Date().toISOString(), text })))
    changes.emit('change')
  }
  child.stdout.setEncoding('utf8').on('data', (chunk: string) => {
    output += chunk
    const texts = (unfinished + chunk).split('\n')
    unfinished = texts.pop()!
    addLines(texts)
  })
  const signal = (name: NodeJS.Signals) => {
    try {
      process.kill(-child.pid!, name)
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error
    }
  }
  child.once('exit', () => job.stopped && signal('SIGKILL'))
  const closed = once(child, 'close').then((exit) => {
    if (unfinished) addLines([unfinished])
    job.exitCode = exitCode(exit as Exit)
    job.finishedAt = new Date()
    changes.emit('change')
  })
  const job = {
    startedAt: new Date(),
    finishedAt: undefined as Date | undefined,
    exitCode: undefined as number | undefined,
    stopped: false,
    lines,
    queued: () => Date.now() - job.startedAt.getTime() < QUEUED_MS,
    output: () => output,
    async follow(from: number, print: (line: { at: string; text: string }) => void, hungUp: AbortSignal) {
      for (let next = from; !hungUp.aborted; ) {
        while (next < lines.length) print(lines[next++])
        if (job.finishedAt) return
        await once(changes, 'change', { signal: hungUp }).catch(() => {})
      }
    },
    async stop(graceMs = 0) {
      if (job.finishedAt) return
      job.stopped = true
      if (graceMs) signal('SIGTERM')
      const kill = setTimeout(() => signal('SIGKILL'), graceMs)
      await closed
      clearTimeout(kill)
    },
  }
  return job
}
