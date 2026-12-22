import { mkdirSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '../src/test.ts'

test('an existing folder is imported by typing its path when the server cannot show a folder picker', async ({ page, launchOrx }) => {
  const orx = await launchOrx({
    seed: (root) => writeFileSync(path.join(root, 'bin', 'osascript'), '#!/bin/sh\necho "No user interaction allowed. (-1713)" >&2\nexit 1\n', { mode: 0o755 }),
  })
  await orx.onboard()
  const project = await orx.createProject('start')
  const folder = path.join(orx.root, 'kept', 'tokenizer')
  mkdirSync(folder, { recursive: true })
  writeFileSync(path.join(folder, 'train.py'), 'print("loss=0.5")\n')
  await project.open(page)

  await page.getByRole('button', { name: /^start/, expanded: false }).click()
  await page.getByRole('dialog', { name: 'Projects' }).getByRole('button', { name: 'New project' }).click()
  await page.getByRole('button', { name: 'Import', exact: true }).click()
  const dialog = page.getByRole('dialog', { name: 'Import' })
  await dialog.getByRole('button', { name: 'Choose an existing project folder' }).click()
  await expect(dialog.getByRole('alert')).toBeVisible()

  await dialog.getByRole('textbox', { name: 'Project location' }).fill(folder)
  await expect(dialog.getByRole('alert')).toBeHidden()
  await dialog.getByRole('textbox', { name: 'Project name' }).fill('Tokenizer')
  await dialog.getByRole('button', { name: 'Use folder' }).click()
  await expect(dialog).toBeHidden()
  const { projects } = await (await page.request.get(`${orx.url}/api/projects`)).json()
  expect(projects.map((row: { name: string }) => row.name)).toContain('Tokenizer')
})
