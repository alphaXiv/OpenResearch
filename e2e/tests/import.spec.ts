import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { FAKE_AGENT } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

const fixture = path.join(import.meta.dirname, '../fixtures/orx-0.2.32.sql')
const issues = 'https://github.com/alphaXiv/OpenResearch/issues/new'
const project = '88ea9225-75bb-466f-8c9d-6818ffc7ad38'
const baselineChat = `/projects/${project}/tasks/chat_5fea1b94-19f7-4556-be95-35bd67d5a110`
const clusterChat = `/projects/${project}/tasks/chat_3c2f7a10-6f0e-4b7b-9d55-0a4a6c1e8d21`
const lostRun =
  'Reason: This run was started by orx 0.2.32 or earlier, and this version of orx cannot check or stop it, so how it ended is unknown. It may still be running and using its machine. Before running the experiment again, ask the user to look on that machine and stop the run there if it is still going.\n'

function dataDir(root: string) {
  const data = path.join(root, 'home', '.local', 'share', 'openresearch')
  mkdirSync(data, { recursive: true, mode: 0o700 })
  return data
}

function seedJunkStore(root: string) {
  const legacy = path.join(dataDir(root), 'orx.db')
  writeFileSync(legacy, 'This is not a database. '.repeat(64))
  return digest(legacy)
}

function seedLegacyStore(root: string, change = '', data = dataDir(root)) {
  const home = path.join(root, 'home')
  const repo = path.join(home, 'projects', 'imported')
  mkdirSync(repo, { recursive: true })
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: { ...process.env, HOME: home } })
  git('init', '-q', '-b', 'main')
  git('commit', '-q', '--allow-empty', '-m', 'Start the project')
  const settings = path.join(home, '.config', 'openresearch', 'settings.json')
  mkdirSync(path.dirname(settings), { recursive: true })
  writeFileSync(settings, JSON.stringify({ acpHarnesses: [{ id: 'acp:502eb726-fe7b-4708-8c00-5d16945193af', name: 'E2E Agent', executable: process.execPath, arguments: [FAKE_AGENT] }] }))
  mkdirSync(data, { recursive: true, mode: 0o700 })
  const sql = readFileSync(fixture, 'utf8').replaceAll('@ROOT@', root).replaceAll('@NODE@', process.execPath).replaceAll('@AGENT@', FAKE_AGENT)
  const db = new DatabaseSync(path.join(data, 'orx.db'))
  db.exec('PRAGMA journal_mode = WAL;' + sql + change)
  db.close()
  return digest(path.join(data, 'orx.db'))
}

function contents(file: string) {
  const db = new DatabaseSync(file, { readOnly: true })
  const schema = db.prepare('SELECT type, name, sql FROM sqlite_master ORDER BY type, name').all()
  const tables = schema.filter(({ type }) => type === 'table').map(({ name }) => {
    const rows = db.prepare(`SELECT * FROM "${name}"`)
    rows.setReadBigInts(true)
    return [name, rows.all()]
  })
  const version = db.prepare('PRAGMA user_version').get()
  db.close()
  return JSON.stringify([version, schema, tables], (_, value) => (typeof value === 'bigint' ? `${value}` : value))
}

function digest(file: string) {
  return createHash('sha256').update(readFileSync(file)).digest('hex')
}

async function served(log: string) {
  await expect.poll(() => readFileSync(log, 'utf8')).toMatch(/^orx up: dashboard on /m)
  return readFileSync(log, 'utf8')
}

function lastLine(log: string) {
  return readFileSync(log, 'utf8').trimEnd().split('\n').at(-1)
}

test('projects, chats, runs and an unfinished turn survive the move from orx.db to store.db', async ({ page, agent, launchOrx }) => {
  let seeded = ''
  agent.script(lostRun, [{ say: 'I will ask before running the cluster sweep again.' }])
  const orx = await launchOrx({
    seed: (root) => {
      seedLegacyStore(root)
      seeded = contents(path.join(dataDir(root), 'orx.db'))
    },
  })
  const legacy = path.join(orx.data, 'orx.db')
  const fenced = seeded.replace('{"key":"min_reader_version","value":"1"}', '{"key":"min_reader_version","value":"2"}')
  expect(fenced).not.toBe(seeded)
  expect(contents(legacy)).toBe(fenced)
  expect(existsSync(path.join(orx.data, 'store.db'))).toBe(true)
  expect(await served(orx.log)).not.toContain('orx up: imported')

  await page.goto(orx.url)
  await expect(page).toHaveURL(orx.url + baselineChat)
  await page.getByRole('button', { name: 'New Chat · imported' }).click()
  await expect(page.getByRole('heading', { name: 'What should we research?' })).toBeVisible()
  await expect(page.getByRole('button', { name: 'Agent and model for this chat: E2E Model' })).toBeVisible()

  await page.goto(orx.url + clusterChat)
  await expect(page.getByText('Submitted the cluster sweep.')).toBeVisible()
  await expect(page.getByText('from OpenResearch:')).toBeVisible()
  await expect(page.getByText('Reporting stopped for the cluster sweep: its log directory cannot be read.')).toBeVisible()
  await expect(page.getByText('I will ask before running the cluster sweep again.')).toBeVisible()

  await page.goto(orx.url + baselineChat)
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
  await expect(page.getByText('Cluster sweep', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('Outcome unavailable').first()).toBeVisible()
  await page.getByText('Cluster sweep', { exact: true }).first().click()
  await expect(page.getByRole('region', { name: /^Cluster sweep/ }).getByText(lostRun.slice('Reason: '.length).trim())).toBeVisible()

  await orx.restart()
  await page.goto(orx.url + baselineChat)
  await expect(page.getByText('The loader spends most of its time decoding JPEGs.')).toBeVisible()
  await page.getByRole('navigation', { name: 'Workspace' }).getByRole('button', { name: 'Find in chats' }).click()
  await page.getByRole('combobox', { name: 'Find in chats' }).fill('baseline')
  await expect(page.getByRole('listbox', { name: 'Search results' }).getByRole('option').filter({ hasText: 'Launched the baseline.' })).toBeVisible()
  expect(contents(legacy)).toBe(fenced)
})

for (const [title, seed, refusal] of [
  [
    'an orx.db older than 0.2.32 is refused and left alone',
    (root: string) => seedLegacyStore(root, 'PRAGMA user_version = 1;'),
    (legacy: string) =>
      `${legacy} was last updated by an orx older than 0.2.32 (schema version 1), and this version of orx imports only what orx 0.2.32 writes (schema version 2). Install orx 0.2.32 from https://github.com/alphaXiv/OpenResearch/releases/tag/v0.2.32, start it once so it updates ${legacy}, then install this version again and start it. ${legacy} has not been changed.`,
  ],
  [
    'an orx.db from before 0.2.32 without ui_state.machine_names is refused and left alone',
    (root: string) => seedLegacyStore(root, 'ALTER TABLE ui_state DROP COLUMN machine_names;'),
    (legacy: string) =>
      `${legacy} was last updated by an orx older than 0.2.32 (schema version 2, without the ui_state.machine_names column), and this version of orx imports only what orx 0.2.32 writes (schema version 2). Install orx 0.2.32 from https://github.com/alphaXiv/OpenResearch/releases/tag/v0.2.32, start it once so it updates ${legacy}, then install this version again and start it. ${legacy} has not been changed.`,
  ],
  [
    'an orx.db with a newer schema version is refused and left alone',
    (root: string) => seedLegacyStore(root, 'PRAGMA user_version = 3;'),
    (legacy: string) =>
      `${legacy} was written by an orx newer than 0.2.32 (schema version 3, minimum reader version 1), and this version of orx imports only what orx 0.2.32 writes (schema version 2). Update orx, then start it again. ${legacy} has not been changed.`,
  ],
  [
    'an orx.db newer than 0.2.32 is refused and left alone',
    (root: string) => seedLegacyStore(root, "UPDATE store_metadata SET value = 3 WHERE key = 'min_reader_version';"),
    (legacy: string) =>
      `${legacy} was written by an orx newer than 0.2.32 (schema version 2, minimum reader version 3), and this version of orx imports only what orx 0.2.32 writes (schema version 2). Update orx, then start it again. ${legacy} has not been changed.`,
  ],
  [
    'an orx.db that is not a database is refused and left alone',
    seedJunkStore,
    (legacy: string) =>
      `${legacy} is not a database orx can read (file is not a database). It has not been changed. Replace it with a backup copy and start orx again, or keep it aside by renaming it to ${legacy}.unreadable and starting orx again: orx then starts without it. Report this message at ${issues} so that the cause can be found.`,
  ],
] as const) {
  test(title, async ({ launchOrx }) => {
    let root = ''
    let seeded = ''
    await expect(launchOrx({ seed: (dir) => void (seeded = seed((root = dir))) })).rejects.toThrow('orx up exited (1) before serving')
    const data = dataDir(root)
    const legacy = path.join(data, 'orx.db')
    await expect.poll(() => lastLine(path.join(root, 'orx.log'))).toBe(refusal(legacy))
    expect(digest(legacy)).toBe(seeded)
    expect(existsSync(path.join(data, 'store.db'))).toBe(false)
  })
}

test('an orx.db that was fenced by an import that did not finish is imported', async ({ page, agent, launchOrx }) => {
  agent.script(lostRun, [{ say: 'I will ask before running the cluster sweep again.' }])
  const orx = await launchOrx({ seed: (root) => void seedLegacyStore(root, "UPDATE store_metadata SET value = 2 WHERE key = 'min_reader_version';") })
  expect(await served(orx.log)).not.toContain('orx up: imported')
  await page.goto(orx.url + clusterChat)
  await expect(page.getByText('Submitted the cluster sweep.')).toBeVisible()
  await expect(page.getByText('I will ask before running the cluster sweep again.')).toBeVisible()
})

test('an orx.db in a data directory given as a relative ORX_DATA_DIR is imported', async ({ page, agent, launchOrx }) => {
  agent.script(lostRun, [{ say: 'I will ask before running the cluster sweep again.' }])
  const orx = await launchOrx({
    cwd: 'work',
    env: { ORX_DATA_DIR: 'research-data' },
    seed: (root) => void seedLegacyStore(root, '', path.join(root, 'work', 'research-data')),
  })
  expect(orx.data).toBe(path.join(orx.root, 'work', 'research-data'))
  expect(existsSync(path.join(orx.data, 'store.db'))).toBe(true)
  expect(existsSync(path.join(orx.root, 'home', '.local', 'share', 'openresearch', 'store.db'))).toBe(false)
  await page.goto(orx.url + clusterChat)
  await expect(page.getByText('Submitted the cluster sweep.')).toBeVisible()
  await expect(page.getByText('I will ask before running the cluster sweep again.')).toBeVisible()
  await page.goto(orx.url + baselineChat)
  await expect(page.getByText('Launched the baseline.')).toBeVisible()
})

test('an empty orx.db is left alone and orx starts empty', async ({ page, launchOrx }) => {
  const orx = await launchOrx({ seed: (root) => writeFileSync(path.join(dataDir(root), 'orx.db'), '') })
  const legacy = path.join(orx.data, 'orx.db')
  expect(await served(orx.log)).toContain(
    `orx up: ${legacy} has no local_projects table, so it is not a database from orx 0.2.32 or earlier and nothing was imported from it. It has not been changed.`,
  )
  expect(statSync(legacy).size).toBe(0)
  await page.goto(orx.url)
  await expect(page.getByRole('heading', { name: 'The local-first workspace for research agents' })).toBeVisible()
})

test('an orx.db beside an existing store.db is not imported and the user is told how to import it', async ({ launchOrx }) => {
  let seeded = ''
  const orx = await launchOrx({
    seed: (root) => {
      seeded = seedLegacyStore(root)
      writeFileSync(path.join(dataDir(root), 'store.db'), '')
    },
  })
  const legacy = path.join(orx.data, 'orx.db')
  const store = path.join(orx.data, 'store.db')
  expect(await served(orx.log)).toContain(
    `orx up: ${legacy} was not imported, because ${store} already exists. orx uses ${store} and leaves ${legacy} unchanged. To import ${legacy} instead, move ${store} out of ${orx.data} and start orx again.`,
  )
  expect(digest(legacy)).toBe(seeded)
})

test('an orx.db that orx may not write to is refused and left alone', async ({ launchOrx }) => {
  test.skip(process.getuid?.() === 0, 'root writes to read-only files, so the import cannot be refused this way')
  let root = ''
  let seeded = ''
  const seed = (dir: string) => {
    seeded = seedLegacyStore((root = dir))
    chmodSync(path.join(dataDir(dir), 'orx.db'), 0o444)
  }
  await expect(launchOrx({ seed })).rejects.toThrow('orx up exited (1) before serving')
  const data = dataDir(root)
  const legacy = path.join(data, 'orx.db')
  const store = path.join(data, 'store.db')
  const refusal = `Could not import ${legacy} into ${store}. ${legacy} is unchanged. The import must write to ${legacy} so that orx 0.2.32 and earlier cannot change it afterwards, and orx may not write to it. Make ${legacy} and ${data} writable for your user (on macOS and Linux: \`chmod u+w ${legacy} ${data}\`; on Windows, clear Read-only in the file's Properties), then start orx again. The error was: `
  await expect.poll(() => lastLine(path.join(root, 'orx.log'))?.startsWith(refusal)).toBe(true)
  expect(lastLine(path.join(root, 'orx.log'))).toContain('readonly database')
  expect(digest(legacy)).toBe(seeded)
  expect(existsSync(store)).toBe(false)
})

test('an import replaces a leftover store.db.import and reports the legacy rows it could not bring over', async ({ page, agent, launchOrx }) => {
  agent.script(lostRun, [{ say: 'I will ask before running the cluster sweep again.' }])
  const orx = await launchOrx({
    seed: (root) => {
      seedLegacyStore(
        root,
        `UPDATE chat_messages SET parts_json = '{broken' WHERE rowid = (SELECT MIN(rowid) FROM chat_messages);
         INSERT INTO native_invocation_identities (harness, call_id, identity_json) VALUES ('codex', 'call_1', '{broken');
         UPDATE run_monitor_state SET state_json = '[]';
         INSERT INTO project_env_vars (project_id, key, value, created_at) VALUES ('a-deleted-project', 'TOKEN', 'x', 1);
         INSERT INTO flag_wakes (run_id, chat_session_id, flag_id, dedupe, body, created_at) SELECT run_id, chat_session_id, '', 'empty', 'Flag', 1 FROM run_notices;
         INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at) SELECT run_id, chat_session_id, 'watch_flag', 'old', 'Flag', 1 FROM run_notices;
         PRAGMA foreign_keys = OFF;
         INSERT INTO run_subscriptions (run_id, chat_session_id, created_at) VALUES ('a-deleted-run', '${clusterChat.split('/').at(-1)}', 1), ('9e4b2d77-5a13-4c0f-b1c8-7d6e3f2a1b90', 'a-deleted-chat', 1);
         INSERT INTO run_dismissals (run_id, chat_session_id) VALUES ('a-deleted-run', 'a-deleted-chat');
         INSERT INTO chat_run_wakeups (run_id, chat_session_id, requested_at) VALUES ('a-deleted-run', 'a-deleted-chat', 1);`,
      )
      writeFileSync(path.join(dataDir(root), 'store.db.import'), 'An interrupted import left this behind.')
    },
  })
  const legacy = path.join(orx.data, 'orx.db')
  const log = await served(orx.log)
  for (const reported of [
    '1 chat_messages row has a parts_json that is not valid JSON, and the import used [] in its place',
    '1 native_invocation_identities row has an identity_json that is not valid JSON, and the import left that row out',
    '1 run_monitor_state row has a state_json that is not a JSON object, and the import left it empty',
    '1 project_env_vars row refers to local_projects rows that were not imported, and the import left that row out',
    '1 flag_wakes row has an empty flag_id, and the import left that row out',
    '1 run_notices row of kind watch_flag carries no flag_id, and the import left that row out',
    '2 run_subscriptions rows refer to chat_sessions or runs rows that were not imported, and the import left those rows out',
    '1 run_dismissals row refers to chat_sessions or runs rows that were not imported, and the import left that row out',
    '1 chat_run_wakeups row refers to chat_sessions or runs rows that were not imported, and the import left that row out',
  ])
    expect(log).toContain(`orx up: imported ${legacy}, where ${reported}. ${legacy} still holds those rows as they were.`)
  expect(existsSync(path.join(orx.data, 'store.db.import'))).toBe(false)
  await page.goto(orx.url + clusterChat)
  await expect(page.getByText('I will ask before running the cluster sweep again.')).toBeVisible()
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
  const refusal = `${store} was written by a newer orx: it has migrations this version does not know (9999). Update orx, then start it again. ${store} has not been changed.`
  await expect.poll(() => lastLine(orx.log)).toBe(refusal)
  expect(digest(store)).toBe(before)

  const started = orx.cli('projects')
  expect(started.status).toBe(1)
  expect(started.stderr.trimEnd()).toMatch(/^OpenResearch server exited \(exit status: 1\)\. See \S+\.log\. Its last message was: /)
  expect(started.stderr.trimEnd().split('Its last message was: ')[1]).toBe(refusal)
  expect(digest(store)).toBe(before)
})

test('a store.db that is not a database is refused and left alone', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const store = path.join(orx.data, 'store.db')
  let before = ''
  await expect(
    orx.restart('SIGTERM', {
      meanwhile: async () => {
        for (const sidecar of ['-wal', '-shm']) rmSync(store + sidecar, { force: true })
        writeFileSync(store, 'This is not a database. '.repeat(64))
        before = digest(store)
      },
    }),
  ).rejects.toThrow('orx up exited (1) before serving')
  const refusal = `${store} is not a database orx can read (file is not a database). It has not been changed. Replace it with a backup copy and start orx again, or keep it aside by renaming it to ${store}.unreadable and starting orx again: orx then imports ${path.join(orx.data, 'orx.db')} again if it is still there, or starts empty. Report this message at ${issues} so that the cause can be found.`
  await expect.poll(() => lastLine(orx.log)).toBe(refusal)
  expect(digest(store)).toBe(before)

  const started = orx.cli('projects')
  expect(started.status).toBe(1)
  expect(started.stderr.trimEnd().split('Its last message was: ')[1]).toBe(refusal)
  expect(digest(store)).toBe(before)
})
