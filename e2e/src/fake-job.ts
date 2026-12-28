import { spawn } from 'node:child_process'
import { EventEmitter, once } from 'node:events'
import { createInterface } from 'node:readline'

export type Job = ReturnType<typeof startJob>

export function startJob(command: string[], cwd: string, env: Record<string, string> = {}) {
  const child = spawn(command[0], command.slice(1), {
    cwd,
    env: { PATH: process.env.PATH, HOME: cwd, ...env },
    detached: true,
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  const lines: { at: string; text: string }[] = []
  const changes = new EventEmitter()
  changes.setMaxListeners(0)
  for (const input of [child.stdout, child.stderr]) {
    createInterface({ input }).on('line', (text) => {
      lines.push({ at: new Date().toISOString(), text })
      changes.emit('change')
    })
  }
  const closed = once(child, 'close').then(([code]) => {
    job.exitCode = code ?? 137
    job.finishedAt = new Date()
    changes.emit('change')
  })
  const job = {
    startedAt: new Date(),
    finishedAt: undefined as Date | undefined,
    exitCode: undefined as number | undefined,
    stopped: false,
    lines,
    async follow(from: number, print: (line: { at: string; text: string }) => void, signal: AbortSignal) {
      for (let next = from; !signal.aborted; ) {
        while (next < lines.length) print(lines[next++])
        if (job.finishedAt) return
        await once(changes, 'change', { signal }).catch(() => {})
      }
    },
    async stop() {
      if (job.finishedAt) return
      job.stopped = true
      try {
        process.kill(-child.pid!, 'SIGKILL')
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code !== 'ESRCH') throw error
      }
      await closed
    },
  }
  return job
}
