import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { FAKE_AGENT } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

const fixture = path.join(import.meta.dirname, '../fixtures/orx-0.2.32.sql')

function seedLegacyStore(root: string) {
  const home = path.join(root, 'home')
  const repo = path.join(home, 'projects', 'imported')
  mkdirSync(repo, { recursive: true })
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: { ...process.env, HOME: home } })
  git('init', '-q', '-b', 'main')
  git('commit', '-q', '--allow-empty', '-m', 'Start the project')
  const data = path.join(home, '.local', 'share', 'openresearch')
  mkdirSync(data, { recursive: true, mode: 0o700 })
  const sql = readFileSync(fixture, 'utf8').replaceAll('@ROOT@', root).replaceAll('@NODE@', process.execPath).replaceAll('@AGENT@', FAKE_AGENT)
  const db = new DatabaseSync(path.join(data, 'orx.db'))
  db.exec(sql)
  db.close()
  return digest(path.join(data, 'orx.db'))
}

function digest(file: string) {
  return createHash('sha256').update(readFileSync(file)).digest('hex')
}

test('projects, chats, runs and an unfinished turn survive the move from orx.db to store.db', async ({ page, agent, launchOrx }) => {
  let seeded = ''
  const orx = await launchOrx({ seed: (root) => void (seeded = seedLegacyStore(root)) })
  const legacy = path.join(orx.data, 'orx.db')
  expect(existsSync(path.join(orx.data, 'store.db'))).toBe(true)

  await page.goto(`${orx.url}/projects/88ea9225-75bb-466f-8c9d-6818ffc7ad38/tasks/chat_5fea1b94-19f7-4556-be95-35bd67d5a110`)
  await expect(page.getByText('Run a baseline.', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('Launched the baseline.')).toBeVisible()
  await expect(page.getByText('The baseline finished at loss 0.125.')).toBeVisible()
  await expect(page.getByText('Profiling the loader.')).toBeVisible()
  await expect(page.getByText('nanochat (demo)').first()).toBeVisible()

  const recovery = page.getByRole('button', { name: 'Continue', exact: true })
  await expect(recovery).toBeVisible()
  agent.script('Profile the data loader.', [{ say: 'The loader spends most of its time decoding JPEGs.' }])
  await recovery.click()
  await expect(page.getByText('The loader spends most of its time decoding JPEGs.')).toBeVisible()

  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Experiments' }).click()
  await expect(page.getByText('Baseline', { exact: true }).first()).toBeVisible()

  await orx.restart()
  await page.goto(`${orx.url}/projects/88ea9225-75bb-466f-8c9d-6818ffc7ad38/tasks/chat_5fea1b94-19f7-4556-be95-35bd67d5a110`)
  await expect(page.getByText('The loader spends most of its time decoding JPEGs.')).toBeVisible()
  const search = await (await page.request.get(`${orx.url}/api/search?q=baseline&scope=all`)).json()
  expect(search.hits.map((hit: { sessionId: string }) => hit.sessionId)).toContain('chat_5fea1b94-19f7-4556-be95-35bd67d5a110')
  expect(digest(legacy)).toBe(seeded)
})
