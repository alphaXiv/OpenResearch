import { spawn, spawnSync } from 'node:child_process'
import { EventEmitter, once } from 'node:events'
import { existsSync, mkdirSync, readFileSync, renameSync, watch, writeFileSync } from 'node:fs'
import { createServer, connect, type Socket } from 'node:net'
import path from 'node:path'
import { pipeline } from 'node:stream/promises'

const args = process.argv.slice(2)
if (args.includes('-G') || args.includes('-V')) {
  const real = spawnSync('/usr/bin/ssh', args, { stdio: 'inherit' })
  process.exit(real.status ?? 1)
}
if (args.includes('-O')) process.exit(255)

const separator = args.indexOf('--')
if (separator < 0) {
  process.stderr.write(`fake ssh: no destination in ${args.join(' ')}\n`)
  process.exit(255)
}
const [destination, command] = args.slice(separator + 1)
const forward = args[args.indexOf('-L') + 1]
const home = path.join(process.env.ORX_E2E_REMOTES!, destination.split('@').pop()!)
mkdirSync(path.join(home, 'tmp'), { recursive: true })
const shell = path.join(home, '.fake-shell')
if (!existsSync(shell)) {
  const temp = `${shell}.${process.pid}`
  writeFileSync(
    temp,
    '#!/bin/sh\ncase "$1" in\n  -*c*) shift; [ -f "$HOME/.profile" ] && . "$HOME/.profile"; exec /bin/sh -c "$@" ;;\n  *) exec /bin/sh "$@" ;;\nesac\n',
    { mode: 0o755 },
  )
  renameSync(temp, shell)
}

const inherited = ['LANG', 'ORX_E2E_AGENT', 'ORX_E2E_AGENT_LOG', 'OPENRESEARCH_API_URL', 'NO_PROXY', 'no_proxy', 'ORX_SKIP_DEMO_PREWARM', 'ORX_TEST_SPEEDUP', 'HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY', 'http_proxy', 'https_proxy', 'all_proxy']
const env = {
  ...Object.fromEntries(inherited.filter((name) => process.env[name] !== undefined).map((name) => [name, process.env[name]!])),
  HOME: home,
  USER: process.env.USER ?? 'e2e',
  LOGNAME: process.env.LOGNAME ?? 'e2e',
  PATH: '/usr/bin:/bin:/usr/sbin:/sbin',
  SHELL: shell,
  TMPDIR: path.join(home, 'tmp'),
}

export type LinkShape = { bytesPerSecond?: number; latencyMs?: number; drop?: boolean; frozen?: boolean | 'responses' }
const shapeFile = path.join(home, 'tunnel-link.json')
let shape: LinkShape = {}
const changes = new EventEmitter()
changes.setMaxListeners(0)
const sockets = new Set<Socket>()

function readShape() {
  shape = existsSync(shapeFile) ? JSON.parse(readFileSync(shapeFile, 'utf8')) : {}
  if (shape.drop) for (const socket of sockets) socket.destroy()
  changes.emit('shape')
}

const shapeTraffic = (direction: 'requests' | 'responses') => async function* (source: AsyncIterable<Buffer>, { signal }: { signal?: AbortSignal } = {}) {
  const frozen = () => shape.frozen === true || shape.frozen === direction
  for await (const chunk of source) {
    if (direction === 'requests') readShape()
    while (frozen()) await once(changes, 'shape', { signal })
    const { bytesPerSecond, latencyMs = 0 } = shape
    const delay = latencyMs + (bytesPerSecond ? Math.ceil(chunk.length * 1000 / bytesPerSecond) : 0)
    if (delay > 0) {
      const timer = AbortSignal.timeout(delay)
      await once(timer, 'abort', { signal })
    }
    while (frozen()) await once(changes, 'shape', { signal })
    yield chunk
  }
}

const proxy = args.includes('-L')
  ? await new Promise<ReturnType<typeof createServer>>((resolve) => {
      const [, localPort, , remotePort] = forward.split(':')
      watch(home, { persistent: false }, (_event, filename) => {
        if (filename === path.basename(shapeFile)) readShape()
      })
      readShape()
      const server = createServer((socket) => {
        if (shape.drop) {
          socket.destroy()
          return
        }
        const upstream = connect(Number(remotePort), '127.0.0.1')
        sockets.add(socket)
        const transfer = [pipeline(socket, shapeTraffic('requests'), upstream), pipeline(upstream, shapeTraffic('responses'), socket)]
        void Promise.all(transfer).catch(() => {
          socket.destroy()
          upstream.destroy()
        }).finally(() => sockets.delete(socket))
      })
      server.listen(Number(localPort), '127.0.0.1', () => resolve(server))
    })
  : null
if (proxy) {
  const temp = path.join(home, `tunnel.pid.${process.pid}`)
  writeFileSync(temp, String(process.pid))
  renameSync(temp, path.join(home, 'tunnel.pid'))
}

const child = spawn('/bin/sh', ['-c', command ?? 'true'], { cwd: home, env, stdio: ['pipe', 'inherit', 'inherit'] })
process.stdin.pipe(child.stdin)
child.stdin.on('error', () => {})
child.on('exit', (code, signal) => {
  proxy?.close()
  process.exit(code ?? (signal ? 255 : 0))
})
