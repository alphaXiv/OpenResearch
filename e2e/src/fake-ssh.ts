import { type ChildProcess, fork, spawn, spawnSync } from 'node:child_process'
import { EventEmitter, once } from 'node:events'
import { appendFileSync, existsSync, mkdirSync, openSync, readFileSync, readSync, renameSync, symlinkSync, unlinkSync, watch, writeFileSync } from 'node:fs'
import { createServer, connect, Socket } from 'node:net'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { Transform } from 'node:stream'
import { pipeline } from 'node:stream/promises'
import { boolean, type Checked, either, literal, number, object, optional, parse, present, string } from './shape.ts'

const faultsCheck = object({
  prompt: optional(string),
  pauseAt: optional(literal('prompt', 'reuse')),
  refuse: optional(either(literal(true), string)),
  forwardOnly: optional(boolean),
  quiet: optional(boolean),
  busyForward: optional(string),
  beforeForward: optional(string),
  trace: optional(boolean),
  killShellAt: optional(string),
  dropAfter: optional(string),
  before: optional(object({ match: string, run: string })),
  hold: optional(string),
  coalesce: optional(boolean),
  sentinel: optional(boolean),
  flushBytes: optional(number),
  inject: optional(object({ after: string, bytes: string })),
  replace: optional(object({ from: string, to: string })),
  cut: optional(object({ at: string, exit: optional(number) })),
  partial: optional(boolean),
})

const args = process.argv.slice(2)
if (args.includes('-G') || args.includes('-V')) {
  const real = spawnSync('/usr/bin/ssh', args, { argv0: 'ssh', stdio: 'inherit' })
  process.exit(real.status ?? 1)
}

const settings = args[args.indexOf('-F') + 1]
if (args.includes('-F') && !existsSync(settings)) {
  process.stderr.write(`Can't open user config file ${settings}: No such file or directory\n`)
  process.exit(255)
}

const isJump = args.includes('-W')
const separator = isJump ? args.length - 1 : args.indexOf('--')
if (separator < 0) {
  process.stderr.write(`fake ssh: no destination in ${args.join(' ')}\n`)
  process.exit(255)
}
const target = isJump ? separator : separator + 1
const destination = args[target]
const hostname = destination.slice(destination.lastIndexOf('@') + 1)
const command = args.at(target + 1)
const forward = args.includes('-L') ? args[args.indexOf('-L') + 1] : undefined
const home = path.join(present(process.env.ORX_E2E_REMOTES, 'ORX_E2E_REMOTES'), hostname)
const file = (name: string) => path.join(home, name)
const read = (name: string) => existsSync(file(name)) ? readFileSync(file(name), 'utf8').trim() : ''
const log = (event: string, data: object = {}) => appendFileSync(file('ssh.log'), `${JSON.stringify({ event, pid: process.pid, ...data })}\n`)
const controlPath = args.includes('-S') ? args[args.indexOf('-S') + 1] : args.find((arg) => arg.startsWith('ControlPath='))?.slice('ControlPath='.length)
const mux = controlPath && controlPath !== 'none'
const nonce = command?.match(/N=([0-9a-f]{32});/)?.[1]
const faults = parse(faultsCheck, read('faults.json') || '{}')
if (faults.forwardOnly && !forward) delete faults.cut
const matches = (pattern: string | undefined, value: string) => pattern && new RegExp(pattern).test(value)
mkdirSync(path.join(home, 'tmp'), { recursive: true })
const shell = path.join(home, '.fake-shell')
if (!existsSync(shell)) {
  const temp = `${shell}.${process.pid}`
  writeFileSync(
    temp,
    '#!/bin/sh\ncase "$1" in\n  -*c*) case "$1" in *l*) echo login >> "$HOME/logins";; esac; shift; [ -f "$HOME/.profile" ] && . "$HOME/.profile"; exec /bin/sh -c "$@" ;;\n  *) exec /bin/sh "$@" ;;\nesac\n',
    { mode: 0o755 },
  )
  renameSync(temp, shell)
}

const inherited = ['LANG', 'ORX_E2E_AGENT', 'ORX_E2E_AGENT_LOG', 'OPENRESEARCH_API_URL', 'NO_PROXY', 'no_proxy', 'ORX_SKIP_DEMO_PREWARM', 'ORX_TEST_SPEEDUP', 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy']
const env = {
  ...Object.fromEntries(Object.entries(process.env).filter(([name]) => inherited.includes(name))),
  HOME: home,
  ORX_APPS_DIR: path.join(home, 'Applications'),
  USER: process.env.USER ?? 'e2e',
  LOGNAME: process.env.LOGNAME ?? 'e2e',
  PATH: `${path.join(home, '../bin')}:${read('path') || '/usr/bin:/bin:/usr/sbin:/sbin'}`,
  ...(existsSync(file('ca.pem')) ? { CURL_CA_BUNDLE: file('ca.pem') } : {}),
  ...(nonce && faults.trace ? { SHELLOPTS: 'xtrace:errexit' } : {}),
  SHELL: shell,
  TMPDIR: path.join(home, 'tmp'),
}

const linkShape = object({
  uplink: optional(number),
  bytesPerSecond: optional(number),
  latencyMs: optional(number),
  drop: optional(boolean),
  frozen: optional(either(boolean, literal('requests', 'responses'))),
  holdRequest: optional(string),
  stallRequest: optional(string),
  dropRequest: optional(string),
  breakAnswer: optional(string),
  refuseSession: optional(boolean),
  health: optional(literal('protocol', 'unhealthy')),
  leavingMaster: optional(number),
  master: optional(number),
})
export type LinkShape = Checked<typeof linkShape>
const shapeFile = path.join(home, 'tunnel-link.json')
let shape: LinkShape = {}
const changes = new EventEmitter()
changes.setMaxListeners(0)
const sockets = new Set<Socket>()

function readShape() {
  shape = existsSync(shapeFile) ? parse(linkShape, readFileSync(shapeFile, 'utf8')) : {}
  if (shape.master && shape.master !== process.pid) shape = {}
  if (shape.drop) for (const socket of sockets) socket.destroy()
  changes.emit('shape')
}

const shapeTraffic = (direction: 'requests' | 'responses', client: Socket) => async function* (source: AsyncIterable<Buffer>, { signal }: { signal?: AbortSignal } = {}) {
  const frozen = () => shape.frozen === true || shape.frozen === direction
  for await (const chunk of source) {
    if (direction === 'requests') {
      readShape()
      const count = (marks: string) => {
        appendFileSync(file(marks), '+')
        const leave = () => appendFileSync(file(marks), '-')
        if (client.destroyed) leave()
        else client.once('close', leave)
      }
      if (chunk.includes('GET /api/events HTTP')) count('event-streams')
      if (chunk.includes('GET /api/health HTTP')) appendFileSync(file('health-checks'), '+')
      if (shape.dropRequest && chunk.includes(shape.dropRequest)) {
        client.destroy()
        return
      }
      if (shape.holdRequest && chunk.includes(shape.holdRequest)) {
        await fetch(`${process.env.ORX_E2E_AGENT}/hold/${encodeURIComponent(shape.holdRequest)}`, { signal })
      }
      const stalled = () => shape.stallRequest && chunk.includes(shape.stallRequest)
      if (stalled()) count('stalled-requests')
      while (stalled()) await once(changes, 'shape', { signal })
    }
    while (frozen()) await once(changes, 'shape', { signal })
    const { bytesPerSecond, latencyMs = 0 } = shape
    const delay = latencyMs + (bytesPerSecond ? Math.ceil(chunk.length * 1000 / bytesPerSecond) : 0)
    if (delay > 0) {
      const timer = AbortSignal.timeout(delay)
      await once(timer, 'abort', { signal })
    }
    while (frozen()) await once(changes, 'shape', { signal })
    if (direction === 'responses' && shape.breakAnswer && chunk.includes(shape.breakAnswer)) {
      yield chunk.subarray(0, chunk.indexOf('\r\n\r\n') + 5)
      return
    }
    if (direction === 'responses' && shape.health && chunk.includes('"dashboardProtocol"')) {
      const reply = chunk.toString()
      yield Buffer.from(shape.health === 'protocol'
        ? reply.replace('"dashboardProtocol":10', '"dashboardProtocol":11')
        : reply.replace('"ok":true', '"ok":null'))
    } else {
      yield chunk
    }
  }
}

const until = async (time: number) => {
  const delay = Math.ceil(time - Date.now())
  if (delay > 0) await once(AbortSignal.timeout(delay), 'abort')
}

const SSH_TAKES_IN = 2 * 1024 * 1024
let uplinkFree = 0

function sharedUplink() {
  let sent = Promise.resolve()
  return new Transform({
    readableObjectMode: true,
    transform(chunk: Buffer, _encoding, done) {
      const { uplink = Infinity } = shape
      const due = Math.max(uplinkFree, Date.now()) + (chunk.length * 1000) / uplink
      uplinkFree = due
      sent = sent.then(() => until(due)).then(() => void this.push(chunk))
      void until(due - (SSH_TAKES_IN * 1000) / uplink).then(() => done())
    },
    flush: (done) => void sent.then(() => done()),
  })
}

if (process.send || forward) {
  watch(home, { persistent: false }, (_event, filename) => {
    if (filename === path.basename(shapeFile)) readShape()
  })
  readShape()
}

const complain = (text: string) => { if (!faults.quiet) process.stderr.write(text) }
const pause = async (at: 'prompt' | 'reuse') => {
  if (faults.pauseAt === at) await fetch(`${process.env.ORX_E2E_AGENT}/hold/${at}`)
}
const refusesLogin = nonce && faults.refuse && (!faults.forwardOnly || forward)

const refuseLogin = () => new Promise<never>(() => {
  const refusal = faults.refuse === true ? `${destination}: Permission denied (publickey).\n${'x'.repeat(20480)}` : faults.refuse ?? ''
  process.stderr.write(faults.quiet ? '' : refusal, () => process.exit(255))
})

let transport: ChildProcess | undefined

async function signIn() {
  const resolved = spawnSync('/usr/bin/ssh', ['-vv', '-G', ...args.slice(0, separator), destination, ...(command ? ['true'] : [])], { argv0: 'ssh', encoding: 'utf8' })
  const setting = (name: string) => new RegExp(`^${name} (.*)$`, 'im').exec(resolved.stdout)?.[1] ?? 'none'
  const patience = Number(process.env.ORX_E2E_SSH_PATIENCE) || Infinity
  if (isJump) log('jump', { seconds: Number(setting('connecttimeout')), controlPath: setting('controlpath') })
  const implicit = /^debug1: Setting implicit ProxyCommand from ProxyJump: (.*)$/m.exec(resolved.stderr)?.[1]
  const proxy = implicit?.replace(' -vv -W ', ' -W ') ?? setting('proxycommand')
  if (proxy !== 'none') {
    const line = `exec ${proxy.replaceAll('%h', setting('hostname')).replaceAll('%p', setting('port')).replaceAll('%n', hostname)}`
    const hidesProxy = setting('controlpath') !== 'none' && setting('controlpersist') !== 'no'
    transport = spawn(process.env.SHELL ?? '/bin/sh', ['-c', line], {
      env: { ...process.env, ORX_E2E_SSH_PATIENCE: String(Math.min(patience, Number(setting('connecttimeout')) || Infinity)) },
      stdio: ['pipe', 'pipe', hidesProxy ? 'ignore' : 'inherit'],
    })
    const [open] = (await Promise.race([once(present(transport.stdout, 'the proxy output'), 'data'), once(transport, 'exit')])) as unknown[]
    if (!Buffer.isBuffer(open)) {
      process.stderr.write('kex_exchange_identification: Connection closed by remote host\nConnection closed by UNKNOWN port 65535\n')
      process.exit(255)
    }
  }
  if (!faults.prompt) return
  if (setting('batchmode') === 'yes') {
    if (mux) log('connection')
    if (!/QUIET|SILENT/.test(setting('loglevel'))) process.stderr.write(`${destination}: Permission denied (password).\n`)
    process.exit(255)
  }
  let answer: string
  if (args.includes('-M')) {
    answer = spawnSync(present(process.env.SSH_ASKPASS, 'SSH_ASKPASS'), [faults.prompt], { encoding: 'utf8' }).stdout.trim()
  } else if (isJump) {
    log('asked')
    const terminal = openSync('/dev/tty', 'r+')
    writeFileSync(terminal, faults.prompt)
    const secondsToAnswer = 60
    if (patience < secondsToAnswer) process.exit(255)
    const line = Buffer.alloc(256)
    answer = line.toString('utf8', 0, readSync(terminal, line)).trim()
  } else {
    process.stderr.write('Authorized use only\nWaiting for the gateway… ')
    await pause('prompt')
    log('asked')
    process.stdout.write(faults.prompt)
    const typed: unknown[] = await once(createInterface({ input: process.stdin }), 'line')
    answer = String(typed[0])
  }
  if (answer !== 'fixture-answer') {
    log('wrong-answer')
    process.exit(255)
  }
  log('sign-in')
}

function openConfiguredForward() {
  if (!faults.busyForward) return
  complain(`bind [127.0.0.1]:8888: ${faults.busyForward}\n`)
  if (!args.includes('ExitOnForwardFailure=yes')) return
  if (mux) log('connection')
  complain('Could not request local forwarding.\n')
  process.exit(255)
}

const listeners = new Map<string, ReturnType<typeof createServer>>()
const pidFile = file('tunnel.pid')

async function listen(spec: string) {
  const [, localPort, , remotePort] = spec.split(':')
  const server = createServer((socket) => {
    readShape()
    if (shape.drop) {
      socket.destroy()
      return
    }
    const upstream = connect(Number(remotePort), '127.0.0.1')
    sockets.add(socket).add(upstream)
    const transfer = [pipeline(socket, sharedUplink(), shapeTraffic('requests', socket), upstream), pipeline(upstream, shapeTraffic('responses', socket), socket)]
    void Promise.all(transfer).catch(() => {
      socket.destroy()
      upstream.destroy()
    }).finally(() => {
      sockets.delete(socket)
      sockets.delete(upstream)
    })
  })
  server.listen(Number(localPort), '127.0.0.1')
  await once(server, 'listening')
  listeners.set(spec, server)
  const temp = `${pidFile}.${process.pid}`
  writeFileSync(temp, String(process.pid))
  renameSync(temp, pidFile)
}

async function request(operation: string) {
  const socket = connect(present(controlPath, 'a control path'))
  let connected = false
  let reply = ''
  try {
    await once(socket, 'connect')
    connected = true
    socket.end(operation)
    for await (const chunk of socket) reply += chunk
  } catch {
    reply = ''
  }
  if (connected && !reply && args.includes('-O') && !args.includes('-oProxyCommand=false')) log('connection')
  return reply.startsWith('ok') && reply
}

if (isJump) {
  log('connection')
  if (faults.refuse) await refuseLogin()
  else {
    await signIn()
    process.stdout.write('open\n')
    process.stdin.on('end', () => process.exit(0)).resume()
  }
} else if (process.send) {
  const serve = async (socket: Socket) => {
    readShape()
    if (shape.leavingMaster === process.pid) {
      socket.destroy()
      process.exit(0)
    }
    let body = ''
    socket.on('error', () => {})
    socket.on('data', (chunk) => { body += chunk.toString() })
    if (!await once(socket, 'end').catch(() => null)) return
    const [op, spec] = body.split(' ')
    if (op === 'session') {
      readShape()
      while (shape.frozen === true) await once(changes, 'shape')
      await until(uplinkFree)
      appendFileSync(file('session-probes'), '.')
      socket.end(shape.refuseSession ? 'refused' : 'ok')
      return
    }
    if (op === 'stop' || op === 'exit') {
      writeFileSync(file('stopped.json'), JSON.stringify({ pid: process.pid, forwarding: listeners.size > 0 }))
      control.close()
      if (op === 'exit') {
        for (const server of listeners.values()) server.close()
        for (const socket of sockets) socket.destroy()
      }
    } else if (op === 'cancel' && listeners.has(spec)) {
      listeners.get(spec)?.close()
      listeners.delete(spec)
      if (!listeners.size && existsSync(pidFile)) unlinkSync(pidFile)
    } else if (op === 'forward') {
      try {
        await listen(spec)
      } catch {
        socket.end('refused')
        return
      }
    } else if (op !== 'check') {
      socket.end('refused')
      return
    }
    socket.end(`ok ${process.pid}`)
  }
  const control = createServer({ allowHalfOpen: true }, (socket) => void serve(socket))
  control.listen(controlPath)
  await once(control, 'listening')
  log('connection')
  if (process.env.ORX_E2E_SSH_THROUGH) new Socket({ fd: 5 }).on('close', () => process.exit(0)).resume().unref()
  process.send('ready')
  process.disconnect?.()
} else {
  if (faults.beforeForward && forward && !args.includes('-O')) spawnSync('/bin/sh', ['-c', faults.beforeForward], { cwd: home })
  if (args.includes('-S') && !args.includes('-M')) {
    spawnSync('/usr/bin/ssh', ['-G', ...args.slice(0, separator), destination], { argv0: 'ssh' })
    const operation = args.includes('-O') ? args[args.indexOf('-O') + 1] : 'session'
    log('control', { operation })
    const reply = await request(forward ? `${operation} ${forward}` : operation)
    if (!reply) process.exit(255)
    if (operation === 'check') process.stderr.write(`Master running (pid=${reply.split(' ')[1]})\n`)
    if (operation !== 'session') process.exit(0)
  } else if (mux) {
    if (existsSync(file('win32'))) {
      process.stderr.write('getsockname failed: Not a socket\n')
      process.exit(255)
    }
  } else {
    log('connection')
    await signIn()
    openConfiguredForward()
  }
  if (mux && (!args.includes('-S') || args.includes('-M'))) {
    const reuses = args.includes('-oProxyCommand=false')
    if (reuses) await pause('reuse')
    if (!await request('check')) {
      if (reuses) {
        process.stderr.write('Connection closed by UNKNOWN port 65535\n')
        process.exit(255)
      }
      if (existsSync(controlPath)) unlinkSync(controlPath)
      if (refusesLogin) {
        log('connection')
        await refuseLogin()
      }
      await signIn()
      openConfiguredForward()
      const master = fork(import.meta.filename, [...args, home], {
        detached: true,
        env: { ...process.env, ORX_E2E_SSH_THROUGH: transport ? '1' : '' },
        stdio: ['ignore', 'ignore', 'ignore', 'ipc', transport?.stdin ?? 'ignore', transport?.stdout ?? 'ignore'],
      })
      master.unref()
      const [outcome] = (await Promise.race([once(master, 'message'), once(master, 'exit')])) as unknown[]
      if (outcome !== 'ready') process.exit(255)
    }
    if (args.includes('-M')) process.exit(0)
  }
  if (!args.includes('-S')) log('channel', { args, forward, controlPath })
  if (refusesLogin) {
    await refuseLogin()
  } else {
    if (forward) {
      let refused = false
      if (Number(read('refuse-forwards')) > 0) {
        writeFileSync(file('refuse-forwards'), String(Number(read('refuse-forwards')) - 1))
        const port = Number(forward.split(':')[1])
        const race = createServer()
        race.listen(port, '127.0.0.1')
        await once(race, 'listening')
      }
      if (mux) refused = !await request(`forward ${forward}`)
      else await listen(forward).catch(() => { refused = true })
      if (refused) {
        process.stderr.write('Could not request local forwarding.\n')
        process.exit(255)
      }
    }
    const name = read('shell')
    if (name) {
      const dir = file('shell-bin')
      mkdirSync(dir, { recursive: true })
      const sh = path.join(dir, 'sh')
      if (!existsSync(sh)) {
        const location = spawnSync('/bin/sh', ['-c', `command -v ${name}`], { encoding: 'utf8', env })
        if (location.status !== 0) throw new Error(`Missing shell ${name}`)
        symlinkSync(location.stdout.trim(), sh)
      }
      env.PATH = `${dir}:${env.PATH}`
    }
    if (command?.includes('ORX1')) {
      const { stdout } = spawnSync('/usr/bin/ssh', ['-G', ...args.slice(0, separator), destination], { argv0: 'ssh', encoding: 'utf8' })
      process.stderr.write(`Authenticated to ${/^hostname (.*)$/m.exec(stdout)?.[1] ?? destination} (fake).\n`)
    }
    const startup = existsSync(file('rc')) ? '. "$HOME/rc"; ' : ''
    const child = spawn('/bin/sh', ['-c', startup + (command ?? 'true')], { cwd: home, env, stdio: ['pipe', 'pipe', 'inherit'] })
    child.stdin.on('error', () => {})
    if (forward) {
      changes.on('shape', () => shape.frozen === true ? process.stdin.pause() : process.stdin.resume())
      readShape()
    }
    let drop = ''
    let i = 0
    if (!nonce) {
      process.stdin.pipe(child.stdin)
    } else {
      const relay = async () => {
        let pending = ''
        let attached = false
        process.stdin.setEncoding('utf8')
        for await (const chunk of process.stdin) {
          if (attached) {
            child.stdin.write(chunk)
            continue
          }
          pending += chunk
          while (pending.includes('\n')) {
            const at = pending.indexOf('\n')
            const line = pending.slice(0, at)
            pending = pending.slice(at + 1)
            if (line.startsWith('X ') && !pending.includes('\n')) {
              pending = `${line}\n${pending}`
              break
            }
            if (line) log('record', { line })
            if (line.startsWith('R ')) i++
            if (matches(faults.killShellAt, line)) {
              child.kill('SIGKILL')
              process.exit(255)
            }
            if (matches(faults.dropAfter, line)) drop = `${nonce}F${i}\n`
            if (faults.before && matches(faults.before.match, line)) {
              const result = spawnSync('/bin/sh', ['-c', faults.before.run], { cwd: home, env })
              if (result.status) throw new Error(result.stderr.toString())
            }
            if (faults.hold && matches(faults.hold, line)) await fetch(`${process.env.ORX_E2E_AGENT}/hold/${encodeURIComponent(faults.hold)}`)
            if (line.startsWith('X ')) {
              attached = true
              const extra = faults.coalesce ? 'ping\n' : faults.sentinel ? 'R touch sentinel\n' : ''
              child.stdin.write(`${line}\n${pending}${extra}`)
              break
            }
            child.stdin.write(`${line}\n`)
          }
        }
        child.stdin.end()
      }
      void relay()
    }
    const exit = new Promise<number>((resolve) => child.once('exit', (code, signal) => resolve(code ?? (signal ? 255 : 0))))
    const send = async (bytes: Buffer) => {
      if (faults.flushBytes === 1) {
        for (const byte of bytes) await new Promise<void>((resolve) => process.stdout.write(Buffer.from([byte]), () => resolve()))
      } else if (!process.stdout.write(bytes)) await once(process.stdout, 'drain')
    }
    if (nonce && (faults.inject || faults.replace || faults.cut || faults.dropAfter)) {
      const expand = (value: string) => value.replaceAll('<N>', nonce)
      let pending = ''
      child.stdout.setEncoding('utf8')
      for await (const chunk of child.stdout) {
        pending += chunk
        const n = pending.lastIndexOf('\n') + 1
        let lines = pending.slice(0, n)
        pending = pending.slice(n)
        if (faults.inject) {
          const key = `${nonce + faults.inject.after}\n`
          lines = lines.replace(key, key + expand(faults.inject.bytes))
        }
        if (faults.replace) lines = lines.replace(expand(faults.replace.from), expand(faults.replace.to))
        const cut = drop || (faults.cut && expand(faults.cut.at))
        if (cut && lines.includes(cut)) {
          const end = lines.indexOf(cut) + (drop ? (faults.partial ? nonce.length + 1 : 0) : cut.length)
          child.kill('SIGKILL')
          process.stdout.write(lines.slice(0, end), () => process.exit(faults.cut?.exit ?? 255))
          break
        }
        await send(Buffer.from(lines))
      }
      if (pending) await send(Buffer.from(pending))
    } else {
      const output: AsyncIterable<Buffer> = child.stdout
      for await (const chunk of output) await send(chunk)
    }
    const code = await exit
    while (shape.frozen === true) await once(changes, 'shape')
    process.exit(code)
  }
}
