import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { FAKE_AGENT } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

const fixture = path.join(import.meta.dirname, '../fixtures/orx-0.2.32.sql')

function seedLegacyStore(root: string, change = '') {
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
  db.exec(sql + change)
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

for (const [title, change, refusal] of [
  [
    'an orx.db older than 0.2.32 is refused and left alone',
    'PRAGMA user_version = 1;',
    (legacy: string) =>
      `${legacy} was last updated by an orx older than 0.2.32 (schema version 1), and this version of orx imports only what orx 0.2.32 writes (schema version 2). Install orx 0.2.32, start it once so it updates ${legacy}, then start this version again. ${legacy} has not been changed.`,
  ],
  [
    'an orx.db newer than 0.2.32 is refused and left alone',
    "UPDATE store_metadata SET value = 2 WHERE key = 'min_reader_version';",
    (legacy: string) =>
      `${legacy} was written by an orx newer than 0.2.32 (schema version 2, minimum reader version 2), and this version of orx imports only what orx 0.2.32 writes (schema version 2). Update orx, then start it again. ${legacy} has not been changed.`,
  ],
] as const) {
  test(title, async ({ launchOrx }) => {
    let root = ''
    let seeded = ''
    await expect(launchOrx({ seed: (dir) => void (seeded = seedLegacyStore((root = dir), change)) })).rejects.toThrow('orx up exited (1) before serving')
    const data = path.join(root, 'home', '.local', 'share', 'openresearch')
    const legacy = path.join(data, 'orx.db')
    await expect.poll(() => readFileSync(path.join(root, 'orx.log'), 'utf8').trimEnd().split('\n').at(-1)).toBe(refusal(legacy))
    expect(digest(legacy)).toBe(seeded)
    expect(existsSync(path.join(data, 'store.db'))).toBe(false)
    rmSync(root, { recursive: true, force: true })
  })
}

test('an import reports legacy rows whose JSON it could not read', async ({ launchOrx }) => {
  const orx = await launchOrx({ seed: (root) => void seedLegacyStore(root, "UPDATE chat_messages SET parts_json = '{broken' WHERE rowid = (SELECT MIN(rowid) FROM chat_messages);") })
  const legacy = path.join(orx.data, 'orx.db')
  await expect
    .poll(() => readFileSync(path.join(orx.root, 'orx.log'), 'utf8'))
    .toContain(`orx up: imported ${legacy}, where 1 chat_messages rows have a parts_json that is not valid JSON, and the import used [] in its place. ${legacy} is unchanged.`)
})

test('a store.db migrated by a newer orx is refused and left alone', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const store = path.join(orx.data, 'store.db')
  let before = ''
  await expect(
    orx.restart('SIGTERM', {
      meanwhile: async () => {
        const db = new DatabaseSync(store)
        db.exec("INSERT INTO __diesel_schema_migrations (version) VALUES ('9999')")
        db.close()
        before = digest(store)
      },
    }),
  ).rejects.toThrow('orx up exited (1) before serving')
  await expect
    .poll(() => readFileSync(path.join(orx.root, 'orx.log'), 'utf8').trimEnd().split('\n').at(-1))
    .toBe(`${store} was written by a newer orx: it has migrations this version does not know (9999). Update orx, then start it again. ${store} has not been changed.`)
  expect(digest(store)).toBe(before)
})
