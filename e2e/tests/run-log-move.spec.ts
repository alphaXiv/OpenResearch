import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test('moving the data folder in Settings', async ({ page, agent, runs, launchOrx }) => {
  test.slow()
  const orx = await launchOrx({ appWindow: true })
  await orx.onboard()
  const project = await orx.createProject('move-logs')
  const command = runs.script([{ log: 'orx-move-log' }, { orx: { progress: 1, total: 2 } }, { hold: 'training' }])
  agent.script('Run a baseline.', [
    { run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Baseline --run-command '${command}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') },
    { say: 'Launched the baseline.' },
  ])
  agent.script('finished with status **done**', [{ say: 'Baseline finished.' }])
  await project.open(page)
  await send(page, 'Run a baseline.')
  await runs.reached('training')
  await expect(page.getByText('Launched the baseline.', { exact: true })).toBeVisible()

  const openChat = () => page.getByRole('complementary').getByRole('button', { name: /^Run a baseline\./ }).click()
  const askToMove = async (target: string) => {
    await page.getByRole('button', { name: 'Settings', exact: true }).click()
    await page.getByRole('textbox', { name: 'New location' }).fill(target)
    await page.getByRole('button', { name: 'Move data here' }).click()
    await page.getByRole('dialog').getByRole('button', { name: 'Move data here' }).click()
  }
  const log = page.getByText('orx-move-log')
  const showLogs = async () => {
    await openChat()
    await page.getByRole('button', { name: 'New tab' }).click()
    await page.getByRole('menuitem', { name: 'Progress' }).click()
    const baseline = page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: 'Baseline' })
    await baseline.getByRole('button', { name: 'Logs' }).click()
    await expect(log).toBeVisible()
  }

  const moved = path.join(orx.root, 'moved-data')
  await askToMove(moved)
  await expect(page.getByText(/Can't move while work is in progress .*1 active run/)).toBeVisible()
  await page.getByRole('dialog').getByRole('button', { name: 'Cancel' }).click()

  await openChat()
  runs.release('training')
  await expect(page.getByText('Baseline finished.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await askToMove(moved)
  await expect(page.getByText('Moved. orx is now using the new location.')).toBeVisible()
  await page.locator('form').getByRole('button', { name: 'Dismiss' }).click()
  await expect(page.getByText('Moved. orx is now using the new location.')).toBeHidden()
  await showLogs()

  const saved = path.join(moved, 'run-logs')
  for (const name of readdirSync(saved).filter((name) => name.endsWith('.ranges.json'))) {
    const manifest = path.join(saved, name)
    writeFileSync(manifest, readFileSync(manifest, 'utf8').replaceAll(moved, orx.data))
  }
  await page.reload()
  await expect(log).toBeVisible()

  const disk = mkdtempSync(process.platform === 'linux' ? '/dev/shm/orx-e2e-' : path.join(orx.root, 'disk-'))
  try {
    await askToMove(path.join(disk, 'data'))
    await expect(page.getByText('Moved. orx is now using the new location.')).toBeVisible()
    await showLogs()
  } finally {
    await orx.stop()
    rmSync(disk, { recursive: true, force: true })
  }
})
