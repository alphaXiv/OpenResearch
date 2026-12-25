import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmdirSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { request } from 'node:http'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { DatabaseSync } from 'node:sqlite'
import type { Locator, Page, WebSocketRoute } from '@playwright/test'
import type { ClientFrame } from '../../ui/src/api.gen.ts'
import type { LinkShape } from '../src/fake-ssh.ts'
import { remotePid, watchMachineRequests } from '../src/machines.ts'
import { freePort, sshLog, type Orx } from '../src/orx.ts'
import { chatState, composer, expect, send, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

async function addRemote(page: Page, host: string) {
  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: 'Connect to remote' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('combobox', { name: 'Host or ssh command' }).fill(host)
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await expect(dialog.getByRole('checkbox', { name: /Keep this machine on the same version as this computer/ })).toBeChecked()
  await dialog.getByRole('button', { name: 'Connect', exact: true }).click()
  return dialog
}

const signInTerminal = (scope: Page | Locator) => scope.getByRole('group', { name: /^SSH connection terminal for/ })
const agentsStep = (dialog: Locator) => dialog.getByRole('heading', { name: /^Set up agents on / })

async function answer(scope: Page | Locator, text: string, prompt = 'Password:') {
  const terminal = signInTerminal(scope)
  await expect(terminal).toContainText(prompt, { timeout: 30_000 })
  await terminal.locator('.xterm-helper-textarea').focus()
  await terminal.page().keyboard.type(text)
  await terminal.page().keyboard.press('Enter')
}

function asksForPassword(orx: Orx, host: string, faults: object = {}) {
  const home = orx.addRemote(host)
  changeLogin(home, faults)
  return home
}

function changeLogin(home: string, faults: object) {
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Password:', ...faults }))
}

function writeSshConfig(orx: Orx, text: string) {
  const directory = path.join(orx.root, 'home', '.ssh')
  mkdirSync(directory, { recursive: true })
  const config = path.join(directory, 'config')
  writeFileSync(config, text)
  return config
}

function countTerminals(page: Page) {
  const opened: string[] = []
  page.on('websocket', (socket) => {
    if (socket.url().includes('/_orx/ssh/connect')) opened.push(socket.url())
  })
  return opened
}

const remoteSession = async (page: Page, orx: Orx) => (await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()).sessions[0]

function configureLink(home: string, shape: LinkShape) {
  const link = path.join(home, 'tunnel-link.json')
  writeFileSync(`${link}.tmp`, JSON.stringify(shape))
  renameSync(`${link}.tmp`, link)
}

function probes(home: string) {
  return statSync(path.join(home, 'session-probes'), { throwIfNoEntry: false })?.size ?? 0
}

const remoteEnv = (home: string) => ({
  HOME: home,
  XDG_CONFIG_HOME: path.join(home, '.config'),
  XDG_DATA_HOME: path.join(home, '.local', 'share'),
  XDG_CACHE_HOME: path.join(home, '.cache'),
  TMPDIR: path.join(home, 'tmp'),
  PATH: '/usr/bin:/bin:/usr/sbin:/sbin',
  LANG: 'en_US.UTF-8',
  ORX_SKIP_DEMO_PREWARM: '1',
  ORX_TEST_SPEEDUP: '20',
})

async function startApp(home: string, binary: string, extra: Record<string, string> = {}) {
  const env = { ...remoteEnv(home), ...extra }
  mkdirSync(env.TMPDIR, { recursive: true })
  const url = `http://127.0.0.1:${await freePort()}`
  const child = spawn(binary, ['up', '--app-window', '--port', new URL(url).port], { env, stdio: ['pipe', 'pipe', 'pipe'] })
  const exited = new Promise<void>((resolve) => child.once('exit', () => resolve()))
  await new Promise<void>((resolve, reject) => {
    const lines = createInterface({ input: child.stderr! })
    child.once('exit', (code, signal) => reject(new Error(`app server exited (${signal ?? code})`)))
    lines.on('line', (line) => {
      if (line.includes(url)) resolve()
    })
  })
  const stop = async () => {
    if (child.exitCode === null) child.kill('SIGTERM')
    await exited
  }
  return { url, exited, stop }
}

async function openRemoteDashboard(orx: Orx, host: string) {
  const child = spawn(process.env.ORX_E2E_BINARY!, ['up', '--remote', host, '--no-browser', '--port', String(await freePort())], { env: orx.env, stdio: ['ignore', 'ignore', 'pipe'] })
  const dashboard = await new Promise<string>((resolve, reject) => {
    let said = ''
    createInterface({ input: child.stderr }).on('line', (line) => {
      said += `${line}\n`
      const url = /^orx up --remote: dashboard on (\S+)$/.exec(line)?.[1]
      if (url) resolve(url)
    })
    child.once('exit', () => reject(new Error(said)))
  })
  return { child, dashboard }
}

function dropConnection(orx: Orx, home: string) {
  const config = writeSshConfig(orx, 'HalfTyped yes\n')
  process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')
  return () => writeFileSync(config, '')
}

async function createRemoteChat(page: Page, orx: Orx, remoteHome: string) {
  const sessionsResponse = await page.request.get(`${orx.url}/api/remote/sessions`)
  await expect(sessionsResponse).toBeOK()
  const { sessions: [remote] } = await sessionsResponse.json()
  const prefix = `/_orx/workspaces/${remote.id}`
  const remoteApi = `${orx.url}${prefix}/api`
  const headers = { origin: orx.url }
  await orx.onboard(prefix)
  const projectResponse = await page.request.post(`${remoteApi}/projects`, {
    headers,
    data: { name: 'Cluster Training', path: path.join(remoteHome, 'training'), createFolder: true, requireNewFolder: true, initializeGit: true },
  })
  await expect(projectResponse).toBeOK()
  const { project } = await projectResponse.json()
  const chatResponse = await page.request.post(`${remoteApi}/chat/sessions`, { headers, data: { projectId: project.id } })
  await expect(chatResponse).toBeOK()
  const { session } = await chatResponse.json()
  const chat = `${remoteApi}/chat/sessions/${session.id}`
  const rename = (title: string) => page.request.patch(chat, { headers, data: { title } })
  return { remote, project, session, headers, rename, chat, workspace: `${orx.url}${prefix}` }
}

async function openRemoteChat(page: Page, orx: Orx, host: string, password?: string) {
  await orx.onboard()
  const local = await orx.createProject('Local')
  const home = password ? asksForPassword(orx, host) : orx.addRemote(host)
  await local.open(page)
  const dialog = await addRemote(page, host)
  if (password) await answer(dialog, password)
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  const { workspace, project, chat, rename } = await createRemoteChat(page, orx, home)
  await expect(await rename('Check remote delivery')).toBeOK()
  await page.getByRole('button', { name: /^Check remote delivery/ }).click()
  await expect(composer(page)).toBeEditable()
  return { home, local, workspace, project, chat }
}

test('a remote is kept on this computer’s build, a newer one connects, and one on a newer protocol asks to update this computer', async ({ page, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('remote')
  orx.addRemote('gpu-box')
  orx.addRemote('next-box', { reports: '99.0.0' })
  const newer = orx.addRemote('new-box', { reports: '99.0.0', protocol: 99 })
  await project.open(page)

  const dialog = await addRemote(page, 'gpu-box')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?gpu-box\W?$/ }), 'the remote host starts on this build and its API answers').toBeVisible({ timeout: 60_000 })
  const settings = JSON.parse(readFileSync(path.join(orx.config, 'settings.json'), 'utf8'))
  expect(settings.matchedRemotes).toEqual(['gpu-box'])
  await dialog.getByRole('button', { name: 'Done' }).click()

  const compatible = await addRemote(page, 'next-box')
  await expect(compatible.getByRole('heading', { name: /^Set up agents on \W?next-box\W?$/ }), 'a newer build of the same protocol connects').toBeVisible({ timeout: 60_000 })
  await compatible.getByRole('button', { name: 'Done' }).click()

  const refused = await addRemote(page, 'new-box')
  await expect(refused.getByRole('heading', { name: 'Update this computer' })).toBeVisible({ timeout: 30_000 })
  await expect(refused.getByText(/'new-box' runs OpenResearch 99\.0\.0, newer than this computer's .+\. Update OpenResearch on this computer, then reconnect\./)).toBeVisible()
  await expect(refused.getByRole('button', { name: 'Check again' }), 'a development build has no update to install, so the one action checks again').toBeVisible()
  for (const gone of ['Update', 'Disconnect', 'Close']) await expect(refused.getByRole('button', { name: gone, exact: true })).toBeHidden()
  expect(readFileSync(path.join(newer, '.cargo', 'bin', 'orx'), 'utf8'), 'nothing was installed over the newer build').toContain('99.0.0')
})

test('the project sidebar groups remote chats and reconnects without hiding local projects', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const local = await orx.createProject('Local Analysis')
  const remoteHome = orx.addRemote('gpu-sidebar')
  await page.addInitScript(() => localStorage.setItem('sidebar-grouping', 'projects'))
  await local.open(page)

  const dialog = await addRemote(page, 'gpu-sidebar')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on / })).toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  const { remote, project, session, headers, rename } = await createRemoteChat(page, orx, remoteHome)
  await expect(await rename('Training on the cluster')).toBeOK()

  const sidebar = page.getByRole('complementary').filter({ has: page.getByRole('button', { name: 'Customize view' }) })
  const localProject = sidebar.getByRole('button', { name: /^Local Analysis/ }).filter({ hasNotText: 'New Chat' })
  const remoteProject = sidebar.getByRole('button', { name: /^Cluster Training/ }).filter({ hasNotText: 'New Chat' })
  const host = sidebar.getByRole('button', { name: 'gpu-sidebar', exact: true })
  await expect(localProject).toBeVisible()
  await expect(host).toHaveAttribute('aria-expanded', 'true')
  await expect(remoteProject).toBeVisible()
  await host.press('Enter')
  await expect(host).toHaveAttribute('aria-expanded', 'false')
  await expect(remoteProject).toHaveCount(0)
  await expect(localProject).toBeVisible()
  await host.click()

  const chat = sidebar.getByRole('button', { name: /^Training on the cluster/ })
  await expect(chat).toBeVisible()
  await expect(await rename('Training on the GPU')).toBeOK()
  const renamed = sidebar.getByRole('button', { name: /^Training on the GPU/ })
  await expect(renamed).toBeVisible()
  await renamed.click()
  await expect(page).toHaveURL(new RegExp(`/projects/${project.id}/tasks/${session.id}$`))
  await expect(page).toHaveTitle('Training on the GPU')
  await expect(localProject).toBeVisible()
  await expect(renamed).toBeVisible()
  await expect(sidebar.getByRole('button', { name: 'Settings', exact: true }), 'the shell stays on this computer').toBeVisible()

  await page.reload()
  await expect(page, 'reload reopens the remote chat').toHaveTitle('Training on the GPU', { timeout: 30_000 })
  await page.goBack()
  await expect(page).toHaveURL(new RegExp(`/projects/${local.id}`))
  await expect(page).toHaveTitle('OpenResearch')

  await local.open(page)
  await expect(await page.request.post(`${orx.url}/api/remote/sessions/${remote.id}/disconnect`, { headers })).toBeOK()
  const reconnect = sidebar.getByRole('button', { name: /Reconnect.*gpu-sidebar/ })
  await expect(reconnect).toBeVisible()
  await expect(localProject).toBeVisible()
  await reconnect.click()
  await expect(host).toHaveAttribute('aria-expanded', 'true', { timeout: 30_000 })
  await expect(renamed).toBeVisible()
})

test('a remote reconnects on its own after the link freezes and thaws', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('remote')
  const remoteHome = orx.addRemote('gpu-stall')
  await project.open(page)

  const dialog = await addRemote(page, 'gpu-stall')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?gpu-stall\W?$/ })).toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  const sessions = async () => (await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()).sessions
  const [remote] = await sessions()
  const master = path.join(remoteHome, 'tunnel.pid')
  const original = readFileSync(master, 'utf8')
  const stopped = path.join(remoteHome, 'stopped.json')
  configureLink(remoteHome, { frozen: 'responses', refuseSession: true })
  await expect.poll(() => probes(remoteHome), { message: 'a refused SSH session still answers while tunnel replies are lost' }).toBeGreaterThanOrEqual(2)
  expect(readFileSync(master, 'utf8')).toBe(original)

  configureLink(remoteHome, { frozen: true })
  await expect.poll(() => existsSync(stopped), { message: 'the SSH session probe timed out and retired the master', timeout: 60_000 }).toBe(true)
  expect(JSON.parse(readFileSync(stopped, 'utf8'))).toEqual({ pid: Number(original), forwarding: false })
  configureLink(remoteHome, { latencyMs: 20, bytesPerSecond: 32_768 })
  await expect.poll(() => existsSync(master) && readFileSync(master, 'utf8') !== original, { timeout: 30_000 }).toBe(true)
  await expect.poll(async () => (await sessions())[0].status, { timeout: 30_000 }).toBe('connected')
  await expect(await page.request.get(`${orx.url}/_orx/workspaces/${remote.id}/api/health`), 'the workspace answers through the shaped link').toBeOK()
})

test('a machine stays connected and answers other chats while a big file goes up a slow uplink', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '1' } })
  const { home, workspace, project } = await openRemoteChat(page, orx, 'gpu-uplink')
  const master = readFileSync(path.join(home, 'tunnel.pid'), 'utf8')
  const headers = { origin: orx.url }
  const { session } = await (await page.request.post(`${workspace}/api/chat/sessions`, { headers, data: { projectId: project.id } })).json()
  const other = `${workspace}/api/chat/sessions/${session.id}`
  agent.script('How far along?', [{ say: 'Halfway there.' }])
  agent.script('Resume from this.', [{ say: 'Resumed.' }])

  configureLink(home, { uplink: 64 * 1024 })
  await composer(page).fill('Resume from this.')
  await page.locator('section').filter({ has: composer(page) }).locator('input[type=file]').setInputFiles({ name: 'checkpoint.bin', mimeType: 'application/octet-stream', buffer: Buffer.alloc(16 * 1024 * 1024) })
  await page.keyboard.press('Enter')
  const uploading = page.getByRole('progressbar', { name: /^Uploading [1-9]\d*%/ })
  await expect(uploading).toBeVisible()
  await expect(await page.request.post(`${other}/message`, { headers, data: { text: 'How far along?' }, timeout: 15_000 })).toBeOK()
  await expect.poll(async () => (await page.request.get(`${other}/messages`)).text()).toContain('Halfway there.')
  await expect(uploading).toBeVisible()

  configureLink(home, {})
  await expect(page.getByText('Resumed.')).toBeVisible({ timeout: 30_000 })
  expect(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')).toBe(master)
})

test('an import whose file stops arriving holds up no attachment to the same machine', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  const { home, workspace } = await openRemoteChat(page, orx, 'gpu-import')
  configureLink(home, { holdRequest: 'last bytes for now' })
  const importing = request(`${workspace}/api/projects/import?path=${encodeURIComponent(path.join(home, 'shared'))}`, { method: 'POST', headers: { origin: orx.url, 'content-type': 'application/octet-stream' } })
  importing.write(Buffer.alloc(64 * 1024))
  importing.write('last bytes for now')
  await agent.reached('last bytes for now')

  agent.script('Resume from this.', [{ say: 'Resumed.' }])
  await composer(page).fill('Resume from this.')
  await page.locator('section').filter({ has: composer(page) }).locator('input[type=file]').setInputFiles({ name: 'checkpoint.bin', mimeType: 'application/octet-stream', buffer: Buffer.alloc(200 * 1024) })
  await page.keyboard.press('Enter')
  await expect(page.getByText('Resumed.')).toBeVisible()
  agent.release('last bytes for now')
  importing.once('error', () => {}).destroy()
})

for (const pauseAttach of [false, true]) {
  test(`a paused remote host keeps its tunnel and admits the pending send once${pauseAttach ? ' when attachment stdin also stalls' : ''}`, async ({ page, agent, launchOrx }) => {
    test.setTimeout(120_000)
    const orx = await launchOrx()
    const { home, chat } = await openRemoteChat(page, orx, 'gpu-pause')
    const prompt = 'Train for one epoch.'
    agent.script(prompt, [{ say: 'Epoch complete.' }])
    const host = remotePid(home, 'host')
    const attach = remotePid(home, 'attach')
    const tunnel = () => readFileSync(path.join(home, 'tunnel.pid'), 'utf8')
    const original = tunnel()
    const before = probes(home)
    const sending = page.getByRole('status').filter({ hasText: 'Sending…' })
    const errors = page.getByText(/Reconnecting to|Message not sent|Not confirmed/)
    process.kill(host, 'SIGSTOP')
    try {
      if (pauseAttach) process.kill(attach, 'SIGSTOP')
      await send(page, prompt)
      await expect(sending).toBeVisible()
      await expect.poll(() => probes(home), { message: 'the gateway kept probing past the paced attachment timeout' }).toBeGreaterThanOrEqual(before + 2)
      await expect(sending).toBeVisible()
      await expect(errors).toHaveCount(0)
    } finally {
      process.kill(host, 'SIGCONT')
      if (pauseAttach) process.kill(attach, 'SIGCONT')
    }
    await expect(page.getByText('Epoch complete.')).toBeVisible()
    await expect(sending).toBeHidden()
    await expect(errors).toHaveCount(0)
    expect(tunnel()).toBe(original)
    expect(remotePid(home, 'attach')).toBe(attach)
    const { messages } = await (await page.request.get(`${chat}/messages`)).json()
    expect(messages.filter((message: { role: string }) => message.role === 'user')).toHaveLength(1)
    expect(readFileSync(orx.agentLog, 'utf8').split('\n').filter((line) => line.includes('"session/prompt"'))).toHaveLength(1)
  })
}

test('the gateway distinguishes a current attachment rejected by the host from a signed-out publish', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  const { home, workspace, project } = await openRemoteChat(page, orx, 'gpu-expire')
  const publish = await page.request.post(`${workspace}/api/projects/${project.id}/publish`, { headers: { origin: orx.url }, data: {} })
  expect(publish.status()).toBe(401)
  expect(await publish.json()).toEqual({ error: 'Sign in to OpenResearch to publish a link.' })

  configureLink(home, { holdRequest: 'current-token' })
  const held = page.request.get(`${workspace}/api/health?current-token`)
  await agent.reached('current-token')
  configureLink(home, { holdRequest: '/api/health ' })
  const attach = remotePid(home, 'attach')
  process.kill(attach, 'SIGSTOP')
  try {
    await expect.poll(async () => {
      const preview = await page.request.get(`${workspace}/_orx/stop-host`)
      return (await preview.json()).attachmentCount
    }).toBe(0)
    agent.release('current-token')
    const response = await held
    expect(response.status()).toBe(502)
    expect(await response.json()).toEqual({ error: 'The remote OpenResearch connection is unavailable.' })
    const { sessions: [remote] } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
    expect(remote.status).toBe('connected')
  } finally {
    configureLink(home, {})
    process.kill(attach, 'SIGCONT')
  }
  await expect.poll(async () => (await page.request.get(`${workspace}/api/health`)).ok(), { timeout: 30_000 }).toBe(true)
})

test('requests on an expired attachment get a gateway 502, and ones whose connection drops name the machine', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('gpu-detach')
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'gpu-detach')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on / })).toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  const { sessions: [remote] } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
  const workspace = `${orx.url}/_orx/workspaces/${remote.id}`
  const headers = { origin: orx.url }
  const hold = (holdRequest: string) => {
    configureLink(home, { holdRequest })
    return page.request.get(`${workspace}/api/health?${holdRequest}`, { timeout: 60_000 })
  }
  const disconnected = hold('before-reconnect')
  await agent.reached('before-reconnect')
  const rotated = hold('after-reconnect')
  await agent.reached('after-reconnect')

  await expect(await page.request.post(`${workspace}/_orx/disconnect`, { headers })).toBeOK()
  await expect.poll(() => existsSync(path.join(home, 'tunnel.pid')), { message: 'cancel closed the listener while existing requests drained' }).toBe(false)
  await expect.poll(async () => {
    const preview = await page.request.get(`${workspace}/_orx/stop-host`)
    return (await preview.json()).attachmentCount
  }).toBe(0)
  agent.release('before-reconnect')
  expect((await disconnected).status()).toBe(502)

  await expect(await page.request.post(`${workspace}/_orx/reconnect`, { headers })).toBeOK()
  await expect.poll(async () => (await page.request.get(`${workspace}/api/health`)).ok(), { timeout: 30_000 }).toBe(true)
  agent.release('after-reconnect')
  const response = await rotated
  expect(response.status()).toBe(502)
  expect(await response.json()).toEqual({ error: 'The remote OpenResearch connection is unavailable.' })

  const read = hold('dropped-read')
  await agent.reached('dropped-read')
  configureLink(home, { holdRequest: 'dropped-write' })
  const write = page.request.post(`${workspace}/api/settings/ui-state?dropped-write`, { headers, data: { tourCompleted: true } })
  await agent.reached('dropped-write')
  configureLink(home, { drop: true })
  expect([(await read).status(), await (await read).json()]).toEqual([502, { error: 'The connection to gpu-detach dropped. Try again.' }])
  expect([(await write).status(), await (await write).json()]).toEqual([502, { error: 'The connection to gpu-detach dropped before it answered. Check there before you try again.' }])
})

test('a delivery check waits for the owner to finish preparing the worktree', async ({ page, agent, project }) => {
  const { project: { repoPath } } = await (await page.request.get(`/api/projects/${project.id}`)).json()
  const hook = path.join(repoPath, '.git', 'hooks', 'post-checkout')
  writeFileSync(hook, `#!/bin/sh\nexec '${process.execPath}' -e 'fetch("${agent.url}/hold/checkout")'\n`, { mode: 0o755 })
  agent.script('Prepare the data', [{ say: 'Ready to train.' }])
  await page.route('**/api/events', (route) => route.abort())
  let silent = true
  await page.routeWebSocket('**/api/events/ws', (socket) => void (silent ? socket.close() : socket.connectToServer()))
  await project.open(page)
  const posted = page.waitForRequest('**/api/chat/sessions/*/message')
  await send(page, 'Prepare the data with /preprocess@project')
  const request = await posted
  const { clientTurnId } = request.postDataJSON()
  const sending = page.getByRole('status').filter({ hasText: 'Sending…' })
  await expect(page.getByRole('feed').getByText('Prepare the data')).toBeVisible()
  await expect(sending).toHaveCount(0)
  await agent.reached('checkout')
  const check = page.request.get(request.url().replace(/message$/, `submissions/${clientTurnId}`))
  try {
    await expect(sending).toBeVisible()
  } finally {
    agent.release('checkout')
  }
  expect(await (await check).json()).toEqual({ accepted: true })
  await expect(sending).toBeHidden()
  await expect(page.getByRole('feed').getByText('Prepare the data')).toBeVisible()
  await page.unroute('**/api/events')
  silent = false
  await page.reload()
  await expect(page.getByText('Ready to train.')).toBeVisible()
})

test('a 404 from the delivery check leaves the message unconfirmed', async ({ page, project }) => {
  await project.open(page)
  await page.route('**/api/chat/sessions/*/message', (route) => route.abort('connectionfailed'))
  const checks = '**/api/chat/sessions/*/submissions/*'
  let attempts = 0
  await page.route(checks, (route) => {
    attempts++
    const url = route.request().url().replace(/sessions\/[^/]+\/submissions/, 'sessions/missing/submissions')
    return route.continue({ url })
  })
  const check = page.waitForResponse(checks)
  const prompt = 'Run another epoch.'
  await send(page, prompt)
  expect((await check).status()).toBe(404)
  await expect(page.getByRole('alert')).toContainText('Not confirmed')
  await expect(composer(page)).not.toContainText(prompt)
  await expect(page.getByRole('feed').getByText(prompt)).toHaveCount(0)
  expect(attempts).toBe(1)
})

test('a lost side question survives a reload, and clears on reconnecting if it reached the agent late', async ({ page, agent, project, orx }) => {
  const sockets: WebSocketRoute[] = []
  let deaf = false
  await page.routeWebSocket('**/api/events/ws', (socket) => {
    socket.connectToServer().onMessage((message) => {
      if (!deaf) socket.send(message)
    })
    sockets.push(socket)
  })
  agent.script('Plan the run.', [{ say: 'Use the baseline.' }])
  await project.open(page)
  await send(page, 'Plan the run.')
  await expect(page.getByText('Use the baseline.')).toBeVisible()

  const endpoint = '**/api/chat/sessions/*/message'
  const checks = '**/api/chat/sessions/*/submissions/*'
  await page.route(endpoint, (route) => route.abort('connectionfailed'), { times: 1 })
  await page.route(checks, (route) => route.continue())
  const first = page.waitForRequest(endpoint)
  const check = page.waitForResponse(checks)
  const question = 'Which batch size?'
  await send(page, `/side ${question}`)
  const request = await first
  expect(await (await check).json()).toEqual({ accepted: false })
  const side = page.getByRole('complementary').filter({ has: page.getByRole('textbox', { name: 'Side chat title' }) })
  await expect(side.getByRole('alert')).toContainText('Not confirmed')
  await page.reload()
  await expect(side.getByRole('alert')).toContainText('Not confirmed')

  agent.script(question, [{ say: 'Use 32.' }])
  deaf = true
  const late = await page.request.post(request.url(), { headers: { origin: orx.url }, data: request.postDataJSON() })
  await expect(late).toBeOK()
  const sideId = /sessions\/([^/]+)/.exec(request.url())![1]
  await expect.poll(async () => JSON.stringify(await chatState(page, sideId))).toContain('Use 32.')
  deaf = false
  await sockets.at(-1)!.close()
  await expect(side.getByText('Use 32.')).toBeVisible()
  await expect(side.getByRole('alert')).toHaveCount(0)
  await expect(side.getByRole('feed').getByText(question, { exact: true })).toHaveCount(1)
  const { messages } = await (await page.request.get(request.url().replace(/message$/, 'messages'))).json()
  expect(messages.filter((message: { role: string }) => message.role === 'user')).toHaveLength(1)
})

test('a lost send stays pending until the remote confirms it once', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  const requests = watchMachineRequests(page)
  const { home, local, chat } = await openRemoteChat(page, orx, 'gpu-send')
  const prompt = 'Measure validation loss.'
  const messages = () => requests.filter(({ path }) => `${orx.url}${path}` === `${chat}/message`)
  const checks = () => {
    const { clientTurnId } = JSON.parse(messages().at(-1)!.body!)
    return requests.filter(({ path }) => path.endsWith(`/submissions/${clientTurnId}`)).map(({ status, content }) => (status === 200 ? JSON.parse(content || 'null') : status))
  }
  configureLink(home, { frozen: true })
  await send(page, prompt)
  const sending = page.getByRole('status').filter({ hasText: 'Sending…' })
  await expect(sending).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(new RegExp(`/projects/${local.id}`))
  configureLink(home, { drop: true })
  await expect.poll(() => messages()[0]!.waiting).toBe(false)
  configureLink(home, {})
  await expect.poll(checks, { timeout: 30_000 }).toContainEqual({ accepted: false })
  await page.goForward()
  await expect(page.getByRole('alert').filter({ hasText: prompt })).toContainText('Not confirmed')
  await expect(composer(page)).not.toContainText(prompt)
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toHaveCount(0)
  await expect(sending).toBeHidden()

  agent.script(prompt, [{ hold: 'submitted' }, { say: 'Validation complete.' }])
  await page.getByRole('button', { name: `Put back ${prompt}` }).click()
  configureLink(home, { frozen: 'responses' })
  await composer(page).press('Enter')
  await agent.reached('submitted')
  configureLink(home, { drop: true })
  await expect.poll(() => checks().filter((answer) => answer === 502 || answer === 503).length).toBeGreaterThan(1)
  await expect(sending).toBeVisible()
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toBeVisible()
  await expect(page.getByText(prompt, { exact: true })).toHaveCount(1)
  await expect(page.getByText(/Not confirmed/)).toHaveCount(0)

  configureLink(home, {})
  await expect.poll(checks).toContainEqual({ accepted: true })
  await expect(sending).toBeHidden()
  agent.release('submitted')
  await expect(page.getByText('Validation complete.')).toBeVisible()
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toBeVisible()
  await expect(composer(page)).not.toContainText(prompt)
  const { messages: saved } = await (await page.request.get(`${chat}/messages`)).json()
  expect(saved.filter((message: { role: string }) => message.role === 'user')).toHaveLength(1)
})

test('a remote host is not stopped while its running experiments cannot be counted', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  const { home } = await openRemoteChat(page, orx, 'count-box')
  const host = remotePid(home, 'host')
  const store = new DatabaseSync(path.join(home, '.local', 'share', 'openresearch', 'store.db'), { timeout: 5000 })
  const dialog = page.getByRole('dialog', { name: /^Disconnect from / })
  const stopHost = async () => {
    await page.getByRole('button', { name: /^Machines/ }).click()
    await page.getByRole('button', { name: /^Actions for \W?count-box\W?$/ }).click()
    await page.getByRole('menuitem', { name: 'Disconnect…' }).click()
    await dialog.getByRole('checkbox', { name: 'Also stop OpenResearch on the remote host' }).check()
    await dialog.getByRole('button', { name: 'Disconnect', exact: true }).click()
  }

  store.exec("INSERT INTO __diesel_schema_migrations (version) VALUES ('9999')")
  await stopHost()
  await expect(dialog).toContainText('Leave 1 submitted experiment running.')
  await expect(dialog.getByRole('alert')).toContainText('Could not check for running experiments on this machine, so OpenResearch was not stopped.')
  expect(remotePid(home, 'host'), 'the host keeps running').toBe(host)

  store.exec("DELETE FROM __diesel_schema_migrations WHERE version = '9999'")
  store.close()
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click()
  await stopHost()
  await expect(dialog).toBeHidden()
  await expect.poll(() => spawnSync('kill', ['-0', String(host)]).status, { message: 'the host exits' }).not.toBe(0)
})

test('a remote that fails to connect offers a chat on this computer to debug it', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('remote')
  await project.open(page)

  const dialog = await addRemote(page, 'offline-box')
  await dialog.getByRole('button', { name: 'Install', exact: true }).click()
  await expect(dialog.getByRole('heading', { name: /^Could not connect to \W?offline-box\W?$/ }), 'the remote has no network to fetch OpenResearch').toBeVisible({ timeout: 60_000 })
  await expect(dialog.getByRole('button', { name: 'Reconnect' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Debug with agent' }).click()

  await expect(dialog).toBeHidden()
  await expect(composer(page), 'the new chat holds the host, the error and the goal, waiting for Send').toHaveText(/remote machine offline-box\.[\s\S]*Could not find the latest canary build[\s\S]*Find out why and get the machine ready to connect again/)
})

test('desktop app and SSH remote host coexist in both directions without losing access', async ({ page, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('coexist')
  const desktopHome = orx.addRemote('desktop-box')
  const reverseHome = orx.addRemote('remote-first')
  await project.open(page)

  const desktop = await startApp(desktopHome, path.join(desktopHome, '.cargo', 'bin', 'orx'))
  try {
    const localHealthBefore = await page.request.get(`${desktop.url}/api/health`)
    await expect(localHealthBefore).toBeOK()
    expect((await localHealthBefore.json()).instanceId).toBeNull()

    const dialog = await addRemote(page, 'desktop-box')
    await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?desktop-box\W?$/ })).toBeVisible({ timeout: 60_000 })
    await dialog.getByRole('button', { name: 'Done' }).click()

    const { sessions } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
    const desktopSession = sessions.find((s: { host: string }) => s.host === 'desktop-box')
    expect(desktopSession).toBeTruthy()
    const remoteHealth = await page.request.get(`${orx.url}/_orx/workspaces/${desktopSession.id}/api/health`)
    await expect(remoteHealth).toBeOK()
    expect((await remoteHealth.json()).instanceId).toBeTruthy()
    const localHealthAfter = await page.request.get(`${desktop.url}/api/health`)
    await expect(localHealthAfter).toBeOK()
    expect((await localHealthAfter.json()).instanceId).toBeNull()
  } finally {
    await desktop.stop()
  }

  const reverseDialog = await addRemote(page, 'remote-first')
  await expect(reverseDialog.getByRole('heading', { name: /^Set up agents on \W?remote-first\W?$/ })).toBeVisible({ timeout: 60_000 })
  await reverseDialog.getByRole('button', { name: 'Done' }).click()
  const { sessions: afterReverse } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
  const reverseSession = afterReverse.find((s: { host: string }) => s.host === 'remote-first')
  expect(reverseSession).toBeTruthy()
  const firstHealth = await (await page.request.get(`${orx.url}/_orx/workspaces/${reverseSession.id}/api/health`)).json()
  expect(firstHealth.instanceId).toBeTruthy()

  const reverseBin = path.join(reverseHome, '.cargo', 'bin', 'orx')
  const statusOut = execFileSync(reverseBin, ['remote-host', 'status'], { env: remoteEnv(reverseHome), encoding: 'utf8' })
  const statusLine = statusOut.split('\n').find((line) => line.startsWith('ORX_REMOTE_HOST='))!
  const priorRemotePort: number = JSON.parse(statusLine.slice('ORX_REMOTE_HOST='.length)).descriptor.port
  const reverse = await startApp(reverseHome, reverseBin)
  try {
    const localHealth = await page.request.get(`${reverse.url}/api/health`)
    await expect(localHealth).toBeOK()
    expect((await localHealth.json()).instanceId).toBeNull()

    const priorAuthCheck = await page.request.get(`http://127.0.0.1:${priorRemotePort}/api/health`)
    expect(priorAuthCheck.status(), 'previously authenticated remote port stays authenticated after desktop takeover').toBe(401)

    await expect
      .poll(
        async () => {
          const res = await page.request.get(`${orx.url}/_orx/workspaces/${reverseSession.id}/api/health`)
          if (!res.ok()) return null
          return (await res.json()).instanceId
        },
        { message: 'remote workspace stays attached with the same instanceId after desktop app hand-off', timeout: 30_000 },
      )
      .toBe(firstHealth.instanceId)

    const quitResponse = await page.request.post(`${reverse.url}/api/app-window/quit`, {
      headers: { origin: reverse.url },
    })
    expect(quitResponse.status()).toBe(204)
    await reverse.exited

    await expect
      .poll(
        async () => {
          const res = await page.request.get(`${orx.url}/_orx/workspaces/${reverseSession.id}/api/health`)
          if (!res.ok()) return null
          return (await res.json()).instanceId
        },
        { message: 'remote workspace reattaches to the persistent host after idle desktop quit', timeout: 30_000 },
      )
      .toBe(firstHealth.instanceId)
  } finally {
    await reverse.stop()
  }
})

test('SSH Connect prefers a macOS app bundle over a stale binary in ~/.cargo/bin', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('app-discovery')
  const macHome = orx.addRemote('mac-app-box', { reports: '0.1.0', protocol: 1 })
  const macOsDir = path.join(macHome, 'Applications', 'OpenResearch.app', 'Contents', 'MacOS')
  mkdirSync(macOsDir, { recursive: true })
  const binaryDir = path.dirname(process.env.ORX_E2E_BINARY!)
  copyFileSync(path.join(binaryDir, 'orx'), path.join(macOsDir, 'OpenResearch'))
  copyFileSync(path.join(binaryDir, 'orx-host'), path.join(macOsDir, 'orx-host'))
  symlinkSync('OpenResearch', path.join(macOsDir, 'orx'))
  await project.open(page)

  const dialog = await addRemote(page, 'mac-app-box')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?mac-app-box\W?$/ }), 'Connect uses OpenResearch.app instead of the stale ~/.cargo/bin/orx').toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  expect(readFileSync(path.join(macHome, '.cargo', 'bin', 'orx'), 'utf8')).toContain('0.1.0')
})

test('SSH Connect prefers a Linux AppImage desktop entry over a stale binary in ~/.cargo/bin', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('appimage-discovery')
  const linuxHome = orx.addRemote('appimage-box', { reports: '0.1.0', protocol: 1 })
  const appsDir = path.join(linuxHome, 'opt')
  const desktopDir = path.join(linuxHome, '.local', 'share', 'applications')
  mkdirSync(appsDir, { recursive: true })
  mkdirSync(desktopDir, { recursive: true })
  const binaryDir = path.dirname(process.env.ORX_E2E_BINARY!)
  const realOrx = path.join(appsDir, 'orx-real')
  copyFileSync(path.join(binaryDir, 'orx'), realOrx)
  copyFileSync(path.join(binaryDir, 'orx-host'), path.join(appsDir, 'orx-host'))
  const appImage = path.join(appsDir, 'OpenResearch.AppImage')
  writeFileSync(
    appImage,
    `#!/bin/sh\nif [ "$1" = server ]; then shift; exec '${realOrx}' "$@"; fi\nexit 1\n`,
    { mode: 0o755 },
  )
  writeFileSync(
    path.join(desktopDir, 'openresearch.desktop'),
    `[Desktop Entry]\nName=OpenResearch\nExec="${appImage}" %u\nTryExec=${appImage}\n`,
  )
  await project.open(page)

  const dialog = await addRemote(page, 'appimage-box')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?appimage-box\W?$/ }), 'Connect invokes the AppImage via its server entry point').toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  expect(readFileSync(path.join(linuxHome, '.cargo', 'bin', 'orx'), 'utf8')).toContain('0.1.0')
})

test('a compatible remote desktop app connects without background self-updates or channel switches', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('desktop-noop-update')
  const macHome = orx.addRemote('stable-mac-box')
  const configDir = path.join(macHome, '.config', 'openresearch')
  mkdirSync(configDir, { recursive: true })
  writeFileSync(path.join(configDir, 'settings.json'), JSON.stringify({ updateChannel: 'stable' }))
  const macOsDir = path.join(macHome, 'Applications', 'OpenResearch.app', 'Contents', 'MacOS')
  mkdirSync(macOsDir, { recursive: true })
  const binaryDir = path.dirname(process.env.ORX_E2E_BINARY!)
  const realOrx = path.join(macHome, '.real-desktop', 'orx')
  mkdirSync(path.dirname(realOrx), { recursive: true })
  copyFileSync(path.join(binaryDir, 'orx'), realOrx)
  copyFileSync(path.join(binaryDir, 'orx-host'), path.join(path.dirname(realOrx), 'orx-host'))
  const updateLog = path.join(macHome, 'update-calls.log')
  const bundleOrx = path.join(macOsDir, 'orx')
  writeFileSync(
    bundleOrx,
    `#!/bin/sh\nif [ "$*" = '--no-telemetry version --identity' ]; then exit 2; fi\nif [ "$*" = --version ]; then echo 'orx 0.1.0'; exit 0; fi\nif [ "$*" = '--no-telemetry version --build-id' ]; then echo '0.1.0'; exit 0; fi\nif [ "$1" = update ]; then echo called >> '${updateLog}'; exit 1; fi\nexec '${realOrx}' "$@"\n`,
    { mode: 0o755 },
  )
  await project.open(page)

  const dialog = await addRemote(page, 'stable-mac-box')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?stable-mac-box\W?$/ })).toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()

  const { sessions } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
  const session = sessions.find((s: { host: string }) => s.host === 'stable-mac-box')
  expect(session).toBeTruthy()
  expect(session.status).toBe('connected')
  expect(session.canUpdate).toBe(false)
  const settings = JSON.parse(readFileSync(path.join(configDir, 'settings.json'), 'utf8'))
  expect(settings.updateChannel).toBe('stable')
  expect(() => readFileSync(updateLog, 'utf8')).toThrow()
})

for (const mode of ['mux', 'prepared', 'plain']) {
  test(`SSH prepare uses two channels and reconnect uses one (${mode})`, async ({ launchOrx }) => {
    test.setTimeout(60_000)
    const mux = mode === 'mux'
    const orx = await launchOrx({ env: mux ? {} : { ORX_TEST_SSH_NO_MUX: '1' } })
    const home = orx.addRemote('two', { identity: 'extra' })
    if (!mux) writeFileSync(path.join(home, 'win32'), '')
    writeSshConfig(orx, 'Host two\n  RequestTTY force\n')
    const session = await orx.connect(mode === 'plain' ? 'two:2222' : 'two')
    await session.wait('connected')
    const first = sshLog(home)
    expect(first.connections).toHaveLength(mux ? 1 : 2)
    expect(first.channels).toHaveLength(2)
    expect(first.channels[0].forward).toBeUndefined()
    expect(first.channels[1].forward).toBeTruthy()
    expect(first.controls).toEqual([])
    expect(readFileSync(path.join(home, 'logins'), 'utf8')).toBe('login\n')
    expect(readFileSync(path.join(home, 'calls'), 'utf8').match(/--identity/g)).toHaveLength(1)

    process.kill(first.channels[1].pid, 'SIGKILL')
    await expect.poll(() => sshLog(home).channels.length).toBe(3)
    await session.wait('connected')
    const reconnect = sshLog(home)
    expect(reconnect.connections).toHaveLength(mux ? 1 : 3)
    expect(reconnect.channels[2].forward).toBeTruthy()
    expect(reconnect.records.slice(first.records.length)).toEqual([expect.stringMatching(/remote-host ensure --expected-instance/), expect.stringMatching(/^X .*remote-host attach --expected-instance/)])
    expect(readFileSync(path.join(home, 'logins'), 'utf8')).toBe('login\n')
    await session.preview()
    expect(sshLog(home).channels).toHaveLength(4)
    await session.post('disconnect')
    if (mux) {
      await session.post('reconnect')
      await session.wait('connected')
      const warm = sshLog(home)
      expect(warm.channels).toHaveLength(6)
      expect(warm.connections).toHaveLength(1)
      expect(warm.controls.map(({ operation }) => operation)).toEqual(['cancel', 'check', 'cancel'])
      expect(warm.records.slice(-7).filter((line) => line.includes('remote-host ensure'))).toHaveLength(1)
    } else {
      expect(sshLog(home).controls).toEqual([])
      for (const channel of sshLog(home).channels) expect(channel.controlPath).toBe('none')
    }
    for (const channel of sshLog(home).channels) {
      expect(channel.args).toContain('-T')
      expect(channel.args.includes('ExitOnForwardFailure=yes')).toBe(Boolean(channel.forward))
    }
  })
}

test('a busy port in the user’s own SSH forwards never stops a reconnect', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('forwards')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ busyForward: 'Address already in use' }))
  const session = await orx.connect('forwards')
  await session.wait('connected')
  expect(sshLog(home).connections).toHaveLength(1)

  process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')
  await expect.poll(() => sshLog(home).channels.length, { timeout: 30_000 }).toBe(4)
  await session.wait('connected')
  const cold = sshLog(home)
  expect(cold.connections).toHaveLength(2)
  expect(cold.channels.slice(2).map(({ forward }) => Boolean(forward))).toEqual([false, true])

  process.kill(cold.channels[3].pid, 'SIGKILL')
  await expect.poll(() => sshLog(home).channels.length).toBe(5)
  await session.wait('connected')
  expect(sshLog(home).connections).toHaveLength(2)
  expect(sshLog(home).channels[4].forward).toBeTruthy()
})

for (const [name, fault, detail] of [
  ['a busy port', { busyForward: 'Address already in use' }, 'bind [127.0.0.1]:8888: Address already in use'],
  ['a busy port ssh says nothing about', { busyForward: 'Address already in use', quiet: true }, 'no stderr'],
  ['a refusal ssh says nothing about', { refuse: true, forwardOnly: true, quiet: true }, 'no stderr'],
] as const) {
  test(`without connection sharing, ${name} ends the first attach after one login`, async ({ launchOrx }) => {
    test.setTimeout(60_000)
    const orx = await launchOrx({ env: { ORX_TEST_SSH_NO_MUX: '1' } })
    const home = orx.addRemote('unshared')
    writeFileSync(path.join(home, 'faults.json'), JSON.stringify(fault))
    const session = await orx.connect('unshared')
    expect((await session.wait('disconnected')).error).toContain(`SSH closed before the remote dashboard became ready: ${detail}`)
    expect(sshLog(home).connections, 'one to prepare and one to attach').toHaveLength(2)
  })
}

test('a port that keeps the first attach from opening shows what ssh said and no login terminal', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx({ env: { ORX_TEST_SSH_NO_MUX: '1' } })
  await orx.onboard()
  const home = orx.addRemote('taken')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ busyForward: 'Address already in use\nproxy: ssh tunnel to the jump host failed' }))
  await (await orx.createProject('Local')).open(page)
  let terminals = 0
  page.on('websocket', (socket) => {
    if (socket.url().includes('/_orx/ssh/connect')) terminals++
  })

  const dialog = await addRemote(page, 'taken')
  await expect(dialog.getByText('SSH closed before the remote dashboard became ready: bind [127.0.0.1]:8888: Address already in use')).toBeVisible({ timeout: 45_000 })
  await expect(dialog.getByRole('button', { name: 'Reconnect' })).toBeVisible()
  expect(terminals).toBe(0)
  expect(sshLog(home).connections).toHaveLength(2)
})

const MASTER_DIES = { beforeForward: `pid=$(sed -n 's/.*"event":"connection","pid":\\([0-9]*\\).*/\\1/p' ssh.log | tail -n 1); kill -9 $pid; while kill -0 $pid; do :; done` }

test('without connection sharing, a login refused at the first attach shows what ssh said and no sign-in', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx({ env: { ORX_TEST_SSH_NO_MUX: '1' } })
  await orx.onboard()
  const home = orx.addRemote('refused')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ refuse: true, forwardOnly: true }))
  await (await orx.createProject('Local')).open(page)

  const dialog = await addRemote(page, 'refused')
  await expect(dialog.getByRole('heading', { name: /^Could not connect to \W?refused\W?$/ })).toBeVisible({ timeout: 45_000 })
  await expect(dialog.getByText('refused: Permission denied (publickey).')).toBeVisible()
  await expect(signInTerminal(dialog)).toHaveCount(0)
})

test('after the shared connection went away, a login refused at the first attach opens the sign-in', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('refused')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ ...MASTER_DIES, refuse: true, forwardOnly: true }))
  await (await orx.createProject('Local')).open(page)

  const terminals = countTerminals(page)
  const dialog = await addRemote(page, 'refused')
  await expect.poll(() => terminals.length, { timeout: 45_000 }).toBe(1)
  await expect(dialog.getByRole('button', { name: 'Sign in', exact: true })).toBeVisible({ timeout: 15_000 })
  expect(terminals).toHaveLength(1)
})

test('a login refused without a word after the shared connection went away is not tried again', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('expired')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ ...MASTER_DIES, refuse: true, forwardOnly: true, quiet: true }))
  const session = await orx.connect('expired')
  expect((await session.wait('disconnected')).error).toBe('SSH closed before the remote dashboard became ready: no stderr')
  expect(sshLog(home).connections, 'the shared connection and the refused one').toHaveLength(2)
})

test('a refused login stays refused when a busy port is what ssh says last', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx({ env: { ORX_TEST_SSH_NO_MUX: '1' } })
  const home = orx.addRemote('masked')
  const session = await orx.connect('masked')
  await session.wait('connected')

  const refuse = `proxy: connecting\rclo@jump: Permission denied (publickey).\r\n${'x'.repeat(20480)}\nbind [127.0.0.1]:8888: Permission denied\n`
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ refuse }))
  process.kill(sshLog(home).channels[1].pid, 'SIGKILL')
  expect((await session.wait('disconnected')).error).toContain('Permission denied')
  expect(sshLog(home).connections, 'one refused login on top of the first two').toHaveLength(3)
})

test('without connection sharing, a reconnect waits for a port Windows calls “Permission denied”', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx({ env: { ORX_TEST_SSH_NO_MUX: '1' } })
  const home = orx.addRemote('waits')
  const session = await orx.connect('waits')
  await session.wait('connected')

  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ busyForward: 'Permission denied' }))
  process.kill(sshLog(home).channels[1].pid, 'SIGKILL')
  await expect.poll(() => sshLog(home).connections.length, { timeout: 30_000 }).toBeGreaterThanOrEqual(4)
  expect((await session.status()).status).toBe('reconnecting')
  writeFileSync(path.join(home, 'faults.json'), '{}')
  await session.wait('connected')
})

test('asking about a shared connection that is going away never logs in', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('leaving')
  const session = await orx.connect('leaving')
  await session.wait('connected')

  configureLink(home, { leavingMaster: Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')) })
  process.kill(sshLog(home).channels[1].pid, 'SIGKILL')
  await expect.poll(() => sshLog(home).channels.length).toBe(4)
  await session.wait('connected')
  expect(sshLog(home).controls.map(({ operation }) => operation).join()).toContain('cancel,check')
  expect(sshLog(home).connections, 'the first login and one for the new shared connection').toHaveLength(2)
})

test('every machine is reached with the settings the user’s own ssh picks, even when they send orx’s variables there', async ({ launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  orx.addRemote('gate')
  const shell = path.join(orx.root, 'proxy-shell')
  const config = writeSshConfig(orx, `Match host matched,ported
  HostName matched.invalid
  User researcher
  StrictHostKeyChecking yes
  UserKnownHostsFile "~/.ssh/lab hosts" ~/.ssh/more_hosts
  IdentitiesOnly yes
  IdentityFile "~/.ssh/lab key"
Match user scientist
  IdentityFile ~/.ssh/team
Host cluster
  User scientist
  ProxyCommand echo "$SHELL" | tee ${shell}; cat >/dev/null
Host jumped
  ProxyJump gate
  UserKnownHostsFile ~/.ssh/known-%C
Host jumped plain
  ProxyUseFdpass yes
`)
  const settings = (args: string[]) => execFileSync('/usr/bin/ssh', ['-G', ...args], { encoding: 'utf8' })
    .split('\n')
    .filter((line) => /^(hostname|user|port|stricthostkeychecking|userknownhostsfile|identitiesonly|identityfile|proxyusefdpass) /.test(line))
  for (const [host, port] of [['matched'], ['ported', '2222'], ['cluster'], ['jumped', '2222'], ['plain']]) {
    const home = orx.addRemote(host)
    writeFileSync(path.join(home, 'rc'), 'export ORX_SSH_SHELL=/opt/homebrew/bin/fish\n')
    await (await orx.connect(port ? `${host}:${port}` : host)).wait('connected')
    const [{ args }] = sshLog(home).channels
    const own = settings(['-F', config, ...(port ? ['-p', port] : []), host])
    expect(settings([...args.slice(0, args.indexOf('--')), host]), host).toEqual(own)
  }
  expect(readFileSync(shell, 'utf8').trim(), 'a proxy command sees the user’s own shell').toBe(orx.env.SHELL)
})

test('two machines at the same private address behind different gateways never share a connection', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const gates = ['east-gate', 'west-gate'].map((host) => orx.addRemote(host))
  writeSshConfig(orx, `Host east west
  HostName 10.0.0.8
  ProxyCommand ssh -W %h:%p %n-gate
`)
  for (const host of ['east', 'west']) {
    orx.addRemote(host)
    await (await orx.connect(host)).wait('connected')
  }
  expect(gates.map((gate) => sshLog(gate).connections.length)).toEqual([1, 1])
})

for (const identity of ['partial', 'extra', 'fails'] as const) {
  test(`SSH identity reply is ${identity}`, async ({ launchOrx }) => {
    test.setTimeout(30_000)
    const orx = await launchOrx()
    const home = orx.addRemote('identity', { identity, reports: '99.0.0' })
    const session = await orx.connect('identity')
    await session.wait(identity === 'fails' ? 'needsInstall' : 'connected')
    const calls = readFileSync(path.join(home, 'calls'), 'utf8').trim().split('\n').filter((line) => line.includes('version'))
    expect(calls).toEqual(identity === 'extra' ? ['--no-telemetry version --identity'] : [
      '--no-telemetry version --identity', '--version', '--no-telemetry version --build-id', '--no-telemetry version --dashboard-protocol',
    ])
  })
}

test('a machine that asks for a password connects after one sign-in, comes back without another while that lasts, and asks again once it ends', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'asks', { pauseAt: 'prompt' })
  writeSshConfig(orx, 'Host asks\n  LogLevel QUIET\n')
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'asks')
  const terminal = signInTerminal(dialog)
  const title = dialog.getByRole('heading', { name: /^Sign in to \W?asks\W?$/ })

  await agent.reached('prompt')
  await expect(terminal).toContainText('Waiting for the gateway')
  await terminal.locator('.xterm-helper-textarea').focus()
  await page.keyboard.type('typed-too-early')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Password:' }))
  agent.release('prompt')
  await answer(dialog, 'wrong')
  await expect(terminal).toContainText('ssh asks exited with code 255')
  await expect(terminal).not.toContainText('typed-too-early')
  await expect(title).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Debug with agent' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Try again' }).click()
  await expect(terminal).not.toContainText('exited with code')
  await answer(dialog, 'fixture-answer')
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 60_000 })
  expect(existsSync(path.join(home, '.orx')), 'a machine for chats gets nothing for experiments').toBe(false)

  const before = sshLog(home)
  process.kill(before.channels.at(-1)!.pid, 'SIGKILL')
  await expect.poll(() => sshLog(home).channels.length).toBe(before.channels.length + 1)
  await expect.poll(async () => (await remoteSession(page, orx)).status).toBe('connected')
  expect(sshLog(home).connections).toHaveLength(before.connections.length)
  expect(sshLog(home).signIns).toHaveLength(1)

  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Choose a device (1 or 2):\n' }))
  process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')
  await expect(title).toBeVisible({ timeout: 30_000 })
  await expect(terminal, 'a login that ended by itself waits for a click').toHaveCount(0)
  await dialog.getByRole('button', { name: 'Sign in', exact: true }).click()
  await answer(dialog, 'fixture-answer', 'Choose a device (1 or 2):')
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 60_000 })
  expect(sshLog(home).signIns).toHaveLength(2)
})

test('a machine that asks for a password and one that is unreachable are told apart everywhere', async ({ page, launchOrx }) => {
  test.setTimeout(90_000)
  const orx = await launchOrx()
  await orx.onboard()
  asksForPassword(orx, 'asks')
  writeFileSync(path.join(orx.addRemote('down'), 'faults.json'), JSON.stringify({ refuse: 'ssh: connect to host down port 22: Connection refused\n' }))
  for (const host of ['asks', 'down']) await (await orx.connect(host)).wait('disconnected')
  await (await orx.createProject('Local')).open(page)

  const sidebar = page.getByRole('complementary')
  await expect(sidebar.getByText('Needs sign-in', { exact: true })).toBeVisible()
  await expect(sidebar.getByText('Could not connect', { exact: true })).toBeVisible()
  await expect(sidebar.getByRole('button', { name: /^Details \W?down\W?$/ })).toBeVisible()
  await sidebar.getByRole('button', { name: /^Sign in \W?asks\W?$/ }).click()
  const dialog = page.getByRole('dialog', { name: 'asks' })
  await expect(signInTerminal(dialog)).toContainText('Password:', { timeout: 30_000 })
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()

  await page.setViewportSize({ width: 800, height: 820 })
  await page.getByRole('button', { name: 'Machines (1 machine needs sign-in)' }).click()
  const picker = page.getByRole('dialog', { name: 'Machines' })
  await expect(picker.getByText('Needs sign-in', { exact: true })).toBeVisible()
  await expect(picker.getByText('Could not connect', { exact: true })).toBeVisible()
  await expect(page.getByText('Not connected', { exact: true })).toHaveCount(0)
  const key = picker.getByRole('button', { name: /^Sign in to / })
  await expect(key).toHaveCount(1)

  const terminals = countTerminals(page)
  await key.hover()
  await expect(page.getByRole('menuitem', { name: 'Forget this machine…', exact: true })).toBeVisible()
  await key.click()
  await expect(signInTerminal(dialog)).toContainText('Password:', { timeout: 30_000 })
  expect(terminals).toHaveLength(1)
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()

  await page.getByRole('button', { name: 'Machines (1 machine needs sign-in)' }).click()
  for (const [host, action] of [['down', 'Details'], ['asks', 'Sign in']]) {
    await picker.getByRole('button', { name: new RegExp(`^Actions for \\W?${host}\\W?$`) }).click()
    await expect(page.getByRole('menuitem', { name: action, exact: true })).toBeVisible()
    await expect(page.getByRole('menuitem', { name: 'Rename and change icon…', exact: true })).toBeVisible()
    await expect(page.getByText('Not connected', { exact: true })).toHaveCount(0)
    await page.keyboard.press('Escape')
    await page.mouse.move(0, 0)
  }
  await picker.getByRole('checkbox', { name: /^Show \W?asks\W? in sidebar$/ }).uncheck()
  await expect(page.getByRole('button', { name: 'Machines', exact: true }), 'only the hidden machine had something to answer').toBeVisible()
  await page.keyboard.press('Escape')

  await page.goto(`${page.url().split('/tasks')[0]}/settings/agents`)
  for (const [host, status, action] of [['asks', 'Needs sign-in', 'Sign in'], ['down', 'Could not connect', 'Details']]) {
    await page.getByRole('button', { name: /^Machine: / }).click()
    const item = page.getByRole('menuitem', { name: new RegExp(`^${host}`) })
    await expect(item).toContainText(status)
    await item.click()
    await expect(page.getByRole('button', { name: action, exact: true }).last()).toBeVisible()
  }
})

test('a machine behind three jump hosts, each written another way in one rule for every machine but the first, signs in to the one that asks for a password, and says when it is down', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const down = 'ssh: connect to host gate port 22: Connection refused'
  const gate = asksForPassword(orx, 'gate', { prompt: 'Jump password:', refuse: `${down}\n` })
  const second = orx.addRemote('2001:db8::7')
  const third = orx.addRemote('192.0.2.8')
  asksForPassword(orx, 'behind')
  writeSshConfig(orx, `Host * !gate
  ProxyJump ssh://gate/,[2001:db8::7],192.0.2.8
Host gate
  LogLevel QUIET
Host *
  ControlMaster auto
  ControlPath ~/.ssh/own-%C
  ControlPersist 5m
`)
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'behind')
  await expect(dialog.getByText(down)).toBeVisible({ timeout: 30_000 })

  writeFileSync(path.join(gate, 'faults.json'), JSON.stringify({ prompt: 'Jump password:' }))
  await dialog.getByRole('button', { name: 'Reconnect' }).click()
  await dialog.getByRole('button', { name: 'Sign in' }).click()
  await answer(dialog, 'fixture-answer', 'Jump password:')
  await answer(dialog, 'fixture-answer')
  await expect(signInTerminal(dialog)).not.toContainText('debug1')
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 60_000 })
  expect(sshLog(gate).prompts, 'only the sign-in asks').toHaveLength(1)

  const timeouts = [gate, second, third].map((hop) => [...new Set(sshLog(hop).jumps.map(({ seconds }) => seconds))])
  expect(timeouts, 'only a sign-in leaves time to type at the jump host before').toEqual([[10], [10, 300], [10, 300]])
})

test('a rule in the SSH settings that takes its time never keeps a sign-in from opening', async ({ page, launchOrx }) => {
  test.setTimeout(90_000)
  const orx = await launchOrx()
  await orx.onboard()
  asksForPassword(orx, 'asks')
  await (await orx.connect('asks')).wait('disconnected')
  await (await orx.createProject('Local')).open(page)

  writeSshConfig(orx, `Match originalhost asks exec "mkdir ${path.join(orx.root, 'asked-once')} || sleep 11"
  LogLevel INFO
`)
  await page.getByRole('button', { name: /^Sign in \W?asks\W?$/ }).click()
  const dialog = page.getByRole('dialog', { name: 'asks' })
  await answer(dialog, 'fixture-answer')
  await expect(dialog).toBeHidden({ timeout: 60_000 })
})

test('a reconnect follows the SSH settings for the network this computer is on now, and looks for orx again there', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('lab')
  const gate = orx.addRemote('gate')
  const offCampus = path.join(orx.root, 'off-campus')
  writeSshConfig(orx, `Match originalhost lab exec "test -e ${offCampus}"
  ProxyJump gate
Match originalhost lab
  IdentityFile ~/.ssh/campus
`)
  const session = await orx.connect('lab')
  await session.wait('connected')
  expect(sshLog(gate).connections, 'on campus nothing goes through the gate').toHaveLength(0)

  writeFileSync(offCampus, '')
  mkdirSync(path.join(home, '.local', 'bin'), { recursive: true })
  renameSync(path.join(home, '.cargo', 'bin', 'orx'), path.join(home, '.local', 'bin', 'orx'))
  process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')
  await expect.poll(() => sshLog(gate).connections.length, { timeout: 30_000 }).toBe(1)
  await session.wait('connected')
  expect(sshLog(home).connections).toHaveLength(2)
})

test('a jump host that the SSH settings only bring in while connecting is never asked without a click', async ({ launchOrx }) => {
  const orx = await launchOrx()
  orx.addRemote('roams')
  const gate = asksForPassword(orx, 'gate')
  const onCampus = path.join(orx.root, 'on-campus')
  writeFileSync(onCampus, '')
  writeSshConfig(orx, `Match originalhost roams !exec "rm ${onCampus}"
  ProxyJump gate
`)
  const { error } = await (await orx.connect('roams')).wait('disconnected')
  expect(error).toContain('gate: Permission denied (password).')
  expect(sshLog(gate).prompts).toHaveLength(0)
})

test('a reconnect waits for SSH settings that can’t be read, then comes back', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const home = orx.addRemote('lab')
  const config = writeSshConfig(orx, '')
  const session = await orx.connect('lab')
  await session.wait('connected')

  writeFileSync(config, 'HalfTyped yes\n')
  process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')
  await expect.poll(async () => (await session.status()).error).toContain('Bad configuration option')
  expect((await session.status()).status).toBe('reconnecting')
  writeFileSync(config, '')
  await session.wait('connected')
})

test('a connection comes back on the same login after its settings file is cleaned out of /tmp', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const home = orx.addRemote('lab')
  const session = await orx.connect('lab')
  await session.wait('connected')

  const { args, pid } = sshLog(home).channels.at(-1)!
  rmSync(args[args.indexOf('-F') + 1])
  process.kill(pid, 'SIGKILL')
  await expect.poll(() => sshLog(home).channels.filter(({ forward }) => forward).length).toBe(2)
  await session.wait('connected')
  expect(sshLog(home).connections).toHaveLength(1)
})

test('changing a connected machine’s command opens the machine it names now and leaves the old connection running', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('lab')
  await (await orx.connect('lab')).wait('connected')
  const before = Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8'))
  await (await orx.createProject('Local')).open(page)

  await page.getByRole('button', { name: 'Machines', exact: true }).click()
  await page.getByRole('button', { name: /^Actions for \W?lab\W?$/ }).click()
  await page.getByRole('menuitem', { name: 'Rename and change icon…', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('textbox', { name: 'SSH connection' }).fill('ssh -p 2202 lab')
  await dialog.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(dialog).toBeHidden()
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 30_000 }).toBe('connected')

  expect(sshLog(home).connections, 'the new command opens a connection of its own').toHaveLength(2)
  expect(process.kill(before, 0), 'work on the old machine keeps its connection').toBe(true)
})

test('a save that a connected machine is too busy for offers Retry', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  const { home, workspace, chat } = await openRemoteChat(page, orx, 'lab')
  const remembered = async () => (await (await page.request.get(`${workspace}/api/settings/ui-state`)).json()).workspace?.lastLocation
  await expect.poll(remembered).toContain(chat.split('/').at(-1)!)

  const retry = page.getByRole('button', { name: 'Retry', exact: true })
  const store = new DatabaseSync(path.join(home, '.local/share/openresearch/store.db'), { timeout: 5000 })
  try {
    store.exec('BEGIN IMMEDIATE')
    await page.getByRole('button', { name: 'New Chat', exact: true }).first().click()
    await expect(retry).toHaveCount(2, { timeout: 20_000 })
  } finally {
    store.close()
  }
  await retry.first().click()
  await expect(retry).toHaveCount(1)
  await retry.click()
  await expect(retry).toHaveCount(0)
  await expect.poll(remembered).toContain('/tasks/new')
})

test('a chat opened while its machine reconnects is remembered once the machine is back, and forgetting the machine instead leaves no error', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  const toMachines = watchMachineRequests(page)
  const saving = Promise.withResolvers<() => void>()
  let holdNextSave = false
  await page.routeWebSocket('**/api/events/ws', (socket) => {
    const server = socket.connectToServer()
    socket.onMessage((message) => {
      const frame = JSON.parse(String(message)) as ClientFrame
      if (!holdNextSave || frame.type !== 'request' || frame.method !== 'POST' || !frame.path.endsWith('/api/settings/ui-state')) return server.send(message)
      holdNextSave = false
      saving.resolve(() => socket.send(JSON.stringify({ type: 'down', id: frame.id })))
    })
  })
  const { home, workspace, project, chat } = await openRemoteChat(page, orx, 'lab')
  const headers = { origin: orx.url }
  const created = await page.request.post(`${workspace}/api/chat/sessions`, { headers, data: { projectId: project.id } })
  await expect(created).toBeOK()
  const { session } = await created.json()
  await expect(await page.request.patch(`${workspace}/api/chat/sessions/${session.id}`, { headers, data: { title: 'Compare the runs' } })).toBeOK()
  const saved = async (route: string) => (await page.request.get(`${workspace}/api/${route}`)).json()
  const remembered = async () => [(await saved(`projects/${project.id}/ui-state`)).lastTaskId, (await saved('settings/ui-state')).workspace?.lastLocation]
  const first = chat.split('/').at(-1)!
  await page.getByRole('button', { name: /^Compare the runs/ }).click()
  await expect.poll(remembered).toEqual([session.id, expect.stringContaining(session.id)])

  const restore = dropConnection(orx, home)
  await expect(page.getByRole('status').filter({ hasText: 'Reconnecting to' })).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(new RegExp(`/tasks/${first}`))
  await expect(page.getByRole('textbox', { name: 'Session title' })).toHaveValue('Check remote delivery')
  restore()

  await expect.poll(remembered, { timeout: 30_000 }).toEqual([first, expect.stringContaining(first)])

  holdNextSave = true
  await page.goForward()
  const loseSave = await saving.promise
  const reconnect = dropConnection(orx, home)
  await expect(page.getByRole('status').filter({ hasText: 'Reconnecting to' })).toBeVisible()
  reconnect()
  await expect(page.getByRole('status').filter({ hasText: 'Reconnecting to' })).toHaveCount(0)
  const rename = () => page.request.patch(`${workspace}/api/chat/sessions/${session.id}`, { headers, data: { title: 'Compare both runs' } })
  await expect.poll(async () => (await rename()).ok(), { timeout: 30_000 }).toBe(true)
  await expect(page.getByRole('textbox', { name: 'Session title' })).toHaveValue('Compare both runs')
  loseSave()
  await expect.poll(remembered, { message: 'a save lost with the old connection goes again on the new one' }).toEqual([session.id, expect.stringContaining(session.id)])
  await expect(page.getByText('The remote OpenResearch connection is unavailable.')).toHaveCount(0)

  await page.waitForResponse(async (response) =>
    response.url() === `${orx.url}/api/remote/sessions` && (await response.json()).sessions[0].status === 'connected')
  const listed = Promise.withResolvers<void>()
  await page.route('**/api/remote/sessions', async (route) => {
    await listed.promise
    await route.continue()
  })
  await expect(await page.request.post(`${workspace}/_orx/disconnect`, { headers })).toBeOK()
  const strip = page.getByRole('button', { name: /^Disconnected from / })
  await expect(strip).toBeVisible()
  const before = toMachines.length
  await page.goBack()
  await expect.poll(() => toMachines.slice(before)
    .filter(({ method, path, status }) => method === 'POST' && path.endsWith('/ui-state') && status === 502)
    .map(({ path }) => path.replace(/.*\/api\//, '')).sort()).toEqual([`projects/${project.id}/ui-state`, 'settings/ui-state'])
  await strip.click()
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 30_000 }).toBe('connected')
  listed.resolve()
  await expect.poll(remembered, { message: 'a machine that kept running gets the saves it missed', timeout: 30_000 }).toEqual([first, expect.stringContaining(first)])

  dropConnection(orx, home)
  await expect(page.getByRole('status').filter({ hasText: 'Reconnecting to' })).toBeVisible()
  await page.goForward()
  await expect(page).toHaveURL(new RegExp(`/tasks/${session.id}`))
  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: /^Actions for \W?lab\W?$/ }).click()
  await page.getByRole('menuitem', { name: 'Forget this machine…', exact: true }).click()
  await page.getByRole('dialog', { name: /^Forget \W?lab/ }).getByRole('button', { name: 'Forget', exact: true }).click()
  await expect(page.getByRole('status').filter({ hasText: 'Reconnecting to' })).toHaveCount(0)
  const error = page.getByText('Remote session not found.')
  await expect(error).toHaveCount(0)
  await expect(error.waitFor({ timeout: 5_000 }), 'the unsaved chat of a forgotten machine is no error').rejects.toThrow('Timeout')
})

test('a machine’s menu leaves its Update button free in a narrow window', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  orx.addRemote('lab', { reports: '0.2.0' })
  await (await orx.connect('lab')).wait('connected')
  await (await orx.createProject('Local')).open(page)
  await page.setViewportSize({ width: 800, height: 820 })

  await page.getByRole('button', { name: /^Machines/ }).click()
  const update = page.getByRole('dialog', { name: 'Machines' }).getByRole('button', { name: /^Update \W?lab\W?$/ })
  await update.hover()
  await expect(page.getByRole('menuitem', { name: 'Forget this machine…', exact: true })).toBeVisible()
  await update.click({ trial: true, timeout: 5_000 })
})

test('a machine’s live usage is its own in Settings, and its open dialog says when the connection drops', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('lab')
  await (await orx.connect('lab')).wait('connected')
  const local = await orx.createProject('Local')
  await page.goto(`${orx.url}/projects/${local.id}/settings/compute`)

  await page.getByRole('button', { name: /^Machine: / }).click()
  await page.getByRole('menuitem', { name: /^lab/ }).click()
  await expect(page.getByRole('button', { name: /^\W?lab.*CPU/ })).toBeVisible()

  await page.getByRole('button', { name: 'Machines', exact: true }).click()
  await page.getByRole('button', { name: /^Actions for \W?lab\W?$/ }).click()
  await page.getByRole('menuitem', { name: /^Usage on \W?lab\W?$/ }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog.getByText('Live', { exact: true })).toBeVisible()
  dropConnection(orx, home)
  await expect(dialog.getByText('Not connected', { exact: true })).toBeVisible({ timeout: 30_000 })
})

test('a machine’s running experiments leave the Machines menu when its connection drops', async ({ page, agent, runs, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  const { home, project } = await openRemoteChat(page, orx, 'lab')
  const training = runs.script([{ hold: 'training' }])
  agent.script('Start training.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Training --run-command '${training}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
    ].join('\n') },
    { say: 'Training started.' },
  ])
  await send(page, 'Start training.')
  await runs.reached('training')

  await page.getByRole('button', { name: 'Machines', exact: true }).click()
  const running = page.getByRole('group', { name: 'Running experiments' })
  await expect(running.getByRole('button', { name: /^Training/ })).toBeVisible()
  dropConnection(orx, home)
  await expect(running, 'nothing old is shown as running now').toHaveCount(0, { timeout: 30_000 })
  runs.release('training')
})

test('the page of orx up --remote names its machine in the live usage and stops asking for it while the connection is down', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('lab')
  const { child, dashboard } = await openRemoteDashboard(orx, 'lab')
  try {
    await expect.poll(async () => (await (await page.request.get(`${dashboard}/_orx/runtime`)).json()).session.status, { timeout: 30_000 }).toBe('connected')
    const post = async (route: string, data: object) => {
      const response = await page.request.post(`${dashboard}/api/${route}`, { headers: { origin: new URL(dashboard).origin }, data })
      await expect(response).toBeOK()
      return response.json()
    }
    await post('settings/ui-state', { onboardingCompleted: true, tourCompleted: true })
    const { project } = await post('projects', { name: 'Remote', path: path.join(home, 'training'), createFolder: true, requireNewFolder: true, initializeGit: true })
    await page.goto(new URL(`/projects/${project.id}/settings/compute`, dashboard).href)
    await expect(page.getByRole('button', { name: /^\W?lab.*CPU/ })).toBeVisible()
    dropConnection(orx, home)
    await expect(page.getByRole('button', { name: /^\W?lab.*Not connected/ })).toBeVisible({ timeout: 30_000 })
  } finally {
    if (child.kill('SIGINT')) await once(child, 'exit')
  }
})

test('a login that ends under an open chat waits for a click, and signing in brings the chat back with its draft', async ({ page, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  let reading = Promise.resolve()
  await page.routeWebSocket('**/api/events/ws', (socket) => {
    const server = socket.connectToServer()
    socket.onMessage(async (message) => {
      if (String(message).includes('/_orx/runtime"')) await reading
      server.send(message)
    })
  })
  const { home, workspace } = await openRemoteChat(page, orx, 'asks', 'fixture-answer')
  await composer(page).fill('A draft worth keeping')
  const terminals = countTerminals(page)
  const before = sshLog(home).connections.length

  process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')
  const strip = page.getByRole('button', { name: /^\W?asks\W?'s SSH access needs a password or authentication code Sign in$/ })
  await expect(strip).toBeVisible({ timeout: 30_000 })
  await expect(composer(page)).toHaveText('A draft worth keeping')
  expect(terminals).toHaveLength(0)

  await page.getByRole('button', { name: 'New Chat', exact: true }).click()
  await page.getByRole('button', { name: 'Local', exact: true }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'Sign in', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'asks' })
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()
  await expect(dialog).toBeHidden()
  await page.goBack()
  await expect(composer(page)).toHaveText('A draft worth keeping')
  await expect(strip).toBeVisible()

  const machines = page.getByRole('button', { name: 'Machines (1 machine needs sign-in)' })
  const picker = page.getByRole('dialog', { name: 'Machines' })
  const visible = picker.getByRole('checkbox', { name: /^Show \W?asks\W? in sidebar$/ })
  await machines.click()
  await picker.getByRole('button', { name: /^Actions for \W?asks\W?$/ }).click()
  await page.getByRole('menuitem', { name: /^Forget this machine/ }).click()
  const forget = page.getByRole('dialog', { name: /^Forget \W?asks/ })
  await expect(forget).toBeVisible()
  await expect(forget.getByRole('checkbox')).toHaveCount(0)
  await forget.getByRole('button', { name: 'Cancel' }).click()

  await machines.click()
  await visible.uncheck()
  await visible.click()
  await expect(dialog).toBeVisible()
  await expect(picker).toBeHidden()
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()
  await orx.api('/api/remote/sessions', { host: 'asks' })
  expect((await page.request.get(`${workspace}/_orx/stop-host`)).status()).toBe(409)
  expect(sshLog(home).connections, 'the one attempt after the login ended').toHaveLength(before + 1)
  expect(sshLog(home).signIns).toHaveLength(1)

  const faults = path.join(home, 'faults.json')
  writeFileSync(faults, JSON.stringify({ prompt: 'Password:', refuse: 'ssh: connect to host asks port 22: Connection refused\n' }))
  await expect(await page.request.post(`${workspace}/_orx/reconnect`, { headers: { origin: orx.url } })).toBeOK()
  const details = page.getByRole('button', { name: /^Could not connect to \W?asks\W? .*Details$/ })
  await expect(details).toBeVisible({ timeout: 30_000 })
  const opened = terminals.length
  const stale = Promise.withResolvers<void>()
  reading = stale.promise
  writeFileSync(faults, JSON.stringify({ prompt: 'Password:' }))
  await orx.api('/api/remote/sessions', { host: 'asks' })
  await expect(machines, 'the list of machines hears of the refusal first').toBeVisible({ timeout: 30_000 })
  await details.click()
  stale.resolve()
  await expect(dialog.getByRole('button', { name: 'Sign in', exact: true })).toBeVisible()
  expect(terminals, 'Details never starts a sign-in').toHaveLength(opened)
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()

  await strip.click()
  await answer(dialog, 'fixture-answer')
  await expect(dialog).toBeHidden({ timeout: 60_000 })
  await expect(strip).toBeHidden()
  await expect(composer(page)).toHaveText('A draft worth keeping')
  expect(sshLog(home).signIns).toHaveLength(2)
})

test('a frozen link never costs the login a person typed, and a dead one asks again after one attempt', async ({ page, agent, launchOrx }) => {
  test.setTimeout(150_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'typed')
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'typed')
  await answer(dialog, 'fixture-answer')
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 60_000 })

  const status = async () => (await remoteSession(page, orx))?.status
  const reusing = () => sshLog(home).channels.filter(({ args }) => args.includes('-oProxyCommand=false')).length
  const freeze = async () => {
    const before = reusing()
    configureLink(home, { frozen: true })
    await expect.poll(reusing, { message: 'the retry goes through the typed login', timeout: 30_000 }).toBeGreaterThan(before)
  }
  const saved = path.join(orx.data, 'remote-sessions')
  const record = path.join(saved, readdirSync(saved).find((name) => name.endsWith('.signed-in'))!)
  for (const change of ['none', 'unreadable record', 'restart']) {
    if (change === 'unreadable record') {
      renameSync(record, `${record}.kept`)
      mkdirSync(record)
    }
    if (change === 'restart') {
      rmdirSync(record)
      renameSync(`${record}.kept`, record)
      await orx.restart()
      await orx.api('/api/remote/sessions', { host: 'typed' })
      await expect.poll(status, { timeout: 30_000 }).toBe('connected')
    }
    await freeze()
    configureLink(home, {})
    await expect.poll(status, { timeout: 30_000 }).toBe('connected')
    expect(sshLog(home).controls.map(({ operation }) => operation)).not.toContain('stop')
    expect(sshLog(home).signIns).toHaveLength(1)
  }

  const login = Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8'))
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Password:', pauseAt: 'reuse' }))
  configureLink(home, { frozen: true })
  await agent.reached('reuse')
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()
  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: 'Connect to remote' }).click()
  await dialog.getByRole('button', { name: /^typed.*Connecting…$/ }).click()
  await expect(dialog.getByRole('heading', { name: /^Reconnecting to / })).toBeVisible()

  const { connections } = sshLog(home)
  process.kill(login, 'SIGKILL')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Password:' }))
  agent.release('reuse')
  await expect(dialog.getByRole('button', { name: 'Sign in', exact: true })).toBeVisible({ timeout: 30_000 })
  await expect(signInTerminal(dialog), 'nobody asked to sign in').toHaveCount(0)
  for (const crashed of [false, true, true]) {
    if (crashed) await orx.restart('SIGKILL')
    await expect.poll(() => remoteSession(page, orx)).toMatchObject({ status: 'disconnected', needsUser: 'signIn' })
    expect(sshLog(home).connections, 'a refusal outlives orx').toHaveLength(connections.length + 1)
  }
  expect(sshLog(home).signIns).toHaveLength(1)
})

test('a typed login that stops answering can be replaced from the chat at once, past the jump host connection that stopped with it', async ({ page, agent, launchOrx }) => {
  test.setTimeout(150_000)
  const orx = await launchOrx()
  const gate = orx.addRemote('gate')
  writeSshConfig(orx, `Host asks
  ProxyJump gate
Host gate
  ControlMaster auto
  ControlPath ~/.ssh/own-%C
  ControlPersist 5m
`)
  const { home } = await openRemoteChat(page, orx, 'asks', 'fixture-answer')
  const jumpSockets = () => sshLog(gate).jumps.map(({ controlPath }) => controlPath === 'none' ? 'none' : 'own')
  await composer(page).fill('A draft worth keeping')
  const terminals = countTerminals(page)
  const before = sshLog(home).connections.length

  const faults = path.join(home, 'faults.json')
  writeFileSync(faults, JSON.stringify({ prompt: 'Password:', pauseAt: 'reuse' }))
  configureLink(home, { frozen: true })
  const strip = page.getByRole('button', { name: /^Reconnecting to \W?asks\W? Sign in$/ })
  await expect(strip).toBeVisible({ timeout: 30_000 })
  expect(terminals).toHaveLength(0)
  expect(sshLog(home).connections, 'orx waits for the login').toHaveLength(before)
  await agent.reached('reuse')
  const stalled = jumpSockets()
  expect(new Set(stalled)).toEqual(new Set(['own']))

  writeFileSync(faults, JSON.stringify({ prompt: 'Password:' }))
  configureLink(home, {})
  await strip.click()
  const dialog = page.getByRole('dialog', { name: 'asks' })
  await answer(dialog, 'fixture-answer')
  await expect(dialog).toBeHidden({ timeout: 60_000 })
  await expect(page.getByRole('button', { name: /asks.* Sign in$/ })).toBeHidden()
  await expect(composer(page)).toHaveText('A draft worth keeping')
  expect(sshLog(home).controls.filter(({ operation }) => operation === 'stop')).toHaveLength(1)
  expect(sshLog(home).signIns).toHaveLength(2)
  expect(jumpSockets().slice(stalled.length), 'the check and the sign-in').toEqual(['none', 'none'])
  agent.release('reuse')

  process.kill(sshLog(home).connections.at(-1)!.pid, 'SIGKILL')
  await expect.poll(jumpSockets, { timeout: 30_000 }).toEqual([...stalled, 'none', 'none', 'own'])
})

const loginPid = (home: string) => Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8'))
const orxKeys = (home: string) => readFileSync(path.join(home, '.ssh', 'authorized_keys'), 'utf8').match(/^ssh-ed25519 \S+ openresearch$/gm) ?? []
const keyOffer = (dialog: Locator) => dialog.getByRole('heading', { name: 'Set up an SSH key?' })

async function dropLogin(home: string) {
  const { connections } = sshLog(home)
  process.kill(loginPid(home), 'SIGKILL')
  await expect.poll(() => sshLog(home).connections.length, { timeout: 30_000 }).toBeGreaterThan(connections.length)
}

async function setUpKey(dialog: Locator, leave: string) {
  await dialog.getByRole('button', { name: 'Set up key' }).click()
  await expect(dialog.getByRole('heading', { name: 'SSH key set up' })).toBeVisible({ timeout: 30_000 })
  await dialog.getByRole('button', { name: leave, exact: true }).click()
}

async function editMachine(page: Page, host: string) {
  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: new RegExp(`^Actions for \\W?${host}\\W?$`) }).click()
  await page.getByRole('menuitem', { name: 'Rename and change icon…', exact: true }).click()
  return page.getByRole('dialog')
}

test('after one password, a machine that got a key comes back by itself, and experiments never use the key', async ({ page, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'keyed', { keys: true })
  const known = path.join(home, '.ssh', 'authorized_keys')
  mkdirSync(path.dirname(known))
  writeFileSync(known, 'ssh-ed25519 AAAA someone')
  writeSshConfig(orx, 'Host keyed\n  User researcher\n')
  const project = await orx.createProject('Local')
  await project.open(page)
  const dialog = await addRemote(page, 'keyed')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  await expect(dialog).toContainText(/Public key, added on \W?researcher@keyed\W?/)
  await setUpKey(dialog, 'Continue')
  await expect(agentsStep(dialog)).toBeVisible()
  expect(readFileSync(known, 'utf8')).toMatch(/^ssh-ed25519 AAAA someone\n+ssh-ed25519 \S+ openresearch\n$/)

  const status = async () => (await remoteSession(page, orx))?.status
  await dropLogin(home)
  await expect.poll(status, { timeout: 30_000 }).toBe('connected')
  await orx.restart('SIGKILL', { meanwhile: async () => void process.kill(loginPid(home), 'SIGKILL') })
  await orx.api('/api/remote/sessions', { host: 'keyed' })
  await expect.poll(status, { timeout: 30_000 }).toBe('connected')
  expect(sshLog(home).prompts).toHaveLength(1)

  const before = sshLog(home)
  const sockets = before.channels.flatMap(({ controlPath }) => controlPath ?? [])
  expect(new Set(sockets).size, 'the key never changes which connection is shared').toBe(1)
  const run = (...args: string[]) => execFileSync(process.env.ORX_E2E_BINARY!, args, { env: orx.env, encoding: 'utf8' })
  const experiment = /^ *id: *(\S+)/m.exec(run('create-experiment', project.id, '--title', 'Training', '--run-command', 'true'))![1]
  run('exp', 'run', experiment, '--backend', 'ssh', '--host', 'keyed')
  const runLogins = () => sshLog(home).identities.slice(before.identities.length)
  await expect.poll(() => runLogins().length, { timeout: 30_000 }).toBeGreaterThan(0)
  expect(runLogins().flat().join('\n')).not.toContain('openresearch_ed25519')
})

test('a typed login that freezes right after the machine got a key is replaced without a sign-in', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'keyed', { keys: true })
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'keyed')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  await setUpKey(dialog, 'Continue')
  await dialog.getByRole('button', { name: 'Done' }).click()

  const terminals = countTerminals(page)
  const { connections } = sshLog(home)
  configureLink(home, { frozen: true, master: loginPid(home) })
  const asked: (string | null)[] = []
  await expect.poll(async () => {
    asked.push((await remoteSession(page, orx)).needsUser)
    return sshLog(home).connections.length
  }, { timeout: 60_000 }).toBeGreaterThan(connections.length)
  expect(asked).not.toContain('signIn')
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 30_000 }).toBe('connected')
  expect(terminals).toHaveLength(0)
  expect(sshLog(home).prompts).toHaveLength(1)
})

test('“Not now” in one window never undoes the key another one set up, and Edit machine stops using it and brings it back', async ({ page, context, launchOrx }) => {
  test.setTimeout(240_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'shared', { keys: true })
  await (await orx.connect('shared')).wait('disconnected')
  const project = await orx.createProject('Local')
  const windows = [page, await context.newPage()]
  const [first, second] = windows.map((window) => window.getByRole('dialog', { name: 'shared' }))
  for (const window of windows) await project.open(window)

  const status = () => remoteSession(page, orx)
  const signIn = async () => {
    for (const window of windows) {
      await window.getByRole('button', { name: /^Sign in \W?shared\W?$/ }).click()
      await expect(signInTerminal(window)).toContainText(window === page ? 'Password:' : 'Another window is signing in to', { timeout: 30_000 })
    }
    await answer(first, 'fixture-answer')
  }
  for (const signIns of [1, 2]) {
    await signIn()
    for (const dialog of [first, second]) await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
    await setUpKey(first, 'Done')
    await second.getByRole('button', { name: 'Not now' }).click()
    for (const dialog of [first, second]) await expect(dialog).toBeHidden()
    expect(await status()).toMatchObject({ status: 'connected', sshKey: { inUse: true, offer: false } })
    expect(sshLog(home).signIns).toHaveLength(signIns)
    expect(orxKeys(home)).toHaveLength(1)
    if (signIns === 2) break

    await dropLogin(home)
    await expect.poll(async () => (await status()).status, { timeout: 30_000 }).toBe('connected')
    writeFileSync(path.join(home, '.ssh', 'authorized_keys'), '')
    await dropLogin(home)
  }

  const edit = await editMachine(page, 'shared')
  const stop = edit.getByRole('button', { name: 'Stop using' })
  const name = edit.getByRole('textbox', { name: 'Name' })
  await expect(stop).toBeVisible()
  await name.fill('Another name')
  await expect(edit.getByText('OpenResearch key')).toBeHidden()
  await name.fill('shared')
  await stop.click()
  await expect(edit.getByRole('status')).toContainText(orxKeys(home)[0]!.slice(-'12345678 openresearch'.length))
  await expect(edit.getByRole('button', { name: 'Set up…' })).toBeVisible()
  expect(orxKeys(home), 'orx never removes a line').toHaveLength(1)
  await page.keyboard.press('Escape')

  await dropLogin(home)
  await signIn()
  for (const dialog of [first, second]) await expect(dialog).toBeHidden({ timeout: 60_000 })
  expect(sshLog(home).signIns).toHaveLength(3)

  await (await editMachine(page, 'shared')).getByRole('button', { name: 'Set up…' }).click()
  await setUpKey(first, 'Done')
  await expect(first).toBeHidden()
  expect(await status()).toMatchObject({ sshKey: { inUse: true } })
  expect(orxKeys(home)).toHaveLength(1)
})

test('a machine that wants a code after the key says so, stops using the key it had, and never offers one again', async ({ page, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'strict', { keys: 'code' })
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'strict')
  await answer(dialog, 'fixture-answer')
  const hearsOfTheCode = async (start: string, leave: string) => {
    await dialog.getByRole('button', { name: start }).click({ timeout: 60_000 })
    await expect(dialog.getByRole('heading', { name: /^\W?strict\W? asks for more than a key$/ })).toBeVisible({ timeout: 30_000 })
    await expect(dialog).toContainText(orxKeys(home)[0]!.slice(-'12345678 openresearch'.length))
    await dialog.getByRole('button', { name: leave, exact: true }).click()
  }
  await hearsOfTheCode('Set up key', 'Continue')
  await expect(agentsStep(dialog)).toBeVisible()
  await dialog.getByRole('button', { name: 'Done' }).click()

  changeLogin(home, { keys: true })
  await (await editMachine(page, 'strict')).getByRole('button', { name: 'Set up…' }).click()
  await setUpKey(dialog, 'Done')
  changeLogin(home, { keys: 'code' })
  const signIn = async () => {
    await dropLogin(home)
    await expect.poll(async () => (await remoteSession(page, orx)).needsUser, { timeout: 30_000 }).toBe('signIn')
    await orx.restart('SIGKILL')
    await page.reload()
    await page.getByRole('button', { name: /^Sign in \W?strict\W?$/ }).click({ timeout: 30_000 })
    await answer(dialog, 'fixture-answer')
  }
  await signIn()
  chmodSync(orx.config, 0o500)
  await dialog.getByRole('button', { name: 'Set up key' }).click({ timeout: 60_000 })
  await expect(dialog.getByRole('alert')).toContainText(/asks for more than a key\. OpenResearch couldn't save that and may still try it: Could not save .*settings\.json/, { timeout: 30_000 })
  expect((await remoteSession(page, orx)).sshKey).toMatchObject({ inUse: true })
  chmodSync(orx.config, 0o700)
  await hearsOfTheCode('Try again', 'Done')
  expect((await remoteSession(page, orx)).sshKey).toMatchObject({ inUse: false, offer: false })
  await signIn()
  await expect(dialog).toBeHidden({ timeout: 60_000 })
  expect(sshLog(home).signIns).toHaveLength(3)
})

test('a key that only the machine’s website can add is ready to copy, and works once it is there', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'website', { keys: 'website' })
  const known = path.join(home, '.ssh', 'authorized_keys')
  mkdirSync(path.dirname(known))
  writeFileSync(known, '', { mode: 0o444 })
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write'], { origin: orx.url })
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'website')
  await answer(dialog, 'fixture-answer')
  await dialog.getByRole('button', { name: 'Set up key' }).click({ timeout: 60_000 })
  const failed = dialog.getByRole('alert')
  await expect(failed).toContainText(/couldn't save it in \W?~\/\.ssh\/authorized_keys/, { timeout: 30_000 })
  await dialog.getByRole('button', { name: 'Copy key' }).click()
  const copied = () => page.evaluate(() => navigator.clipboard.readText())
  await expect.poll(copied).toMatch(/^ssh-ed25519 \S+ openresearch$/)
  const key = await copied()

  const tryAgain = dialog.getByRole('button', { name: 'Try again' })
  chmodSync(known, 0o600)
  await tryAgain.click()
  await expect(failed).toContainText(/didn't accept the key/, { timeout: 30_000 })
  expect(orxKeys(home)).toEqual([key])
  changeLogin(home, { keys: 'website', pauseAt: 'check' })
  await tryAgain.click()
  await expect(failed).toContainText(/couldn't check the key/, { timeout: 30_000 })
  await expect(dialog, 'the line from the try before is still there').toContainText(key.slice(-'12345678 openresearch'.length))
  changeLogin(home, { keys: 'website' })
  const additions = () => sshLog(home).controls.filter(({ args }) => args.at(-1)!.includes('authorized_keys')).length
  const added = additions()

  writeFileSync(path.join(home, 'website-keys'), key)
  chmodSync(orx.config, 0o500)
  await tryAgain.click()
  await expect(failed).toContainText('The key works, but', { timeout: 30_000 })
  chmodSync(orx.config, 0o700)
  await dropLogin(home)
  await expect.poll(async () => (await remoteSession(page, orx)).needsUser, { timeout: 30_000 }).toBe('signIn')
  await tryAgain.click()
  await expect(dialog.getByRole('heading', { name: 'SSH key set up' })).toBeVisible({ timeout: 30_000 })
  expect(additions()).toBe(added)
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 30_000 })
  expect(sshLog(home).prompts).toHaveLength(1)
})

test('a key is used only for the account it was set up for, and never behind a jump host', async ({ page, launchOrx }) => {
  test.setTimeout(240_000)
  const orx = await launchOrx()
  await orx.onboard()
  orx.addRemote('gate')
  const configure = (one: string) => writeSshConfig(orx, `Host one
  ${one}
Host east west
  ProxyJump gate
Host one two east west
  HostName lab.internal
  User researcher
`)
  configure('')
  const [one, two, east, west] = ['one', 'two', 'east', 'west'].map((host) => asksForPassword(orx, host, { keys: true }))
  symlinkSync(one, path.join(path.dirname(one), 'lab.internal'))
  for (const host of ['one', 'two', 'east', 'west']) await (await orx.connect(host)).wait('disconnected')
  await (await orx.createProject('Local')).open(page)

  const signIn = async (host: string) => {
    await page.getByRole('button', { name: new RegExp(`^Sign in \\W?${host}\\W?$`) }).click()
    const dialog = page.getByRole('dialog', { name: host })
    await answer(dialog, 'fixture-answer')
    return dialog
  }
  const namesKey = (home: string) => sshLog(home).identities.at(-1)!.some((identity) => identity.endsWith('openresearch_ed25519'))
  for (const host of ['east', 'west']) {
    await expect(await signIn(host)).toBeHidden({ timeout: 60_000 })
    const edit = await editMachine(page, host)
    await expect(edit.getByRole('textbox', { name: 'SSH connection' })).toBeVisible()
    await expect(edit.getByText('OpenResearch key')).toHaveCount(0)
    await page.keyboard.press('Escape')
  }

  await setUpKey(await signIn('one'), 'Done')
  const other = await signIn('two')
  await other.getByRole('button', { name: 'Not now' }).click({ timeout: 60_000 })
  await expect(other).toBeHidden()
  expect(namesKey(two), 'the same account on another saved machine').toBe(false)
  await dropLogin(one)
  expect(namesKey(one)).toBe(true)

  const settled = async () => (await orx.api<{ sessions: { host: string; status: string }[] }>('/api/remote/sessions')).sessions.find(({ host }) => host === 'one')!.status
  await expect.poll(settled, { timeout: 30_000 }).toBe('connected')
  for (const [change, offers] of [['ProxyJump gate', false], ['User someone', true], ['User someone', false]] as const) {
    configure(change)
    await dropLogin(one)
    await expect.poll(settled, { timeout: 30_000 }).toBe('disconnected')
    expect(namesKey(one), change).toBe(false)
    const dialog = await signIn('one')
    if (offers) await dialog.getByRole('button', { name: 'Not now' }).click({ timeout: 60_000 })
    await expect(dialog).toBeHidden({ timeout: 60_000 })
  }
})

test('a machine that lost the key’s line takes the person’s own login, and offers a sign-in once that fails too', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'keyed', { keys: true })
  const config = writeSshConfig(orx, 'Host keyed\n  IdentityFile ~/.ssh/own\n')
  writeFileSync(path.join(path.dirname(config), 'own'), 'a key the machine declines')
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'keyed')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  await setUpKey(dialog, 'Continue')
  await dialog.getByRole('button', { name: 'Done' }).click()

  writeFileSync(path.join(home, '.ssh', 'authorized_keys'), '')
  changeLogin(home, { keys: true, agent: { accepted: true } })
  await dropLogin(home)
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 30_000 }).toBe('connected')

  const signIn = page.getByRole('button', { name: /^Sign in \W?keyed\W?$/ })
  changeLogin(home, { keys: true, maxTries: 2 })
  await dropLogin(home)
  await expect(signIn, 'only the login with the key has too many tries').toBeVisible({ timeout: 30_000 })
  changeLogin(home, { keys: true, maxTries: 3, agent: { declined: 2 } })
  const { connections } = sshLog(home)
  await orx.api(`/api/remote/sessions/${(await remoteSession(page, orx)).id}/reconnect`, undefined, 'POST')
  await expect.poll(() => sshLog(home).connections.length, { timeout: 30_000 }).toBe(connections.length + 2)
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 30_000 }).toBe('disconnected')
  expect((await remoteSession(page, orx)).needsUser, 'only the login without the key has too many tries').toBe('signIn')
  expect(sshLog(home).prompts).toHaveLength(1)
})

test('a key setup that ends late undoes neither “Stop using” nor the answer for a new address', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '2' } })
  await orx.onboard()
  const home = asksForPassword(orx, 'late', { keys: true })
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'late')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  await setUpKey(dialog, 'Continue')
  await dialog.getByRole('button', { name: 'Done' }).click()

  const saved = () => JSON.parse(readFileSync(path.join(orx.config, 'settings.json'), 'utf8')).sshKeys
  const { id, sshKey: { account } } = await remoteSession(page, orx)
  expect(saved()).toEqual({ late: account })
  changeLogin(home, { keys: true, pauseAt: 'check' })
  const setUpElsewhere = async (meanwhile: () => Promise<unknown>) => {
    const setUp = page.request.post(`${orx.url}/api/remote/sessions/${id}/ssh-key`, { headers: { origin: orx.url }, data: { account } })
    await agent.reached('check')
    await meanwhile()
    agent.release('check')
    return (await setUp).status()
  }

  const edit = await editMachine(page, 'late')
  const stopped = page.waitForResponse((response) => response.request().method() === 'DELETE')
  expect(await setUpElsewhere(async () => {
    const asked = page.waitForRequest((request) => request.method() === 'DELETE')
    await edit.getByRole('button', { name: 'Stop using' }).click()
    await asked
  })).toBe(200)
  await stopped
  expect(saved()).toEqual({ late: false })
  await expect(edit.getByRole('button', { name: 'Set up…' })).toBeVisible()

  expect(await setUpElsewhere(() => orx.api('/api/remote/hosts/late', { command: 'ssh someone@late', keepMatched: false }, 'PUT'))).toBe(409)
  expect(saved()).toEqual({ late: false })
})

test('a key setup whose machine gets a new address after the line was added says that the line is there', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx({ env: { ORX_TEST_SPEEDUP: '2' } })
  await orx.onboard()
  const home = asksForPassword(orx, 'moved', { keys: true, pauseAt: 'check' })
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'moved')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  const { sshKey: { account } } = await remoteSession(page, orx)
  await dialog.getByRole('button', { name: 'Set up key' }).click()
  await agent.reached('check')
  agent.release('check')
  await expect.poll(() => existsSync(path.join(home, '.ssh', 'authorized_keys')), { timeout: 30_000 }).toBe(true)
  await agent.reached('check')
  await orx.api('/api/remote/hosts/moved', { command: 'ssh someone@moved', keepMatched: false }, 'PUT')
  agent.release('check')
  await expect(dialog.getByRole('alert')).toContainText(`'moved' was changed or removed during the setup. The key was added to ${account}, and nothing was saved.`, { timeout: 30_000 })
  await expect(dialog).toContainText(orxKeys(home)[0]!.slice(-'12345678 openresearch'.length))
  expect(JSON.parse(readFileSync(path.join(orx.config, 'settings.json'), 'utf8')).sshKeys ?? {}).toEqual({})
})

for (const state of ['reconnecting', 'disconnected']) {
  test(`a key that logs in but may not forward can be stopped while the machine is ${state}, and the person’s own login comes back`, async ({ page, launchOrx }) => {
    test.setTimeout(120_000)
    const orx = await launchOrx()
    await orx.onboard()
    const home = asksForPassword(orx, 'narrow', { keys: 'locksForwards' })
    await (await orx.createProject('Local')).open(page)
    const dialog = await addRemote(page, 'narrow')
    await answer(dialog, 'fixture-answer')
    await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
    await setUpKey(dialog, 'Continue')
    await dialog.getByRole('button', { name: 'Done' }).click()

    await dropLogin(home)
    const status = async () => (await remoteSession(page, orx)).status
    const tries = () => sshLog(home).channels.filter(({ forward }) => forward).length
    const tried = tries()
    await expect.poll(tries, { timeout: 30_000 }).toBeGreaterThan(tried + 2)
    if (state === 'disconnected') await orx.api(`/api/remote/sessions/${(await remoteSession(page, orx)).id}/disconnect`, undefined, 'POST')
    expect(await status()).toBe(state)

    const edit = await editMachine(page, 'narrow')
    await expect(edit.getByText('In use', { exact: true })).toBeVisible()
    await edit.getByRole('button', { name: 'Stop using' }).click()
    await expect(edit.getByRole('status')).toContainText(orxKeys(home)[0]!.slice(-'12345678 openresearch'.length))
    await expect(edit.getByText('Not in use', { exact: true })).toBeVisible()
    await expect(edit.getByRole('button', { name: 'Set up…' }), 'only a connected machine can get a key').toHaveCount(0)

    if (state === 'disconnected') await edit.getByRole('button', { name: 'Connect', exact: true }).click()
    await page.keyboard.press('Escape')
    await page.getByRole('button', { name: /^Sign in \W?narrow\W?$/ }).click({ timeout: 30_000 })
    await answer(dialog, 'fixture-answer')
    await expect.poll(status, { timeout: 60_000 }).toBe('connected')
    expect(sshLog(home).signIns).toHaveLength(2)
  })
}

for (const works of [true, false]) test(`a login with the key that is still under way when “Stop using” is clicked is not kept${works ? '' : ', even if the machine runs nothing for it'}`, async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'slow', { keys: true })
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'slow')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  await setUpKey(dialog, 'Continue')
  await dialog.getByRole('button', { name: 'Done' }).click()

  changeLogin(home, { keys: true, pauseAt: 'key' })
  process.kill(loginPid(home), 'SIGKILL')
  await agent.reached('key')
  const edit = await editMachine(page, 'slow')
  await edit.getByRole('button', { name: 'Stop using' }).click()
  await expect(edit.getByText('Not in use', { exact: true })).toBeVisible()
  await page.keyboard.press('Escape')
  changeLogin(home, { keys: true })
  if (!works) writeFileSync(path.join(home, 'rc'), 'exit 1\n')
  agent.release('key')
  await expect(page.getByRole('button', { name: /^Sign in \W?slow\W?$/ })).toBeVisible({ timeout: 30_000 })
})

test('“Stop using” leaves the connection that experiments signed in to, and the chat connects over it', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'both', { keys: true })
  const project = await orx.createProject('Local')
  await project.open(page)
  const dialog = await addRemote(page, 'both')
  await answer(dialog, 'fixture-answer')
  await expect(keyOffer(dialog)).toBeVisible({ timeout: 60_000 })
  await setUpKey(dialog, 'Continue')
  await dialog.getByRole('button', { name: 'Done' }).click()
  const [chat, typed] = [sshLog(home).channels[0]!.controlPath, loginPid(home)]
  await orx.api(`/api/remote/sessions/${(await remoteSession(page, orx)).id}/disconnect`, undefined, 'POST')
  process.kill(typed, 'SIGKILL')
  rmSync(chat)

  await page.goto(`${orx.url}/projects/${project.id}/settings/compute`)
  await page.getByRole('button', { name: 'Add compute' }).click()
  await dialog.getByRole('button', { name: /SSH/ }).click()
  await dialog.getByRole('combobox', { name: 'Host or ssh command' }).fill('both')
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await dialog.getByRole('button', { name: 'Connect', exact: true }).click()
  await answer(dialog, 'fixture-answer')
  const sockets = () => sshLog(home).controls.map(({ args }) => args[args.indexOf('-S') + 1]!)
  const experiments = () => sockets().find((socket) => socket !== chat && existsSync(socket))
  await expect.poll(experiments, { timeout: 30_000 }).toBeTruthy()
  symlinkSync(experiments()!, chat)

  await project.open(page)
  const edit = await editMachine(page, 'both')
  await edit.getByRole('button', { name: 'Stop using' }).click()
  await expect(edit.getByText('Not in use', { exact: true })).toBeVisible()
  await edit.getByRole('button', { name: 'Connect', exact: true }).click()
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 60_000 }).toBe('connected')
  expect(sshLog(home).signIns, 'one password for the chat and one for the experiments').toHaveLength(2)
})

test('a key that this computer’s own ssh settings rule out is never added to the machine', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'picky', { keys: true })
  writeSshConfig(orx, 'Host picky\n  PubkeyAcceptedAlgorithms -ssh-ed25519\n')
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'picky')
  await answer(dialog, 'fixture-answer')
  await dialog.getByRole('button', { name: 'Set up key' }).click({ timeout: 60_000 })
  await expect(dialog.getByRole('alert')).toContainText(/ssh-ed25519 key .* not in PubkeyAcceptedAlgorithms/, { timeout: 30_000 })
  expect(existsSync(path.join(home, '.ssh', 'authorized_keys'))).toBe(false)
})

test('a key that a machine doesn’t need, doesn’t take or can’t work with is never called set up', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('odd')
  await (await orx.createProject('Local')).open(page)
  const dialog = await addRemote(page, 'odd')
  await expect(agentsStep(dialog)).toBeVisible({ timeout: 60_000 })
  await dialog.getByRole('button', { name: 'Done' }).click()
  await (await editMachine(page, 'odd')).getByRole('button', { name: 'Set up…' }).click()
  const failed = dialog.getByRole('alert')
  const tryAgain = dialog.getByRole('button', { name: 'Try again' })
  await dialog.getByRole('button', { name: 'Set up key' }).click()
  await expect(failed).toContainText('It let OpenResearch in without asking for the key.', { timeout: 30_000 })

  changeLogin(home, {})
  await tryAgain.click()
  await expect(failed).toContainText(/didn't accept the key/, { timeout: 30_000 })
  expect(existsSync(path.join(home, '.ssh', 'authorized_keys')), 'a machine that takes no keys gets no line').toBe(false)

  changeLogin(home, { keys: 'locksHome' })
  await tryAgain.click()
  await expect(failed).toContainText("Can't write in /nonexistent.", { timeout: 30_000 })
  expect((await remoteSession(page, orx)).sshKey).toMatchObject({ inUse: false })
})

test('settings that can’t be read end a dropped connection with the reason, and it comes back after the repair', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  const { home } = await openRemoteChat(page, orx, 'lab')
  const settings = path.join(orx.config, 'settings.json')
  const saved = readFileSync(settings, 'utf8')
  writeFileSync(settings, '{')
  process.kill(loginPid(home), 'SIGKILL')
  await expect(page.getByText(/Could not parse .*settings\.json/)).toBeVisible({ timeout: 30_000 })
  writeFileSync(settings, saved)
  await page.getByRole('button', { name: 'Details' }).last().click()
  await page.getByRole('dialog').getByRole('button', { name: 'Reconnect' }).click()
  await expect.poll(async () => (await remoteSession(page, orx)).status, { timeout: 30_000 }).toBe('connected')
})

test('a file on its way to a machine whose login is gone comes back at once', async ({ page, agent, launchOrx }) => {
  test.setTimeout(150_000)
  const orx = await launchOrx()
  const { home } = await openRemoteChat(page, orx, 'asks', 'fixture-answer')
  const login = Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8'))
  configureLink(home, { uplink: 256 * 1024 })
  await composer(page).fill('Resume from this.')
  await page.locator('section').filter({ has: composer(page) }).locator('input[type=file]').setInputFiles({ name: 'checkpoint.bin', mimeType: 'application/octet-stream', buffer: Buffer.alloc(16 * 1024 * 1024) })
  await page.keyboard.press('Enter')
  await expect(page.getByRole('progressbar', { name: /^Uploading [1-9]\d*%/ })).toBeVisible()

  const faults = path.join(home, 'faults.json')
  writeFileSync(faults, JSON.stringify({ prompt: 'Password:', pauseAt: 'reuse' }))
  configureLink(home, { frozen: true })
  await agent.reached('reuse')
  process.kill(login, 'SIGKILL')
  writeFileSync(faults, JSON.stringify({ prompt: 'Password:' }))
  agent.release('reuse')
  await expect(page.getByRole('alert').filter({ hasText: 'The connection to asks dropped. Try again.' })).toBeVisible({ timeout: 10_000 })
  expect(await remoteSession(page, orx)).toMatchObject({ status: 'disconnected', needsUser: 'signIn' })
})
test('a changed host key shows what ssh said, starts no sign-in, and connects once the key is accepted', async ({ page, launchOrx }) => {
  test.setTimeout(90_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('rebuilt')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ refuse: [
    '@'.repeat(59),
    '@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @',
    '@'.repeat(59),
    ...Array(100).fill('debug1: a proxy that has a lot to say'),
    'Someone could be eavesdropping on you right now (man-in-the-middle attack)!',
    'Offending ED25519 key in /home/e2e/.ssh/known_hosts:4',
    'Host key for rebuilt has changed and you have requested strict checking.',
    'Host key verification failed.\n',
  ].join('\r\n') }))
  await (await orx.createProject('Local')).open(page)
  const terminals = countTerminals(page)

  const dialog = await addRemote(page, 'rebuilt')
  await expect(dialog.getByRole('heading', { name: /^An SSH key for \W?rebuilt\W? changed$/ })).toBeVisible({ timeout: 30_000 })
  await expect(dialog.getByText('Offending ED25519 key in /home/e2e/.ssh/known_hosts:4')).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Debug with agent' })).toHaveCount(0)
  await dialog.getByRole('button', { name: 'Close remote host picker' }).click()
  await page.getByRole('button', { name: 'Machines (Host key changed)' }).click()
  await page.getByRole('button', { name: /^Actions for \W?rebuilt\W?$/ }).click()
  await page.getByRole('menuitem', { name: 'Details', exact: true }).click()

  writeFileSync(path.join(home, 'faults.json'), '{}')
  await dialog.getByRole('button', { name: 'Try again' }).click()
  await expect(dialog).toBeHidden({ timeout: 60_000 })
  await expect.poll(async () => (await remoteSession(page, orx)).status).toBe('connected')
  expect(terminals).toHaveLength(0)
})

test('a second window is told about the first one’s sign-in instead of starting its own, and can take over once that one fails', async ({ page, context, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'shared')
  await (await orx.connect('shared')).wait('disconnected')
  const project = await orx.createProject('Local')
  const second = await context.newPage()
  const dialogs = []
  for (const window of [page, second]) {
    await project.open(window)
    await window.getByRole('button', { name: /^Sign in \W?shared\W?$/ }).click()
    dialogs.push(window.getByRole('dialog', { name: 'shared' }))
    await expect(signInTerminal(dialogs.at(-1)!)).toContainText(window === page ? 'Password:' : 'Another window is signing in to', { timeout: 30_000 })
  }
  expect(sshLog(home).prompts).toHaveLength(1)

  await answer(dialogs[0], 'wrong')
  await expect(signInTerminal(dialogs[0])).toContainText('exited with code 255')
  await dialogs[1].getByRole('button', { name: 'Try again' }).click()
  await answer(dialogs[1], 'fixture-answer')
  for (const dialog of dialogs) await expect(dialog).toBeHidden({ timeout: 60_000 })
  expect(sshLog(home).prompts).toHaveLength(2)
  expect(sshLog(home).signIns).toHaveLength(1)
})

test('a sign-in uses the machine’s current SSH settings, even when they changed since it was refused', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = asksForPassword(orx, 'moved')
  const gate = asksForPassword(orx, 'gate', { prompt: 'Jump password:' })
  await (await orx.connect('moved')).wait('disconnected')
  await (await orx.createProject('Local')).open(page)

  writeSshConfig(orx, 'Host moved\n  ProxyJump gate\n')
  await page.getByRole('button', { name: /^Sign in \W?moved\W?$/ }).click()
  const dialog = page.getByRole('dialog', { name: 'moved' })
  await answer(dialog, 'fixture-answer', 'Jump password:')
  await answer(dialog, 'fixture-answer')
  await expect(dialog).toBeHidden({ timeout: 60_000 })
  for (const machine of [gate, home]) expect(sshLog(machine).prompts).toHaveLength(1)
})

test('Sign in starts one even while another part of the page still shows the machine connected', async ({ page, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  const { home, local } = await openRemoteChat(page, orx, 'asks', 'fixture-answer')
  const { session } = await orx.api<{ session: { id: string } }>('/api/chat/sessions', { projectId: local.id })
  await orx.api(`/api/chat/sessions/${session.id}`, { title: 'Local notes' }, 'PATCH')
  const dialog = page.getByRole('dialog', { name: 'asks' })
  const endLogin = () => process.kill(Number(readFileSync(path.join(home, 'tunnel.pid'), 'utf8')), 'SIGKILL')

  const listed = Promise.withResolvers<void>()
  await page.route(`${orx.url}/api/remote/sessions`, async (route) => {
    await listed.promise
    await route.continue()
  })
  endLogin()
  await page.getByRole('button', { name: /^\W?asks\W?'s SSH access needs a password or authentication code Sign in$/ }).click()
  await answer(dialog, 'fixture-answer')
  listed.resolve()
  await expect(dialog).toBeHidden({ timeout: 60_000 })

  await page.getByRole('button', { name: /^Local notes/ }).click()
  endLogin()
  await page.getByRole('complementary').getByRole('button', { name: /^Sign in \W?asks\W?$/ }).click()
  await answer(dialog, 'fixture-answer')
  await expect(dialog).toBeHidden({ timeout: 60_000 })
  expect(sshLog(home).signIns).toHaveLength(3)
})

test('showing this computer in the sidebar never signs in to a machine that is saved as “local”', async ({ page, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  asksForPassword(orx, 'local')
  await (await orx.connect('local')).wait('disconnected')
  await (await orx.createProject('Local')).open(page)

  await page.getByRole('button', { name: 'Machines (1 machine needs sign-in)' }).click()
  const thisComputer = page.getByRole('dialog', { name: 'Machines' }).getByRole('checkbox').first()
  await thisComputer.uncheck()
  await thisComputer.check()
  await expect(thisComputer).toBeVisible()
  await expect(page.getByRole('dialog', { name: 'local' })).toHaveCount(0)
})

test('a dialog left open never starts a sign-in when the machine refuses someone else', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('left-open')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ refuse: 'ssh: connect to host left-open port 22: Connection refused\n' }))
  await (await orx.createProject('Local')).open(page)
  const terminals = countTerminals(page)
  const dialog = await addRemote(page, 'left-open')
  const signIn = dialog.getByRole('button', { name: 'Sign in', exact: true })
  await expect(dialog.getByRole('heading', { name: /^Could not connect to / })).toBeVisible({ timeout: 30_000 })

  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Password:' }))
  await orx.api('/api/remote/sessions', { host: 'left-open' })
  await expect(signIn, 'another window tried again').toBeVisible({ timeout: 30_000 })
  expect(terminals).toHaveLength(0)

  await signIn.click()
  await answer(dialog, 'wrong')
  await expect(signInTerminal(dialog)).toContainText('exited with code 255')
  await orx.api('/api/remote/hosts/left-open', undefined, 'DELETE')
  await (await orx.connect('left-open')).wait('disconnected')
  await expect(signIn, 'another window removed the machine and added it again').toBeVisible({ timeout: 30_000 })
  await expect(signInTerminal(dialog)).toHaveCount(0)
  expect(terminals).toHaveLength(1)
  expect(sshLog(home).prompts).toHaveLength(1)
})

test('setup that resumes after this computer updated waits for a click to sign in', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('newer', { reports: '99.0.0', protocol: 99 })
  await (await orx.createProject('Local')).open(page)
  const terminals = countTerminals(page)
  const dialog = await addRemote(page, 'newer')
  await expect(dialog.getByRole('heading', { name: 'Update this computer' })).toBeVisible({ timeout: 30_000 })

  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: 'Password:' }))
  process.kill(sshLog(home).connections[0].pid, 'SIGKILL')
  await orx.restart()
  await page.reload()
  await expect(dialog.getByRole('button', { name: 'Sign in', exact: true })).toBeVisible({ timeout: 30_000 })
  expect(terminals).toHaveLength(0)
})

test('the keyboard leaves the sign-in, and closing it over a half-typed password sends nothing and leaves no ssh behind', async ({ page, launchOrx }) => {
  test.setTimeout(90_000)
  const orx = await launchOrx()
  await orx.onboard()
  orx.addRemote('left')
  const gate = asksForPassword(orx, 'gate')
  writeSshConfig(orx, 'Host left\n  ProxyJump gate\n')
  await (await orx.connect('left')).wait('disconnected')
  await (await orx.createProject('Local')).open(page)
  await page.getByRole('button', { name: /^Sign in \W?left\W?$/ }).click()
  const dialog = page.getByRole('dialog', { name: 'left' })
  await expect(signInTerminal(dialog)).toContainText('Password:', { timeout: 30_000 })
  const [{ pid: jump }] = sshLog(gate).prompts
  const machine = execFileSync('ps', ['-o', 'ppid=', '-p', String(jump)], { encoding: 'utf8' }).trim()

  const input = signInTerminal(dialog).getByRole('textbox')
  await expect(input).toBeFocused()
  await page.keyboard.press('Tab')
  await expect(input).not.toBeFocused()
  await input.focus()
  await page.keyboard.type('half-typed')
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()
  await expect.poll(() => spawnSync('ps', ['-p', `${machine},${jump}`]).status, 'the machine’s ssh and the jump host’s are gone').toBe(1)
  expect(sshLog(gate).wrongAnswers).toHaveLength(0)
})

test('orx up --remote with a port opens the page at the sign-in when the jump host asks for a password, and no other orx asks at the same time', async ({ page, context, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  orx.addRemote('alone')
  const gate = asksForPassword(orx, 'gate')
  writeSshConfig(orx, 'Host alone\n  ProxyJump gate\n')
  await (await orx.connect('alone:2222')).wait('disconnected')
  const { id } = await remoteSession(page, orx)
  const { child, dashboard } = await openRemoteDashboard(orx, 'alone:2222')
  try {
    await page.goto(dashboard)
    await expect(page.getByRole('heading', { name: /^Sign in to \W?alone:2222\W?$/ })).toBeVisible()
    await expect(signInTerminal(page)).toHaveCount(0)
    const refusal = (page: Page, address: string) => page.evaluate((address) => new Promise((resolve) => {
      new WebSocket(address).onmessage = ({ data }) => resolve(data)
    }), address)
    for (const query of ['host=alone&backend=ssh', 'session=the-one-before']) {
      expect(await refusal(page, `/_orx/ssh/connect?${query}`), 'a page from before this server').toContain('Reload it to sign in')
    }
    await page.getByRole('button', { name: 'Sign in', exact: true }).click()
    await expect(signInTerminal(page)).toContainText('Password:', { timeout: 30_000 })
    const other = await context.newPage()
    await other.goto(orx.url)
    expect(await refusal(other, `/_orx/workspaces/${id}/_orx/ssh/connect?session=${id}`)).toContain('Another window is signing in to')
    expect(sshLog(gate).prompts).toHaveLength(1)
    await answer(page, 'fixture-answer')
    await expect.poll(async () => (await (await page.request.get(`${dashboard}/_orx/runtime`)).json()).session.status, { timeout: 30_000 }).toBe('connected')
    await expect(page.getByRole('heading', { name: /^Sign in to / })).toBeHidden()
    expect(sshLog(gate).signIns).toHaveLength(1)
  } finally {
    if (child.kill('SIGINT')) await once(child, 'exit')
  }
})

for (const saved of [false, true]) test(`adding a machine for experiments ${saved ? 'uses its saved password' : 'asks for its code once'} and sets it up`, async ({ page, launchOrx }, info) => {
  test.setTimeout(240_000)
  test.skip(saved && process.platform === 'darwin', 'saved passwords use the native Keychain on macOS')
  const directory = info.outputPath('host')
  mkdirSync(directory, { recursive: true })
  const root = path.resolve(import.meta.dirname, '../..')
  execFileSync('cargo', ['build', '--locked', '-p', 'orx-host', '--profile', 'host'], { cwd: root })
  const os = process.platform === 'darwin' ? 'darwin' : 'linux'
  const arch = process.arch === 'arm64' ? 'aarch64' : 'x86_64'
  copyFileSync(path.resolve(root, process.env.CARGO_TARGET_DIR ?? 'target', 'host/orx-host'), path.join(directory, `orx-host-${os}-${arch}`))
  const orx = await launchOrx({ env: { ORX_HOST_BIN_DIR: directory } })
  await orx.onboard()
  const home = orx.addRemote('lab')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ prompt: saved ? 'Password:' : 'One-time code:' }))
  if (saved) writeFileSync(path.join(orx.root, 'bin/secret-tool'), `#!/bin/sh\n[ "$1" = lookup ] && echo '{"Password:":"fixture-answer"}'\n`, { mode: 0o755 })
  const project = await orx.createProject('Local')
  await page.goto(`${orx.url}/projects/${project.id}/settings/compute`)

  await page.getByRole('button', { name: 'Add compute' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('button', { name: /SSH/ }).click()
  await dialog.getByRole('combobox', { name: 'Host or ssh command' }).fill('lab')
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await dialog.getByRole('button', { name: 'Connect', exact: true }).click()
  if (!saved) await answer(dialog, 'fixture-answer', 'One-time code:')
  await expect(dialog.getByText(/is ready for experiments/)).toBeVisible({ timeout: 60_000 })
  expect(sshLog(home).signIns).toHaveLength(1)
})

test('a remote host that fails to start offers no sign-in, and a refusal buried in noise is not tried again', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('traced', { script: `if [ "$2" = ensure ] && [ ! -f "$HOME/allow" ]; then echo 'host failed' >&2; exit 1; fi` })
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ trace: true }))
  await (await orx.createProject('Local')).open(page)
  const terminals = countTerminals(page)
  const dialog = await addRemote(page, 'traced')
  await expect(dialog.getByText('ssh traced failed (exit 1): host failed', { exact: true })).toBeVisible({ timeout: 45_000 })
  await expect(dialog.getByRole('button', { name: 'Reconnect' })).toBeVisible()
  expect(terminals).toHaveLength(0)
  expect(sshLog(home).records.filter((r) => r.includes('remote-host ensure'))).toHaveLength(1)
  await page.keyboard.press('Escape')
  await expect(dialog).toBeHidden()

  writeFileSync(path.join(home, 'allow'), '')
  writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ trace: true, refuse: true, forwardOnly: true }))
  const { id } = await remoteSession(page, orx)
  const before = sshLog(home).channels.length
  await expect(await page.request.post(`${orx.url}/_orx/workspaces/${id}/_orx/reconnect`, { headers: { origin: orx.url } })).toBeOK()
  await expect.poll(async () => {
    const session = await remoteSession(page, orx)
    return session.status === 'disconnected' && session.error
  }, { timeout: 20_000 }).toBe('ssh traced failed (exit 255): traced: Permission denied (publickey).')
  expect(sshLog(home).channels).toHaveLength(before + 2)
  expect(existsSync(path.join(home, 'tunnel.pid'))).toBe(false)
})

test('a machine running the desktop app offers its update, asks before stopping an agent and keeps the others working', async ({ page, agent, outside, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
  const attempts: string[] = []
  let beforeUpdate = async () => {}
  await page.routeWebSocket('**/api/events/ws', (socket) => {
    const server = socket.connectToServer()
    socket.onMessage(async (message) => {
      const frame = JSON.parse(String(message)) as ClientFrame
      if (frame.type === 'request' && frame.path.endsWith('/_orx/update')) {
        attempts.push(frame.body ?? '')
        await beforeUpdate()
      }
      server.send(message)
    })
  })
  const local = await orx.createProject('Local')
  const home = orx.addRemote('mac-box')
  const macOs = path.join(home, 'Applications', 'OpenResearch.app', 'Contents', 'MacOS')
  mkdirSync(macOs, { recursive: true })
  const binaryDir = path.dirname(process.env.ORX_E2E_BINARY!)
  const app = path.join(macOs, 'OpenResearch')
  copyFileSync(path.join(binaryDir, 'orx'), app)
  copyFileSync(path.join(binaryDir, 'orx-host'), path.join(macOs, 'orx-host'))
  const staged = path.join(home, '.config', 'openresearch', 'update-check-app-bundle.json')
  const installed = path.join(home, 'installed-build')
  const offline = path.join(home, 'offline')
  writeFileSync(
    path.join(macOs, 'orx'),
    `#!/bin/sh
case "$*" in
  update*) [ ! -f '${offline}' ] || { echo 'The download failed.' >&2; exit 1; }
    echo 'OpenResearch 999.0.0 is ready. The running app installs it when it restarts.' ;;
  '--no-telemetry version --identity') exit 2 ;;
  '--no-telemetry version --build-id') cat '${installed}' 2>/dev/null || exec '${app}' "$@" ;;
  'remote-host restart'*) '${app}' "$@" && echo updated > '${installed}' && rm '${staged}' ;;
  *) exec '${app}' "$@" ;;
esac
`,
    { mode: 0o755 },
  )
  const server = await startApp(home, app, {
    ORX_NO_UPDATE_CHECK: '1',
    ORX_E2E_AGENT: agent.url,
    ORX_E2E_AGENT_LOG: path.join(home, 'agent.log'),
    OPENRESEARCH_API_URL: outside.url,
    ALL_PROXY: outside.url,
    NO_PROXY: '127.0.0.1,localhost',
  })
  try {
    const instance = async () => (await (await page.request.get(`${server.url}/api/update`)).json()).instance
    await local.open(page)
    const setup = await addRemote(page, 'mac-box')
    await expect(setup.getByRole('heading', { name: /^Set up agents on / })).toBeVisible({ timeout: 60_000 })
    await setup.getByRole('button', { name: 'Done' }).click()

    const { workspace, project, headers, rename } = await createRemoteChat(page, orx, home)
    await expect(await rename('Profile the loader')).toBeOK()
    agent.script('Profile the data loader.', [{ say: 'Profiling the loader. ' }, { hold: 'profiling' }, { say: 'It decodes JPEGs.' }])
    await page.getByRole('button', { name: /^Profile the loader/ }).click()
    await send(page, 'Profile the data loader.')
    await agent.reached('profiling')

    const update = page.getByRole('button', { name: /^Update \W?mac-box\W?$/ })
    await expect(update).toHaveCount(0)
    writeFileSync(staged, JSON.stringify({ checked_at: 0, latest: '999.0.0', installed_version: '999.0.0', installed_tag: 'v999.0.0' }))
    await expect(update, 'the machine reports its own waiting update').toBeVisible({ timeout: 30_000 })
    await expect(page.getByRole('button', { name: 'Machines (Update available)' })).toBeVisible()

    const startAgent = async (title: string, say: string) => {
      const created = await page.request.post(`${workspace}/api/chat/sessions`, { headers, data: { projectId: project.id } })
      await expect(created).toBeOK()
      const chat = `${workspace}/api/chat/sessions/${(await created.json()).session.id}`
      await expect(await page.request.patch(chat, { headers, data: { title } })).toBeOK()
      agent.holdStart(title)
      agent.script(`${title}.`, [{ say }])
      await page.getByRole('button', { name: new RegExp(`^${title}`) }).click()
      await send(page, `${title}.`)
      await agent.reached(title)
    }
    await startAgent('Check the labels', 'The labels match.')
    const before = await instance()
    const asking = page.getByRole('dialog', { name: 'Work is still running' })

    writeFileSync(offline, '')
    await update.click()
    await asking.getByRole('button', { name: 'Apply', exact: true }).click()
    await expect(page.getByText('The download failed.')).toBeVisible({ timeout: 30_000 })
    expect(attempts, 'a failed download is not tried again with leave to stop agents').toEqual(['{"stopAgents":false,"stopSessions":false}'])
    rmSync(offline)

    beforeUpdate = async () => {
      beforeUpdate = async () => {}
      await startAgent('Check the sizes', 'The sizes match.')
    }

    await update.click()
    await expect(asking).toContainText('Check the labels')
    await expect(asking, 'an agent the restart carries over is not listed').not.toContainText('Profile the loader')
    await asking.getByRole('button', { name: 'Apply', exact: true }).click()
    await expect(asking, 'an agent that started since is asked about too').toContainText('Check the sizes', { timeout: 30_000 })
    expect(await instance(), 'a refused update leaves the app running').toBe(before)
    await asking.getByRole('button', { name: 'Cancel' }).click()
    agent.release('Check the labels')
    agent.release('Check the sizes')
    await expect.poll(async () => {
      const { agents } = await (await page.request.get(`${workspace}/api/pending-work`)).json()
      return agents.filter((agent: { resumesAfterRestart: boolean }) => !agent.resumesAfterRestart)
    }, { message: 'only work the restart carries over is left' }).toEqual([])

    await update.click()
    await expect.poll(async () => await instance().catch(() => before) === before, { message: 'the app restarted', timeout: 60_000 }).toBe(false)
    await page.getByRole('button', { name: /^Profile the loader/ }).click()
    agent.release('profiling')
    await expect(page.getByText('Profiling the loader. It decodes JPEGs.', { exact: true })).toBeVisible({ timeout: 30_000 })
    await expect(page.getByText('This turn did not finish.')).toBeHidden()
    await expect(update, 'nothing is left to update').toHaveCount(0)
  } finally {
    await server.stop()
  }
})
