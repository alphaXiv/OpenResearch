import { execFileSync, spawn } from 'node:child_process'
import { copyFileSync, mkdirSync, readFileSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer, type AddressInfo } from 'node:net'
import path from 'node:path'
import { createInterface } from 'node:readline'
import type { Page } from '@playwright/test'
import { composer, expect, test } from '../src/test.ts'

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
  const rename = (title: string) => page.request.patch(`${remoteApi}/chat/sessions/${session.id}`, { headers, data: { title } })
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

  const desktopEnv = {
    HOME: desktopHome,
    XDG_CONFIG_HOME: path.join(desktopHome, '.config'),
    XDG_DATA_HOME: path.join(desktopHome, '.local', 'share'),
    XDG_CACHE_HOME: path.join(desktopHome, '.cache'),
    TMPDIR: path.join(desktopHome, 'tmp'),
    PATH: '/usr/bin:/bin:/usr/sbin:/sbin',
    LANG: 'en_US.UTF-8',
    ORX_SKIP_DEMO_PREWARM: '1',
    ORX_TEST_SPEEDUP: '20',
  }
  mkdirSync(desktopEnv.TMPDIR, { recursive: true })
  const desktopPort = await freePort()
  const desktopBin = path.join(desktopHome, '.cargo', 'bin', 'orx')
  const desktopChild = spawn(desktopBin, ['up', '--app-window', '--port', String(desktopPort)], {
    env: desktopEnv,
    stdio: ['pipe', 'pipe', 'pipe'],
  })
  const desktopReady = new Promise<void>((resolve, reject) => {
    const lines = createInterface({ input: desktopChild.stderr! })
    desktopChild.once('exit', (code, signal) => reject(new Error(`desktop server exited (${signal ?? code})`)))
    lines.on('line', (line) => {
      if (line.includes(`http://127.0.0.1:${desktopPort}`)) resolve()
    })
  })
  try {
    await desktopReady
    const localHealthBefore = await page.request.get(`http://127.0.0.1:${desktopPort}/api/health`)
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
    const localHealthAfter = await page.request.get(`http://127.0.0.1:${desktopPort}/api/health`)
    await expect(localHealthAfter).toBeOK()
    expect((await localHealthAfter.json()).instanceId).toBeNull()
  } finally {
    desktopChild.kill('SIGTERM')
    await new Promise((resolve) => desktopChild.once('exit', resolve))
  }

  const reverseDialog = await addRemote(page, 'remote-first')
  await expect(reverseDialog.getByRole('heading', { name: /^Set up agents on \W?remote-first\W?$/ })).toBeVisible({ timeout: 60_000 })
  await reverseDialog.getByRole('button', { name: 'Done' }).click()
  const { sessions: afterReverse } = await (await page.request.get(`${orx.url}/api/remote/sessions`)).json()
  const reverseSession = afterReverse.find((s: { host: string }) => s.host === 'remote-first')
  expect(reverseSession).toBeTruthy()
  const firstHealth = await (await page.request.get(`${orx.url}/_orx/workspaces/${reverseSession.id}/api/health`)).json()
  expect(firstHealth.instanceId).toBeTruthy()

  const reverseEnv = {
    HOME: reverseHome,
    XDG_CONFIG_HOME: path.join(reverseHome, '.config'),
    XDG_DATA_HOME: path.join(reverseHome, '.local', 'share'),
    XDG_CACHE_HOME: path.join(reverseHome, '.cache'),
    TMPDIR: path.join(reverseHome, 'tmp'),
    PATH: '/usr/bin:/bin:/usr/sbin:/sbin',
    LANG: 'en_US.UTF-8',
    ORX_SKIP_DEMO_PREWARM: '1',
    ORX_TEST_SPEEDUP: '20',
  }
  mkdirSync(reverseEnv.TMPDIR, { recursive: true })
  const reverseBin = path.join(reverseHome, '.cargo', 'bin', 'orx')
  const statusOut = execFileSync(reverseBin, ['remote-host', 'status'], { env: reverseEnv, encoding: 'utf8' })
  const statusLine = statusOut.split('\n').find((line) => line.startsWith('ORX_REMOTE_HOST='))!
  const priorRemotePort: number = JSON.parse(statusLine.slice('ORX_REMOTE_HOST='.length)).descriptor.port
  const reverseLocalPort = await freePort()
  const reverseChild = spawn(reverseBin, ['up', '--app-window', '--port', String(reverseLocalPort)], {
    env: reverseEnv,
    stdio: ['pipe', 'pipe', 'pipe'],
  })
  const reverseReady = new Promise<void>((resolve, reject) => {
    const lines = createInterface({ input: reverseChild.stderr! })
    reverseChild.once('exit', (code, signal) => reject(new Error(`reverse app server exited (${signal ?? code})`)))
    lines.on('line', (line) => {
      if (line.includes(`http://127.0.0.1:${reverseLocalPort}`)) resolve()
    })
  })
  const reverseExited = new Promise<void>((resolve) => reverseChild.once('exit', () => resolve()))
  try {
    await reverseReady
    const localHealth = await page.request.get(`http://127.0.0.1:${reverseLocalPort}/api/health`)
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

    const quitResponse = await page.request.post(`http://127.0.0.1:${reverseLocalPort}/api/app-window/quit`, {
      headers: { origin: `http://127.0.0.1:${reverseLocalPort}` },
    })
    expect(quitResponse.status()).toBe(204)
    await reverseExited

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
    if (reverseChild.exitCode === null) {
      reverseChild.kill('SIGTERM')
      await reverseExited
    }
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
    `#!/bin/sh\nif [ "$*" = --version ]; then echo 'orx 0.1.0'; exit 0; fi\nif [ "$*" = '--no-telemetry version --build-id' ]; then echo '0.1.0'; exit 0; fi\nif [ "$1" = update ]; then echo called >> '${updateLog}'; exit 1; fi\nexec '${realOrx}' "$@"\n`,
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
