import { readFileSync } from 'node:fs'
import { expect, send, test } from '../src/test.ts'

test('a Codex turn streams, asks permission, takes a steer once and compacts', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('codex-turn')
  agent.script('Profile the data loader.', [
    { think: 'Checking the loader first.' },
    { say: 'Profiling the loader.' },
    { permission: 'python profile_loader.py' },
    { hold: 'profiling' },
    { say: 'The loader spends most of its time decoding JPEGs.' },
  ])
  await project.open(page)
  await send(page, 'Profile the data loader.')
  await expect(page.getByText('Profiling the loader.', { exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'Allow', exact: true }).click()
  await agent.reached('profiling')

  await send(page, 'Also check the augmentations.')
  await expect.poll(() => agent.steers).toEqual([expect.stringContaining('Also check the augmentations.')])
  agent.release('profiling')
  await expect(page.getByText('The loader spends most of its time decoding JPEGs.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  await expect(page.getByText('Also check the augmentations.', { exact: true })).toHaveCount(1)
  expect(agent.steers).toHaveLength(1)

  await send(page, '/compact')
  await expect(page.getByText('Context compacted', { exact: true })).toBeVisible()
  expect(readFileSync(orx.agentLog, 'utf8')).toContain('"method":"thread/compact/start"')
})

test('a Codex turn and its permission card survive orx up crashing', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ codex: true })
  await orx.onboard('', { harness: 'codex' })
  const project = await orx.createProject('codex-restart')
  agent.script('Profile the data loader.', [
    { say: 'Profiling the loader.' },
    { hold: 'profiling' },
    { say: 'The loader spends most of its time decoding JPEGs.' },
    { permission: 'python profile_loader.py' },
    { say: 'Profiling finished.' },
  ])
  await project.open(page)
  await send(page, 'Profile the data loader.')
  await agent.reached('profiling')
  await expect(page.getByText('Profiling the loader.', { exact: true })).toBeVisible()

  await orx.restart('SIGKILL')
  await page.reload()
  agent.release('profiling')
  await expect(page.getByText('The loader spends most of its time decoding JPEGs.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toBeVisible()

  await orx.restart('SIGKILL')
  await page.reload()
  await expect(page.getByRole('button', { name: 'Allow', exact: true })).toHaveCount(1)
  await page.getByRole('button', { name: 'Allow', exact: true }).click()
  await expect(page.getByText('Profiling finished.', { exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Stop', exact: true })).toBeHidden()
  await expect(page.getByText(/before this turn finished/)).toBeHidden()
  await page.reload()
  await page.getByRole('button', { name: /^Worked for/ }).click()
  for (const text of ['Profiling the loader.', 'The loader spends most of its time decoding JPEGs.', 'Profiling finished.']) {
    await expect(page.getByText(text, { exact: true })).toHaveCount(1)
  }
})
