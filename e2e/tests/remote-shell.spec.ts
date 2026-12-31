import path from 'node:path'
import { call } from '../src/api.ts'
import { composer, expect, send, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

test('stopping a machine and starting it again', async ({ page, context, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('lab')
  const session = await orx.connect('lab')
  await session.wait('connected')
  await orx.onboard(`/_orx/workspaces/${session.id}`)
  const machine = `${orx.url}/_orx/workspaces/${session.id}`
  const folder = { name: 'Training', path: path.join(home, 'training'), createFolder: true, requireNewFolder: true, initializeGit: true }
  const { project } = await call(machine, 'projects.create', null, folder)
  const { session: chat } = await call(machine, 'chats.create', null, { projectId: project.id })
  const chatPage = `${orx.url}/projects/${project.id}/tasks/${chat.id}?machine=${session.id}`
  await page.goto(chatPage)
  await expect(composer(page)).toBeEditable()
  const secondWindow = await context.newPage()
  await secondWindow.goto(chatPage)
  await expect(composer(secondWindow)).toBeEditable()

  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: /^Actions for \W?lab\W?$/ }).click()
  await page.getByRole('menuitem', { name: 'Disconnect…' }).click()
  const dialog = page.getByRole('dialog', { name: /^Disconnect from \W?lab/ })
  await dialog.getByRole('checkbox', { name: 'Also stop OpenResearch on the remote host' }).check()
  const disconnect = dialog.getByRole('button', { name: 'Disconnect', exact: true })
  await expect(disconnect).toBeEnabled()
  await expect(dialog).not.toContainText('active agent turn')

  agent.script('Train the model.', [{ say: 'Training now.' }, { hold: 'training' }])
  await send(secondWindow, 'Train the model.')
  await expect(secondWindow.getByText('Training now.')).toBeVisible({ timeout: 30_000 })
  await disconnect.click()
  await expect(dialog.getByRole('alert')).toContainText('Remote activity changed. Review the current work before stopping.')
  await expect(dialog).toContainText('Interrupt 1 active agent turn.')
  await disconnect.click()
  await expect(dialog).toBeHidden({ timeout: 30_000 })

  await page.getByRole('button', { name: /^Disconnected from \W?lab\W? .*Retry$/ }).click()
  await expect(composer(page)).toBeEditable({ timeout: 30_000 })
  agent.script('Summarize the results.', [{ say: 'Accuracy reached 92%.' }])
  await send(page, 'Summarize the results.')
  await expect(page.getByText('Accuracy reached 92%.')).toBeVisible({ timeout: 30_000 })
})
