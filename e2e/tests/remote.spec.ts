import { readFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { expect, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

async function addRemote(page: Page, host: string) {
  await page.getByRole('button', { name: /^Machines:/ }).click()
  await page.getByRole('button', { name: 'Connect to remote' }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('combobox', { name: 'Host or ssh command' }).fill(host)
  await dialog.getByRole('button', { name: 'Continue' }).click()
  await expect(dialog.getByRole('checkbox', { name: /Keep this machine on the same version as this computer/ })).toBeChecked()
  await dialog.getByRole('button', { name: 'Connect', exact: true }).click()
  return dialog
}

test('a remote is kept on this computer’s build, and a newer one asks to update this computer', async ({ page, launchOrx }) => {
  test.setTimeout(120_000)
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('remote')
  orx.addRemote('gpu-box')
  const newer = orx.addRemote('new-box', { reports: '99.0.0' })
  await project.open(page)

  const dialog = await addRemote(page, 'gpu-box')
  await expect(dialog.getByRole('heading', { name: /^Set up agents on \W?gpu-box\W?$/ }), 'the remote host starts on this build and its API answers').toBeVisible({ timeout: 60_000 })
  const settings = JSON.parse(readFileSync(path.join(orx.config, 'settings.json'), 'utf8'))
  expect(settings.matchedRemotes).toEqual(['gpu-box'])
  await dialog.getByRole('button', { name: 'Done' }).click()

  const refused = await addRemote(page, 'new-box')
  await expect(refused.getByRole('heading', { name: 'Update this computer' })).toBeVisible({ timeout: 30_000 })
  await expect(refused.getByText(/'new-box' runs OpenResearch 99\.0\.0, newer than this computer's .+\. Update OpenResearch on this computer, then reconnect\./)).toBeVisible()
  await expect(refused.getByRole('button', { name: 'Update', exact: true })).toBeHidden()
  expect(readFileSync(path.join(newer, '.cargo', 'bin', 'orx'), 'utf8'), 'nothing was installed over the newer build').toContain('99.0.0')
})
