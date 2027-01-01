import { mkdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { call } from '../src/api.ts'
import { installScript } from '../src/fake-command.ts'
import { FAKE_AGENT } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

test('installing orx on a machine from the connect dialog', async ({ page, launchOrx }) => {
  test.setTimeout(90_000)
  const orx = await launchOrx({ env: { ORX_TEST_REMOTE_INSTALLER: 'https://releases.example/install.sh' } })
  await orx.onboard()
  const home = orx.addRemote('lab')
  renameSync(path.join(home, '.cargo/bin'), path.join(home, 'release'))
  installScript(path.join(orx.root, 'remotes/bin/curl'), `echo 'cp -R "$HOME/release" "$CARGO_HOME/bin"' > "$6"`)
  const config = path.join(home, '.config/openresearch')
  mkdirSync(config, { recursive: true })
  const agent = { id: 'acp:3f0c2c1e-6d0b-4c55-9a51-0f6f5f0f7a10', name: 'Protein Agent', executable: process.execPath, arguments: [FAKE_AGENT] }
  writeFileSync(path.join(config, 'settings.json'), JSON.stringify({ acpHarnesses: [agent] }))

  await (await orx.createProject('Local')).open(page)
  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: 'Connect to remote' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('combobox', { name: 'Host or ssh command' }).fill('lab')
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await dialog.getByRole('button', { name: 'Connect', exact: true }).click()
  await expect(dialog.getByRole('heading', { name: 'Install OpenResearch?' })).toBeVisible({ timeout: 30_000 })
  await dialog.getByRole('button', { name: 'Install', exact: true }).click()

  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?lab/ })).toBeVisible({ timeout: 60_000 })
  await expect(dialog.getByText('Protein Agent', { exact: true })).toBeVisible({ timeout: 30_000 })
})

test('updating an outdated machine asks before it stops agents', async ({ page, agent, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('lab', {
    runningAs: { version: '0.1.0', build: '0.1.0', protocol: 9 },
    script: `case "$*" in *--stop-agents*) ;; 'remote-host restart'*) exec "$real" "$@" ;; esac`,
  })
  const updated = path.join(home, 'restarted')
  writeFileSync(updated, '')
  const session = await orx.connect('lab')
  await session.wait('connected')
  await orx.onboard(`/_orx/workspaces/${session.id}`)
  const machine = `${orx.url}/_orx/workspaces/${session.id}`
  const folder = { name: 'Training', path: path.join(home, 'training'), createFolder: true, requireNewFolder: true, initializeGit: true }
  const { project } = await call(machine, 'projects.create', null, folder)
  const { session: chat } = await call(machine, 'chats.create', null, { projectId: project.id })
  agent.holdStart('starting')
  agent.script('Train the model.', [{ say: 'Accuracy reached 92%.' }])
  await orx.api(`/_orx/workspaces/${session.id}/api/chat/sessions/${chat.id}/message`, { text: 'Train the model.' })
  await agent.reached('starting')
  await session.post('disconnect')
  rmSync(updated)

  await (await orx.createProject('Local')).open(page)
  await page.getByRole('button', { name: /^Reconnect \W?lab\W?$/ }).click()
  await page.getByRole('button', { name: /^Set up… \W?lab\W?$/ }).click({ timeout: 30_000 })
  const dialog = page.getByRole('dialog', { name: /^\W?lab\W?$/ })
  await expect(dialog.getByRole('heading', { name: 'Update OpenResearch?' })).toBeVisible({ timeout: 30_000 })
  await dialog.getByRole('button', { name: /^Update \W?lab\W?$/ }).click()
  const warning = page.getByRole('dialog', { name: 'Work is still running' })
  await expect(warning).toContainText(/Updating now stops every agent and task on \W?lab/, { timeout: 30_000 })
  await warning.getByRole('button', { name: 'Apply', exact: true }).click()
  const row = page.getByRole('button', { name: /^Train the model\. .*lab$/ })
  await expect(row.getByText(/^Done$|ago$/).filter({ visible: true })).toBeVisible({ timeout: 60_000 })
  await row.click()
  await expect(page.getByText('Accuracy reached 92%.')).toBeVisible({ timeout: 30_000 })
})
