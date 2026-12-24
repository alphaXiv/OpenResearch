import { execFileSync, spawn, spawnSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from 'node:fs'
import { createServer, type AddressInfo } from 'node:net'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { DatabaseSync } from 'node:sqlite'
import type { Page, Route, WebSocketRoute } from '@playwright/test'
import type { LinkShape } from '../src/fake-ssh.ts'
import { sshLog, type Orx } from '../src/orx.ts'
import { chatState, composer, expect, send, test } from '../src/test.ts'

async function freePort() {
  const server = createServer()
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const { port } = server.address() as AddressInfo
  await new Promise((resolve) => server.close(resolve))
  return port
}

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

function configureLink(home: string, shape: LinkShape) {
  const link = path.join(home, 'tunnel-link.json')
  writeFileSync(`${link}.tmp`, JSON.stringify(shape))
  renameSync(`${link}.tmp`, link)
}

function remotePid(home: string, role: 'host' | 'attach') {
  const command = role === 'host' ? 'up --no-browser --remote-host --port 0' : 'remote-host attach --expected-instance .*'
  const pid = Number(execFileSync('pgrep', ['-fx', `${home}/[.]cargo/bin/orx ${command}`], { encoding: 'utf8' }))
  expect(pid).toBeGreaterThan(1)
  return pid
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

async function openRemoteChat(page: Page, orx: Orx, host: string) {
  await orx.onboard()
  const local = await orx.createProject('Local')
  const home = orx.addRemote(host)
  await local.open(page)
  const dialog = await addRemote(page, host)
  await expect(dialog.getByRole('heading', { name: /^Set up agents on / })).toBeVisible({ timeout: 60_000 })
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

for (const pauseAttach of [false, true]) {
  test(`a paused remote host keeps its tunnel and admits the pending send once${pauseAttach ? ' when attachment stdin also stalls' : ''}`, async ({ page, agent, launchOrx }) => {
    test.setTimeout(120_000)
    const orx = await launchOrx()
    const { home, chat } = await openRemoteChat(page, orx, 'gpu-pause')
    const prompt = 'Train for one epoch.'
    agent.script(prompt, [{ say: 'Epoch complete.' }])
    const posted = Promise.withResolvers<Route>()
    await page.route(`${chat}/message`, (route) => posted.resolve(route), { times: 1 })
    await send(page, prompt)
    const route = await posted.promise

    const host = remotePid(home, 'host')
    const attach = remotePid(home, 'attach')
    const tunnel = () => readFileSync(path.join(home, 'tunnel.pid'), 'utf8')
    const original = tunnel()
    const before = probes(home)
    const response = page.waitForResponse(`${chat}/message`)
    const sending = page.getByRole('status').filter({ hasText: 'Sending…' })
    const errors = page.getByText(/Reconnecting to|Message not sent|Not confirmed/)
    process.kill(host, 'SIGSTOP')
    try {
      if (pauseAttach) process.kill(attach, 'SIGSTOP')
      await route.continue()
      await expect(sending).toBeVisible()
      await expect.poll(() => probes(home), { message: 'the gateway kept probing past the paced attachment timeout' }).toBeGreaterThanOrEqual(before + 2)
      await expect(sending).toBeVisible()
      await expect(errors).toHaveCount(0)
    } finally {
      process.kill(host, 'SIGCONT')
      if (pauseAttach) process.kill(attach, 'SIGCONT')
    }
    expect((await response).ok()).toBe(true)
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
    expect(response.status()).toBe(503)
    expect(await response.json()).toEqual({ error: 'The remote OpenResearch connection is unavailable.' })
    const { sessions: [remote] } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
    expect(remote.status).toBe('connected')
  } finally {
    configureLink(home, {})
    process.kill(attach, 'SIGCONT')
  }
  await expect.poll(async () => (await page.request.get(`${workspace}/api/health`)).ok(), { timeout: 30_000 }).toBe(true)
})

test('requests on an expired attachment get a gateway 503 before and after reconnecting', async ({ page, agent, launchOrx }) => {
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
  expect((await disconnected).status()).toBe(503)

  await expect(await page.request.post(`${workspace}/_orx/reconnect`, { headers })).toBeOK()
  await expect.poll(async () => (await page.request.get(`${workspace}/api/health`)).ok(), { timeout: 30_000 }).toBe(true)
  agent.release('after-reconnect')
  const response = await rotated
  expect(response.status()).toBe(503)
  expect(await response.json()).toEqual({ error: 'The remote OpenResearch connection is unavailable.' })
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
  const { home, local, chat } = await openRemoteChat(page, orx, 'gpu-send')
  const prompt = 'Measure validation loss.'
  const checks = `${chat}/submissions/*`
  await page.route(`${chat}/message`, (route) => route.abort('connectionfailed'), { times: 1 })
  await page.route(checks, (route) => route.abort('connectionfailed'))
  const first = page.waitForRequest(`${chat}/message`)
  await send(page, prompt)
  let check = `${chat}/submissions/${(await first).postDataJSON().clientTurnId}`
  const sending = page.getByRole('status').filter({ hasText: 'Sending…' })
  await expect(sending).toBeVisible()
  await page.goBack()
  await expect(page).toHaveURL(new RegExp(`/projects/${local.id}`))
  const missing = page.waitForResponse(check)
  await page.route(checks, (route) => route.continue())
  expect(await (await missing).json()).toEqual({ accepted: false })
  await page.goForward()
  await expect(page.getByRole('alert')).toContainText('Not confirmed')
  await expect(composer(page)).not.toContainText(prompt)
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toHaveCount(0)
  await expect(sending).toBeHidden()

  agent.script(prompt, [{ hold: 'submitted' }, { say: 'Validation complete.' }])
  const posted = page.waitForRequest(`${chat}/message`)
  await page.getByRole('button', { name: `Put back ${prompt}` }).click()
  configureLink(home, { frozen: 'responses' })
  await composer(page).press('Enter')
  check = `${chat}/submissions/${(await posted).postDataJSON().clientTurnId}`
  await agent.reached('submitted')
  const failed = page.waitForResponse(check)
  configureLink(home, { drop: true })
  expect((await failed).ok()).toBe(false)
  expect((await page.waitForResponse(check)).ok()).toBe(false)
  await expect(sending).toBeVisible()
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toBeVisible()
  await expect(page.getByText(prompt, { exact: true })).toHaveCount(1)
  await expect(page.getByText(/Not confirmed/)).toHaveCount(0)

  const confirmed = page.waitForResponse((response) => response.url() === check && response.ok())
  configureLink(home, {})
  expect(await (await confirmed).json()).toEqual({ accepted: true })
  await expect(sending).toBeHidden()
  agent.release('submitted')
  await expect(page.getByText('Validation complete.')).toBeVisible()
  await expect(page.getByRole('feed').getByText(prompt, { exact: true })).toBeVisible()
  await expect(composer(page)).not.toContainText(prompt)
  const { messages } = await (await page.request.get(`${chat}/messages`)).json()
  expect(messages.filter((message: { role: string }) => message.role === 'user')).toHaveLength(1)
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
    const config = path.join(orx.root, 'home', '.ssh')
    mkdirSync(config, { recursive: true })
    writeFileSync(path.join(config, 'config'), 'Host two\n  RequestTTY force\n')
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

for (const [when, env, fault] of [
  ['without connection sharing', { ORX_TEST_SSH_NO_MUX: '1' }, {}],
  ['after the shared connection went away', {}, MASTER_DIES],
] as const) {
  test(`${when}, a login refused at the first attach opens the login terminal`, async ({ page, launchOrx }) => {
    test.setTimeout(60_000)
    const orx = await launchOrx({ env })
    await orx.onboard()
    const home = orx.addRemote('refused')
    writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ ...fault, refuse: true, forwardOnly: true }))
    await (await orx.createProject('Local')).open(page)

    const dialog = await addRemote(page, 'refused')
    await expect(dialog.getByRole('group', { name: /^SSH connection terminal for/ })).toBeVisible({ timeout: 45_000 })
  })
}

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

for (const auth of ['otp', 'password']) {
  test(`traced ${auth} login and a noisy refusal each stop after one attempt`, async ({ page, launchOrx }, info) => {
    test.setTimeout(240_000)
    test.skip(auth === 'password' && process.platform === 'darwin', 'saved passwords use the native Keychain on macOS')
    const directory = info.outputPath('host')
    mkdirSync(directory, { recursive: true })
    const root = path.resolve(import.meta.dirname, '../..')
    const target = process.env.CARGO_TARGET_DIR ?? path.join(root, 'target')
    execFileSync('cargo', ['build', '--locked', '-p', 'orx-host', '--profile', 'host'], { cwd: root })
    const os = process.platform === 'darwin' ? 'darwin' : 'linux'
    const arch = process.arch === 'arm64' ? 'aarch64' : 'x86_64'
    copyFileSync(path.resolve(root, target, 'host/orx-host'), path.join(directory, `orx-host-${os}-${arch}`))
    const orx = await launchOrx({ env: { ORX_HOST_BIN_DIR: directory } })
    await orx.onboard()
    const host = `traced-${auth}`
    const home = orx.addRemote(host, { script: `if [ "$2" = ensure ] && [ ! -f "$HOME/allow" ]; then echo 'host failed' >&2; exit 1; fi` })
    const prompt = auth === 'otp' ? 'One-time code:' : 'Password:'
    writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ trace: true, prompt }))
    if (auth === 'password') {
      writeFileSync(path.join(orx.root, 'bin/secret-tool'), `#!/bin/sh\n[ "$1" = lookup ] && echo '{"Password:":"fixture-answer"}'\n`, { mode: 0o755 })
    }
    await (await orx.createProject('Local')).open(page)
    let terminals = 0
    page.on('websocket', (socket) => {
      if (socket.url().includes('/_orx/ssh/connect')) terminals++
    })
    const dialog = await addRemote(page, host)
    if (auth === 'otp') {
      await expect(dialog.getByText(prompt, { exact: false })).toBeVisible({ timeout: 30_000 })
      await dialog.locator('.xterm-helper-textarea').focus()
      await page.keyboard.type('fixture-answer')
      await page.keyboard.press('Enter')
    }
    await expect(dialog.getByText(`ssh ${host} failed (exit 1): host failed`, { exact: true })).toBeVisible({ timeout: 45_000 })
    await expect(dialog.getByRole('button', { name: 'Reconnect' })).toBeVisible()
    expect(terminals).toBe(1)
    expect(sshLog(home).records.filter((r) => r.includes('remote-host ensure'))).toHaveLength(2)
    await page.keyboard.press('Escape')
    await expect(dialog).toBeHidden()
    writeFileSync(path.join(home, 'allow'), '')
    writeFileSync(path.join(home, 'faults.json'), JSON.stringify({ trace: true, prompt, refuse: true, forwardOnly: true }))
    const { sessions: [{ id }] } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
    const base = `${orx.url}/_orx/workspaces/${id}/_orx`
    const before = sshLog(home).channels.length
    await expect(await page.request.post(`${base}/reconnect`, { headers: { origin: orx.url } })).toBeOK()
    await expect.poll(async () => {
      const { session } = await (await page.request.get(`${base}/runtime`)).json()
      return session.status === 'disconnected' && session.error
    }, { timeout: 20_000 }).toBe(`ssh ${host} failed (exit 255): Permission denied`)
    expect(sshLog(home).channels).toHaveLength(before + 2)
    expect(existsSync(path.join(home, 'tunnel.pid'))).toBe(false)
    expect(readFileSync(path.join(home, 'ssh.log'), 'utf8').match(/"event":"interactive"/g)).toHaveLength(1)
  })
}

test('a machine running the desktop app offers its update, asks before stopping an agent and keeps the others working', async ({ page, agent, outside, launchOrx }) => {
  test.setTimeout(180_000)
  const orx = await launchOrx()
  await orx.onboard()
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
    const attempts: string[] = []
    page.on('request', (request) => {
      if (request.url().endsWith('/_orx/update')) attempts.push(request.postData() ?? '')
    })

    writeFileSync(offline, '')
    await update.click()
    await asking.getByRole('button', { name: 'Apply', exact: true }).click()
    await expect(page.getByText('The download failed.')).toBeVisible({ timeout: 30_000 })
    expect(attempts, 'a failed download is not tried again with leave to stop agents').toEqual(['{"stopAgents":false,"stopSessions":false}'])
    rmSync(offline)

    await page.route('**/_orx/update', async (route) => {
      await startAgent('Check the sizes', 'The sizes match.')
      await route.continue()
    }, { times: 1 })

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
