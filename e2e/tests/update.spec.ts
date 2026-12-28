import { readFileSync, writeFileSync } from 'node:fs'
import { request } from 'node:http'
import path from 'node:path'
import type { ApiError, PendingWork } from '../../ui/src/api.gen.ts'
import type { Message } from '../src/fake-agent.ts'
import { openTerminal } from '../src/terminal.ts'
import { expect, send, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'the hand-off signal is Unix-only')

const allow = (page: import('@playwright/test').Page) => page.getByRole('button', { name: 'Allow this action', exact: true })
const updateReady = (config: string) =>
  writeFileSync(path.join(config, 'update-check-unknown.json'), JSON.stringify({ checked_at: 0, latest: '999.0.0', installed_version: '999.0.0', installed_tag: 'v999.0.0' }))
const numbers = (text: string) => Array.from(text.matchAll(/\bN:(\d+)\r?$/gm), (match) => Number(match[1]))

test('an approval and a terminal in flight carry over to another executable with the first one deleted', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ ownBuild: true })
  await orx.onboard()
  const project = await orx.createProject('update')
  agent.script('Inspect the data.', [{ permission: 'Read the training data' }, { say: 'Data inspection finished.' }])
  await project.open(page)
  await send(page, 'Inspect the data.')
  await expect(allow(page)).toBeVisible()

  const before = await openTerminal(orx, project.id, 'one')
  before.write('echo SHELL=$$; (i=0; while :; do i=$((i+1)); echo "N:$i"; sleep 0.05; done) &\n')
  await expect.poll(() => numbers(before.output()).length, { message: 'the loop is printing' }).toBeGreaterThan(5)
  const shell = Number(/SHELL=(\d+)\r?$/m.exec(before.output())![1])
  const printed = numbers(before.output()).at(-1)!

  const binary = orx.replaceBuild()
  await orx.restart('SIGUSR2', { binary })
  before.close()

  const after = await openTerminal(orx, project.id, 'one')
  await expect.poll(() => numbers(after.output()).at(-1) ?? 0, { message: 'the loop went on past the restart' }).toBeGreaterThan(printed + 20)
  const counted = numbers(after.output())
  expect(counted, 'every number once, in order, from the first').toEqual(Array.from({ length: counted.length }, (_, index) => index + 1))
  after.write('echo AGAIN=$$\n')
  await expect.poll(() => /AGAIN=(\d+)\r?$/m.exec(after.output())?.[1], { message: 'the shell answers' }).toBe(String(shell))
  expect(() => process.kill(shell, 0), 'the shell never exited').not.toThrow()

  const fresh = await openTerminal(orx, project.id, 'two')
  fresh.write('echo FRESH=$((6*7))\n')
  await expect.poll(() => /FRESH=42\r?$/m.test(fresh.output())).toBe(true)
  after.close()
  fresh.close()

  await page.reload()
  await expect(allow(page)).toHaveCount(1)
  await allow(page).click()
  await expect(page.getByText('Data inspection finished.', { exact: true })).toBeVisible()
  await expect(page.getByText('This turn did not finish.')).toBeHidden()
  await page.reload()
  await expect(page.getByText('Data inspection finished.', { exact: true })).toHaveCount(1)
  await expect(allow(page)).toBeHidden()

  const log = readFileSync(orx.agentLog, 'utf8')
    .split('\n')
    .filter(Boolean)
    .map((line) => {
      const [pid, arrow, ...json] = line.split(' ')
      return { pid, arrow, message: JSON.parse(json.join(' ')) as Message }
    })
  const asked = log.filter(({ arrow, message }) => arrow === '→' && message.method === 'session/request_permission')
  expect(asked, 'the agent asked once').toHaveLength(1)
  const answered = log.filter(({ arrow, message }) => arrow === '←' && message.method === undefined && message.id === asked[0].message.id)
  expect(answered, 'and was answered once, by the process that asked').toMatchObject([{ pid: asked[0].pid }])
})

test('Apply ends a running sign-in without asking', async ({ page, launchOrx }) => {
  const waitingSignIn = (root: string) => writeFileSync(path.join(root, 'bin', 'gh'), '#!/bin/sh\nread answer\n', { mode: 0o755 })
  const orx = await launchOrx({ appWindow: true, seed: waitingSignIn })
  await orx.onboard()
  const project = await orx.createProject('sign-in')
  updateReady(orx.config)

  const startSignIn = async () => {
    const socket = new (WebSocket as unknown as new (url: URL, options: { headers: Record<string, string> }) => WebSocket)(
      new URL('/api/settings/commands/run?command=gh+auth+login', orx.url.replace('http', 'ws')),
      { headers: { origin: orx.url } },
    )
    await new Promise((resolve) => socket.addEventListener('open', resolve))
    return socket
  }
  const running = async () => ((await (await page.request.get(`${orx.url}/api/pending-work`)).json()) as PendingWork).sessions
  const finished = await startSignIn()
  await expect.poll(running).toHaveLength(1)
  finished.send(new TextEncoder().encode('\r'))
  await expect.poll(running, 'a finished sign-in is not running, though its shell is still open').toEqual([])
  expect(finished.readyState).toBe(WebSocket.OPEN)

  const signIn = await startSignIn()
  const closed = new Promise((resolve) => signIn.addEventListener('close', resolve))

  const olderDashboard = await page.request.post(`${orx.url}/api/update/restart`, { headers: { origin: orx.url }, data: { stopAgents: true } })
  expect(olderDashboard.status(), 'a dashboard that never showed the sign-in cannot stop it').toBe(409)
  expect(((await olderDashboard.json()) as ApiError).error).toBe("OpenResearch can't restart yet: `gh auth login` is still running in Settings. Try again once it finishes.")

  await project.open(page)
  await page.getByRole('button', { name: 'Apply', exact: true }).click()
  await expect(page.getByRole('alertdialog', { name: 'Updating OpenResearch' })).toBeVisible()
  await closed
  await expect(page.getByRole('alertdialog', { name: 'Update not installed' })).toBeVisible()
})

test('Apply stops an agent that cannot carry over once the user agrees, and it continues afterwards', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('just-started')
  updateReady(orx.config)
  agent.script('Log the run.', [{ hold: 'starting' }])
  await project.open(page)
  await send(page, 'Log the run.')
  await agent.reached('starting')
  agent.script('Log the run.', [{ say: 'The run is logged.' }])

  await page.getByRole('button', { name: 'Apply', exact: true }).click()
  const asking = page.getByRole('dialog', { name: 'Work is still running' })
  await expect(asking.getByRole('button', { name: 'Log the run.' })).toBeVisible()
  const updating = page.getByRole('alertdialog', { name: 'Updating OpenResearch' })
  await expect(updating).toBeHidden()
  await asking.getByRole('button', { name: 'Apply', exact: true }).click()
  await expect(updating).toBeVisible()
  await expect(page.getByRole('alertdialog', { name: 'Update not installed' })).toBeVisible()
  await expect(page.getByText('The run is logged.', { exact: true })).toBeVisible()
})

test('a queued message in a stopped chat does not hold an update and is still there after it', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('queued')
  updateReady(orx.config)
  agent.script('Log the run.', [{ say: 'Logging. ' }, { hold: 'logging' }])
  await project.open(page)
  await send(page, 'Log the run.')
  await agent.reached('logging')
  await send(page, 'Then compare it.')
  await page.getByRole('button', { name: 'Stop', exact: true }).click()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await orx.restart()
  await page.reload()
  await expect(page.getByText('Then compare it.', { exact: true })).toBeVisible()

  await page.getByRole('button', { name: 'Apply', exact: true }).click()
  await expect(page.getByRole('alertdialog', { name: 'Updating OpenResearch' })).toBeVisible()
  await page.getByRole('alertdialog', { name: 'Update not installed' }).getByRole('button', { name: 'Close' }).click()
  await expect(page.getByText('Then compare it.', { exact: true })).toBeVisible()
})

test('a card asking for variables carries over an update and its answer reaches the agent', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('env-card')
  updateReady(orx.config)
  const told = path.join(orx.root, 'told.json')
  const call = { jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'request_env', arguments: { reason: 'To log the run.', variables: [{ name: 'E2E_API_KEY' }] } } }
  agent.script('Log the run.', [{ run: `printf '%s\\n' '${JSON.stringify(call)}' | orx mcp > '${told}'` }, { say: 'The run is logged.' }])
  await project.open(page)
  await send(page, 'Log the run.')
  const card = page.locator('.composer').getByRole('form', { name: 'Set environment variables' })
  await expect(card).toContainText('To log the run.')

  await page.getByRole('button', { name: 'Apply', exact: true }).click()
  await expect(page.getByRole('alertdialog', { name: 'Updating OpenResearch' })).toBeVisible()
  const unchanged = page.getByRole('alertdialog', { name: 'Update not installed' })
  await unchanged.getByRole('button', { name: 'Close' }).click()
  await expect(unchanged).toBeHidden()

  await card.getByLabel('E2E_API_KEY').fill('e2e-secret')
  await card.getByRole('button', { name: 'Save', exact: true }).click()
  await expect(page.getByText('The run is logged.', { exact: true })).toBeVisible()
  await expect(card).toBeHidden()
  await expect(page.getByText(/^Saved .*E2E_API_KEY.* for this project$/)).toHaveCount(1)
  expect(readFileSync(told, 'utf8')).toContain('Saved `E2E_API_KEY` for this project.')
})

test('Apply names a change still being made, then applies once it finishes', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('unfinished')
  updateReady(orx.config)
  agent.script('Log the run.', [{ say: 'Logging. ' }, { hold: 'logging' }, { say: 'The run is logged.' }])
  await project.open(page)
  await send(page, 'Log the run.')
  await agent.reached('logging')
  await expect(page.getByText('Logging.', { exact: true })).toBeVisible()
  const chat = new URL(page.url()).pathname.split('/').at(-1)!

  const starting = request(`${orx.url}/api/runs`, { method: 'POST', headers: { origin: orx.url, 'content-type': 'application/json', 'content-length': 2, 'x-orx-chat': chat } })
  const answered = new Promise((resolve) => starting.on('response', (response) => resolve(response.resume())))
  starting.write('{')

  await page.getByRole('button', { name: 'Apply', exact: true }).click()
  const asking = page.getByRole('dialog', { name: 'Work is still running' })
  await expect(asking).toContainText('The update applies once these finish')
  await expect(asking.getByRole('button', { name: 'Log the run.' })).toContainText('Starting an experiment')
  await expect(asking).not.toContainText('/api/')
  const updating = page.getByRole('alertdialog', { name: 'Updating OpenResearch' })
  await expect(updating).toBeHidden()

  starting.end('}')
  await answered
  await expect(updating).toBeVisible()
  await expect(page.getByRole('alertdialog', { name: 'Update not installed' })).toBeVisible()
  agent.release('logging')
  await expect(page.getByText('Logging. The run is logged.', { exact: true })).toBeVisible()
})

test('a page restarting into an update keeps its overlay through the reload', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('overlay')
  updateReady(orx.config)
  await project.open(page)
  const restart = page.getByRole('button', { name: 'Apply', exact: true })
  await expect(restart).toBeVisible()
  const server = orx.pid()

  await page.route('**/assets/*.js', (route) => route.abort())
  const reloaded = page.waitForEvent('domcontentloaded')
  await restart.click()
  const updating = page.getByRole('alertdialog', { name: 'Updating OpenResearch' })
  await expect(updating).toBeVisible()
  await reloaded
  await expect(updating).toBeVisible()
  await expect(updating).toContainText('Applying an update takes')
  expect(orx.pid(), 'the window keeps the same server process, restarted in place').toBe(server)

  await page.unroute('**/assets/*.js')
  await page.reload()
  const unchanged = page.getByRole('alertdialog', { name: 'Update not installed' })
  await expect(unchanged).toContainText(/OpenResearch is still on \W*v/)
  await page.getByRole('button', { name: 'Close' }).click()
  await expect(unchanged).toBeHidden()
  await expect(restart).toBeVisible()
})

test('the stopped screen offers Update when self-updates are available and reports failures', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('stopped-update')
  await page.addInitScript(() => {
    const messages: string[] = []
    const win = window as unknown as {
      __ORX_DESKTOP__: boolean
      __orxIpc: string[]
      __orxRequestServerUpdate?: () => void
      ipc: { postMessage: (msg: string) => void }
    }
    win.__ORX_DESKTOP__ = true
    win.__orxIpc = messages
    win.ipc = Object.freeze({
      postMessage: (msg: string) => messages.push(msg),
    })
    Object.defineProperty(window, '__orxRequestServerUpdate', {
      value: () => win.ipc.postMessage('server:update:signed'),
      configurable: false,
      writable: false,
    })
  })
  await project.open(page)
  await expect(page.getByRole('button', { name: 'Settings', exact: true })).toBeVisible()
  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent('orx:server-stopped', {
        detail: {
          reason: '/tmp/store.db was written by a newer orx: it has migrations this version does not know (0005). Update orx, then start it again.',
          log: 'exit status: 1',
          canUpdate: true,
          preferUpdate: true,
        },
      }),
    )
  })

  const stopped = page.getByRole('alertdialog', { name: 'OpenResearch stopped' })
  await expect(stopped).toBeVisible()
  await expect(stopped).toContainText('was written by a newer orx')
  const updateButton = stopped.getByRole('button', { name: 'Update', exact: true })
  await expect(updateButton).toBeVisible()
  await expect(updateButton).toBeFocused()
  await expect(stopped.getByRole('button', { name: 'Restart', exact: true })).toBeVisible()
  await expect(stopped.getByRole('button', { name: 'Quit', exact: true })).toBeVisible()

  await updateButton.click()
  const updating = page.getByRole('alertdialog', { name: 'Updating OpenResearch' })
  await expect(updating).toBeVisible()
  await expect(updating).toContainText('Downloading and installing…')
  const posted = await page.evaluate(() => (window as unknown as { __orxIpc: string[] }).__orxIpc)
  expect(posted).toContain('server:update:signed')

  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent('orx:server-update-failed', {
        detail: { error: 'OpenResearch 0.2.32 is already up to date on the stable channel.' },
      }),
    )
  })
  await expect(stopped).toBeVisible()
  await expect(stopped).toContainText('already up to date on the stable channel')
  await expect(stopped.getByRole('button', { name: 'Update', exact: true })).toBeVisible()
})
