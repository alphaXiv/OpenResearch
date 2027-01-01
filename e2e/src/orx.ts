import { execFile, spawn, spawnSync, type ChildProcess } from 'node:child_process'
import { randomInt } from 'node:crypto'
import { once } from 'node:events'
import { constants, existsSync, readFileSync, copyFileSync, createWriteStream, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { createServer } from 'node:net'
import { createInterface } from 'node:readline'
import { promisify } from 'node:util'
import { expect, type Page } from '@playwright/test'
import { version } from '../compat.ts'
import type { Agent } from './agent.ts'
import { installScript } from './fake-command.ts'
import type { Commands, RemoteSessionInfo } from '../../ui/src/api/api.gen.ts'
import { call as callCommand, type Command } from './api.ts'
import { remoteSession, sshEvents } from './messages.ts'
import type { Outside } from './outside.ts'
import { type Check, checked, either, number, object, parse, present, record, string } from './shape.ts'

export const ORX = present(process.env.ORX_E2E_BINARY, 'ORX_E2E_BINARY')
export const FAKE_AGENT = path.join(import.meta.dirname, 'fake-agent.ts')
const FAKE_CODEX = path.join(import.meta.dirname, 'fake-codex.ts')
const FAKE_CLAUDE = path.join(import.meta.dirname, 'fake-claude.ts')
const FAKE_CURSOR = path.join(import.meta.dirname, 'fake-cursor.ts')
const FAKE_OPENCODE = path.join(import.meta.dirname, 'fake-opencode.ts')
const FAKE_SSH = path.join(import.meta.dirname, 'fake-ssh.ts')
export const SPEEDUP = 20

type Peer = {
  reports?: string
  protocol?: number
  runningAs?: { version: string; build: string; protocol: number }
  script?: string
  binary?: string
}

export function sshLog(home: string) {
  const log = path.join(home, 'ssh.log')
  const lines = existsSync(log) ? readFileSync(log, 'utf8').trim().split('\n').filter(Boolean) : []
  const events = <T>(name: string, check: Check<T>) => lines.filter((line) => parse(sshEvents.any, line).event === name).map((line) => parse(check, line))
  return {
    channels: events('channel', sshEvents.channel),
    connections: events('connection', sshEvents.any),
    prompts: events('asked', sshEvents.any),
  }
}

export type Orx = Awaited<ReturnType<typeof startOrx>>
export type Project = { id: string; open: (page: Page) => Promise<void> }

export function chatGptLogin(name: string) {
  const claims = Buffer.from(JSON.stringify({ email: `${name}@example.com` })).toString('base64url')
  return JSON.stringify({ auth_mode: 'chatgpt', tokens: { id_token: `fake.${claims}.fake`, refresh_token: `fake-refresh-${name}` } })
}

function copyBuild(from: string, to: string) {
  mkdirSync(to, { recursive: true })
  for (const name of ['orx', 'orx-host']) {
    const file = path.join(path.dirname(from), name)
    if (name === 'orx' || existsSync(file)) copyFileSync(file, path.join(to, name), constants.COPYFILE_FICLONE)
  }
  return path.join(to, 'orx')
}

export const updateReady = (config: string) =>
  writeFileSync(path.join(config, 'update-check-unknown.json'), JSON.stringify({ checked_at: 0, latest: '999.0.0', installed_version: '999.0.0', installed_tag: 'v999.0.0' }))

export async function updateApplied(page: Page, from: string) {
  await expect(page.getByRole('alertdialog', { name: 'Updating OpenResearch' })).toBeHidden({ timeout: 60_000 })
  const unchanged = page.getByRole('alertdialog', { name: 'Update not installed' })
  if (from === version) await unchanged.getByRole('button', { name: 'Close' }).click()
  await expect(unchanged).toBeHidden()
  await page.getByRole('button', { name: 'New Chat' }).click()
}

async function callApi(url: string, route: string, body?: object, method = body ? 'POST' : 'GET'): Promise<unknown> {
  const response = await fetch(`${url}${route}`, {
    method,
    headers: { 'content-type': 'application/json', origin: new URL(url).origin },
    body: body && JSON.stringify(body),
  })
  if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
  return response.json()
}

type NativeHarness = 'codex' | 'claude-code' | 'cursor' | 'antigravity' | 'opencode'

export async function onboard(url: string, native?: NativeHarness) {
  const agent = { name: 'E2E Agent', executable: process.execPath, arguments: [FAKE_AGENT] }
  const harness = native ?? (await callCommand(url, 'harnesses.acp.create', null, agent)).id
  let model: string | null | undefined
  await expect
    .poll(
      async () => {
        const { harnesses } = await callCommand(url, 'harnesses.list', null)
        model = harnesses.find((h) => h.id === harness)?.defaultModel
        return model
      },
      { message: `${harness} reports its default model`, timeout: 30_000 },
    )
    .toBeTruthy()
  await callApi(url, '/api/onboarding/complete', { harness, model })
  await callApi(url, '/api/settings/ui-state', { tourCompleted: true, keepResearching: false })
}

export async function freePort(): Promise<number> {
  const first = 20_000 + Number(process.env.TEST_PARALLEL_INDEX) * 1_000
  const port = randomInt(first, first + 1_000)
  const server = createServer().listen(port, '127.0.0.1')
  try {
    await once(server, 'listening')
  } catch (error) {
    if (error instanceof Error && 'code' in error && error.code === 'EADDRINUSE') return freePort()
    throw error
  }

  await new Promise((resolve) => server.close(resolve))
  return port
}

export async function startOrx({ agent, outside, claude, codex, cursor, antigravity, opencode, env: extra = {}, binary: build = ORX, ownBuild, appWindow, prewarm, seed }: { agent: Agent; outside: Outside; claude?: boolean; codex?: boolean; cursor?: boolean; antigravity?: boolean; opencode?: boolean; env?: Record<string, string>; binary?: string; ownBuild?: boolean; appWindow?: boolean; prewarm?: boolean; seed?: (root: string) => void }) {
  // Short and outside the checkout: orx keeps Unix sockets under its data directory.
  const root = realpathSync(mkdtempSync('/tmp/orx-e2e-'))
  const home = path.join(root, 'home')
  mkdirSync(path.join(home, 'projects'), { recursive: true })
  mkdirSync(path.join(root, 'tmp'))
  writeFileSync(path.join(home, '.gitconfig'), '[user]\n\tname = E2E Researcher\n\temail = e2e@example.com\n')
  const bin = path.join(root, 'bin')
  mkdirSync(bin)
  for (const [name, version, status] of [['claude', '2.1.0 (Claude Code)', '{"loggedIn":false}'], ['gh', 'gh version 2.80.0']]) {
    const auth = status ? `[ "$1" = auth ] && echo '${status}'\n` : ''
    writeFileSync(path.join(bin, name), `#!/bin/sh\n[ "$1" = --version ] && echo "${version}" && exit 0\n${auth}exit 1\n`, { mode: 0o755 })
  }
  if (claude) {
    writeFileSync(path.join(bin, 'claude'), `#!/bin/sh\n[ "$1" = --version ] && echo "2.1.250 (Claude Code)" && exit 0\nexec '${process.execPath}' '${FAKE_CLAUDE}' "$@"\n`, { mode: 0o755 })
  }
  if (cursor) {
    const probes = `case "$1" in\n  --version) echo 2026.01.09-e2e ;;\n  status) echo '{"isAuthenticated":true}' ;;\n  about) echo '{"userEmail":"e2e@example.com"}' ;;\n  models) echo 'cursor-e2e - Cursor E2E (current, default)' ;;\n  *) exec '${process.execPath}' '${FAKE_CURSOR}' "$@" ;;\nesac\n`
    writeFileSync(path.join(bin, 'cursor-agent'), `#!/bin/sh\n${probes}`, { mode: 0o755 })
  }
  if (antigravity) {
    const resets = (hours: number) => new Date(Date.now() + hours * 3_600_000).toISOString()
    const gemini = [{ window: 'weekly', remaining_fraction: 0.57, reset_time: resets(96) }, { window: '5h', remaining_fraction: 0.93, reset_time: resets(3) }]
    const others = [{ window: 'weekly', remaining_fraction: 1 }, { window: '5h', remaining_fraction: 1 }]
    const quota = JSON.stringify({ status: 'SUCCESS', command: { name: 'usage', data: { groups: [{ name: 'Gemini Models', buckets: gemini }, { name: 'Claude and GPT models', buckets: others }] } } })
    const models = `gemini-4-neon-2 Gemini Neon 2
gemini-4-neon-medium Gemini Neon (Medium)
gemini-4-neon-high Gemini Neon (High)
gemini-pro-orchestrator-neon Orchestrator (Neon)
gemini-pro-orchestrator Orchestrator (Carbon)`
    const usage = `[ -f "$HOME/agy-usage.sh" ] && . "$HOME/agy-usage.sh"; echo '${quota}'`
    const probes = `case "$1" in\n  --version) echo 1.0.0-e2e ;;\n  models) echo '${models}' ;;\n  usage) ${usage} ;;\n  acp) shift; exec '${process.execPath}' '${FAKE_AGENT}' "$@" ;;\n  *) exit 1 ;;\nesac\n`
    writeFileSync(path.join(bin, 'agy'), `#!/bin/sh\n${probes}`, { mode: 0o755 })
  }
  if (opencode) {
    const probes = `case "$1" in\n  --version) echo 2.0.6 ;;\n  serve) exec '${process.execPath}' --no-warnings '${FAKE_OPENCODE}' "$@" ;;\n  *) exit 1 ;;\nesac\n`
    writeFileSync(path.join(bin, 'opencode'), `#!/bin/sh\n${probes}`, { mode: 0o755 })
  }
  if (codex) {
    const serve = `[ "$1" = app-server ] && exec '${process.execPath}' '${FAKE_CODEX}' "$@"\n`
    const login = `[ "$1" = login ] && [ "$2" = --with-api-key ] && printf '{"OPENAI_API_KEY":"%s"}' "$(cat)" > "$CODEX_HOME/auth.json" && exit 0\n`
    const signIn = `[ "$1" = login ] && printf '%s' '${chatGptLogin('orx')}' > "$CODEX_HOME/auth.json" && exit 0\n`
    writeFileSync(path.join(bin, 'codex'), `#!/bin/sh\n[ "$1" = --version ] && echo "codex-cli 0.150.0" && exit 0\n${serve}${login}${signIn}exit 1\n`, { mode: 0o755 })
    mkdirSync(path.join(home, '.codex'))
    writeFileSync(path.join(home, '.codex', 'auth.json'), JSON.stringify({ OPENAI_API_KEY: 'sk-e2e' }))
  }
  installScript(path.join(bin, 'uv'), 'exit 0')
  writeFileSync(path.join(bin, 'ssh'), `#!/bin/sh\nexec '${process.execPath}' '${FAKE_SSH}' "$@"\n`, { mode: 0o755 })
  const remotes = path.join(root, 'remotes')
  installScript(path.join(remotes, 'bin', 'uv'), 'exit 0')
  const log = path.join(root, 'orx.log')
  const env = {
    HOME: home,
    XDG_CONFIG_HOME: path.join(home, '.config'),
    XDG_DATA_HOME: path.join(home, '.local', 'share'),
    XDG_CACHE_HOME: path.join(home, '.cache'),
    TMPDIR: path.join(root, 'tmp'),
    PATH: `${bin}:/usr/bin:/bin:/usr/sbin:/sbin`,
    LANG: 'en_US.UTF-8',
    SHELL: '/bin/sh',
    OPENRESEARCH_API_URL: outside.url,
    ...Object.fromEntries(['HTTP_PROXY', 'HTTPS_PROXY', 'ALL_PROXY'].flatMap((name) => [[name, outside.url], [name.toLowerCase(), outside.url]])),
    NO_PROXY: '127.0.0.1,localhost',
    no_proxy: '127.0.0.1,localhost',
    ORX_TEST_SPEEDUP: String(SPEEDUP),
    ...(prewarm ? {} : { ORX_SKIP_DEMO_PREWARM: '1' }),
    ORX_E2E_AGENT: agent.url,
    ORX_E2E_AGENT_LOG: path.join(root, 'agent.log'),
    ORX_E2E_REMOTES: remotes,
    ...extra,
  }

  let binary = ownBuild ? copyBuild(build, path.join(root, 'builds', '0')) : build
  let builds = 0
  let child: ChildProcess | undefined
  let port = 0
  let serves = 0
  const start = async () => {
    if (port === 0) port = await freePort()
    const args = ['up', appWindow ? '--app-window' : '--no-browser', '--port', String(port)]
    const started = spawn(binary, args, { env, stdio: [appWindow ? 'pipe' : 'ignore', 'pipe', 'pipe'] })
    child = started
    const output = createWriteStream(log, { flags: 'a' })
    present(started.stdout, 'orx stdout').pipe(output, { end: false })
    started.once('close', () => output.end())
    const lines = createInterface({ input: present(started.stderr, 'orx stderr') })
    const stderr: string[] = []
    const exited = new Promise<never>((_, reject) =>
      started.once('close', (code, signal) => reject(new Error(`orx up exited (${signal ?? code}) before serving:\n${stderr.join('\n')}`))),
    )
    const serving = new Promise<number>((resolve) =>
      lines.on('line', (line) => {
        output.write(`${line}\n`)
        stderr.push(line)
        const match = /^orx up: dashboard on http:\/\/127\.0\.0\.1:(\d+)$/.exec(line)
        if (!match) return
        serves += 1
        resolve(Number(match[1]))
      }),
    )
    port = await Promise.race([serving, exited])
  }

  const stop = async (signal: NodeJS.Signals = 'SIGTERM') => {
    const running = child
    child = undefined
    if (running?.exitCode !== null) return
    const exited = new Promise((resolve) => running.once('exit', resolve))
    running.kill(signal)
    await exited
  }

  seed?.(root)
  await start()
  const url = `http://127.0.0.1:${port}`

  const call = <K extends Command>(name: K, params: Commands[K]['params'], input?: Commands[K]['input']) => callCommand(url, name, params, input)
  const api = (route: string, body?: object, method?: string) => callApi(url, route, body, method)
  await api('/api/settings/ui-state', { keepResearching: false })

  return {
    url,
    api,
    call,
    root,
    log,
    env,
    binary: () => binary,
    pid: () => child?.pid,
    serves: () => serves,
    config: path.join(env.XDG_CONFIG_HOME, 'openresearch'),
    data: path.join(env.XDG_DATA_HOME, 'openresearch'),
    agentLog: env.ORX_E2E_AGENT_LOG,
    onboard: (prefix = '', { harness }: { harness?: NativeHarness } = {}) => onboard(`${url}${prefix}`, harness),
    async createProject(name: string): Promise<Project> {
      const path = `${home}/projects/${name}`
      const body = { name, path, createFolder: true, requireNewFolder: true, initializeGit: true }
      const { project } = await call('projects.create', null, body)
      return { id: project.id, open: async (page) => { await page.goto(`${url}/projects/${project.id}`) } }
    },
    cli: async (args: string[], executable = binary) => (await promisify(execFile)(executable, args, { env, cwd: home })).stdout,
    stop,
    async close() {
      await stop()
      spawnSync('pkill', ['-f', `${remotes}/`])
      await expect.poll(() => spawnSync('pgrep', ['-f', `${remotes}/`]).status, { message: `remote hosts under ${remotes} exit` }).toBe(1)
    },
    async restart(signal: NodeJS.Signals = 'SIGTERM', { binary: next, env: changed, meanwhile }: { binary?: string; env?: Record<string, string>; meanwhile?: () => unknown } = {}) {
      await stop(signal)
      if (next) binary = next
      Object.assign(env, changed)
      await meanwhile?.()
      await start()
    },
    async connect(host: string, keepMatched = false) {
      await api('/api/remote/hosts', { command: `ssh ${host}`, keepMatched })
      const { id } = await call('remote.createSession', null, { host })
      const base = `/_orx/workspaces/${id}/_orx`
      const status = async () => checked(object({ session: remoteSession }), await api(`${base}/runtime`)).session
      return {
        id,
        status,
        async wait(state: RemoteSessionInfo['status']) {
          await expect.poll(async () => {
            const info = await status()
            return info.status === state ? state : `${info.status}: ${info.error}`
          }, { message: `${host} becomes ${state}`, timeout: 15_000 }).toBe(state)
          return status()
        },
        post: (operation: string, body: object = {}) => api(`${base}/${operation}`, body),
        preview: async () => checked(record(either(string, number)), await api(`${base}/stop-host`)),
      }
    },
    addRemote(alias: string, { reports, protocol, runningAs, script, binary: build = ORX }: Peer = {}) {
      const home = path.join(remotes, alias)
      const bin = path.join(home, '.cargo', 'bin')
      const orx = copyBuild(build, bin)
      if (reports || runningAs || script) {
        const real = path.join(home, '.real', 'orx')
        mkdirSync(path.dirname(real), { recursive: true })
        renameSync(orx, real)
        copyFileSync(path.join(bin, 'orx-host'), path.join(home, '.real', 'orx-host'))
        const answers = [
          '#!/bin/sh',
          `echo "$*" >> "$HOME/calls"`,
          `real='${real}'`,
          script,
          reports && `[ "$*" = '--no-telemetry version --identity' ] && printf 'ORX_VERSION=${reports}\nORX_BUILD_ID=${reports}\nORX_DASHBOARD_PROTOCOL=${protocol ?? 10}\n' && exit 0`,
          reports && `[ "$*" = --version ] && echo 'orx ${reports}' && exit 0`,
          reports && `[ "$*" = '--no-telemetry version --build-id' ] && echo '${reports}' && exit 0`,
          protocol && `[ "$*" = '--no-telemetry version --dashboard-protocol' ] && echo 'ORX_DASHBOARD_PROTOCOL=${protocol}' && exit 0`,
          runningAs && `[ "$2" = restart ] && touch "$HOME/restarted"`,
          runningAs && `if [ ! -f "$HOME/restarted" ] && { [ "$2" = status ] || [ "$2" = ensure ]; }; then
  out=$("$real" "$@") || exit $?
  printf '%s\\n' "$out" | sed -E 's/"version":"[^"]*"/"version":"${runningAs.version}"/;s/"buildId":"[^"]*"/"buildId":"${runningAs.build}"/;s/"dashboardProtocol":[0-9]+/"dashboardProtocol":${runningAs.protocol}/'
  exit
fi`,
          'exec "$real" "$@"',
        ]
        writeFileSync(orx, `${answers.filter(Boolean).join('\n')}\n`, { mode: 0o755 })
      }
      return home
    },
    replaceBuild() {
      if (!ownBuild) throw new Error('replaceBuild needs a server started with ownBuild')
      const next = copyBuild(binary, path.join(root, 'builds', String(++builds)))
      rmSync(path.dirname(binary), { recursive: true })
      return next
    },
  }
}
