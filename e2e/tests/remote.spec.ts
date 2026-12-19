import { readFileSync, renameSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { composer, expect, test } from '../src/test.ts'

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
  const tunnelPid = path.join(remoteHome, 'tunnel.pid')
  const frozen = readFileSync(tunnelPid, 'utf8')
  const link = path.join(remoteHome, 'tunnel-link.json')
  const configure = (shape: { frozen?: boolean; latencyMs?: number; bytesPerSecond?: number }) => {
    writeFileSync(`${link}.tmp`, JSON.stringify(shape))
    renameSync(`${link}.tmp`, link)
  }
  configure({ frozen: true })
  await expect.poll(() => readFileSync(tunnelPid, 'utf8'), { message: 'a new tunnel replaces the one that stopped answering', timeout: 60_000 }).not.toBe(frozen)
  configure({ latencyMs: 20, bytesPerSecond: 32_768 })
  await expect.poll(async () => (await sessions())[0].status, { timeout: 30_000 }).toBe('connected')
  await expect(await page.request.get(`${orx.url}/_orx/workspaces/${remote.id}/api/health`), 'the workspace answers through the shaped link').toBeOK()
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
