import { spawn } from 'node:child_process'
import { once } from 'node:events'
import { mkdirSync } from 'node:fs'
import path from 'node:path'
import { installScript, serveCommand } from './fake-command.ts'
import { exitCode } from './fake-job.ts'
import { anything, checked, present, record } from './shape.ts'

const container = {
  Id: 'c0ffee'.repeat(11).slice(0, 64),
  Name: '/trainer',
  State: { Status: 'running', StartedAt: '2026-01-01T00:00:00.123456789Z' },
}
const listed = { ID: container.Id, Names: 'trainer' }

const render = (template: string, value: object) =>
  template.replace(/{{(json )?\.([\w.]+)}}/g, (_, json, at: string) => {
    const field = at.split('.').reduce((from: unknown, key) => checked(record(anything), from)[key], value)
    return json ? JSON.stringify(field) : String(field)
  })

const names = (reference: string) => reference === 'trainer' || container.Id.startsWith(reference)

export async function startDocker() {
  let home = ''
  const daemon = await serveCommand(async (args, stdin, reply, hungUp) => {
    const option = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined)
    const missing = (reference: string) => {
      reply.err(`Error response from daemon: No such container: ${reference}\n`)
      return 1
    }
    const command = args[0] === 'container' ? args[1] : args[0]
    if (command === 'info') return 0
    if (command === 'inspect') {
      const reference = args[args.indexOf('--') + 1]
      if (!names(reference)) return missing(reference)
      const format = option('--format')
      reply.out(format ? `${render(format, container)}\n` : `${JSON.stringify([container])}\n`)
      return 0
    }
    if (command === 'ls') {
      const wanted = option('--filter')?.replace(/^id=/, '') ?? ''
      if (container.Id.startsWith(wanted)) reply.out(`${args.includes('--quiet') ? container.Id : render(present(option('--format'), '--format'), listed)}\n`)
      return 0
    }
    if (command === 'exec') {
      const interactive = args[1] === '-i'
      const [reference, program, ...rest] = args.slice(interactive ? 2 : 1)
      if (!names(reference)) return missing(reference)
      const child = spawn(program, rest, { cwd: home, env: { HOME: home, PATH: process.env.PATH }, detached: true, stdio: ['pipe', 'pipe', 'pipe'] })
      child.stdin.on('error', () => {})
      if (interactive) {
        stdin.pipe(child.stdin)
        hungUp.addEventListener('abort', () => child.stdin.end())
      } else child.stdin.end()
      child.stdout.on('data', reply.out)
      child.stderr.on('data', reply.err)
      await once(child, 'close')
      return exitCode(child)
    }
    reply.err(`fake docker: ${args.join(' ')} is not faked\n`)
    return 125
  })
  return {
    install(file: string, containerHome: string) {
      home = containerHome
      installScript(path.join(home, '.local', 'bin', 'uv'), 'exit 0')
      mkdirSync(home, { recursive: true })
      daemon.install(file)
    },
    close: () => daemon.close(),
  }
}
