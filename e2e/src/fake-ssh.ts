import { type ChildProcess, fork, spawn, spawnSync } from 'node:child_process'
import { EventEmitter, once } from 'node:events'
import { appendFileSync, existsSync, mkdirSync, openSync, readFileSync, readSync, renameSync, symlinkSync, unlinkSync, watch, writeFileSync } from 'node:fs'
import { createServer, connect, Socket } from 'node:net'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { Transform } from 'node:stream'
import { pipeline } from 'node:stream/promises'

const args = process.argv.slice(2)
if (args.includes('-G') || args.includes('-V')) {
  const real = spawnSync('/usr/bin/ssh', args, { argv0: 'ssh', stdio: 'inherit' })
  process.exit(real.status ?? 1)
}

const settings = args[args.indexOf('-F') + 1]
if (args.includes('-F') && settings !== 'none' && !existsSync(settings)) {
  process.stderr.write(`Can't open user config file ${settings}: No such file or directory\n`)
  process.exit(255)
}

const isJump = args.includes('-W')
const separator = isJump ? args.length - 1 : args.indexOf('--')
if (separator < 0) {
  process.stderr.write(`fake ssh: no destination in ${args.join(' ')}\n`)
  process.exit(255)
}
const [destination, command] = args.slice(isJump ? separator : separator + 1)
const forward = args.includes('-L') ? args[args.indexOf('-L') + 1] : undefined
const home = path.join(process.env.ORX_E2E_REMOTES!, destination.split('@').pop()!)
const file = (name: string) => path.join(home, name)
const read = (name: string) => existsSync(file(name)) ? readFileSync(file(name), 'utf8').trim() : ''
const log = (event: string, data: object = {}) => appendFileSync(file('ssh.log'), JSON.stringify({ event, pid: process.pid, ...data }) + '\n')
const controlPath = args.includes('-S') ? args[args.indexOf('-S') + 1] : args.find((arg) => arg.startsWith('ControlPath='))?.slice('ControlPath='.length)
const mux = controlPath && controlPath !== 'none'
const nonce = command?.match(/N=([0-9a-f]{32});/)?.[1]
const faults = JSON.parse(read('faults.json') || '{}')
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
  ...Object.fromEntries(inherited.filter((name) => process.env[name] !== undefined).map((name) => [name, process.env[name]!])),
  HOME: home,
  ORX_APPS_DIR: path.join(home, 'Applications'),
  USER: process.env.USER ?? 'e2e',
  LOGNAME: process.env.LOGNAME ?? 'e2e',
  PATH: read('path') || '/usr/bin:/bin:/usr/sbin:/sbin',
  ...(existsSync(file('ca.pem')) ? { CURL_CA_BUNDLE: file('ca.pem') } : {}),
  ...(nonce && faults.trace ? { SHELLOPTS: 'xtrace:errexit' } : {}),
  SHELL: shell,
  TMPDIR: path.join(home, 'tmp'),
}

export type LinkShape = { uplink?: number; bytesPerSecond?: number; latencyMs?: number; drop?: boolean; frozen?: boolean | 'requests' | 'responses'; holdRequest?: string; stallRequest?: string; dropRequest?: string; breakAnswer?: string; refuseSession?: boolean; health?: 'protocol' | 'unhealthy'; leavingMaster?: number; master?: number }
const shapeFile = path.join(home, 'tunnel-link.json')
let shape: LinkShape = {}
const changes = new EventEmitter()
changes.setMaxListeners(0)
const sockets = new Set<Socket>()

function readShape() {
  shape = existsSync(shapeFile) ? JSON.parse(readFileSync(shapeFile, 'utf8')) : {}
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
const pause = async (at: 'prompt' | 'reuse' | 'check' | 'key') => {
  if (faults.pauseAt === at) await fetch(`${process.env.ORX_E2E_AGENT}/hold/${at}`)
}
const refusesLogin = nonce && faults.refuse && (!faults.forwardOnly || forward)

const refuseLogin = () => new Promise<never>(() => {
  const refusal = faults.refuse === true ? `${destination}: Permission denied (publickey).\n${'x'.repeat(20480)}` : faults.refuse
  process.stderr.write(faults.quiet ? '' : refusal, () => process.exit(255))
})

let transport: ChildProcess | undefined
let method = 'none'

async function signIn() {
  const resolved = spawnSync('/usr/bin/ssh', ['-vv', '-G', ...args.slice(0, separator), destination, ...(command ? ['true'] : [])], { argv0: 'ssh', encoding: 'utf8' })
  const setting = (name: string) => resolved.stdout.match(new RegExp(`^${name} (.*)$`, 'im'))?.[1] ?? 'none'
  const patience = Number(process.env.ORX_E2E_SSH_PATIENCE) || Infinity
  if (isJump) log('jump', { seconds: Number(setting('connecttimeout')), controlPath: setting('controlpath') })
  const implicit = resolved.stderr.match(/^debug1: Setting implicit ProxyCommand from ProxyJump: (.*)$/m)?.[1]
  const proxy = implicit?.replace(' -vv -W ', ' -W ') ?? setting('proxycommand')
  if (proxy !== 'none') {
    const line = `exec ${proxy.replaceAll('%h', setting('hostname')).replaceAll('%p', setting('port')).replaceAll('%n', destination.split('@').pop()!)}`
    const hidesProxy = setting('controlpath') !== 'none' && setting('controlpersist') !== 'no'
    transport = spawn(process.env.SHELL ?? '/bin/sh', ['-c', line], {
      env: { ...process.env, ORX_E2E_SSH_PATIENCE: String(Math.min(patience, Number(setting('connecttimeout')) || Infinity)) },
      stdio: ['pipe', 'pipe', hidesProxy ? 'ignore' : 'inherit'],
    })
    const [open] = await Promise.race([once(transport.stdout!, 'data'), once(transport, 'exit')])
    if (!Buffer.isBuffer(open)) {
      process.stderr.write('kex_exchange_identification: Connection closed by remote host\nConnection closed by UNKNOWN port 65535\n')
      process.exit(255)
    }
  }
  if (!faults.prompt) return
  if (faults.keys) {
    const identities = [...resolved.stdout.matchAll(/^identityfile (.*)$/gm)].map(([, identity]) => identity.replace(/^~/, process.env.HOME!))
    log('identities', { identities })
    const accepted = [...(faults.keys === 'website' ? [] : ['.ssh/authorized_keys']), 'website-keys'].flatMap((name) => read(name).split(/\s+/))
    const agent = setting('identitiesonly') === 'yes' ? {} : faults.agent ?? {}
    const skipped = !setting('pubkeyacceptedalgorithms').split(',').includes('ssh-ed25519')
    if (skipped && args.includes('-v')) process.stderr.write(`debug1: Skipping ssh-ed25519 key ${identities[0]} - corresponding algorithm not in PubkeyAcceptedAlgorithms\n`)
    const known = agent.accepted || !skipped && identities.some((identity) => {
      const key = spawnSync('/usr/bin/ssh-keygen', ['-y', '-P', '', '-f', identity], { encoding: 'utf8' }).stdout.split(' ')[1]
      return key && accepted.includes(key)
    })
    if (known && faults.keys !== 'code') {
      if (mux) await pause('key')
      method = 'publickey'
      if (faults.keys === 'locksHome') env.HOME = '/nonexistent'
      return
    }
    if (known) process.stderr.write('Authenticated using "publickey" with partial success.\n')
    if (identities.filter((identity) => existsSync(identity)).length + (agent.declined ?? 0) >= faults.maxTries) {
      if (mux) log('connection')
      process.stderr.write('Received disconnect from 127.0.0.1 port 22:2: Too many authentication failures\n')
      process.exit(255)
    }
  }
  if (setting('batchmode') === 'yes') {
    if (mux) log('connection')
    if (!/QUIET|SILENT/.test(setting('loglevel'))) process.stderr.write(`${destination}: Permission denied (${faults.keys ? 'publickey,password' : 'password'}).\n`)
    process.exit(255)
  }
  let answer: string
  if (args.includes('-M')) {
    answer = spawnSync(process.env.SSH_ASKPASS!, [faults.prompt], { encoding: 'utf8' }).stdout.trim()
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
    ;[answer] = await once(createInterface({ input: process.stdin }), 'line')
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
    if (shape.drop || faults.keys === 'locksForwards' && process.env.ORX_E2E_SSH_METHOD === 'publickey') {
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
  const socket = connect(controlPath!)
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
  if (faults.refuse) process.stderr.write(faults.refuse, () => process.exit(255))
  else {
    await signIn()
    process.stdout.write('open\n')
    process.stdin.on('end', () => process.exit(0)).resume()
  }
} else if (process.send) {
  const control = createServer({ allowHalfOpen: true }, async (socket) => {
    readShape()
    if (shape.leavingMaster === process.pid) {
      socket.destroy()
      process.exit(0)
    }
    let body = ''
    socket.on('error', () => {})
    socket.on('data', (chunk) => { body += chunk })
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
      listeners.get(spec)!.close()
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
  })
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
    log('control', { operation, args })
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
    if (settings === 'none') await pause('check')
    await signIn()
    if (args.includes('-v')) process.stderr.write(`Authenticated to ${destination} ([127.0.0.1]:22) using "${method}".\n`)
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
        env: { ...process.env, ORX_E2E_SSH_THROUGH: transport ? '1' : '', ORX_E2E_SSH_METHOD: method },
        stdio: ['ignore', 'ignore', 'ignore', 'ipc', transport?.stdin ?? 'ignore', transport?.stdout ?? 'ignore'],
      })
      master.unref()
      const [outcome] = await Promise.race([once(master, 'message'), once(master, 'exit')])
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
    if (command?.includes('ORX1')) process.stderr.write(`Authenticated to ${destination} (fake).\n`)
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
              pending = line + '\n' + pending
              break
            }
            if (line) log('record', { line })
            if (line.startsWith('R ')) i++
            if (matches(faults.killShellAt, line)) {
              child.kill('SIGKILL')
              process.exit(255)
            }
            if (matches(faults.dropAfter, line)) drop = `${nonce}F${i}\n`
            if (matches(faults.before?.match, line)) {
              const result = spawnSync('/bin/sh', ['-c', faults.before.run], { cwd: home, env })
              if (result.status) throw new Error(result.stderr.toString())
            }
            if (matches(faults.hold, line)) await fetch(`${process.env.ORX_E2E_AGENT}/hold/${encodeURIComponent(faults.hold)}`)
            if (line.startsWith('X ')) {
              attached = true
              const extra = faults.coalesce ? 'ping\n' : faults.sentinel ? 'R touch sentinel\n' : ''
              child.stdin.write(line + '\n' + pending + extra)
              break
            }
            child.stdin.write(line + '\n')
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
          const key = nonce + faults.inject.after + '\n'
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
      for await (const chunk of child.stdout) await send(chunk)
    }
    const code = await exit
    while (shape.frozen === true) await once(changes, 'shape')
    process.exit(code)
  }
}
