import type { Page } from '@playwright/test'
import { execFileSync } from 'node:child_process'
import { existsSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { composer, expect, send, test } from '../src/test.ts'

const git = (dir: string, ...args: string[]) => execFileSync('git', ['-C', dir, ...args], { encoding: 'utf8' }).trim()

async function repoOf(page: Page, orx: { url: string }, project: { id: string }) {
  const { projects } = await (await page.request.get(`${orx.url}/api/projects`)).json()
  return (projects as { id: string; path: string }[]).find((candidate) => candidate.id === project.id)!.path
}

test('a new chat has its worktree before its first turn, and one that vanished comes back on its branch', async ({ page, project, agent, orx }) => {
  agent.script('Start the learning-rate sweep.', [{ say: 'Sweep set up.' }])
  await project.open(page)
  await send(page, 'Start the learning-rate sweep.')
  await expect(page.getByText('Sweep set up.')).toBeVisible()
  const session = new URL(page.url()).pathname.split('/').at(-1)!
  const worktree = path.join(orx.data, 'worktrees', project.id, session)
  expect(existsSync(path.join(worktree, '.git'))).toBe(true)

  await test.step('the folder vanishes after the agent switched to its own branch', async () => {
    git(worktree, 'switch', '-q', '-c', 'exp/lr-sweep')
    rmSync(worktree, { recursive: true })
  })

  await test.step('the next turn restores it on that branch and says so', async () => {
    agent.script('Continue the sweep.', [{ say: 'Continuing from the last checkpoint.' }])
    await send(page, 'Continue the sweep.')
    await expect(page.getByText('Continuing from the last checkpoint.')).toBeVisible()
    await expect(page.getByRole('status').filter({ hasText: "Restored this chat's worktree on" })).toContainText('exp/lr-sweep')
    expect(git(worktree, 'branch', '--show-current')).toBe('exp/lr-sweep')
  })
})

test('a chat whose worktree cannot be made is not created, and its message stays in the composer', async ({ page, project, orx }) => {
  const repo = await repoOf(page, orx, project)
  // A required smudge filter that fails stops git from checking the worktree out.
  writeFileSync(path.join(repo, '.gitattributes'), '*.bin filter=broken\n')
  writeFileSync(path.join(repo, 'weights.bin'), '0\n')
  git(repo, 'add', '-A')
  git(repo, '-c', 'user.name=E2E', '-c', 'user.email=e2e@example.com', 'commit', '-qm', 'Add weights')
  git(repo, 'config', 'filter.broken.smudge', 'false')
  git(repo, 'config', 'filter.broken.required', 'true')

  await project.open(page)
  await send(page, 'Plan the ablation.')
  await expect(page.getByText("Could not create this chat's worktree")).toBeVisible()
  await expect(composer(page)).toHaveText('Plan the ablation.')
  expect(new URL(page.url()).pathname).not.toMatch(/chat_/)
  expect(git(repo, 'worktree', 'list', '--porcelain').match(/^worktree /gm)).toHaveLength(1)
})
