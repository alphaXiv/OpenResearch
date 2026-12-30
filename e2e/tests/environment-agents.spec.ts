import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { anything, parse, present, record } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

const FAKE_OPENCODE = [
  'const http = require("node:http")',
  'const fs = require("node:fs")',
  'const { DatabaseSync } = require("node:sqlite")',
  'if (process.argv.includes("--version")) {',
  '  console.log("opencode v2.5.1")',
  '  process.exit(0)',
  '}',
  'if (process.env.OPENCODE_DB) {',
  '  const db = new DatabaseSync(process.env.OPENCODE_DB)',
  '  db.exec("PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS session_v2 (id TEXT, directory TEXT); CREATE TABLE IF NOT EXISTS session_message (id TEXT, session_id TEXT, data TEXT); CREATE TABLE IF NOT EXISTS kv (key TEXT, value TEXT); CREATE TABLE IF NOT EXISTS migration (id TEXT PRIMARY KEY, time_completed INTEGER); INSERT OR IGNORE INTO migration VALUES (\'20260910120000_clear_v1_session_permission\', 1); COMMIT;")',
  '  db.close()',
  '}',
  'const inline = process.env.OPENCODE_CONFIG_CONTENT ? JSON.parse(process.env.OPENCODE_CONFIG_CONTENT) : {}',
  'const configured = { ...(inline.provider || {}), ...(inline.providers || {}) }',
  'const authPath = (process.env.XDG_DATA_HOME || "") + "/opencode/auth.json"',
  'const auth = fs.existsSync(authPath) ? JSON.parse(fs.readFileSync(authPath, "utf8")) : {}',
  'const integrations = []',
  'const models = [{ providerID: "opencode", id: "free-e2e", name: "Free E2E", enabled: true, cost: [{ input: 0, output: 0 }] }]',
  'const addIntegration = (id, name, connections) => integrations.push({ id, name, methods: [{ type: "key" }], connections })',
  'const openaiConns = []',
  'if (process.env.OPENAI_API_KEY) openaiConns.push({ type: "env", name: "OPENAI_API_KEY" })',
  'if (configured.openai) openaiConns.push({ type: "credential", id: "cred_openai" })',
  'addIntegration("openai", "OpenAI", openaiConns)',
  'if (openaiConns.length) models.push({ providerID: "openai", id: "gpt-e2e", name: "GPT E2E", enabled: true })',
  'const hfConns = []',
  'if (process.env.HF_TOKEN) hfConns.push({ type: "env", name: "HF_TOKEN" })',
  'if (configured.huggingface) hfConns.push({ type: "credential", id: "cred_hf" })',
  'addIntegration("huggingface", "Hugging Face", hfConns)',
  'if (hfConns.length) models.push({ providerID: "huggingface", id: "hf-e2e", name: "HF E2E", enabled: true })',
  'if (auth.mistral) {',
  '  addIntegration("mistral", "Mistral", [{ type: "credential", id: "cred_mistral" }])',
  '  models.push({ providerID: "mistral", id: "mistral-e2e", name: "Mistral E2E", enabled: true })',
  '}',
  'for (const [id, entry] of Object.entries(configured)) {',
  '  if (entry && entry.canonical === "openai") {',
  '    models.push({ providerID: id, id: "gpt-e2e", name: "GPT E2E", enabled: true })',
  '  }',
  '}',
  'const server = http.createServer((req, res) => {',
  '  res.setHeader("content-type", "application/json")',
  '  if (req.url === "/api/info") return res.end(JSON.stringify({ version: "2.5.1" }))',
  '  if (req.url === "/api/experimental/migration/v1") return res.end(JSON.stringify({ status: "completed" }))',
  '  if (req.url === "/api/plugin") return res.end(JSON.stringify({ data: [{ id: "models" }] }))',
  '  if (req.url === "/api/integration") return res.end(JSON.stringify({ data: integrations }))',
  '  if (req.url === "/api/model") return res.end(JSON.stringify({ data: models }))',
  '  res.statusCode = 404',
  '  res.end("{}")',
  '})',
  'server.listen(0, "127.0.0.1", () => {',
  '  const { port } = server.address()',
  '  process.stdout.write(JSON.stringify({ url: `http://127.0.0.1:${port}` }) + "\\n")',
  '})',
  'process.stdin.resume()',
  'process.stdin.on("end", () => process.exit(0))',
].join('\n')

test('Environment API keys do not alter Claude Code auth or leak into Claude while other vars still reach commands', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ claude: true })
  await orx.onboard('', { harness: 'claude-code' })
  const project = await orx.createProject('env-claude')

  await page.goto(orx.url)
  await page.getByRole('button', { name: 'Settings' }).click()
  await page.getByRole('tab', { name: 'Environment' }).click()
  await page.getByRole('button', { name: 'Add variable' }).click()
  await page.getByRole('textbox', { name: 'New variable key' }).fill('ANTHROPIC_API_KEY')
  await page.getByRole('textbox', { name: 'New variable value' }).fill('sk-ant-env-only')
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.getByRole('button', { name: /Add .*ANTHROPIC_API_KEY.* as Research Agent/ })).toBeVisible()

  await page.getByRole('button', { name: 'Add variable' }).click()
  await page.getByRole('textbox', { name: 'New variable key' }).fill('RESEARCH_FLAG')
  await page.getByRole('textbox', { name: 'New variable value' }).fill('from-env')
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.getByRole('button', { name: /Delete .*RESEARCH_FLAG/ })).toBeVisible()
  await expect(page.getByRole('button', { name: /Add .*RESEARCH_FLAG.* as Research Agent/ })).toHaveCount(0)

  await page.getByRole('tab', { name: 'Agents' }).click()
  await page.getByRole('button', { name: 'Refresh' }).first().click()
  await expect(page.getByRole('button', { name: /^Claude Code\b/ })).toBeVisible()
  await expect(page.getByRole('switch', { name: 'Use Anthropic' })).toHaveCount(0)

  for (const [key, value] of [['CLAUDE_CODE_OAUTH_TOKEN', 'oauth-env-only'], ['DISABLE_AUTOUPDATER', '0']]) {
    const saved = await page.request.post(`${orx.url}/api/settings/env`, { data: { key, value }, headers: { origin: orx.url } })
    expect(saved.ok()).toBe(true)
  }

  await page.goto(`${orx.url}/projects/${project.id}/tasks/new`)
  agent.script('Check environment variables.', [
    { run: 'printf "flag=%s;key=[%s];oauth=[%s];updater=%s" "$RESEARCH_FLAG" "$ANTHROPIC_API_KEY" "$CLAUDE_CODE_OAUTH_TOKEN" "$DISABLE_AUTOUPDATER"' },
    { say: 'Checked.' },
  ])
  await send(page, 'Check environment variables.')
  await expect(page.getByText('Checked.')).toBeVisible()
  const sessionId = /\/tasks\/([^/?#]+)/.exec(page.url())?.[1]
  expect(sessionId).toBeTruthy()
  const stored = JSON.stringify(await (await page.request.get(`${orx.url}/api/chat/sessions/${sessionId}/messages`)).json())
  expect(stored).toContain('flag=from-env;key=[];oauth=[];updater=1')
  expect(stored).not.toContain('sk-ant-env-only')
  expect(stored).not.toContain('oauth-env-only')
})

test('OpenCode ignores env-only providers and Environment adds a known key to OpenCode or Codex as an independent Research Agent', async ({ page, launchOrx }) => {
  const orx = await launchOrx({
    claude: true,
    codex: true,
    env: { OPENAI_API_KEY: 'sk-host-shell-only' },
    seed: (root) => {
      const script = path.join(root, 'fake-opencode.cjs')
      writeFileSync(script, FAKE_OPENCODE)
      writeFileSync(path.join(root, 'bin', 'opencode'), `#!/bin/sh\nexec '${process.execPath}' '${script}' "$@"\n`, { mode: 0o755 })
      const opencodeData = path.join(root, 'home', '.local', 'share', 'opencode')
      mkdirSync(opencodeData, { recursive: true })
      writeFileSync(path.join(opencodeData, 'auth.json'), JSON.stringify({ mistral: { type: 'api', key: 'sk-user-mistral' } }))
    },
  })
  await orx.onboard('', { harness: 'claude-code' })

  await page.goto(orx.url)
  await page.getByRole('button', { name: 'Settings' }).click()
  await page.getByRole('tab', { name: 'Environment' }).click()
  await page.getByRole('textbox', { name: /Value for .*HF_TOKEN/ }).fill('hf_env_secret_1234')
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.getByRole('button', { name: /Add .*HF_TOKEN.* as Research Agent/ })).toBeVisible()

  await page.getByRole('button', { name: 'Add variable' }).click()
  await page.getByRole('textbox', { name: 'New variable key' }).fill('OPENAI_API_KEY')
  await page.getByRole('textbox', { name: 'New variable value' }).fill('sk-env-openai-9999')
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.getByRole('button', { name: /Add .*OPENAI_API_KEY.* as Research Agent/ })).toBeVisible()

  await page.getByRole('tab', { name: 'Agents' }).click()
  await expect(page.getByRole('switch', { name: 'Use Mistral' })).toBeVisible()
  await expect(page.getByRole('switch', { name: 'Use OpenAI', exact: true })).toHaveCount(0)
  await expect(page.getByRole('switch', { name: 'Use Hugging Face', exact: true })).toHaveCount(0)
  const listed = await orx.call('harnesses.list', null)
  const opencode = present(listed.harnesses.find((h) => h.id === 'opencode' && !h.profile), 'OpenCode')
  expect(opencode.models.map((model) => model.id).filter((id) => /^(openai|huggingface)\//.test(id))).toEqual([])

  await page.getByRole('tab', { name: 'Environment' }).click()
  const addOpenAI = page.getByRole('button', { name: /Add .*OPENAI_API_KEY.* as Research Agent/ })
  const dialog = page.getByRole('dialog')
  const runIn = async (agent: RegExp) => {
    await addOpenAI.click()
    await expect(dialog.getByText('Which agent should use this key?')).toBeVisible()
    await dialog.getByRole('button', { name: agent }).click()
    await expect(page.getByRole('dialog', { name: 'Name this agent' })).toBeVisible()
  }

  await runIn(/^OpenCode/)
  await expect(dialog.getByRole('textbox', { name: 'Name' })).toHaveValue('OpenAI')
  await expect(dialog.getByText('GPT E2E')).toBeVisible()
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await expect(dialog).toBeHidden()

  const providersFile = path.join(orx.config, 'opencode-providers.json')
  expect(JSON.parse(readFileSync(providersFile, 'utf8'))).toEqual({})

  await runIn(/^OpenCode/)
  await dialog.getByRole('textbox', { name: 'Name' }).fill('Lab OpenAI')
  await dialog.getByRole('button', { name: 'Add Lab OpenAI' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByText(/Added .*Lab OpenAI.* to Agents\./)).toBeVisible()

  await runIn(/^OpenAI Codex/)
  await dialog.getByRole('button', { name: 'Add OpenAI Codex 2' }).click()
  await expect(dialog).toBeHidden()
  await expect(page.getByText(/Added .*OpenAI Codex 2.* to Agents\./)).toBeVisible()

  await page.getByRole('button', { name: /Delete .*OPENAI_API_KEY/ }).click()
  await expect(addOpenAI).toHaveCount(0)

  await page.getByRole('tab', { name: 'Agents' }).click()
  await expect(page.getByRole('switch', { name: 'Use Lab OpenAI' })).toBeVisible()
  const savedProviders = parse(record(anything), readFileSync(providersFile, 'utf8'))
  expect(savedProviders.openai).toMatchObject({ name: 'Lab OpenAI', kind: 'key', key: 'sk-env-openai-9999' })
  const { harnesses } = await orx.call('harnesses.list', null)
  const codex = present(harnesses.find((h) => h.profile?.name === 'OpenAI Codex 2'), 'the added agent')
  expect(codex.authMethod).toBe('apiKey')
  const auth = readFileSync(path.join(orx.data, 'agents', 'profiles', present(codex.profile, 'its profile').id, 'auth.json'), 'utf8')
  expect(JSON.parse(auth)).toEqual({ OPENAI_API_KEY: 'sk-env-openai-9999' })
})
