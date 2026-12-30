import { execFileSync, spawn, spawnSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer as createHttpServer } from 'node:http'
import path from 'node:path'
import { DatabaseSync } from 'node:sqlite'
import { portOf } from '../src/listen.ts'
import { FAKE_AGENT, type Orx } from '../src/orx.ts'
import { checked, present, string } from '../src/shape.ts'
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


function seedLegacyStore(root: string, change = '', version = '0.2.32') {
  const home = path.join(root, 'home')
  const repo = path.join(home, 'projects', 'imported')
  mkdirSync(repo, { recursive: true })
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: { ...process.env, HOME: home, XDG_CONFIG_HOME: path.join(home, '.config') } })
  git('init', '-q', '-b', 'main')
  writeFileSync(path.join(repo, 'notes.md'), 'Warm up for 200 steps.')
  git('add', 'notes.md')
  git('commit', '-q', '-m', 'Start the project')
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

const killServers = (orx: Orx) => spawnSync('pkill', ['-KILL', '-f', `^${orx.binary()} up `])

const runHost = (orx: Orx) => runOrx({ ...orx, env: { ...orx.env, ORX_REMOTE_INSTANCE: 'restarted' } }, 'up', '--remote-host', '--no-browser', '--port', '0')
const openWindow = (orx: Orx) => runOrx(orx, 'up', '--app-window', '--port', new URL(orx.url).port)
const answers = (orx: Orx) => spawnSync(orx.binary(), ['remote-host', 'status'], { env: orx.env }).status === 0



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

test('projects, chats and runs from the oldest supported version show up after a first start was killed', async ({ page, agent, launchOrx }) => {
  agent.script(lostRun, [{ say: 'I will ask before running the long sweep again.' }])
  const orx = await launchOrx({
    claude: true,
    seed: (root) => {
      seedLegacyStore(root, '', '0.2.19')
      const db = new DatabaseSync(path.join(dataDir(root), 'store.db'))
      db.exec('PRAGMA journal_mode = WAL; CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP);')
      db.close()
    },
  })
  await page.goto(orx.url)
  await page.getByRole('complementary').getByRole('button', { name: /Run Broken loader experiment on local backend/ }).click()
  await expect(page.getByText(/^Now start the Long sweep experiment/)).toBeVisible()
  await expect(page.getByText('I will ask before running the long sweep again.')).toBeVisible()

  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  const experiment = (title: string) => page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: title })
  await expect(experiment('Baseline')).toContainText('Done')
  await expect(experiment('Broken loader')).toContainText('Failed')
  await expect(experiment('Long sweep')).toContainText('Outcome unavailable')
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
      rmSync(cache, { recursive: true })
      await page.goto(orx.url)
      await page.getByRole('complementary').getByRole('button', { name: /^Broken Loader Experiment/ }).click()
      await expect(page.getByText(/^Now start the Long sweep experiment/)).toBeVisible()
      await page.getByRole('button', { name: 'New tab' }).click()
      await page.getByRole('menuitem', { name: 'Files' }).click()
      await page.getByRole('region', { name: 'Files' }).getByText('notes.md').click()
      await expect(page.getByText('Warm up for 200 steps.')).toBeVisible()
    } finally {
      killServers(orx)
      rmSync(cache, { recursive: true, force: true })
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
