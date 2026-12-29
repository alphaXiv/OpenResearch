import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { once } from 'node:events'
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer as createHttpServer, request } from 'node:http'
import { connect, createServer, type Socket } from 'node:net'
import path from 'node:path'
import { createInterface } from 'node:readline'
import { DatabaseSync } from 'node:sqlite'
import { output } from '../src/api.ts'
import { portOf } from '../src/listen.ts'
import { FAKE_AGENT, type Orx } from '../src/orx.ts'
import { array, checked, number, object, parse, present, string } from '../src/shape.ts'
import { expect, send, test } from '../src/test.ts'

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
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: { ...process.env, HOME: home, XDG_CONFIG_HOME: path.join(home, '.config') } })
  git('init', '-q', '-b', 'main')
  git('commit', '-q', '--allow-empty', '-m', 'Start the project')
  const data = dataDir(root)
  const sql = readFileSync(fixture(version), 'utf8').replaceAll('@ROOT@', root).replaceAll('@NODE@', process.execPath).replaceAll('@AGENT@', FAKE_AGENT)
  const db = new DatabaseSync(path.join(data, 'orx.db'))
  db.exec(`PRAGMA journal_mode = WAL;${sql}${change}`)
  db.close()
  return digest(path.join(data, 'orx.db'))
}

const starting = 'Starting OpenResearch… The first start after an update can take a minute.'

function runOrx(orx: Pick<Orx, 'binary'> & { env: NodeJS.ProcessEnv }, ...args: string[]) {
  const child = spawn(orx.binary(), args, { env: orx.env })
  let output = ''
  for (const stream of [child.stdout, child.stderr]) stream.setEncoding('utf8').on('data', (text: string) => (output += text))
  const hangUp = () => child.stdio.forEach((stream) => stream?.destroy())
  return { pid: present(child.pid, 'the pid of orx'), stdin: child.stdin, hangUp, output: () => output, exited: new Promise((resolve) => child.once('close', resolve)) }
}

const dataId = (orx: Orx) => createHash('sha256').update(orx.data).digest('hex').slice(0, 32)
const runtimeFile = (orx: Orx, extension: string) => `/tmp/orx-${present(process.getuid?.(), 'a user id')}/${dataId(orx)}.${extension}`
const killServers = (orx: Orx) => spawnSync('pkill', ['-KILL', '-f', `^${orx.binary()} up `])

const runHost = (orx: Orx) => runOrx({ ...orx, env: { ...orx.env, ORX_REMOTE_INSTANCE: 'restarted' } }, 'up', '--remote-host', '--no-browser', '--port', '0')
const reconnect = (orx: Orx) => runOrx(orx, 'remote-host', 'ensure', '--expected-instance', 'restarted')
const openWindow = (orx: Orx) => runOrx(orx, 'up', '--app-window', '--port', new URL(orx.url).port)
const answers = (orx: Orx) => spawnSync(orx.binary(), ['remote-host', 'status'], { env: orx.env }).status === 0
const holdHostname = (orx: Orx) => writeFileSync(path.join(orx.root, 'bin', 'hostname'), '#!/bin/sh\ncurl -s "$ORX_E2E_AGENT/hold/hostname"\necho lab-gpu\n', { mode: 0o755 })

async function answerLikeAHostFromBeforeHandOffs(orx: Orx) {
  const socket = runtimeFile(orx, 'sock')
  const current = `${socket}.current`
  renameSync(socket, current)
  const answer = async (client: Socket) => {
    const [line] = checked(array(string), await once(createInterface(client), 'line'))
    const request = parse(object({ op: string }), line)
    if (request.op === 'handOff') {
      client.destroy()
      return
    }
    const host = connect(current).on('error', () => client.destroy())
    host.write(`${JSON.stringify({ ...request, legacy_fallback: false })}\n`)
    const [reply] = checked(array(string), await once(createInterface(host), 'line'))
    client.end(`${reply.replace('"appliesStagedUpdates":true', '"appliesStagedUpdates":false')}\n`)
  }
  const older = createServer((client) => void answer(client))
  await new Promise<void>((resolve) => older.listen(socket, resolve))
  return older
}

async function keepsWaiting({ pid }: { pid: number }) {
  const elapsed = () => execFileSync('ps', ['-o', 'etime=', '-p', String(pid)], { encoding: 'utf8' }).trim()
  await expect.poll(() => elapsed() >= '00:04', { message: 'the command is still waiting after four seconds' }).toBe(true)
}

const slowToImport = `WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 6000)
  INSERT INTO chat_messages (id, session_id, role, parts_json, created_at)
  SELECT 'bulk_' || i, (SELECT id FROM chat_sessions LIMIT 1), 'assistant', json_array(json_object('id', 'part_' || i, 'type', 'text', 'text', hex(randomblob(1500)))), i FROM n;`

async function beforeFirstStart(orx: Orx, change = slowToImport) {
  await orx.stop()
  for (const name of readdirSync(orx.data).filter((name) => name.startsWith('store.db'))) rmSync(path.join(orx.data, name))
  seedLegacyStore(orx.root, change, '0.2.30')
}

async function pauseImport(orx: Orx) {
  const importing = path.join(orx.data, 'store.db.import')
  await expect.poll(() => existsSync(importing), { message: 'the import is under way', intervals: [10], timeout: 30_000 }).toBe(true)
  const server = Number(execFileSync('pgrep', ['-f', `^${orx.binary()} up `], { encoding: 'utf8' }))
  process.kill(server, 'SIGSTOP')
  if (!existsSync(importing)) process.kill(server, 'SIGKILL')
  expect(existsSync(importing), 'the server is paused before the import ends').toBe(true)
  return server
}

function contents(file: string, without = '') {
  const db = new DatabaseSync(file, { readOnly: true })
  const schema = db.prepare('SELECT type, name, sql FROM sqlite_master WHERE tbl_name != ? ORDER BY type, name').all(without)
  const tables = schema.filter(({ type }) => type === 'table').map(({ name }) => {
    const rows = db.prepare(`SELECT * FROM "${checked(string, name)}"`)
    rows.setReadBigInts(true)
    return [name, rows.all()]
  })
  const version = db.prepare('PRAGMA user_version').get()
  db.close()
  return JSON.stringify([version, schema, tables], (_, value: unknown) => (typeof value === 'bigint' ? `${value}` : value))
}

function rowsIn(file: string) {
  const db = new DatabaseSync(file, { readOnly: true })
  const rows = ['local_projects', 'local_experiments', 'runs', 'chat_sessions', 'chat_messages', 'chat_turns'].flatMap((table) =>
    db.prepare(`SELECT '${table} ' || id AS row FROM ${table}`).all().map(({ row }) => row),
  )
  db.close()
  return rows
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
  const search = await orx.call('search', null, { q: 'baseline', scope: 'all' })
  expect(search.hits.map((hit) => hit.sessionId)).toContain('chat_5fea1b94-19f7-4556-be95-35bd67d5a110')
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
      meanwhile: () => {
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

test('a command says it is starting OpenResearch, stops waiting after a minute, and picks the same start up when it is run again', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'pausing the import needs SIGSTOP')
  test.setTimeout(150_000)
  const orx = await launchOrx({ ownBuild: true })
  await beforeFirstStart(orx)
  const command = runOrx(orx, 'projects')
  try {
    const server = await pauseImport(orx)
    await expect.poll(command.output).toBe(`${starting}\n`)
    expect(await command.exited).toBe(1)
    expect(command.output()).toContain(`OpenResearch (pid ${server}) is still starting. Wait a minute, then try again.`)

    const again = runOrx(orx, 'projects')
    await expect.poll(again.output).toBe(`${starting}\n`)
    process.kill(server, 'SIGCONT')
    expect(await again.exited).toBe(0)
    expect(again.output()).toContain('Imported')
  } finally {
    killServers(orx)
  }
})

test('a second orx up during a first start waits for it and opens the same dashboard, and a window says where it is', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'pausing the import needs SIGSTOP')
  const orx = await launchOrx({ ownBuild: true })
  await beforeFirstStart(orx)
  const up = () => runOrx(orx, 'up', '--no-browser', '--port', '0')
  const first = up()
  try {
    const server = await pauseImport(orx)
    await expect.poll(first.output).toBe(`orx up: importing ${path.join(orx.data, 'orx.db')}. This can take a minute.\n`)
    const second = up()
    const window = openWindow(orx)
    for (const { output } of [second, window]) await expect.poll(output).toBe(`${starting}\n`)
    process.kill(server, 'SIGCONT')
    expect(await second.exited).toBe(0)
    const [, dashboard] = present(/^orx up: dashboard on (.+)$/m.exec(second.output()), 'a dashboard address')
    await expect.poll(first.output).toContain(`orx up: dashboard on ${dashboard}`)
    expect(await window.exited).toBe(1)
    expect(window.output()).toContain(`OpenResearch is already running at ${dashboard}. Quit this window, then open OpenResearch again.`)
  } finally {
    killServers(orx)
  }
})

test('a window opened while a command runs the first start takes over once the projects are in', async ({ page, launchOrx }) => {
  test.skip(process.platform === 'win32', 'pausing the import needs SIGSTOP')
  const orx = await launchOrx({ ownBuild: true, appWindow: true })
  await beforeFirstStart(orx)
  const command = runOrx(orx, 'projects')
  try {
    const server = await pauseImport(orx)
    const window = openWindow(orx)
    await expect.poll(window.output).toBe(`${starting}\n`)
    process.kill(server, 'SIGCONT')
    expect(await command.exited, command.output()).toBe(0)
    expect(command.output()).toContain('Imported')
    await expect.poll(window.output).toContain(`orx up: dashboard on ${orx.url}`)
    await page.goto(orx.url)
    await expect(page.getByText('Imported').first()).toBeVisible()
  } finally {
    killServers(orx)
  }
})

test('a window closed while it takes over from a command’s server leaves that server saving changes', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a window takes over from a command’s server on Unix')
  const orx = await launchOrx({ ownBuild: true, appWindow: true })
  await orx.stop()
  try {
    expect(await runOrx(orx, 'projects').exited).toBe(0)
    const { port } = parse(object({ port: number }), readFileSync(runtimeFile(orx, 'server.json'), 'utf8'))
    const url = `http://127.0.0.1:${port}`
    const route = `${url}/api/settings/ui-state`
    const body = JSON.stringify({ keepResearching: false })
    const headers = { 'content-type': 'application/json', 'content-length': String(body.length), origin: url }
    const saves = async (within: number) => (await fetch(route, { method: 'POST', headers, body, signal: AbortSignal.timeout(within) })).ok

    const unfinished = request(route, { method: 'POST', headers })
    await new Promise((resolve) => unfinished.write(body.slice(0, 1), resolve))
    expect(await saves(10_000)).toBe(true)
    const window = openWindow(orx)
    await expect.poll(() => saves(500).catch((error: Error) => error.name), { message: 'the server holds changes back to hand off' }).toBe('TimeoutError')
    window.stdin.end()
    expect(await window.exited, window.output()).toBe(0)

    unfinished.end(body.slice(1))
    expect(await saves(10_000)).toBe(true)
  } finally {
    killServers(orx)
  }
})

test('a window closed during a first start leaves no server behind, and the next window waits for the import', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'pausing the import needs SIGSTOP')
  const orx = await launchOrx({ ownBuild: true, appWindow: true })
  await beforeFirstStart(orx)
  const closed = openWindow(orx)
  try {
    const server = await pauseImport(orx)
    closed.stdin.end()
    const next = openWindow(orx)
    await expect.poll(next.output).toBe(`${starting}\n`)
    process.kill(server, 'SIGCONT')
    expect(await closed.exited).toBe(0)
    expect(closed.output()).not.toContain('dashboard on')
    await expect.poll(next.output).toContain(`orx up: dashboard on ${orx.url}`)
  } finally {
    killServers(orx)
  }
})

for (const [first, code] of [['a window closed', 0], ['a server whose log is full', 101]] as const) {
  test(`${first} while projects move in from a cache folder on another disk leaves them where the next window finds them`, async ({ page, launchOrx }) => {
    test.skip(process.platform !== 'linux', 'the move copies only between two disks')
    const cache = mkdtempSync('/dev/shm/orx-e2e-')
    const orx = await launchOrx({ ownBuild: true, appWindow: true, env: { ORX_CACHE_DIR: cache } })
    try {
      const cached = path.join(cache, 'repos', 'imported')
      const unreadable = path.join(orx.root, 'home', 'projects', 'imported')
      const [finishedRun, failedRun] = ['547c94fb-f992-4d20-ad40-b925fd3b851e', '8119995f-50e3-442c-a97e-d26a1079eac3']
      await beforeFirstStart(
        orx,
        `UPDATE local_projects SET repo_path = '${cached}';
        INSERT INTO local_projects (id, name, slug, github_owner, github_repo, repo_path, created_at, updated_at) VALUES ('unreadable', 'Unreadable', 'unreadable', '', '', '${unreadable}', 0, 0);
        UPDATE runs SET (experiment_id, chat_session_id) = (SELECT experiment_id, chat_session_id FROM runs WHERE id = '${failedRun}') WHERE id = '${finishedRun}';
        INSERT INTO chat_run_wakeups (run_id, chat_session_id, requested_at) SELECT id, chat_session_id, 0 FROM runs WHERE id IN ('${finishedRun}', '${failedRun}');`,
      )
      cpSync(unreadable, cached, { recursive: true })
      chmodSync(path.join(unreadable, '.git', 'config'), 0)
      for (const [folder, file] of [['run-logs', `${finishedRun}.tail.log`], ['run-signals', `${finishedRun}.json`]]) {
        mkdirSync(path.join(orx.data, folder), { recursive: true })
        writeFileSync(path.join(orx.data, folder, file), '', { mode: 0 })
      }
      const server = code === 0 ? openWindow(orx) : runOrx({ ...orx, binary: () => '/bin/sh' }, '-c', '"$0" up --no-browser --port 0 2>/dev/full', orx.binary())
      if (code === 0) server.hangUp()
      expect(await server.exited).toBe(code)

      const next = openWindow(orx)
      await expect.poll(next.output).toContain(`orx up: dashboard on ${orx.url}`)
      const { projects } = await output('projects.list', await page.request.get(`${orx.url}/api/projects`))
      const imported = present(projects.find(({ name }) => name === 'Imported'), 'the imported project')
      expect(imported.repoPath).toBe(path.join(orx.data, 'repos', 'imported'))
      expect(existsSync(path.join(imported.repoPath, '.git'))).toBe(true)
      expect(existsSync(cached)).toBe(false)
    } finally {
      killServers(orx)
      rmSync(cache, { recursive: true, force: true })
    }
  })
}

test('connecting to a remote outlasts a first start that a command waiting behind it gives up on', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  test.setTimeout(150_000)
  const orx = await launchOrx({ ownBuild: true })
  await beforeFirstStart(orx)
  const connecting = runOrx(orx, 'remote-host', 'ensure')
  try {
    const host = await pauseImport(orx)
    const command = runOrx(orx, 'projects')
    await expect.poll(command.output).toBe(`${starting}\n`)
    expect(await command.exited).toBe(1)
    expect(command.output()).toContain('Another OpenResearch process is still starting. Wait a minute, then try again.')

    process.kill(host, 'SIGCONT')
    expect(await connecting.exited).toBe(0)
    expect(connecting.output()).toMatch(/^ORX_REMOTE_HOST=\{/)
  } finally {
    killServers(orx)
  }
})

test('reconnecting to a remote host that restarted into an import waits for it', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx({ ownBuild: true })
  await beforeFirstStart(orx)
  runHost(orx)
  try {
    const host = await pauseImport(orx)
    const reconnecting = reconnect(orx)
    await keepsWaiting(reconnecting)
    process.kill(host, 'SIGCONT')
    expect(await reconnecting.exited, reconnecting.output()).toBe(0)
    expect(reconnecting.output()).toContain('"instanceId":"restarted"')
  } finally {
    killServers(orx)
  }
})

test('connecting and reconnecting to a remote host wait until it takes connections', async ({ agent, launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx()
  await orx.stop()
  holdHostname(orx)
  const host = runHost(orx)
  try {
    await agent.reached('hostname')
    const connections = [reconnect(orx), runOrx(orx, 'remote-host', 'ensure')]
    for (const connection of connections) await keepsWaiting(connection)
    expect(answers(orx), 'the host takes connections already').toBe(false)
    agent.release('hostname')
    for (const connection of connections) {
      expect(await connection.exited, connection.output()).toBe(0)
      expect(connection.output()).toContain('"instanceId":"restarted"')
    }
  } finally {
    process.kill(host.pid, 'SIGKILL')
  }
})

test('a server on another machine that shares the data folder is not waited for', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx()
  for (const extension of ['lock', 'sock', 'server.json']) rmSync(runtimeFile(orx, extension))
  const record = path.join(path.dirname(orx.data), `.orx-remote-${dataId(orx)}.json`)
  writeFileSync(record, JSON.stringify({ ...JSON.parse(readFileSync(record, 'utf8')), hostname: 'login-a' }))

  const elsewhere = 'Another OpenResearch dashboard is using this database on login-a. Stop it before starting a persistent host.'
  for (const [args, message] of [
    [['remote-host', 'ensure'], elsewhere],
    [['remote-host', 'ensure', '--expected-instance', 'restarted'], elsewhere],
    [['projects'], 'Its last message was: Another OpenResearch dashboard is already using this database.'],
  ] as const) {
    const command = runOrx(orx, ...args)
    expect(await command.exited).toBe(1)
    expect(command.output(), args.join(' ')).toContain(message)
  }
})

test('a first start on another machine that shares the data folder is not waited for', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx({ ownBuild: true })
  await beforeFirstStart(orx)
  runOrx(orx, 'remote-host', 'ensure')
  try {
    await pauseImport(orx)
    rmSync(runtimeFile(orx, 'lock'))
    for (const args of [['projects'], ['remote-host', 'ensure']]) {
      const command = runOrx(orx, ...args)
      expect(await command.exited).toBe(1)
      expect(command.output(), args.join(' ')).toContain(`${orx.data} is in use, but no OpenResearch on this computer answers.`)
    }
  } finally {
    killServers(orx)
  }
})

test('commands find a server again after its record was cleaned out of /tmp', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'the record is in the data folder there')
  const orx = await launchOrx()
  const record = runtimeFile(orx, 'server.json')
  rmSync(record)
  await expect.poll(() => existsSync(record)).toBe(true)
  const command = runOrx(orx, 'projects')
  expect(await command.exited, command.output()).toBe(0)
})

test('a window closed while it waits for this machine’s remote host leaves that host alone', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx({ ownBuild: true, appWindow: true })
  await beforeFirstStart(orx)
  const host = runHost(orx)
  try {
    await pauseImport(orx)
    const window = openWindow(orx)
    await expect.poll(window.output).toBe(`${starting}\n`)
    window.stdin.end()
    expect(await window.exited).toBe(0)

    process.kill(host.pid, 'SIGCONT')
    await expect.poll(() => answers(orx), { timeout: 30_000 }).toBe(true)
    expect(readFileSync(runtimeFile(orx, 'server.json'), 'utf8')).toContain(`"pid":${host.pid},`)
  } finally {
    killServers(orx)
  }
})

test('a window closed while an older remote host updates for it leaves that host running', async ({ agent, launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx({ ownBuild: true, appWindow: true })
  await orx.stop()
  const host = runHost(orx)
  try {
    await expect.poll(() => answers(orx)).toBe(true)
    holdHostname(orx)
    const older = await answerLikeAHostFromBeforeHandOffs(orx)
    try {
      const window = openWindow(orx)
      await agent.reached('hostname')
      window.stdin.end()
      expect(await window.exited).toBe(0)
    } finally {
      older.close()
    }

    agent.release('hostname')
    await expect.poll(() => answers(orx)).toBe(true)
    expect(readFileSync(runtimeFile(orx, 'server.json'), 'utf8')).toContain(`"pid":${host.pid},`)
  } finally {
    killServers(orx)
  }
})

for (const end of ['closes before it opens', 'dies', 'dies after an update'] as const) {
  test(`a window that takes over from this machine’s remote host and ${end} puts that host back with nobody connected`, async ({ page, launchOrx }) => {
    test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
    const orx = await launchOrx({ ownBuild: true, appWindow: true })
    await orx.stop()
    const host = runHost(orx)
    try {
      await expect.poll(() => answers(orx)).toBe(true)
      const window = openWindow(orx)
      await host.exited
      const opened = `orx up: dashboard on ${orx.url}`
      if (end !== 'closes before it opens') await expect.poll(window.output).toContain(opened)
      if (end === 'dies after an update') {
        writeFileSync(path.join(orx.config, 'update-check-unknown.json'), JSON.stringify({ checked_at: 0, latest: '999.0.0', installed_version: '999.0.0', installed_tag: 'v999.0.0' }))
        const restarted = await page.request.post(`${orx.url}/api/update/restart`, { headers: { origin: orx.url }, data: { stopAgents: false } })
        expect(restarted.ok(), await restarted.text()).toBe(true)
        await expect.poll(() => window.output().split(opened).length - 1, { message: 'the server opened twice' }).toBe(2)
      }
      window.stdin.end()
      expect(await window.exited, window.output()).toBe(0)

      const reconnecting = reconnect(orx)
      expect(await reconnecting.exited, reconnecting.output()).toBe(0)
      expect(reconnecting.output()).toContain('"instanceId":"restarted"')
    } finally {
      killServers(orx)
    }
  })
}

for (const lost of ['window', 'server'] as const) {
  test(`after the ${lost} that took over from this machine’s remote host dies, the next window opens at the same address with its agent still at work and a laptop’s sign-in still lent`, async ({ page, agent, launchOrx }) => {
    test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
    const alphaxiv = createHttpServer(({ headers }, response) => response.writeHead(headers.authorization === 'Bearer lent' ? 200 : 401).end('[]'))
    await new Promise<void>((resolve) => alphaxiv.listen(0, '127.0.0.1', resolve))
    const apiUrl = `http://127.0.0.1:${portOf(alphaxiv)}`
    const orx = await launchOrx({ ownBuild: true, appWindow: true, env: { ALPHAXIV_API_URL: apiUrl } })
    await orx.onboard()
    const project = await orx.createProject('takeover')
    await orx.stop()
    runHost(orx)
    try {
      await expect.poll(() => answers(orx)).toBe(true)
      writeFileSync(path.join(orx.config, 'alphaxiv-forwarded.json'), JSON.stringify({ apiUrl, accessToken: 'lent', expiresAtMs: Date.now() + 3_600_000 }))
      const window = openWindow(orx)
      await expect.poll(window.output).toContain(`orx up: dashboard on ${orx.url}`)
      agent.script('Train the model.', [{ permission: 'Read the training data' }, { say: 'Training finished.' }])
      await project.open(page)
      await send(page, 'Train the model.')
      const allow = page.getByRole('button', { name: 'Allow this action', exact: true })
      await expect(allow).toBeVisible()
      if (lost === 'window') {
        window.stdin.end()
        await window.exited
        await expect.poll(() => answers(orx)).toBe(true)
      } else {
        process.kill(window.pid, 'SIGKILL')
        const command = runOrx(orx, 'projects')
        expect(await command.exited, command.output()).toBe(0)
      }

      await expect.poll(openWindow(orx).output).toContain(`orx up: dashboard on ${orx.url}`)
      await page.reload()
      await allow.click()
      await expect(page.getByText('Training finished.', { exact: true })).toBeVisible()

      const library = runOrx(orx, 'alphaxiv', 'library')
      expect(await library.exited, library.output()).toBe(0)
    } finally {
      killServers(orx)
      alphaxiv.close()
    }
  })
}

test('connecting to a machine takes over from the server its last command left, and reconnecting names that server', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')
  const orx = await launchOrx({ ownBuild: true })
  await orx.stop()
  try {
    expect(await runOrx(orx, 'projects').exited).toBe(0)
    const left = execFileSync('pgrep', ['-f', `^${orx.binary()} up --headless `], { encoding: 'utf8' }).trim()
    const reconnecting = reconnect(orx)
    expect(await reconnecting.exited).toBe(1)
    expect(reconnecting.output()).toContain(`Another OpenResearch dashboard (PID ${left}) is using this database on `)

    const connecting = runOrx(orx, 'remote-host', 'ensure')
    expect(await connecting.exited, connecting.output()).toBe(0)
    expect(connecting.output()).toMatch(/^ORX_REMOTE_HOST=\{/)
  } finally {
    killServers(orx)
  }
})

test('an orx.db that can no longer be reached does not stop a start once it was imported', async ({ launchOrx }) => {
  test.skip(process.platform === 'win32', 'the folder is closed with Unix permissions')
  const orx = await launchOrx({ seed: (root) => void seedLegacyStore(root, '', '0.2.30') })
  const legacy = path.join(orx.data, 'orx.db')
  const archive = path.join(orx.root, 'archive')
  try {
    await orx.restart('SIGTERM', {
      meanwhile: () => {
        mkdirSync(archive)
        renameSync(legacy, path.join(archive, 'orx.db'))
        symlinkSync(path.join(archive, 'orx.db'), legacy)
        chmodSync(archive, 0o000)
      },
    })
  } finally {
    chmodSync(archive, 0o700)
  }
})

for (const [title, legacy] of [
  ['a first start killed before it set up store.db starts again', false],
  ['a store.db left empty by a killed first start does not hide an orx.db', true],
] as const) {
  test(title, async ({ launchOrx }) => {
    let before: unknown[] = []
    const orx = await launchOrx({
      seed: (root) => {
        const data = dataDir(root)
        if (legacy) {
          seedLegacyStore(root, '', '0.2.30')
          before = rowsIn(path.join(data, 'orx.db'))
        }
        const db = new DatabaseSync(path.join(data, 'store.db'))
        db.exec('PRAGMA journal_mode = WAL; CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP);')
        db.close()
      },
    })
    const rows = rowsIn(path.join(orx.data, 'store.db'))
    if (legacy) expect(rows).toEqual(expect.arrayContaining(before))
    else expect(rows).not.toContainEqual(expect.stringMatching(/^runs /))
  })
}

test('orx delete database lists and removes the copy an interrupted upgrade left', async ({ launchOrx }) => {
  test.skip(process.platform !== 'linux', 'the terminal comes from the script command of util-linux')
  const orx = await launchOrx()
  await orx.stop()
  const upgrade = path.join(orx.data, 'orx.db.upgrade')
  const importing = path.join(orx.data, 'store.db.import')
  for (const suffix of ['', '-wal', '-shm', '-journal']) writeFileSync(upgrade + suffix, 'An interrupted upgrade left this behind.')
  writeFileSync(`${importing}-wal`, 'An interrupted delete left this behind.')
  const said = execFileSync('script', ['-qec', `${orx.binary()} delete database`, '/dev/null'], { env: orx.env, input: 'DELETE DATABASE\n', encoding: 'utf8' })
  expect(said).toContain(`Database: ${upgrade}`)
  expect(said).toContain(`Database: ${importing}`)
  expect(readdirSync(orx.data).filter((name) => /^(orx|store)\.db/.test(name))).toEqual([])
})
