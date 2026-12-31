#!/usr/bin/env node

import { execFileSync, spawn, spawnSync, type ChildProcess, type SpawnOptions } from 'node:child_process'
import { createHash } from 'node:crypto'
import { closeSync, constants, copyFileSync, cpSync, existsSync, linkSync, lstatSync, mkdirSync, openSync, readdirSync, readFileSync, readSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import process from 'node:process'
import { createInterface } from 'node:readline'
import { backup, DatabaseSync } from 'node:sqlite'
import { fileURLToPath } from 'node:url'
import { stripVTControlCharacters as stripAnsi, styleText } from 'node:util'
import { array, boolean, checked, either, literal, nothing, number, object, optional, parse, string, type Check } from '../e2e/src/shape.ts'

const SCRIPT = fileURLToPath(import.meta.url)
const ROOT = path.dirname(path.dirname(SCRIPT))
const DEV = path.join(ROOT, '.dev')
const LIVE = path.join(DEV, 'live')
const CONFIG = path.join('config', 'openresearch')
const REMOTES = path.join(DEV, 'remotes')
const STATES = path.join(DEV, 'states')
const WINDOWS = process.platform === 'win32'
const EXE = WINDOWS ? '.exe' : ''
const BINARY = path.join(DEV, 'bin', `orx${EXE}`)
const SERVER_LOG = path.join(DEV, 'server.log')
const WORKTREE_HASH = createHash('sha256').update(ROOT).digest()
/**
 * A named pipe on Windows. Elsewhere a socket outside the worktree, which can be nested deeper than a
 * Unix socket path's ~100 bytes allow, and not under TMPDIR, which differs between a person's terminal
 * and an agent's sandbox.
 */
const SOCKET = WINDOWS
  ? `\\\\.\\pipe\\orx-dev-${WORKTREE_HASH.toString('hex', 0, 8)}`
  : path.join(os.homedir(), '.cache', 'orx-dev', `${WORKTREE_HASH.toString('hex', 0, 8)}.sock`)
const LABEL = path.basename(ROOT).replaceAll(/[^a-zA-Z0-9._-]/g, '-')
const APP_NAME = `OpenResearch ${LABEL}`
const APP = path.join(DEV, `${APP_NAME}.app`, 'Contents')
/** The dashboard's orange accent, so a dev window never passes for the installed app. */
const ICON_COLOR = '#da642c'

/** Draws `label` in white into the empty top-right half of the 1024px mark at `png`. Run with `osascript -l JavaScript`. */
const LABEL_ICON = String.raw`
ObjC.import('AppKit')
function run([png, label]) {
  const size = 1024
  const rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(null, size, size, 8, 4, true, false, $.NSDeviceRGBColorSpace, 0, 0)
  $.NSGraphicsContext.saveGraphicsState
  $.NSGraphicsContext.setCurrentContext($.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep))
  $.NSImage.alloc.initWithContentsOfFile(png).drawInRect($.NSMakeRect(0, 0, size, size))

  // AppKit's coordinates run bottom-up.
  const box = { x: 500, y: 560, width: 370, height: 300 }
  const text = $(label)
  let font, attributes
  for (let fontSize = 300; fontSize >= 90; fontSize -= 6) {
    font = $.NSFont.systemFontOfSizeWeight(fontSize, $.NSFontWeightHeavy)
    attributes = $.NSDictionary.dictionaryWithObjectsForKeys($([font, $.NSColor.whiteColor]), $([$.NSFontAttributeName, $.NSForegroundColorAttributeName]))
    if (text.sizeWithAttributes(attributes).width <= box.width) break
  }
  const width = text.sizeWithAttributes(attributes).width
  // Centers the cap height, so the glyphs rather than the line box sit in the middle.
  const baseline = box.y + (box.height - font.capHeight) / 2
  text.drawAtPointWithAttributes($.NSMakePoint(box.x + (box.width - width) / 2, baseline + font.descender), attributes)
  $.NSGraphicsContext.restoreGraphicsState
  rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $()).writeToFileAtomically(png, true)
}`

const USAGE = `Usage:
  node scripts/dev.ts [desktop] [--onboarding | --copy | --state NAME]
  node scripts/dev.ts status [--json]
  node scripts/dev.ts logs [api|web|app|build] [-n LINES]
  node scripts/dev.ts restart | stop
  node scripts/dev.ts remote SSH_HOST [--root /absolute/path]
  node scripts/dev.ts save NAME

Each worktree has one dev server: the backend and Vite, with data in .dev/live. It runs in the
background and any number of terminals and agents share it. node scripts/dev.ts starts it when it is
down; in a terminal it then attaches, otherwise it waits until the server is ready, prints its
URLs, and exits. desktop also opens the app window. restart rebuilds the backend.

The first run starts with onboarding done. A state flag replaces .dev/live, keeping the old one
as .dev/states/previous:
  --onboarding   start empty, at onboarding
  --copy         copy your installed app's database, run logs, run signals and synced environment (including credentials)
  --state NAME   load a state saved with \`save NAME\`

For real-machine testing, build the dashboard with pnpm --dir ui build if ui/dist is missing.
Run node scripts/dev.ts remote SSH_HOST, then node scripts/dev.ts. In the web
dashboard choose Machines → Connect to remote and enter the same SSH host (an alias or
user@host:port). The Linux build uses Zig and cargo-zigbuild and lives under
~/.orx-dev/<worktree>-<hash> unless --root names another dedicated directory.
Run the remote command again after Rust changes to replace the binary and restart the
isolated host. Run node scripts/dev.ts restart to rebuild the laptop side of a running dev server.`

const env = {
  ...process.env,
  ORX_DATA_DIR: path.join(LIVE, 'data'),
  XDG_CONFIG_HOME: path.join(LIVE, 'config'),
  ORX_CONFIG_DIR: path.join(LIVE, CONFIG),
  // Settings every checkout shares, such as where bug reports go.
  ORX_SHARED_CONFIG_DIR: path.join(process.env.XDG_CONFIG_HOME || path.join(os.homedir(), '.config'), 'openresearch'),
  ORX_CACHE_DIR: path.join(DEV, 'cache'),
  ORX_DEV_REMOTES: REMOTES,
}

const SOURCES = ['api', 'web', 'app', 'build'] as const
type Source = (typeof SOURCES)[number] | 'dev'
type Seed = { kind: 'onboarding' | 'copy' } | { kind: 'state'; name: string }
type Options =
  | { command: 'help' }
  | { command: 'save'; name: string }
  | { command: 'status'; json: boolean }
  | { command: 'logs'; source: Source | null; lines: number }
  | { command: 'restart' | 'stop' }
  | { command: 'remote'; host: string; root?: string }
  | { command: 'run'; desktop: boolean; seed: Seed | null }
type Ports = { ui: number; backend: number }
type Owner = { pid: number; ppid: number; command: string }

type Entry = { seq: number; source: Source; text: string }
type Status = { pid: number; ready: boolean; problem: string | null; web: string; api: string; data: string; window: boolean; clients: number }
/** The first line a client sends. `attach` keeps the connection open for key frames; everything else ends at `code`. */
type AttachRequest = { command: 'attach'; owner: boolean; window: boolean; seed: Seed | null }
type Request =
  | { command: 'ping' | 'status' | 'wait' | 'restart' | 'stop' | 'window' }
  | { command: 'logs'; source: Source | null; lines: number }
  | { command: 'load'; seed: Seed }
  | AttachRequest
type Client = { owner: boolean; send: (frame: Frame) => void }
type Frame = { out?: string; entry?: Entry; status?: Status; key?: string; detached?: true; code?: number }

const isLogSource = literal(...SOURCES)
const isSource: Check<Source> = literal(...SOURCES, 'dev')
const isSeed: Check<Seed> = either(object({ kind: literal('onboarding', 'copy') }), object({ kind: literal('state'), name: string }))
const isStatus: Check<Status> = object({ pid: number, ready: boolean, problem: either(nothing, string), web: string, api: string, data: string, window: boolean, clients: number })
const isAttachRequest: Check<AttachRequest> = object({ command: literal('attach'), owner: boolean, window: boolean, seed: either(nothing, isSeed) })
const isCommandRequest: Check<Exclude<Request, AttachRequest>> = either(
  object({ command: literal('ping', 'status', 'wait', 'restart', 'stop', 'window') }),
  object({ command: literal('logs'), source: either(nothing, isSource), lines: number }),
  object({ command: literal('load'), seed: isSeed }),
)
const isFrame: Check<Frame> = object({
  out: optional(string),
  entry: optional(object({ seq: number, source: isSource, text: string })),
  status: optional(isStatus),
  key: optional(string),
  detached: optional(literal(true)),
  code: optional(number),
})

export function parseArgs(argv: string[]): Options {
  if (argv.includes('--help') || argv.includes('-h')) return { command: 'help' }
  const [command, ...rest] = argv
  const stateName = (name: string | undefined) => {
    if (!name || !/^[\w-][\w.-]*$/.test(name)) throw new Error(`Invalid state name: ${name ?? '(missing)'}`)
    return name
  }
  const noArguments = () => {
    if (rest.length > 0) throw new Error(`Unknown argument ${rest[0]}; see node scripts/dev.ts --help`)
  }

  if (command === 'save') {
    if (rest.length !== 1) throw new Error('Usage: node scripts/dev.ts save NAME')
    return { command: 'save', name: stateName(rest[0]) }
  }
  if (command === 'status') {
    const json = rest[0] === '--json'
    if (rest.length > (json ? 1 : 0)) throw new Error('Usage: node scripts/dev.ts status [--json]')
    return { command: 'status', json }
  }
  if (command === 'logs') {
    let source: Source | null = null
    let lines = 200
    for (let index = 0; index < rest.length; index += 1) {
      const arg = rest[index]
      if (arg === '-n') lines = Number(rest[++index])
      else if (isLogSource(arg)) source = arg
      else throw new Error('Usage: node scripts/dev.ts logs [api|web|app|build] [-n LINES]')
    }
    if (!Number.isInteger(lines) || lines < 1) throw new Error('-n takes a positive number of lines')
    return { command: 'logs', source, lines }
  }
  if (command === 'restart' || command === 'stop') {
    noArguments()
    return { command }
  }
  if (command === 'remote') {
    const [host, flag, root] = rest
    if (!host || !/^[\w@.:[\]-]+$/.test(host) || host.startsWith('-') ||
        (rest.length !== 1 && (rest.length !== 3 || flag !== '--root' || !root.startsWith('/') || /[:\r\n]/.test(root)))) {
      throw new Error('Usage: node scripts/dev.ts remote SSH_HOST [--root /absolute/path]')
    }
    return { command, host, root }
  }

  const desktop = command === 'desktop'
  const flags = desktop ? rest : argv
  let seed: Seed | null = null
  for (let index = 0; index < flags.length; index += 1) {
    const flag = flags[index]
    if (seed) throw new Error('Pass at most one of --onboarding, --copy, and --state')
    if (flag === '--onboarding' || flag === '--copy') seed = { kind: flag === '--copy' ? 'copy' : 'onboarding' }
    else if (flag === '--state') seed = { kind: 'state', name: stateName(flags[++index]) }
    else throw new Error(`Unknown argument ${flag}; see node scripts/dev.ts --help`)
  }
  if (desktop && process.platform !== 'darwin') throw new Error('The desktop window requires macOS')
  return { command: 'run', desktop, seed }
}

function seedArgs(seed: Seed | null) {
  if (!seed) return []
  return seed.kind === 'state' ? ['--state', seed.name] : [`--${seed.kind}`]
}

const delay = (milliseconds: number) => new Promise((resolve) => setTimeout(resolve, milliseconds))
const errorMessage = (error: unknown) => error instanceof Error ? error.message : String(error)
const elapsed = (since: number) => `${((performance.now() - since) / 1000).toFixed(1)}s`
/** Cargo's per-crate lines, which only a person watching a cold build wants. */
const isProgress = (entry: Entry) => entry.source === 'build' && /^\s*(Compiling|Checking|Downloaded|Downloading|Locking|Adding|Updating|Blocking)\b/.test(stripAnsi(entry.text))
/** Styled regardless of where the server's output goes; each client strips color it can't show. */
const paint = (format: Parameters<typeof styleText>[0], text: string) => styleText(format, text, { validateStream: false })

// ---------------------------------------------------------------------------------------------
// Ports and state

/** Derived from the worktree, so its URL and the page's localStorage survive restarts. Below macOS's ephemeral range. */
function portsAt(offset: number): Ports {
  const n = (WORKTREE_HASH.readUInt32BE() + offset) % 3000
  return { ui: 43000 + n, backend: 46000 + n }
}

function portFree(port: number, host: string) {
  return new Promise<boolean>((resolve) => {
    const server = net.createServer()
    server.once('error', () => resolve(false))
    server.listen(port, host, () => server.close(() => resolve(true)))
  })
}

function listener(port: number): Owner | null {
  try {
    const pid = execFileSync('lsof', ['-nP', `-iTCP:${port}`, '-sTCP:LISTEN', '-t'], { encoding: 'utf8' }).trim().split('\n')[0]
    const [ppid, ...command] = execFileSync('ps', ['-o', 'ppid=,command=', '-p', pid], { encoding: 'utf8' }).trim().split(/\s+/)
    return { pid: Number(pid), ppid: Number(ppid), command: command.join(' ') }
  } catch {
    return null
  }
}

/** Skips ports another worktree holds, and reclaims ones a killed server of this worktree left to launchd. */
async function choosePorts() {
  const free = (ports: Ports) => Promise.all([portFree(ports.ui, 'localhost'), portFree(ports.backend, '127.0.0.1')])
  for (let offset = 0; offset < 3000; offset += 1) {
    const ports = portsAt(offset)
    const [uiFree, backendFree] = await free(ports)
    const busy: (Owner | null)[] = []
    if (!uiFree) busy.push(listener(ports.ui))
    if (!backendFree) busy.push(listener(ports.backend))
    if (busy.length === 0) return ports

    const ours = busy.filter((owner): owner is Owner => owner?.command.includes(ROOT + path.sep) ?? false)
    if (ours.length < busy.length) continue
    const running = ours.find((owner) => owner.ppid !== 1)
    if (running) throw new Error(`Port ${portsAt(offset).ui} is held by pid ${running.pid}, an older dev run of this worktree`)
    for (const owner of ours) process.kill(owner.pid, 'SIGTERM')
    while ((await free(ports)).includes(false)) await delay(100)
    say(paint('dim', 'Stopped servers a killed run left behind'))
    return ports
  }
  throw new Error('No free dev ports')
}

async function backupDatabase(from: string, to: string) {
  const source = new DatabaseSync(from)
  try {
    await backup(source, to)
  } finally {
    source.close()
  }
}

function isSqlite(file: string) {
  const header = Buffer.alloc(16)
  const fd = openSync(file, 'r')
  readSync(fd, header, 0, header.length, 0)
  closeSync(fd)
  return header.toString('latin1') === 'SQLite format 3\0'
}

/**
 * Keeps hard links linked (orx's lifecycle lock is two linked paths, git clones share objects), and takes
 * databases through SQLite's backup API so a running app can be snapshotted.
 */
export async function copyState(from: string, to: string) {
  const databases: string[] = []
  const inodes = new Map<number, string[]>()
  for (const file of readdirSync(from, { recursive: true, encoding: 'utf8' })) {
    const source = path.join(from, file)
    const stat = lstatSync(source)
    if (!stat.isFile()) continue
    if (stat.nlink > 1) inodes.set(stat.ino, [...(inodes.get(stat.ino) ?? []), file])
    else if (/\.(db|sqlite3?)$/.test(file) && isSqlite(source)) databases.push(file)
  }
  const linked = [...inodes.values()].filter((files) => files.length > 1)
  const skipped = new Set([
    ...databases.flatMap((file) => ['', '-wal', '-shm', '-journal'].map((suffix) => file + suffix)),
    ...linked.flat(),
  ].map((file) => path.join(from, file)))

  cpSync(from, to, { recursive: true, verbatimSymlinks: true, mode: constants.COPYFILE_FICLONE, filter: (source) => !skipped.has(source) })
  for (const file of databases) await backupDatabase(path.join(from, file), path.join(to, file))
  for (const [first, ...rest] of linked) {
    copyFileSync(path.join(from, first), path.join(to, first), constants.COPYFILE_FICLONE)
    for (const file of rest) linkSync(path.join(to, first), path.join(to, file))
  }
}

function installedDataDir() {
  const config = process.env.XDG_CONFIG_HOME || path.join(os.homedir(), '.config')
  try {
    const { dataDir } = parse(object({ dataDir: string }), readFileSync(path.join(config, 'openresearch', 'settings.json'), 'utf8'))
    if (dataDir) return dataDir
  } catch {}
  return path.join(process.env.XDG_DATA_HOME || path.join(os.homedir(), '.local', 'share'), 'openresearch')
}

async function replaceLive(seed: Seed) {
  const next = `${LIVE}.next`
  rmSync(next, { recursive: true, force: true })

  if (seed.kind === 'state') {
    const source = path.join(STATES, seed.name)
    if (!existsSync(source)) {
      const saved = existsSync(STATES) ? readdirSync(STATES) : []
      throw new Error(`No state named ${seed.name}. ${saved.length ? `Saved: ${saved.join(', ')}` : 'Save one with node scripts/dev.ts save NAME'}`)
    }
    await copyState(source, next)
  } else {
    mkdirSync(path.join(next, 'data'), { recursive: true })
    mkdirSync(path.join(next, 'config'))
  }

  if (seed.kind === 'copy') {
    const source = installedDataDir()
    const database = ['store.db', 'orx.db'].find((name) => existsSync(path.join(source, name)))
    if (!database) throw new Error(`No database at ${source}`)
    await backupDatabase(path.join(source, database), path.join(next, 'data', database))
    for (const runData of ['run-logs', 'run-signals']) {
      const from = path.join(source, runData)
      if (existsSync(from)) await copyState(from, path.join(next, 'data', runData))
    }

    const syncedEnv = path.join(os.homedir(), '.openresearch', 'env')
    if (statSync(syncedEnv, { throwIfNoEntry: false })) {
      const config = path.join(next, CONFIG)
      mkdirSync(config)
      writeFileSync(path.join(config, 'env'), readFileSync(syncedEnv), { mode: 0o600 })
    }
  }

  const loaded = seed.kind === 'state' ? `Loaded ${seed.name}` : seed.kind === 'copy' ? "Copied your installed app's database" : 'Started fresh at onboarding'
  if (existsSync(LIVE)) {
    if (existsSync(BINARY) && readdirSync(env.ORX_DATA_DIR).some((name) => name.startsWith('ssh-service-'))) {
      execFileSync(BINARY, ['ssh-service', 'stop'], { env, stdio: 'ignore' })
    }
    const previous = path.join(STATES, 'previous')
    rmSync(previous, { recursive: true, force: true })
    mkdirSync(STATES, { recursive: true })
    renameSync(LIVE, previous)
  }
  renameSync(next, LIVE)
  say(paint('dim', `${loaded}; the replaced state is in .dev/states/previous`))
}

// ---------------------------------------------------------------------------------------------
// The server: one per worktree, detached from whoever started it

/** Recent output, replayed to clients that attach later. */
const log: Entry[] = []
const listeners = new Set<(entry: Entry) => void>()
let sequence = 0

function emit(source: Source, text: string) {
  const entry = { seq: ++sequence, source, text }
  log.push(entry)
  if (log.length > 5000) log.shift()
  // The server's own stdout is .dev/server.log.
  console.info(stripAnsi(text))
  for (const listener of listeners) listener(entry)
}

const say = (text: string) => emit('dev', text)

const children = new Set<ChildProcess>()
const clients = new Set<Client>()
const sockets = new Set<net.Socket>()
let ports: Ports
let vite: ChildProcess | null = null
let backend: ChildProcess | null = null
let appWindow: ChildProcess | null = null
let windowWanted = false
let stopping = false
/** Held for the server's lifetime: SQLite's exclusive lock makes the server single-instance per worktree. */
let instanceLock: DatabaseSync | null = null

const alive = (child: ChildProcess | null) => child?.exitCode === null && child.signalCode === null

function start(command: string, args: string[], options: SpawnOptions = {}) {
  if (stopping) throw new Error('Stopping')
  // The detached server has no console on Windows, so each console child would open a window.
  const child = spawn(command, args, { env, stdio: ['ignore', 'pipe', 'pipe'], windowsHide: true, ...options })
  if (child.pid === undefined) {
    // Spawn failures also emit `error`, which would otherwise crash before the message below.
    child.once('error', () => {})
    throw new Error(`Could not run ${path.basename(command)}; is it installed?`)
  }
  children.add(child)
  child.once('exit', () => children.delete(child))
  return child
}

const GUTTERS: Partial<Record<Source, Parameters<typeof styleText>[0]>> = { api: 'magenta', web: 'cyan', app: 'yellow' }

/** Emits a child's output, under a labeled gutter except for build tools; `rewrite` returns null to drop a line. */
function forward(child: ChildProcess, source: Source, rewrite = (line: string): string | null => line) {
  const color = GUTTERS[source]
  const gutter = color ? `${paint(color, source)} ${paint('dim', '│')} ` : ''
  for (const stream of [child.stdout, child.stderr]) {
    if (!stream) continue
    createInterface({ input: stream }).on('line', (line) => {
      const shown = rewrite(line)
      if (shown !== null) emit(source, gutter + shown)
    })
  }
}

function run(command: string, args: string[], options: SpawnOptions = {}) {
  const child = start(command, args, { env: { ...process.env, CARGO_TERM_COLOR: 'always' }, ...options })
  forward(child, 'build')
  return new Promise<void>((resolve, reject) => {
    child.once('exit', (code) => code === 0 ? resolve() : reject(new Error(`${path.basename(command)} ${args[0]} failed`)))
  })
}

function exited(child: ChildProcess) {
  if (!alive(child)) return Promise.resolve()
  return new Promise((resolve) => child.once('exit', resolve))
}

async function stop(child: ChildProcess, signal: NodeJS.Signals = 'SIGTERM') {
  child.kill(signal)
  const timeout = setTimeout(() => child.kill('SIGKILL'), 10_000)
  await exited(child)
  clearTimeout(timeout)
}

async function waitUntilReady(name: string, url: string, child: ChildProcess) {
  const deadline = Date.now() + 60_000
  while (Date.now() < deadline) {
    if (!alive(child)) throw new Error(`${name} exited before it was ready`)
    try {
      if ((await fetch(url, { signal: AbortSignal.timeout(1000) })).ok) return
    } catch {}
    await delay(100)
  }
  throw new Error(`${name} was not ready within a minute`)
}

async function build() {
  await run('cargo', ['build'], { cwd: ROOT })
  const target = process.env.CARGO_TARGET_DIR || path.join(ROOT, 'target')
  mkdirSync(path.dirname(BINARY), { recursive: true })
  if (WINDOWS && existsSync(BINARY)) {
    // Windows renames a running executable but won't replace it; old copies go once nothing runs them.
    const old = path.join(DEV, 'bin', 'old')
    mkdirSync(old, { recursive: true })
    for (const name of readdirSync(old)) {
      try {
        rmSync(path.join(old, name))
      } catch {}
    }
    renameSync(BINARY, path.join(old, `orx-${Date.now()}.exe`))
  }
  rmSync(BINARY, { force: true })
  // A copy, so a rebuild of the worktree can't swap the binary that the running backend's hooks execute.
  copyFileSync(path.join(target, 'debug', `orx${EXE}`), BINARY, constants.COPYFILE_FICLONE)
  // Debug builds embed no orx-host and look for one beside their executable to wrap local runs.
  if (!WINDOWS) {
    const host = path.join(path.dirname(BINARY), 'orx-host')
    rmSync(host, { force: true })
    copyFileSync(path.join(target, 'debug', 'orx-host'), host, constants.COPYFILE_FICLONE)
  }
}

function installDevRemote(host: string, requestedRoot?: string) {
  const targetProbe = spawnSync('cargo', ['zigbuild', '--help'], { stdio: 'ignore' })
  if (targetProbe.status !== 0) throw new Error('Install cargo-zigbuild with cargo install cargo-zigbuild --version 0.23.4 --locked')
  if (spawnSync('zig', ['version'], { stdio: 'ignore' }).status !== 0) throw new Error('Put Zig on PATH to build for Linux')
  if (!existsSync(path.join(ROOT, 'ui', 'dist', 'index.html'))) throw new Error('Build the dashboard with pnpm --dir ui build before cross-building')

  const endpoint = /^((?:[^:]+@)?(?:\[[^\]]+\]|[^:]+)):(\d+)$/.exec(host)
  const destination = endpoint?.[1] ?? host
  const sshArgs = ['-o', 'BatchMode=yes', '-o', 'ConnectTimeout=15']
  if (endpoint) sshArgs.push('-p', endpoint[2])

  const quote = (value: string) => `'${value.replaceAll("'", "'\\''")}'`
  const ssh = (script: string, input: 'ignore' | number = 'ignore') => {
    const result = spawnSync('ssh', [...sshArgs, '--', destination, `sh -c ${quote(script)}`], { encoding: 'utf8', stdio: [input, 'pipe', 'inherit'] })
    if (result.error) throw new Error(`Could not run SSH for ${host}: ${result.error.message}`)
    if (result.status !== 0) throw new Error(`SSH to ${host} failed (${result.signal ?? `exit ${result.status}`})`)
    return result.stdout
  }
  const platformMarker = 'ORX_DEV_TARGET='
  const probe = ssh(`printf '${platformMarker}%s %s %s\\n' "$(uname -s)" "$(uname -m)" "$(id -un)"`)
  const targetLine = probe.split('\n').find((line) => line.startsWith(platformMarker))
  if (!targetLine) throw new Error(`Could not determine the target platform on ${host}`)
  const [platform, arch, user] = targetLine.slice(platformMarker.length).split(' ')
  if (platform !== 'Linux' || !['x86_64', 'aarch64'].includes(arch) || !user) {
    throw new Error(`Unsupported remote platform on ${host}: ${platform} ${arch}`)
  }

  const target = `${arch}-unknown-linux-musl`
  const build = spawnSync('cargo', ['zigbuild', '--release', '--locked', '--bin', 'orx', '--target', target], { cwd: ROOT, stdio: 'inherit' })
  if (build.error) throw build.error
  if (build.status !== 0) throw new Error(`Cross-build for ${target} failed`)

  const binary = path.resolve(process.env.CARGO_TARGET_DIR || path.join(ROOT, 'target'), target, 'release', 'orx')
  const digest = createHash('sha256').update(readFileSync(binary)).digest('hex')
  const owner = WORKTREE_HASH.toString('hex')
  const defaultRoot = `"$HOME"/.orx-dev/${LABEL}-${owner.slice(0, 8)}`
  const fd = openSync(binary, 'r')
  let output: string
  try {
    output = ssh(String.raw`set -e
umask 077
root=$(realpath -m -- ${requestedRoot ? quote(requestedRoot) : defaultRoot})
for installed in "$HOME/.cargo" "$HOME/.openresearch" "$HOME/.local/share/openresearch" "$HOME/.cache/openresearch" "$HOME/.config/openresearch" \
    "$CARGO_HOME" "$ORX_DATA_DIR" "$ORX_CACHE_DIR" "$ORX_CONFIG_DIR" \
    "${'$'}{XDG_CONFIG_HOME:+$XDG_CONFIG_HOME/openresearch}" "${'$'}{XDG_DATA_HOME:+$XDG_DATA_HOME/openresearch}"; do
  [ -n "$installed" ] || continue
  installed=$(realpath -m -- "$installed")
  case "$root/" in "$installed/"*) printf 'Dev root overlaps %s.\n' "$installed" >&2; exit 1 ;; esac
  case "$installed/" in "$root/"*) printf 'Dev root overlaps %s.\n' "$installed" >&2; exit 1 ;; esac
done
if [ ! -e "$root" ]; then
  mkdir -p "$(dirname "$root")"
  mkdir "$root"
  printf '%s\n' ${owner} > "$root/.orx-dev"
fi
if [ "$(cat "$root/.orx-dev" 2>/dev/null)" != ${owner} ]; then
  printf 'Choose a new dev root. %s already exists. This worktree needs its own directory.\n' "$root" >&2
  exit 1
fi
exec 9<"$root"
flock -x 9
for dir in bin data cache config; do
  if [ -L "$root/$dir" ]; then
    printf 'Dev directory %s/%s is a symlink.\n' "$root" "$dir" >&2
    exit 1
  fi
  mkdir -p "$root/$dir"
done
tmp=$(mktemp -d "$root/.install.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/orx"
printf '%s  %s\n' ${digest} "$tmp/orx" | sha256sum -c >&2
chmod 700 "$tmp/orx"
if [ "$("$tmp/orx" --no-telemetry version --build-channel)" != development ]; then
  printf 'Expected a development build for %s.\n' "$root" >&2
  exit 1
fi
launcher="$root/bin/orx"
reinstall=false
[ ! -x "$launcher" ] || reinstall=true
cat > "$tmp/launcher" <<'ORX_LAUNCHER'
#!/bin/sh
root=$(dirname "$(dirname "$0")")
export ORX_DATA_DIR="$root/data" ORX_CACHE_DIR="$root/cache" ORX_CONFIG_DIR="$root/config"
unset ORX_SHARED_CONFIG_DIR
export PATH="$root/bin:$PATH"
exec "$root/bin/orx-dev" "$@"
ORX_LAUNCHER
chmod 700 "$tmp/launcher"
mv -Tf "$tmp/orx" "$root/bin/orx-dev"
mv -Tf "$tmp/launcher" "$launcher"
descriptor=$("$launcher" remote-host ensure 9<&-)
if "$reinstall"; then
  instance=$(printf '%s\n' "$descriptor" | sed -n 's/^ORX_REMOTE_HOST=.*"instanceId":"\([^"]*\)".*/\1/p')
  if [ -z "$instance" ]; then
    printf 'Could not read the dev host instance at %s.\n' "$root" >&2
    exit 1
  fi
  "$launcher" remote-host restart --expected-instance "$instance" 9<&-
  "$launcher" remote-host ensure --expected-instance "$instance" 9<&- >/dev/null
fi
printf 'ORX_DEV_ROOT=%s\nORX_DEV_BUILD=%s\n' "$root" "$("$launcher" --no-telemetry version --build-id 9<&-)"
`, fd)
  } finally {
    closeSync(fd)
  }

  const root = output.split('\n').find((line) => line.startsWith('ORX_DEV_ROOT='))?.slice('ORX_DEV_ROOT='.length)
  const buildId = output.split('\n').find((line) => line.startsWith('ORX_DEV_BUILD='))?.slice('ORX_DEV_BUILD='.length)
  if (!root || !buildId) throw new Error(`Could not read the installed dev root and build on ${host}`)
  mkdirSync(REMOTES, { recursive: true })
  const entry = path.join(REMOTES, createHash('sha256').update(host).digest('hex'))
  const temp = `${entry}.${process.pid}`
  writeFileSync(temp, JSON.stringify({ root, user }))
  renameSync(temp, entry)
  console.info(`Installed ${buildId} (${target}, sha256 ${digest}) on ${host} at ${root}`)
}

async function startBackend() {
  const child = start(BINARY, ['up', '--no-browser', '--port', String(ports.backend)], {
    env: { ...env, ORX_UI_DEV_ORIGIN: `http://localhost:${ports.ui}` },
  })
  // Drops the startup lines that status already reports.
  forward(child, 'api', (line) => /^orx up: (dashboard on|agents:) /.test(line) ? null : line.replace(/^orx up: /, ''))
  child.once('exit', (code, signal) => {
    if (stopping || child !== backend) return
    say(`${paint('red', `The backend exited (${signal ?? `code ${code}`}).`)} Rebuild and restart it with r or node scripts/dev.ts restart.`)
  })
  await waitUntilReady('The backend', `http://127.0.0.1:${ports.backend}/api/projects`, child)
  return child
}

async function startUi() {
  const ui = path.join(ROOT, 'ui')
  // Inside node_modules, so deleting it forces an install.
  const installed = path.join(ui, 'node_modules', '.dev-installed')
  const installedAt = statSync(installed, { throwIfNoEntry: false })?.mtimeMs ?? 0
  if (['package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml'].some((file) => statSync(path.join(ui, file)).mtimeMs > installedAt)) {
    // Windows installs pnpm as a .cmd, which only cmd.exe runs.
    const [pnpm, ...prefix] = WINDOWS ? ['cmd.exe', '/d', '/c', 'pnpm'] : ['pnpm']
    await run(pnpm, [...prefix, 'install', '--frozen-lockfile', '--reporter=silent'], { cwd: ui })
    writeFileSync(installed, '')
  }

  // Vite's warnings and errors are on stderr; stdout is the banner and per-edit chatter.
  const child = start(process.execPath, [path.join(ui, 'node_modules', 'vite', 'bin', 'vite.js'), '--port', String(ports.ui), '--strictPort'], {
    cwd: ui,
    env: { ...env, ORX_BACKEND: `http://127.0.0.1:${ports.backend}` },
    stdio: ['ignore', 'ignore', 'pipe'],
  })
  forward(child, 'web')
  child.once('exit', () => {
    if (!stopping && child === vite) say(`${paint('red', 'Vite exited.')} Restart it with r or node scripts/dev.ts restart.`)
  })
  vite = child
  await waitUntilReady('Vite', `http://localhost:${ports.ui}/`, child)
}

async function finishOnboarding() {
  say(paint('dim', 'First run: finishing onboarding for you (node scripts/dev.ts --onboarding shows it)'))
  const post = async (route: string, body: object) => {
    const response = await fetch(`http://127.0.0.1:${ports.backend}${route}`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${await response.text()}`)
  }
  // Onboarding picks the agent's default model, which waits for its model catalog.
  const deadline = Date.now() + 60_000
  while (true) {
    const response = await fetch(`http://127.0.0.1:${ports.backend}/api/harnesses?harness=claude-code`)
    if (!response.ok) throw new Error(`/api/harnesses: ${await response.text()}`)
    const { harnesses } = checked(object({ harnesses: array(object({ id: string, catalogPending: optional(boolean) })) }), await response.json())
    if (!harnesses.find((harness) => harness.id === 'claude-code')?.catalogPending) break
    if (Date.now() > deadline) throw new Error('Claude Code was still checking its models after a minute')
    await delay(250)
  }
  await post('/api/onboarding/complete', { harness: 'claude-code', researchAreas: ['AI/ML'] })
  await post('/api/settings/ui-state', { tourCompleted: true })
}

function openWindow() {
  windowWanted = false
  const icon = path.join(APP, 'Resources', 'AppIcon.icns')
  const created = !existsSync(icon)
  if (created) {
    const iconset = path.join(DEV, 'cache', 'AppIcon.iconset')
    const png = path.join(iconset, 'icon_512x512@2x.png')
    mkdirSync(iconset, { recursive: true })
    execFileSync(process.execPath, [path.join(ROOT, 'scripts', 'generate-icon.mjs'), png, '1024', ICON_COLOR])
    execFileSync('osascript', ['-l', 'JavaScript', '-e', LABEL_ICON, png, LABEL])
    mkdirSync(path.dirname(icon), { recursive: true })
    execFileSync('iconutil', ['-c', 'icns', iconset, '-o', icon])
  }
  const executable = path.join(APP, 'MacOS', 'OpenResearch')
  mkdirSync(path.dirname(executable), { recursive: true })
  rmSync(executable, { force: true })
  copyFileSync(BINARY, executable, constants.COPYFILE_FICLONE)
  writeFileSync(path.join(APP, 'Info.plist'), `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleDisplayName</key><string>${APP_NAME}</string>
  <key>CFBundleExecutable</key><string>OpenResearch</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleIdentifier</key><string>org.alphaxiv.openresearch.dev.${WORKTREE_HASH.toString('hex', 0, 8)}</string>
  <key>CFBundleName</key><string>${APP_NAME}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
</dict></plist>
`)
  // The Dock and menu bar read the name and icon from Launch Services, which caches them per bundle.
  if (created) execFileSync('/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister', ['-f', path.dirname(APP)])

  const child = start(executable, ['--dev-desktop', String(ports.ui)])
  forward(child, 'app')
  appWindow = child
  child.once('exit', () => {
    if (child === appWindow) appWindow = null
  })
}

function problem() {
  if (failure) return failure
  if (operations > 0) return null
  if (!alive(vite)) return 'Vite is not running'
  if (!alive(backend)) return 'The backend is not running'
  return null
}

function status(): Status {
  return {
    pid: process.pid,
    ready: operations === 0 && problem() === null,
    problem: problem(),
    web: `http://localhost:${ports.ui}/`,
    api: `http://127.0.0.1:${ports.backend}`,
    data: LIVE,
    window: appWindow !== null,
    clients: clients.size,
  }
}

let operations = 0
let failure: string | null = null
/** The first log entry of the operation in progress, so a client arriving mid-way sees it from the start. */
let operationStart = 0
let queue = Promise.resolve()
const settledWaiters = new Set<() => void>()

/** Runs startup, restarts, and state loads one at a time. A failure is reported and leaves running whatever still runs. */
function lifecycle(operation: () => Promise<void>) {
  operations += 1
  const result = queue.then(async () => {
    failure = null
    operationStart = sequence + 1
    try {
      await operation()
    } catch (error) {
      if (stopping) return
      failure = errorMessage(error)
      say(paint('red', failure))
    }
  }).finally(() => {
    operations -= 1
    if (operations > 0 || stopping) return
    if (windowWanted && status().ready) {
      const refused = tryOpenWindow()
      if (refused) say(paint('red', refused))
    }
    for (const settle of settledWaiters) settle()
    settledWaiters.clear()
    for (const client of clients) client.send({ status: status() })
  })
  queue = result
  return result
}

function settled() {
  return operations === 0 ? Promise.resolve() : new Promise<void>((resolve) => settledWaiters.add(resolve))
}

async function startup(seed: Seed | null) {
  const started = performance.now()
  if (seed) await replaceLive(seed)
  const fresh = !existsSync(LIVE)
  for (const dir of [env.ORX_DATA_DIR, env.XDG_CONFIG_HOME, env.ORX_CACHE_DIR]) mkdirSync(dir, { recursive: true })
  await Promise.all([
    startUi(),
    (async () => {
      await build()
      backend = await startBackend()
      if (fresh) await finishOnboarding()
    })(),
  ])
  say(paint('dim', `Ready in ${elapsed(started)}`))
}

async function restart() {
  const started = performance.now()
  try {
    await build()
  } catch {
    throw new Error(`The build failed${alive(backend) ? '; the previous backend is still running' : ''}`)
  }
  if (!alive(vite)) await startUi()
  const previous = backend
  backend = null
  // SIGUSR2 hands the agents and terminals it keeps to the next backend. Windows ends the process outright, which leaves them to it as a crash does.
  if (previous) await stop(previous, WINDOWS ? 'SIGTERM' : 'SIGUSR2')
  backend = await startBackend()

  // The window runs the old binary too.
  const previousWindow = appWindow
  if (previousWindow) {
    appWindow = null
    windowWanted = true
    await stop(previousWindow)
  }
  say(`${paint('green', '✓')} Restarted in ${elapsed(started)}`)
}

async function load(seed: Seed) {
  const previousWindow = appWindow
  const previousBackend = backend
  appWindow = null
  backend = null
  for (const child of [previousWindow, previousBackend]) if (child) await stop(child)
  await replaceLive(seed)
  if (!existsSync(BINARY)) await build()
  backend = await startBackend()
  if (previousWindow) windowWanted = true
}

function openBrowser() {
  spawn(process.platform === 'darwin' ? 'open' : WINDOWS ? 'explorer' : 'xdg-open', [status().web], { stdio: 'ignore', detached: true })
    .on('error', (error) => say(paint('red', `Could not open the browser. ${error.message}`)))
    .unref()
}

function tryOpenWindow() {
  try {
    openWindow()
    return null
  } catch (error) {
    return `Could not open the window. ${errorMessage(error)}`
  }
}

/** Opens the window now, or once the operation in progress leaves the server ready. Returns why it can't. */
function requestWindow() {
  if (process.platform !== 'darwin') return 'The desktop window requires macOS'
  if (appWindow) return null
  windowWanted = true
  return operations === 0 && status().ready ? tryOpenWindow() : null
}

async function shutdown(code = 0) {
  if (stopping) return
  stopping = true
  say(paint('dim', 'Stopping'))
  await Promise.all([...children].map((child) => stop(child)))
  for (const socket of sockets) {
    socket.end(`${JSON.stringify({ code })}\n`)
  }
  if (!WINDOWS) rmSync(SOCKET, { force: true })
  process.exit(code)
}

/** Streams log entries to a client until `until` settles, then reports whether the server is ready. */
async function streamUntil(send: (frame: Frame) => void, until: Promise<unknown>, from: number) {
  for (const entry of log) if (entry.seq >= from) send({ entry })
  const listener = (entry: Entry) => send({ entry })
  listeners.add(listener)
  try {
    await until
  } finally {
    listeners.delete(listener)
  }
  const current = status()
  send({ status: current })
  return current.ready ? 0 : 1
}

function sender(socket: net.Socket) {
  return (frame: Frame) => {
    if (!socket.destroyed) socket.write(`${JSON.stringify(frame)}\n`)
  }
}

function handle(socket: net.Socket, request: Exclude<Request, AttachRequest>) {
  const send = sender(socket)
  const finish = (code: number, out?: string) => {
    if (out) send({ out })
    send({ code })
    socket.end()
  }
  const finishWith = (result: Promise<number>) => {
    result.then((code) => finish(code), (error) => finish(1, String(error)))
  }

  switch (request.command) {
    case 'ping':
      finish(0)
      return
    case 'status':
      finish(0, JSON.stringify(status()))
      return
    case 'logs': {
      const entries = log.filter((entry) => request.source === null || entry.source === request.source).slice(-request.lines)
      finish(0, entries.map((entry) => entry.text).join('\n'))
      return
    }
    case 'wait':
      finishWith(streamUntil(send, settled(), operations > 0 ? operationStart : sequence + 1))
      return
    case 'restart':
      finishWith(streamUntil(send, lifecycle(restart), sequence + 1))
      return
    case 'load':
      finishWith(streamUntil(send, lifecycle(() => load(request.seed)), sequence + 1))
      return
    case 'window': {
      const refused = requestWindow()
      if (refused) finish(1, refused)
      else finish(0)
      return
    }
    case 'stop':
      finish(0)
      void shutdown()
  }
}

/** Replays recent output to a terminal, then streams it live; the connection stays open for keys. */
function attach(socket: net.Socket, request: AttachRequest): Client {
  const client = { owner: request.owner, send: sender(socket) }
  clients.add(client)
  for (const entry of log.slice(-300)) client.send({ entry })
  const listener = (entry: Entry) => client.send({ entry })
  listeners.add(listener)
  socket.once('close', () => {
    clients.delete(client)
    listeners.delete(listener)
  })

  const { seed } = request
  if (seed) void lifecycle(() => load(seed))
  if (request.window) {
    const refused = requestWindow()
    if (refused) say(paint('red', refused))
  }
  if (operations === 0) client.send({ status: status() })
  return client
}

function handleKey(client: Client, socket: net.Socket, key: string) {
  if (key === 'r' && operations === 0) void lifecycle(restart)
  if (key === 'o') openBrowser()
  if (key === 'd') {
    const refused = requestWindow()
    if (refused) say(paint('red', refused))
  }
  if (key === 'q' || key === '\x03') {
    if (client.owner && clients.size === 1) {
      void shutdown()
      return
    }
    client.send({ detached: true })
    socket.end()
  }
}

async function serve(seed: Seed | null) {
  mkdirSync(DEV, { recursive: true })
  instanceLock = new DatabaseSync(path.join(DEV, 'server.lock'))
  try {
    instanceLock.exec('BEGIN EXCLUSIVE')
  } catch {
    console.error('Another dev server is running for this worktree')
    process.exit(3)
  }

  // A server killed outright leaves its window running; the ports below reclaim everything else.
  if (!WINDOWS) {
    for (const line of execFileSync('ps', ['-Ao', 'pid=,ppid=,command='], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }).split('\n')) {
      const [pid, ppid, ...command] = line.trim().split(/\s+/)
      if (ppid === '1' && command.join(' ').startsWith(path.join(APP, 'MacOS') + path.sep)) process.kill(Number(pid), 'SIGTERM')
    }
  }
  try {
    ports = await choosePorts()
  } catch (error) {
    console.error(errorMessage(error))
    process.exit(1)
  }

  if (!WINDOWS) {
    mkdirSync(path.dirname(SOCKET), { recursive: true, mode: 0o700 })
    rmSync(SOCKET, { force: true })
  }
  const server = net.createServer((socket) => {
    sockets.add(socket)
    socket.once('close', () => sockets.delete(socket))
    socket.on('error', () => {})
    let client: Client | null = null
    readFrames(socket, (raw) => {
      if (client) {
        if (isFrame(raw) && raw.key !== undefined) handleKey(client, socket, raw.key)
      } else if (isAttachRequest(raw)) {
        client = attach(socket, raw)
      } else if (isCommandRequest(raw)) {
        handle(socket, raw)
      } else {
        sender(socket)({ out: 'The running dev server does not know this command', code: 1 })
        socket.end()
      }
    })
  })
  await new Promise<void>((resolve, reject) => server.once('error', reject).listen(SOCKET, resolve))
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(signal, () => void shutdown())
  process.on('uncaughtException', (error) => {
    say(paint('red', error.stack ?? error.message))
    void shutdown(1)
  })
  void lifecycle(() => startup(seed))
}

// ---------------------------------------------------------------------------------------------
// Clients: the launcher, and commands for agents and scripts

function readFrames(socket: net.Socket, onFrame: (frame: unknown) => void) {
  let buffer = ''
  socket.setEncoding('utf8')
  socket.on('data', (chunk: string) => {
    buffer += chunk
    const lines = buffer.split('\n')
    buffer = lines.pop() ?? ''
    for (const line of lines) if (line) onFrame(JSON.parse(line))
  })
}

/** Sends one request, resolving with its exit code, or null when no server is listening. */
function request(message: Request, onFrame: (frame: Frame) => void = () => {}): Promise<number | null> {
  return new Promise((resolve) => {
    let code: number | null = null
    let connected = false
    const socket = net.connect(SOCKET)
    socket.on('connect', () => {
      connected = true
      socket.write(`${JSON.stringify(message)}\n`)
    })
    socket.on('error', () => {})
    socket.on('close', () => resolve(connected ? code ?? 1 : null))
    readFrames(socket, (raw) => {
      const frame = checked(isFrame, raw)
      if (typeof frame.code === 'number') code = frame.code
      onFrame(frame)
    })
  })
}

async function fetchStatus(): Promise<Status | null> {
  const output: string[] = []
  await request({ command: 'status' }, (frame) => {
    if (frame.out) output.push(frame.out)
  })
  return output.length > 0 ? parse(isStatus, output.join('')) : null
}

function printEntry(entry: Entry) {
  if (process.stdout.isTTY) console.info(entry.text)
  else if (!isProgress(entry)) console.info(stripAnsi(entry.text))
}

function summary(status: Status) {
  const state = status.ready ? styleText('dim', 'ready') : styleText('red', status.problem ?? 'starting')
  return [
    '',
    `  ${styleText('bold', APP_NAME)}  ${state}`,
    '',
    `  ${styleText('dim', 'web ')}  ${styleText('cyan', status.web)}`,
    `  ${styleText('dim', 'api ')}  ${status.api}`,
    `  ${styleText('dim', 'data')}  ${path.relative(process.cwd(), status.data) || '.'}`,
    '',
  ].join('\n')
}

async function spawnServer(seed: Seed | null) {
  mkdirSync(DEV, { recursive: true })
  const output = openSync(SERVER_LOG, 'w')
  const child = spawn(process.execPath, [...process.execArgv, SCRIPT, '_serve', ...seedArgs(seed)], {
    cwd: ROOT,
    detached: true,
    stdio: ['ignore', output, output],
    windowsHide: true,
  })
  closeSync(output)
  child.unref()
  const deadline = Date.now() + 60_000
  while ((await request({ command: 'ping' })) === null) {
    // Exit code 3 means a launcher racing this one started the server first.
    if ((!alive(child) && child.exitCode !== 3) || Date.now() > deadline) {
      throw new Error(`The dev server did not start:\n${readFileSync(SERVER_LOG, 'utf8').trim().split('\n').slice(-20).join('\n')}`)
    }
    await delay(50)
  }
}

/** Mirrors the server's log on this terminal and sends it keys, until the server stops or detaches it. */
function attachTerminal(options: { owner: boolean; window: boolean; seed: Seed | null }) {
  const { stdin, stdout } = process
  const socket = net.connect(SOCKET)
  const send = (frame: Request | Frame) => socket.write(`${JSON.stringify(frame)}\n`)
  send({ command: 'attach', ...options })

  let code: number | null = null
  let detached = false
  let summarized = false
  readFrames(socket, (raw) => {
    const frame = checked(isFrame, raw)
    if (frame.entry) printEntry(frame.entry)
    if (frame.status && !summarized) {
      summarized = true
      const keys = [
        ['r', 'rebuild'],
        ['o', 'open in browser'],
        ...(process.platform === 'darwin' ? [['d', 'open window']] : []),
        ['q', options.owner && frame.status.clients === 1 ? 'stop' : 'detach'],
      ]
      stdout.write(`${summary(frame.status)}\n  ${keys.map(([key, action]) => `${styleText('bold', key)} ${styleText('dim', action)}`).join('   ')}\n\n`)
    }
    if (frame.detached) detached = true
    if (typeof frame.code === 'number') code = frame.code
  })

  const onKey = (data: Buffer) => send({ key: data.toString() })
  stdin.setRawMode(true)
  stdin.on('data', onKey)
  stdin.resume()
  socket.on('error', () => {})
  return new Promise<number>((resolve) => {
    socket.on('close', () => {
      stdin.off('data', onKey)
      stdin.setRawMode(false)
      stdin.pause()
      if (detached) console.info(styleText('dim', 'Detached; the dev server keeps running. node scripts/dev.ts stop stops it.'))
      else if (code === null) console.error(`The dev server exited unexpectedly; see ${path.relative(process.cwd(), SERVER_LOG)}`)
      resolve(detached ? 0 : code ?? 1)
    })
  })
}

async function main() {
  const argv = process.argv.slice(2)
  if (argv[0] === '_serve') {
    const options = parseArgs(argv.slice(1))
    return serve(options.command === 'run' ? options.seed : null)
  }

  const options = parseArgs(argv)
  const notRunning = () => {
    console.error('The dev server is not running; start it with node scripts/dev.ts')
    process.exitCode = 2
  }
  const printFrame = (frame: Frame) => {
    if (frame.entry) printEntry(frame.entry)
    if (frame.out) console.info(process.stdout.isTTY ? frame.out : stripAnsi(frame.out))
  }

  switch (options.command) {
    case 'help':
      console.info(USAGE)
      return
    case 'remote':
      installDevRemote(options.host, options.root)
      return
    case 'save': {
      if (!existsSync(LIVE)) throw new Error('Nothing to save yet; run node scripts/dev.ts first')
      const destination = path.join(STATES, options.name)
      rmSync(destination, { recursive: true, force: true })
      await copyState(LIVE, destination)
      console.info(`Saved .dev/states/${options.name}. Load it with node scripts/dev.ts --state ${options.name}`)
      return
    }
    case 'status': {
      const status = await fetchStatus()
      if (status) console.info(options.json ? JSON.stringify(status, null, 2) : summary(status))
      else notRunning()
      return
    }
    case 'logs': {
      const code = await request({ command: 'logs', source: options.source, lines: options.lines }, printFrame)
      if (code === null) notRunning()
      return
    }
    case 'restart': {
      const code = await request({ command: 'restart' }, printFrame)
      if (code === null) notRunning()
      else process.exitCode = code
      return
    }
    case 'stop': {
      if ((await request({ command: 'stop' })) === null) console.info('The dev server is not running')
      return
    }
    case 'run': {
      const running = (await request({ command: 'ping' })) !== null
      if (!running) await spawnServer(options.seed)
      const seed = running ? options.seed : null
      if (process.stdin.isTTY && process.stdout.isTTY) {
        process.exitCode = await attachTerminal({ owner: !running, window: options.desktop, seed })
        return
      }

      const code = seed ? await request({ command: 'load', seed }, printFrame) : await request({ command: 'wait' }, printFrame)
      if (code === 0 && options.desktop) await request({ command: 'window' }, printFrame)
      const status = await fetchStatus()
      if (status) console.info(stripAnsi(summary(status)))
      process.exitCode = code ?? 1
    }
  }
}

if (process.argv[1] && realpathSync(process.argv[1]) === SCRIPT) {
  main().catch((error: Error) => {
    console.error(`${styleText('red', 'dev:')} ${error.message}`)
    process.exitCode = 1
  })
}
