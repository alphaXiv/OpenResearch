import { writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, send, test } from '../src/test.ts'

test('a chat says once when Git is too old to protect its history', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({
    seed: (root) => writeFileSync(path.join(root, 'bin/git'), '#!/bin/sh\n[ "$*" = --version ] && echo "git version 2.25.1" && exit 0\nexec /usr/bin/git "$@"\n', { mode: 0o755 }),
  })
  await orx.onboard()
  const project = await orx.createProject('old-git')
  agent.script('Start here.', [{ run: `git commit -q --allow-empty -m One && git commit -q --amend --allow-empty -m Two && test "$(git log -1 --format=%s)" = Two` }, { say: 'Started.' }])
  agent.script('Carry on.', [{ say: 'Carried on.' }])
  await project.open(page)
  await send(page, 'Start here.')
  await expect(page.getByText('Started.', { exact: true })).toBeVisible({ timeout: 30_000 })
  const warning = page.getByText("The agent can rewrite this project's Git history")
  await expect(warning).toContainText('Install Git 2.31 or newer')
  await expect(warning).toContainText('Git 2.25.1 is installed now.')
  await test.step('the agent rewrote the history', async () => {
    const reply = page.getByRole('article').filter({ hasText: 'Started.' })
    await reply.locator('[data-work-toggle]').click()
    await expect(reply.locator('.tool-row')).toHaveText(/^Ran /)
  })
  await send(page, 'Carry on.')
  await expect(page.getByText('Carried on.', { exact: true })).toBeVisible()
  await expect(warning).toHaveCount(1)
})
