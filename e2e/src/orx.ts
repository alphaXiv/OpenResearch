import { spawn, spawnSync, type ChildProcess } from 'node:child_process'
import { copyFileSync, createWriteStream, mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { createServer, type AddressInfo } from 'node:net'
import { createInterface } from 'node:readline'
import { expect, type Page } from '@playwright/test'
import type { Agent } from './agent.ts'
import type { Outside } from './outside.ts'

const ORX = process.env.ORX_E2E_BINARY!
export const FAKE_AGENT = path.join(import.meta.dirname, 'fake-agent.ts')
const FAKE_CODEX = path.join(import.meta.dirname, 'fake-codex.ts')
const FAKE_CLAUDE = path.join(import.meta.dirname, 'fake-claude.ts')
const FAKE_CURSOR = path.join(import.meta.dirname, 'fake-cursor.ts')
const FAKE_OPENCODE = path.join(import.meta.dirname, 'fake-opencode.ts')
const FAKE_SSH = path.join(import.meta.dirname, 'fake-ssh.ts')
export const SPEEDUP = 20

export type Orx = Awaited<ReturnType<typeof startOrx>>
export type Project = { id: string; open: (page: Page) => Promise<void> }

export function chatGptLogin(name: string) {
  const claims = Buffer.from(JSON.stringify({ email: `${name}@example.com` })).toString('base64url')
  return JSON.stringify({ auth_mode: 'chatgpt', tokens: { id_token: `fake.${claims}.fake`, refresh_token: `fake-refresh-${name}` } })
}

function copyBuild(from: string, to: string) {
  mkdirSync(to, { recursive: true })
  for (const name of ['orx', 'orx-host']) copyFileSync(path.join(path.dirname(from), name), path.join(to, name))
  return path.join(to, 'orx')
}

async function freePort() {
  const server = createServer()
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const { port } = server.address() as AddressInfo
  await new Promise((resolve) => server.close(resolve))
  return port
}

export async function startOrx({ agent, outside, claude, codex, cursor, antigravity, opencode, env: extra = {}, ownBuild, appWindow, prewarm, seed }: { agent: Agent; outside: Outside; claude?: boolean; codex?: boolean; cursor?: boolean; antigravity?: boolean; opencode?: boolean; env?: Record<string, string>; ownBuild?: boolean; appWindow?: boolean; prewarm?: boolean; seed?: (root: string) => void }) {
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
    const usage = `[ -f "$HOME/agy-usage.sh" ] && . "$HOME/agy-usage.sh"; echo '${quota}'`
    const probes = `case "$1" in\n  --version) echo 1.0.0-e2e ;;\n  models) echo 'agy-e2e Antigravity E2E' ;;\n  usage) ${usage} ;;\n  acp) shift; exec '${process.execPath}' '${FAKE_AGENT}' "$@" ;;\n  *) exit 1 ;;\nesac\n`
    writeFileSync(path.join(bin, 'agy'), `#!/bin/sh\n${probes}`, { mode: 0o755 })
  }
  if (opencode) {
    const probes = `case "$1" in\n  --version) echo 2.0.6 ;;\n  serve) exec '${process.execPath}' --no-warnings '${FAKE_OPENCODE}' "$@" ;;\n  *) exit 1 ;;\nesac\n`
    writeFileSync(path.join(bin, 'opencode'), `#!/bin/sh\n${probes}`, { mode: 0o755 })
  }
  if (codex) {
    const serve = `[ "$1" = app-server ] && exec '${process.execPath}' '${FAKE_CODEX}' "$@"\n`
    const login = `[ "$1" = login ] && [ "$2" = --with-api-key ] && printf '{"OPENAI_API_KEY":"%s"}' "$(cat)" > "$CODEX_HOME/auth.json" && exit 0\n`
    const signIn = `[ "$1" = login ] && rm -f "$CODEX_HOME/auth.json" && printf '%s' '${chatGptLogin('orx')}' > "$CODEX_HOME/auth.json" && exit 0\n`
    writeFileSync(path.join(bin, 'codex'), `#!/bin/sh\n[ "$1" = --version ] && echo "codex-cli 0.150.0" && exit 0\n${serve}${login}${signIn}exit 1\n`, { mode: 0o755 })
    mkdirSync(path.join(home, '.codex'))
    writeFileSync(path.join(home, '.codex', 'auth.json'), JSON.stringify({ OPENAI_API_KEY: 'sk-e2e' }))
  }
  writeFileSync(path.join(bin, 'ssh'), `#!/bin/sh\nexec '${process.execPath}' '${FAKE_SSH}' "$@"\n`, { mode: 0o755 })
  const remotes = path.join(root, 'remotes')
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

  let binary = ownBuild ? copyBuild(ORX, path.join(root, 'builds', '0')) : ORX
  let builds = 0
  let child: ChildProcess | undefined
  let port = 0
  let serves = 0
  const start = async () => {
    if (appWindow && port === 0) port = await freePort()
    const args = appWindow ? ['up', '--app-window', '--port', String(port)] : ['up', '--no-browser', '--port', String(port)]
    const started = spawn(binary, args, { env, stdio: [appWindow ? 'pipe' : 'ignore', 'pipe', 'pipe'] })
    child = started
    const output = createWriteStream(log, { flags: 'a' })
    started.stdout!.pipe(output)
    const lines = createInterface({ input: started.stderr! })
    const exited = new Promise<never>((_, reject) =>
      started.once('exit', (code, signal) => reject(new Error(`orx up exited (${signal ?? code}) before serving; see ${log}`))),
    )
    const serving = new Promise<number>((resolve) =>
      lines.on('line', (line) => {
        output.write(`${line}\n`)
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
    if (!running || running.exitCode !== null) return
    const exited = new Promise((resolve) => running.once('exit', resolve))
    running.kill(signal)
    await exited
  }

  seed?.(root)
  await start()
  const url = `http://127.0.0.1:${port}`

  const api = async <T = unknown>(route: string, body?: object): Promise<T> => {
    const response = await fetch(`${url}${route}`, {
      method: body ? 'POST' : 'GET',
      headers: { 'content-type': 'application/json', origin: url },
      body: body && JSON.stringify(body),
    })
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
    return (await response.json()) as T
  }
  await api('/api/settings/ui-state', { keepResearching: false })

  return {
    url,
    root,
    log,
    pid: () => child?.pid,
    serves: () => serves,
    config: path.join(env.XDG_CONFIG_HOME, 'openresearch'),
    data: path.join(env.XDG_DATA_HOME, 'openresearch'),
    agentLog: env.ORX_E2E_AGENT_LOG,
    async onboard(prefix = '', { harness: native }: { harness?: 'codex' | 'claude-code' | 'cursor' | 'antigravity' | 'opencode' } = {}) {
      const agent = { name: 'E2E Agent', executable: process.execPath, arguments: [FAKE_AGENT] }
      const harness = native ?? (await api<{ id: string }>(`${prefix}/api/harnesses/acp`, agent)).id
      let model: string | undefined
      await expect
        .poll(
          async () => {
            const { harnesses } = await api<{ harnesses: { id: string; defaultModel?: string }[] }>(`${prefix}/api/harnesses`)
            model = harnesses.find((h) => h.id === harness)?.defaultModel
            return model
          },
          { message: `${harness} reports its default model`, timeout: 30_000 },
        )
        .toBeTruthy()
      await api(`${prefix}/api/onboarding/complete`, { harness, model })
      await api(`${prefix}/api/settings/ui-state`, { tourCompleted: true, keepResearching: false })
    },
    async createProject(name: string): Promise<Project> {
      const path = `${home}/projects/${name}`
      const body = { name, path, createFolder: true, requireNewFolder: true, initializeGit: true }
      const { project } = await api<{ project: { id: string } }>('/api/projects', body)
      return { id: project.id, open: async (page) => void (await page.goto(`${url}/projects/${project.id}`)) }
    },
    stop,
    async close() {
      await stop()
      spawnSync('pkill', ['-f', `${remotes}/`])
      await expect.poll(() => spawnSync('pgrep', ['-f', `${remotes}/`]).status, { message: `remote hosts under ${remotes} exit` }).toBe(1)
    },
    async restart(signal: NodeJS.Signals = 'SIGTERM', { binary: next, meanwhile }: { binary?: string; meanwhile?: () => Promise<void> } = {}) {
      await stop(signal)
      if (next) binary = next
      await meanwhile?.()
      await start()
    },
    addRemote(alias: string, { reports, protocol }: { reports?: string; protocol?: number } = {}) {
      const home = path.join(remotes, alias)
      const bin = path.join(home, '.cargo', 'bin')
      const orx = copyBuild(ORX, bin)
      if (reports) {
        const real = path.join(home, '.real', 'orx')
        mkdirSync(path.dirname(real), { recursive: true })
        renameSync(orx, real)
        const protocolAnswer = protocol === undefined ? '' : `[ "$*" = '--no-telemetry version --dashboard-protocol' ] && echo 'ORX_DASHBOARD_PROTOCOL=${protocol}' && exit 0\n`
        const answers = `[ "$*" = --version ] && echo 'orx ${reports}' && exit 0\n[ "$*" = '--no-telemetry version --build-id' ] && echo '${reports}' && exit 0\n${protocolAnswer}`
        writeFileSync(orx, `#!/bin/sh\n${answers}exec '${real}' "$@"\n`, { mode: 0o755 })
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
