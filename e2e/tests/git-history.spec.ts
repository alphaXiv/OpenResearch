import { readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Orx } from '../src/orx.ts'
import { expect, send, test } from '../src/test.ts'

const reportIn = (orx: Orx, name: string) => path.join(orx.root, 'home', name)
const lines = (file: string) => readFileSync(file, 'utf8').trim().split('\n')

test('a chat says once when Git is too old to protect its history', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({
    seed: (root) => writeFileSync(path.join(root, 'bin/git'), '#!/bin/sh\n[ "$*" = --version ] && echo "git version 2.25.1" && exit 0\nexec /usr/bin/git "$@"\n', { mode: 0o755 }),
  })
  await orx.onboard()
  const project = await orx.createProject('old-git')
  const report = reportIn(orx, 'old.txt')
  agent.script('Start here.', [{ run: `git commit -q --allow-empty -m One && git commit -q --amend --allow-empty -m Two && git log -1 --format=%s > '${report}'` }, { say: 'Started.' }])
  agent.script('Carry on.', [{ say: 'Carried on.' }])
  await project.open(page)
  await send(page, 'Start here.')
  await expect(page.getByText('Started.', { exact: true })).toBeVisible({ timeout: 30_000 })
  const warning = page.getByText("The agent can rewrite this project's Git history")
  await expect(warning).toContainText('Install Git 2.31 or newer')
  await expect(warning).toContainText('Git 2.25.1 is installed now.')
  await send(page, 'Carry on.')
  await expect(page.getByText('Carried on.', { exact: true })).toBeVisible()
  await expect(warning).toHaveCount(1)
  expect(lines(report)).toEqual(['Two'])
})
