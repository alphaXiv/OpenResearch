import { chmodSync, existsSync, mkdirSync, readFileSync, unlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { FAKE_AGENT, type Orx } from '../src/orx.ts'
import { composer, expect, send, test } from '../src/test.ts'

type HarnessEntry = {
  id: string
  installed: boolean
  agentReady: boolean
  authState: string
  catalogPending?: boolean
  defaultModel?: string
  models: { id: string }[]
}

const BUILTIN_MODELS = [
  ['antigravity', 'gemini-4-neon'],
  ['claude-code', 'claude-e2e'],
  ['codex', 'gpt-e2e'],
  ['cursor', 'cursor-e2e'],
  ['opencode', 'ollama/qwen-local'],
] as const

const FAKE_OPENCODE_SERVER = `import { readFileSync } from 'node:fs'
import { createServer } from 'node:http'
import { DatabaseSync } from 'node:sqlite'
if (process.env.OPENCODE_DB && process.env.OPENCODE_DB !== ':memory:') {
  const db = new DatabaseSync(process.env.OPENCODE_DB)
  db.exec(\`
    PRAGMA busy_timeout = 5000;
    BEGIN IMMEDIATE;
    CREATE TABLE IF NOT EXISTS session_v2 (id TEXT PRIMARY KEY, directory TEXT);
    CREATE TABLE IF NOT EXISTS session_message (id TEXT PRIMARY KEY, session_id TEXT, data TEXT);
    CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT);
    CREATE TABLE IF NOT EXISTS migration (id TEXT PRIMARY KEY, time_completed INTEGER);
    INSERT OR IGNORE INTO migration (id, time_completed) VALUES ('20260910120000_clear_v1_session_permission', 1);
    COMMIT;
  \`)
  db.close()
}
const allModels = [
  { providerID: 'ollama', id: 'qwen-local', name: 'Qwen Local', enabled: true },
  { providerID: 'lmstudio', id: 'llama-local', name: 'Llama Local', enabled: true },
]
function currentModels() {
  try {
    const cfg = JSON.parse(readFileSync(process.env.OPENCODE_CONFIG_PATH, 'utf8'))
    const providers = new Set(Object.keys(cfg.provider ?? {}))
    return allModels.filter((m) => providers.has(m.providerID))
  } catch {
    return allModels
  }
}
const server = createServer((req, res) => {
  const pathname = req.url?.split('?')[0] ?? ''
  const routes = {
    '/api/info': { version: '2.1.0' },
    '/api/experimental/migration/v1': { status: 'completed' },
    '/api/plugin': { data: ['local'] },
    '/api/integration': { data: [{ id: 'anthropic', connections: [] }] },
    '/api/model': { data: currentModels() },
  }
  const body = routes[pathname]
  res.writeHead(body ? 200 : 404, { 'content-type': 'application/json' })
  res.end(JSON.stringify(body ?? {}))
})
server.listen(0, '127.0.0.1', () => {
  const { port } = server.address()
  process.stdout.write(JSON.stringify({ url: 'http://127.0.0.1:' + port }) + '\\n')
})
process.on('SIGTERM', () => server.close(() => process.exit(0)))
`

const FAKE_ACP_AUTH_SHIM = `import { createInterface } from 'node:readline'
const failOn = process.argv[2]
createInterface({ input: process.stdin }).on('line', (line) => {
  if (!line.trim()) return
  const msg = JSON.parse(line)
  if (msg.method === failOn) {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, error: { code: -32000, message: 'Authentication required' } }) + '\\n')
    process.exit(0)
  }
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: 1, agentCapabilities: {}, agentInfo: { name: 'E2E ACP', version: '1.0.0' } } }) + '\\n')
  }
})
`

function installProbeControls(root: string) {
  const bin = path.join(root, 'bin')
  const modeFile = path.join(root, 'probe-mode')
  const writeSh = (name: string, body: string) =>
    writeFileSync(path.join(bin, name), `#!/bin/sh\nmode=$(cat '${modeFile}' 2>/dev/null || echo ok)\n${body}\n`, { mode: 0o755 })
  writeFileSync(modeFile, 'ok')

  const opencodeConfigDir = path.join(root, 'home', '.config', 'opencode')
  const opencodeConfigPath = path.join(opencodeConfigDir, 'opencode.json')
  mkdirSync(opencodeConfigDir, { recursive: true })
  writeFileSync(
    opencodeConfigPath,
    JSON.stringify({
      model: 'ollama/qwen-local',
      provider: {
        ollama: { options: { baseURL: 'http://127.0.0.1:11434/v1' } },
        lmstudio: { options: { baseURL: 'http://127.0.0.1:1234/v1' } },
      },
    }),
  )
  const fakeOpenCode = path.join(root, 'fake-opencode.mjs')
  writeFileSync(fakeOpenCode, FAKE_OPENCODE_SERVER)
  writeSh(
    'opencode',
    `[ "$1" = --version ] && echo "2.1.0" && exit 0
if [ "$1" = serve ]; then
  [ "$mode" = transient-fail ] && exit 1
  OPENCODE_CONFIG_PATH='${opencodeConfigPath}' exec '${process.execPath}' '${fakeOpenCode}'
fi
exit 1`,
  )

  const fakeAcpAuth = path.join(root, 'fake-acp-auth.mjs')
  writeFileSync(fakeAcpAuth, FAKE_ACP_AUTH_SHIM)
  writeSh(
    'agy',
    `[ "$1" = --version ] && echo "agy 1.0.0" && exit 0
if [ "$1" = models ]; then
  case "$mode" in
    transient-fail) echo "dial tcp: connection timed out" >&2; exit 1 ;;
    ambiguous-auth) echo "Could not sign in to Google: service unavailable" >&2; exit 1 ;;
    signed-out) echo "Please sign in by running agy" >&2; exit 1 ;;
    updated) printf "gemini-4-neon Gemini 4 Neon\\ngemini-4-pro Gemini 4 Pro\\n"; exit 0 ;;
    *) printf "gemini-4-neon Gemini 4 Neon\\ngemini-4-carbon Gemini 4 Carbon\\n"; exit 0 ;;
  esac
fi
exit 1`,
  )
  writeSh(
    'fake-acp',
    `[ "$mode" = transient-fail ] && exit 1
[ "$mode" = acp-auth-init ] && exec '${process.execPath}' '${fakeAcpAuth}' initialize
[ "$mode" = acp-auth-session ] && exec '${process.execPath}' '${fakeAcpAuth}' session/new
exec '${process.execPath}' '${FAKE_AGENT}' "$@"`,
  )

  for (const [name, guard] of [
    ['claude', `case " $* " in *" auth status "*) [ "$mode" = transient-fail ] && exit 1 ;; *" --input-format stream-json "*) [ "$mode" = models-fail ] && exit 1 ;; esac`],
    ['codex', `[ "$1" = app-server ] && [ "$mode" = transient-fail ] && exit 1`],
    [
      'cursor-agent',
      `[ "$1" = status ] && [ "$mode" = transient-fail ] && exit 1
[ "$1" = status ] && [ "$mode" = ambiguous-auth ] && echo '{"status":"error"}' && exit 0
[ "$1" = status ] && [ "$mode" = signed-out ] && echo '{"status":"unauthenticated"}' && exit 0
[ "$1" = models ] && ([ "$mode" = transient-fail ] || [ "$mode" = ambiguous-auth ]) && exit 1`,
    ],
  ] as const) {
    const orig = path.join(bin, `${name}.real`)
    writeFileSync(orig, readFileSync(path.join(bin, name)), { mode: 0o755 })
    writeSh(name, `${guard}\nexec '${orig}' "$@"`)
  }
}

async function api<T>(orx: Orx, route: string, body?: object, method?: string): Promise<T> {
  const response = await fetch(`${orx.url}${route}`, {
    method: method ?? (body ? 'POST' : 'GET'),
    headers: { 'content-type': 'application/json', origin: orx.url },
    body: body && JSON.stringify(body),
  })
  if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`)
  return (await response.json()) as T
}

const getHarnesses = (orx: Orx, query = '') => api<{ harnesses: HarnessEntry[] }>(orx, `/api/harnesses${query}`).then((r) => r.harnesses)

async function setupCachedHarnesses(orx: Orx, withAcp = true) {
  await expect
    .poll(
      async () => {
        const list = await getHarnesses(orx)
        return BUILTIN_MODELS.every(([id]) => {
          const entry = list.find((h) => h.id === id)
          return entry?.agentReady && !entry.catalogPending && entry.models.length > 0
        })
      },
      { message: 'builtin harnesses finish initial detection', timeout: 30_000 },
    )
    .toBe(true)
  if (!withAcp) return ''
  const { id } = await api<{ id: string }>(orx, '/api/harnesses/acp', {
    name: 'E2E ACP',
    executable: path.join(orx.root, 'bin', 'fake-acp'),
    arguments: [],
  })
  await expect
    .poll(
      async () => {
        const entry = (await getHarnesses(orx)).find((h) => h.id === id)
        return entry?.agentReady && !entry.catalogPending && entry.models.length > 0
      },
      { message: 'ACP harness finishes initial detection', timeout: 30_000 },
    )
    .toBe(true)
  return id
}

function expectModelsKept(harnesses: HarnessEntry[], acpId: string) {
  for (const [id, model] of [...BUILTIN_MODELS, [acpId, 'e2e'] as const]) {
    const entry = harnesses.find((h) => h.id === id)
    expect(entry, `${id} stays ready with cached models`).toMatchObject({ agentReady: true })
    expect(entry?.catalogPending).not.toBe(true)
    expect(entry?.models.map((m) => m.id)).toContain(model)
  }
}

test('transient probe failures keep cached models and composer usable across all harnesses', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true, cursor: true, seed: installProbeControls })
  const acpId = await setupCachedHarnesses(orx)
  await api(orx, '/api/onboarding/complete', { harness: 'antigravity', model: 'gemini-4-neon' })
  await api(orx, '/api/settings/ui-state', { tourCompleted: true })
  const project = await orx.createProject('transient-cache')
  await project.open(page)

  await expect(page.getByRole('button', { name: /Agent and model for this chat: Gemini 4 Neon/ })).toBeVisible()
  expect(existsSync(path.join(orx.data, 'harness-catalog.json'))).toBe(true)

  writeFileSync(path.join(orx.root, 'probe-mode'), 'transient-fail')
  expectModelsKept(await getHarnesses(orx, '?refresh=1'), acpId)

  writeFileSync(path.join(orx.root, 'probe-mode'), 'models-fail')
  const claude = (await getHarnesses(orx, '?refresh=1&harness=claude-code')).find((h) => h.id === 'claude-code')
  expect(claude).toMatchObject({ agentReady: true, authState: 'ready' })
  expect(claude?.models.map((m) => m.id)).toContain('claude-e2e')

  await page.reload()
  await expect(page.getByRole('button', { name: /Agent and model for this chat: Gemini 4 Neon/ })).toBeVisible()
  await expect(page.getByText(/is unavailable/)).toBeHidden()
  await composer(page).click()
  await composer(page).fill('Still able to type and send')
  await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeEnabled()
})

test('restarting orx hydrates cached models from disk even while probes fail', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true, cursor: true, seed: installProbeControls })
  const acpId = await setupCachedHarnesses(orx)
  await api(orx, '/api/onboarding/complete', { harness: 'antigravity', model: 'gemini-4-neon' })
  await api(orx, '/api/settings/ui-state', { tourCompleted: true })
  const project = await orx.createProject('disk-cache-restart')

  writeFileSync(path.join(orx.root, 'probe-mode'), 'transient-fail')
  await orx.restart('SIGTERM')
  expectModelsKept(await getHarnesses(orx), acpId)
  expectModelsKept(await getHarnesses(orx, '?refresh=1'), acpId)

  await project.open(page)
  await expect(page.getByRole('button', { name: /Agent and model for this chat: Gemini 4 Neon/ })).toBeVisible()
  await expect(page.getByText(/is unavailable|Checking…/)).toBeHidden()
  await composer(page).click()
  await composer(page).fill('Ready right after restart')
  await expect(page.getByRole('button', { name: 'Send', exact: true })).toBeEnabled()

  await page.getByRole('button', { name: /Agent and model for this chat: Gemini 4 Neon/ }).click()
  await page.getByRole('textbox', { name: /Search models/i }).fill('Claude E2E')
  await page.getByRole('textbox', { name: /Search models/i }).press('Enter')
  await expect(page.getByRole('button', { name: /Agent and model for this chat: Claude E2E/ })).toBeVisible()
  await composer(page).fill('')
  agent.script('Verify cached Claude turn.', [{ say: 'Cached Claude replied.' }])
  await send(page, 'Verify cached Claude turn.')
  await expect(page.getByText('Cached Claude replied.')).toBeVisible()
})

test('conclusive sign-out, uninstall, and new models update the catalog and disk cache', async ({ launchOrx }) => {
  const orx = await launchOrx({ claude: true, codex: true, cursor: true, seed: installProbeControls })
  const acpId = await setupCachedHarnesses(orx)

  writeFileSync(path.join(orx.root, 'probe-mode'), 'ambiguous-auth')
  const ambiguous = await getHarnesses(orx, '?refresh=1')
  expect(ambiguous.find((h) => h.id === 'antigravity')).toMatchObject({ agentReady: true, authState: 'ready' })
  expect(ambiguous.find((h) => h.id === 'antigravity')?.models.map((m) => m.id)).toContain('gemini-4-neon')
  expect(ambiguous.find((h) => h.id === 'cursor')).toMatchObject({ agentReady: true, authState: 'ready' })
  expect(ambiguous.find((h) => h.id === 'cursor')?.models.map((m) => m.id)).toContain('cursor-e2e')

  const readDisk = () =>
    JSON.parse(readFileSync(path.join(orx.data, 'harness-catalog.json'), 'utf8')) as {
      entries: { id: string; models: { id: string }[] }[]
    }

  for (const mode of ['acp-auth-init', 'acp-auth-session'] as const) {
    writeFileSync(path.join(orx.root, 'probe-mode'), mode)
    const acp = (await getHarnesses(orx, `?refresh=1&harness=${encodeURIComponent(acpId)}`)).find((h) => h.id === acpId)
    expect(acp, `${mode} evicts ACP`).toMatchObject({ agentReady: false, authState: 'needsLogin', models: [] })
    expect(readDisk().entries.map((entry) => entry.id)).not.toContain(acpId)
    writeFileSync(path.join(orx.root, 'probe-mode'), 'ok')
    const restored = (await getHarnesses(orx, `?refresh=1&harness=${encodeURIComponent(acpId)}`)).find((h) => h.id === acpId)
    expect(restored).toMatchObject({ agentReady: true })
  }

  writeFileSync(path.join(orx.root, 'probe-mode'), 'signed-out')
  unlinkSync(path.join(orx.root, 'bin', 'claude'))
  chmodSync(path.join(orx.root, 'bin', 'fake-acp'), 0o644)

  const after = await getHarnesses(orx, '?refresh=1')
  expect(after.find((h) => h.id === 'antigravity')).toMatchObject({ agentReady: false, authState: 'needsLogin', models: [] })
  expect(after.find((h) => h.id === 'cursor')).toMatchObject({ agentReady: false, authState: 'needsLogin', models: [] })
  expect(after.find((h) => h.id === 'claude-code')).toMatchObject({ installed: false, agentReady: false, models: [] })
  expect(after.find((h) => h.id === acpId)).toMatchObject({ agentReady: false, models: [] })

  const diskIds = readDisk().entries.map((entry) => entry.id)
  expect(diskIds).not.toContain('antigravity')
  expect(diskIds).not.toContain('cursor')
  expect(diskIds).not.toContain('claude-code')
  expect(diskIds).not.toContain(acpId)
  expect(diskIds).toContain('codex')
  expect(diskIds).toContain('opencode')

  writeFileSync(path.join(orx.root, 'probe-mode'), 'transient-fail')
  await api(orx, '/api/opencode/found-providers/ollama', undefined, 'DELETE')
  const afterPartial = (await getHarnesses(orx)).find((h) => h.id === 'opencode')
  expect(afterPartial).toMatchObject({ agentReady: true, defaultModel: 'lmstudio/llama-local' })
  expect(afterPartial?.models.map((m) => m.id)).toEqual(['lmstudio/llama-local'])
  expect(readDisk().entries.find((e) => e.id === 'opencode')?.models.map((m) => m.id)).toEqual(['lmstudio/llama-local'])

  writeFileSync(path.join(orx.root, 'probe-mode'), 'ok')
  const afterRefresh = (await getHarnesses(orx, '?refresh=1&harness=opencode')).find((h) => h.id === 'opencode')
  expect(afterRefresh).toMatchObject({ agentReady: true, defaultModel: 'lmstudio/llama-local' })
  expect(afterRefresh?.models.map((m) => m.id)).toEqual(['lmstudio/llama-local'])
  expect(readDisk().entries.find((e) => e.id === 'opencode')?.models.map((m) => m.id)).toEqual(['lmstudio/llama-local'])

  writeFileSync(path.join(orx.root, 'probe-mode'), 'transient-fail')
  await api(orx, '/api/opencode/found-providers/lmstudio', undefined, 'DELETE')
  const afterRemove = await getHarnesses(orx)
  expect(afterRemove.find((h) => h.id === 'opencode')).toMatchObject({ agentReady: false, models: [] })
  expect(readDisk().entries.map((entry) => entry.id)).not.toContain('opencode')

  writeFileSync(path.join(orx.root, 'probe-mode'), 'updated')
  const agy = (await getHarnesses(orx, '?refresh=1&harness=antigravity')).find((h) => h.id === 'antigravity')
  expect(agy).toMatchObject({ agentReady: true, authState: 'ready' })
  expect(agy?.models.map((m) => m.id)).toEqual(['gemini-4-neon', 'gemini-4-pro'])
  expect(readDisk().entries.find((e) => e.id === 'antigravity')?.models.map((m) => m.id)).toEqual([
    'gemini-4-neon',
    'gemini-4-pro',
  ])
})
