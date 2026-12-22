import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { FAKE_AGENT } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

const fixture = (version: string) => path.join(import.meta.dirname, `../fixtures/orx-${version}.sql`)
const project = '88ea9225-75bb-466f-8c9d-6818ffc7ad38'
const clusterChat = `/projects/${project}/tasks/chat_3c2f7a10-6f0e-4b7b-9d55-0a4a6c1e8d21`
const lostRun =
  'Reason: This run was started by orx 0.2.x, and this version of orx cannot check or stop it, so how it ended is unknown. It may still be running and using its machine. Before running the experiment again, ask the user to look on that machine and stop the run there if it is still going.\n'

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

function seedLegacyStore(root: string, change = '', version = '0.2.32') {
  const home = path.join(root, 'home')
  const repo = path.join(home, 'projects', 'imported')
  mkdirSync(repo, { recursive: true })
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: { ...process.env, HOME: home } })
  git('init', '-q', '-b', 'main')
  git('commit', '-q', '--allow-empty', '-m', 'Start the project')
  const data = dataDir(root)
  const sql = readFileSync(fixture(version), 'utf8').replaceAll('@ROOT@', root).replaceAll('@NODE@', process.execPath).replaceAll('@AGENT@', FAKE_AGENT)
  const db = new DatabaseSync(path.join(data, 'orx.db'))
  db.exec('PRAGMA journal_mode = WAL;' + sql + change)
  db.close()
  return digest(path.join(data, 'orx.db'))
}

function contents(file: string, without = '') {
  const db = new DatabaseSync(file, { readOnly: true })
  const schema = db.prepare('SELECT type, name, sql FROM sqlite_master WHERE tbl_name != ? ORDER BY type, name').all(without)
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

  await page.goto(orx.url + clusterChat)
  await expect(page.getByText('Submitted the cluster sweep.')).toBeVisible()
  await expect(page.getByText('from OpenResearch:')).toBeVisible()
  await expect(page.getByText('Reporting stopped for the cluster sweep: its log directory cannot be read.')).toBeVisible()
  await expect(page.getByText('I will ask before running the cluster sweep again.')).toBeVisible()

  await page.goto(`${orx.url}/projects/${project}/tasks/chat_5fea1b94-19f7-4556-be95-35bd67d5a110`)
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

  await page.getByRole('button', { name: 'New tab' }).click()
  await expect(page.getByRole('menuitem', { name: 'Progress' })).toBeVisible()
  await page.keyboard.press('p')
  await expect(page.getByText('Baseline', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('Cluster sweep', { exact: true }).first()).toBeVisible()
  await expect(page.getByText('Outcome unavailable').first()).toBeVisible()

  await orx.restart()
  await page.goto(`${orx.url}/projects/${project}/tasks/chat_5fea1b94-19f7-4556-be95-35bd67d5a110`)
  await expect(page.getByText('The loader spends most of its time decoding JPEGs.')).toBeVisible()
  const search = await (await page.request.get(`${orx.url}/api/search?q=baseline&scope=all`)).json()
  expect(search.hits.map((hit: { sessionId: string }) => hit.sessionId)).toContain('chat_5fea1b94-19f7-4556-be95-35bd67d5a110')
  expect(contents(legacy)).toBe(fenced)
})

for (const version of ['0.2.30', '0.2.19']) {
  test(`an orx.db last written by ${version} is upgraded on a fresh copy and imported with nothing lost`, async ({ agent, launchOrx }) => {
    const lost = version === '0.2.19'
    if (lost) agent.script(lostRun, [{ hold: 'told' }])
    let seeded = ''
    const orx = await launchOrx({
      claude: lost,
      seed: (root) => {
        seedLegacyStore(root, '', version)
        const legacy = path.join(dataDir(root), 'orx.db')
        writeFileSync(`${legacy}.upgrade`, 'An interrupted import left this behind.')
        seeded = contents(legacy, 'store_metadata')
      },
    })
    const legacy = path.join(orx.data, 'orx.db')
    expect(existsSync(`${legacy}.upgrade`)).toBe(false)
    if (lost) await agent.reached('told')
    const fenced = new DatabaseSync(legacy, { readOnly: true })
    expect(fenced.prepare("SELECT value FROM store_metadata WHERE key = 'min_reader_version'").get()?.value).toBe(2)
    const store = new DatabaseSync(path.join(orx.data, 'store.db'), { readOnly: true })
    expect(store.prepare('PRAGMA foreign_key_check').all()).toEqual([])
    for (const table of ['local_projects', 'local_experiments', 'runs', 'chat_sessions', 'chat_messages', 'chat_turns']) {
      const sql = `SELECT id FROM ${table} ORDER BY id`
      const before = fenced.prepare(sql).all()
      const after = store.prepare(sql).all()
      const canGrow = table === 'chat_turns' || (!lost && table === 'chat_messages')
      expect(after, table).toEqual(canGrow ? expect.arrayContaining(before) : before)
      if (lost && table === 'chat_turns') expect(after).toHaveLength(before.length + 1)
    }
    store.close()
    fenced.close()
    if (lost) agent.release('told')
    expect(contents(legacy, 'store_metadata')).toBe(seeded)
  })
}

for (const [title, seed, refusal] of [
  [
    'an orx.db older than 0.2.32 that its upgrade cannot read is refused and left alone',
    (root: string) => seedLegacyStore(root, 'PRAGMA user_version = 1; DROP TABLE ui_state; CREATE VIEW ui_state AS SELECT 1 AS id;'),
    (legacy: string) =>
      `${legacy} was last updated by an orx older than 0.2.32, and this version of orx could not update a copy of it for the import: Could not update ${legacy}.upgrade the way orx 0.2.32 does: Could not apply database update ALTER TABLE ui_state ADD COLUMN preferred_service_tier TEXT: Cannot add a column to a view: Error code 1: SQL error or missing database. Install orx 0.2.32 from https://github.com/alphaXiv/OpenResearch/releases/tag/v0.2.32, start it once so it updates ${legacy}, then install this version again and start it. ${legacy} has not been changed.`,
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
      `${legacy} is not a database orx can read (file is not a database). It has not been changed. Replace it with a backup copy and start orx again, or run \`orx delete database\` to permanently delete it and start orx empty.`,
  ],
] as const) {
  test(title, async ({ launchOrx }) => {
    let root = ''
    let seeded = ''
    await expect(launchOrx({ seed: (dir) => void (seeded = seed((root = dir))) })).rejects.toThrow('orx up exited (1) before serving')
    const data = dataDir(root)
    const legacy = path.join(data, 'orx.db')
    await expect.poll(() => readFileSync(path.join(root, 'orx.log'), 'utf8').trimEnd().split('\n').at(-1)).toBe(refusal(legacy))
    expect(digest(legacy)).toBe(seeded)
    expect(existsSync(path.join(data, 'store.db'))).toBe(false)
    expect(existsSync(`${legacy}.upgrade`)).toBe(false)
    rmSync(root, { recursive: true, force: true })
  })
}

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
         INSERT INTO run_notices (run_id, chat_session_id, kind, dedupe, body, created_at) SELECT run_id, chat_session_id, 'watch_flag', 'old', 'Flag', 1 FROM run_notices;`,
      )
      writeFileSync(path.join(dataDir(root), 'store.db.import'), 'An interrupted import left this behind.')
    },
  })
  const legacy = path.join(orx.data, 'orx.db')
  const log = readFileSync(path.join(orx.root, 'orx.log'), 'utf8')
  for (const [plain, detail] of [
    [
      '1 message had details that could not be read, and those details were reset',
      '1 chat_messages rows have a parts_json that is not valid JSON, and the import used [] in its place',
    ],
    [
      '1 usage record could not be read and was not carried over',
      '1 native_invocation_identities rows have a identity_json that is not valid JSON, and the import left those rows out',
    ],
    [
      '1 run monitoring record had details that could not be read, and those details were reset',
      '1 run_monitor_state rows have a state_json that is not a JSON object, and the import left it empty',
    ],
    [
      '1 environment variable whose project no longer exists was not carried over',
      '1 project_env_vars rows refer to local_projects rows that were not imported, and the import left those rows out',
    ],
    ['1 run flag alert that named no flag was not carried over', '1 flag_wakes rows have an empty flag_id, and the import left those rows out'],
    [
      '1 run notification about a flag that named no flag was not carried over',
      '1 run_notices rows of kind watch_flag carry no flag_id, and the import left those rows out',
    ],
  ])
    expect(log).toContain(`orx up: imported ${legacy}, but ${plain}. ${legacy} keeps the originals.\norx up: import detail: ${detail}.\n`)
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
  await expect
    .poll(() => readFileSync(path.join(orx.root, 'orx.log'), 'utf8').trimEnd().split('\n').at(-1))
    .toBe(`${store} was written by a newer orx: it has migrations this version does not know (9999). Update orx, then start it again. ${store} has not been changed.`)
  expect(digest(store)).toBe(before)
})
