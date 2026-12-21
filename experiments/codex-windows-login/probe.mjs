import { spawnSync } from 'node:child_process'
import crypto from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {
  AppServer,
  codexEnv,
  configArgs,
  fakeLogin,
  files,
  run,
  serialOf,
  startBackend,
} from './lib.mjs'

const [bin, base, linktool, rounds = '3', only = ''] = process.argv.slice(2)
const windows = process.platform === 'win32'
const rows = []
const check = (round, id, pass, detail = '') => {
  const verdict = pass === null ? 'INFO' : pass ? 'PASS' : 'FAIL'
  rows.push({ round, id, verdict })
  const text = typeof detail === 'string' ? detail : JSON.stringify(detail)
  console.log(`${verdict} | r${round} | ${id} | ${text.replaceAll('\n', ' ').slice(0, 1500)}`)
}
const pause = ms => new Promise(done => setTimeout(done, ms))
const read = file => JSON.parse(fs.readFileSync(file, 'utf8'))
const savedSerial = file => {
  try {
    return serialOf(read(file).tokens.access_token)
  } catch (error) {
    return error.code ?? error.message
  }
}
const inside = (child, parent) =>
  path
    .resolve(child.replace(/^\\\\\?\\/, ''))
    .toLowerCase()
    .startsWith(path.resolve(parent).toLowerCase() + path.sep)
const chats = home => files(home).filter(file => /^(archived_)?sessions\/.*\.jsonl/.test(file))
const snapshot = home =>
  Object.fromEntries(
    files(home).map(file => {
      try {
        const data = fs.readFileSync(path.join(home, file))
        return [file, crypto.createHash('sha1').update(data).digest('hex')]
      } catch (error) {
        return [file, error.code]
      }
    }),
  )
const changes = (before, after) => ({
  added: Object.keys(after).filter(file => !(file in before)),
  changed: Object.keys(after).filter(file => file in before && before[file] !== after[file]),
  removed: Object.keys(before).filter(file => !(file in after)),
})
const brief = diff => ({
  ...diff,
  added: diff.added.filter(file => !file.startsWith('skills/.system/')),
})

const everySource = [
  'cli',
  'vscode',
  'exec',
  'appServer',
  'subAgent',
  'subAgentReview',
  'subAgentCompact',
  'subAgentThreadSpawn',
  'subAgentOther',
  'unknown',
]
async function userView(backend, home) {
  const app = await AppServer.open(bin, backend, home)
  const list = async params =>
    (await app.call('thread/list', { modelProviders: [], limit: 100, ...params })).data
  await list({})
  await pause(500)
  const view = { byDefault: await list({}), every: await list({ sourceKinds: everySource }) }
  await app.close()
  return view
}

const setup = cwd => ({
  cwd,
  model: 'gpt-5.4',
  sandbox: 'read-only',
  approvalPolicy: 'never',
  developerInstructions: 'PLAYBOOK-MARK',
  config: { model_reasoning_effort: 'high', web_search: 'disabled' },
})
const injected = {
  type: 'message',
  role: 'developer',
  content: [{ type: 'input_text', text: 'INJECT-MARK' }],
}
const sqlite = home => `sqlite_home=${JSON.stringify(home)}`

async function world(name) {
  const root = path.join(base, `Jöhn Döe ${name}`)
  const dirs = { root, user: path.join(root, '.codex'), orx: path.join(root, 'orx data', 'codex') }
  dirs.cwd = path.join(root, 'work tree')
  for (const dir of [dirs.user, dirs.orx, dirs.cwd]) fs.mkdirSync(dir, { recursive: true })
  dirs.auth = path.join(dirs.user, 'auth.json')
  fs.writeFileSync(dirs.auth, JSON.stringify(fakeLogin(1)))
  fs.writeFileSync(path.join(dirs.user, 'config.toml'), 'model = "gpt-5.5"\n')
  const backend = await startBackend()
  backend.valid = 1
  return { ...dirs, backend }
}

async function mint(w, config) {
  const app = await AppServer.open(bin, w.backend, w.orx)
  const { thread } = await app.call('thread/start', {
    ...setup(w.cwd),
    config: { ...setup(w.cwd).config, ...config },
  })
  await app.call('thread/inject_items', { threadId: thread.id, items: [injected] })
  await app.close()
  return thread
}

async function userChat(w) {
  const app = await AppServer.open(bin, w.backend, w.user)
  const { thread } = await app.call('thread/start', { cwd: w.cwd, model: 'gpt-5.4' })
  await app.turn(thread.id, 'PROBE:users-own')
  await app.close()
  return thread
}

async function shareHome(round) {
  const w = await world(`share ${round}`)
  const own = await userChat(w)
  const before = await userView(w.backend, w.user)
  const userFiles = snapshot(w.user)
  check(
    round,
    '1c user list before',
    before.byDefault.length === 1 && before.byDefault[0].id === own.id,
    { byDefault: before.byDefault.length, every: before.every.length },
  )

  const thread = await mint(w)
  check(round, '1a chat file written in orx folder, signed out',
    inside(thread.path, w.orx) && fs.existsSync(thread.path) && !fs.existsSync(path.join(w.orx, 'auth.json')),
    path.relative(w.root, thread.path))

  let app = await AppServer.open(bin, w.backend, w.user, [sqlite(w.orx)])
  const resumed = await app.call('thread/resume', { threadId: thread.id, path: thread.path })
  check(round, '1a settings after resume with path only',
    resumed.thread.id === thread.id && resumed.model === 'gpt-5.4' && resumed.approvalPolicy === 'never' && resumed.sandbox.type === 'readOnly',
    { model: resumed.model, approval: resumed.approvalPolicy, sandbox: resumed.sandbox.type, effort: resumed.reasoningEffort })
  const from = w.backend.requests.length
  for (const word of ['one', 'two', 'three']) {
    const turn = await app.turn(thread.id, `PROBE:${word}`)
    if (turn.status !== 'completed') check(round, `1a turn ${word}`, false, turn.error)
  }
  const sent = JSON.stringify(w.backend.requests[from]?.input ?? [])
  check(round, '1a instructions and injected item reach the model',
    sent.includes('PLAYBOOK-MARK') && sent.includes('INJECT-MARK'),
    { effort: w.backend.requests[from]?.reasoning?.effort, webSearch: (w.backend.requests[from]?.tools ?? []).some(tool => tool.type === 'web_search') })

  w.backend.valid = 77
  const refreshed = await app.turn(thread.id, 'PROBE:refresh')
  check(round, '1b refresh saves to the one auth.json, one link',
    refreshed.status === 'completed' && w.backend.refreshes === 1 && savedSerial(w.auth) === 100 && fs.statSync(w.auth).nlink === 1 && !fs.existsSync(path.join(w.orx, 'auth.json')),
    { status: refreshed.status, error: refreshed.error, refreshes: w.backend.refreshes, reused: w.backend.reused, saved: savedSerial(w.auth), links: fs.statSync(w.auth).nlink })
  await app.close()

  const variants = windows
    ? { plain: thread.path.replace(/^\\\\\?\\/, ''), verbatim: `\\\\?\\${thread.path.replace(/^\\\\\?\\/, '')}`, slashes: thread.path.replace(/^\\\\\?\\/, '').replaceAll('\\', '/') }
    : { plain: thread.path }
  for (const [name, file] of Object.entries(variants)) {
    app = await AppServer.open(bin, w.backend, w.user, [sqlite(w.orx)])
    const outcome = await app
      .call('thread/resume', { threadId: thread.id, path: file })
      .then(() => app.turn(thread.id, `PROBE:restart-${name}`))
      .catch(error => ({ status: error.message }))
    await app.close()
    check(round, `1a restart and resume, ${name} path`, outcome.status === 'completed', outcome.status)
  }
  const text = fs.readFileSync(thread.path, 'utf8')
  const words = ['one', 'two', 'three', 'refresh', ...Object.keys(variants).map(name => `restart-${name}`)]
  check(round, '1a every turn is in the orx file, none in the user home',
    words.every(word => text.includes(`PROBE:${word}`)) && chats(w.orx).length === 1 && chats(w.user).length === 1,
    { orx: chats(w.orx).length, user: chats(w.user).length })
  app = await AppServer.open(bin, w.backend, w.user, [sqlite(w.orx)])
  const full = await app.call('thread/resume', { ...setup(w.cwd), threadId: thread.id, path: thread.path })
  const at = w.backend.requests.length
  await app.turn(thread.id, 'PROBE:full')
  await app.close()
  const body = w.backend.requests[at]
  check(round, '1a full setup sent again on resume applies', full.model === 'gpt-5.4' && full.sandbox.type === 'readOnly' && !(body.tools ?? []).some(tool => tool.type === 'web_search') && JSON.stringify(body.input).includes('PLAYBOOK-MARK'),
    { webSearch: (body.tools ?? []).some(tool => tool.type === 'web_search'), playbookCopies: JSON.stringify(body.input).split('PLAYBOOK-MARK').length - 1 })
  const plain = await userView(w.backend, w.user)
  check(round, '1c user lists after a plain chat',
    plain.every.every(chat => chat.id === own.id), { byDefault: plain.byDefault.length, every: plain.every.length })
  check(round, '1c other files changed in the user home by plain chats', null, brief(changes(userFiles, snapshot(w.user))))

  app = await AppServer.open(bin, w.backend, w.user, [sqlite(w.orx)])
  await app.call('thread/resume', { threadId: thread.id, path: thread.path })
  const spawned = w.backend.requests.length
  await app.turn(thread.id, 'PROBE:spawn')
  await pause(2000)
  await app.close()
  const childRan = w.backend.requests.slice(spawned).some(body => JSON.stringify(body.input).includes('PROBE:child say hello') && !JSON.stringify(body.input).includes('PROBE:spawn'))
  const after = await userView(w.backend, w.user)
  const strangers = view => view.filter(chat => chat.id !== own.id).map(chat => [chat.source, chat.originator])
  check(round, '1c sub-agent ran', childRan)
  check(round, '1c sub-agent leaves no file in the user sessions folder', chats(w.user).length === 1, { user: chats(w.user), orx: chats(w.orx) })
  check(round, '1c user default list clean after a sub-agent', strangers(after.byDefault).length === 0, strangers(after.byDefault))
  check(round, '1c user all-sources list clean after a sub-agent', strangers(after.every).length === 0, strangers(after.every))
  w.backend.close()
}

async function subAgentConfig(round) {
  const roleFile = path.join(base, `role-${round}.toml`)
  const memory = 'experimental_thread_store={type="in_memory",id="probe"}'
  const trials = {
    'multi_agent off': [['features.multi_agent=false', 'features.multi_agent_v2=false']],
    'agents.enabled=false': [['agents.enabled=false']],
    'agents.max_depth=0': [['agents.max_depth=0']],
    'multi_agent off in resume config': [[], null, { features: { multi_agent: false, multi_agent_v2: false } }],
    'multi_agent off from thread/start on': [[], null, null, { features: { multi_agent: false, multi_agent_v2: false } }],
    'multi_agent_v2': [['features.multi_agent_v2=true']],
    'in_memory store': [[memory]],
    'history.persistence none': [['history.persistence="none"']],
    'role in_memory store': [[], memory],
    'role sqlite_home': [[], 'SQLITE'],
    'role history none': [[], 'history.persistence="none"'],
  }
  await Promise.all(
    Object.entries(trials).map(async ([name, [extra, role, resumeConfig, startConfig]], index) => {
      const w = await world(`config ${round} ${index}`)
      try {
        const thread = await mint(w, startConfig)
        const args = [sqlite(w.orx), ...extra]
        if (role) {
          const file = path.join(w.root, 'role.toml')
          fs.writeFileSync(file, role === 'SQLITE' ? sqlite(w.orx) : role)
          args.push(`agents.default={description="d",config_file=${JSON.stringify(file)}}`)
        }
        const app = await AppServer.open(bin, w.backend, w.user, args)
        const size = fs.statSync(thread.path).size
        const outcome = await app
          .call('thread/resume', {
            threadId: thread.id,
            path: thread.path,
            ...((resumeConfig || startConfig) && { config: resumeConfig || startConfig }),
          })
          .then(() => app.turn(thread.id, 'PROBE:spawn'))
          .catch(error => ({ status: error.message }))
        await pause(2000)
        await app.close()
        const offered = [...new Set(w.backend.requests.flatMap(body => (body.tools ?? []).flatMap(tool => tool.tools ?? [tool]).map(tool => tool.name)))].includes('spawn_agent')
        const ran = w.backend.requests.some(body => { const input = JSON.stringify(body.input); return input.includes('PROBE:child say hello') && (!input.includes('PROBE:spawn') || input.includes('NEW_TASK')) })
        check(round, `1d ${name}`, null, {
          turn: outcome.status, spawnOffered: offered, subAgentRan: ran, seen: w.backend.requests.length, filesInUser: chats(w.user).length, filesInOrx: chats(w.orx).length,
          chatStillSaved: fs.statSync(thread.path).size > size,
        })
      } catch (error) {
        check(round, `1d ${name}`, null, `did not run: ${error.message}`)
      }
      w.backend.close()
    }),
  )
  fs.rmSync(roleFile, { force: true })
}

async function ephemeral(round) {
  const w = await world(`exec ${round}`)
  await userChat(w)
  await userView(w.backend, w.user)
  const before = snapshot(w.user)
  const lists = await userView(w.backend, w.user)
  const settled = snapshot(w.user)
  const sandboxLog = () => files(w.user).filter(file => /^\.sandbox\/.*\.log$/.test(file)).map(file => fs.readFileSync(path.join(w.user, file), 'utf8')).join('')
  const logged = sandboxLog().length
  const { code, out } = await run(
    bin,
    ['exec', '--ephemeral', '--json', '--skip-git-repo-check', ...configArgs(w.backend, [sqlite(w.orx), 'sandbox_mode="read-only"', 'model="gpt-5.4"']), 'PROBE:one-shot'],
    { env: codexEnv(w.backend, w.user), cwd: w.cwd },
  )
  const diff = changes(settled, snapshot(w.user))
  const gained = sandboxLog().slice(logged)
  const after = await userView(w.backend, w.user)
  check(round, '1e sandbox log lines added by exec', null, gained.replaceAll(base, 'BASE'))
  check(round, '1e exec --ephemeral answers', code === 0 && out.includes('reply to one-shot'), code === 0 ? '' : out.slice(-600))
  check(round, '1e no file added, changed or removed in the user home', !diff.added.length && !diff.changed.length && !diff.removed.length, brief(diff))
  check(round, '1e no chat file and no new listing', chats(w.user).length === 1 && after.every.length === lists.every.length, { chats: chats(w.user).length, every: after.every.length })
  check(round, '1e control: what the user own Codex start alone changes', null, brief(changes(before, settled)))
  w.backend.close()
}

async function concurrentRefresh(round) {
  for (const [name, sharing] of [['orx chats', true], ['control: only the user own Codex', false]]) {
    const w = await world(`race ${round} ${sharing}`)
    const extra = sharing ? [sqlite(w.orx)] : []
    const apps = await Promise.all([0, 1].map(() => AppServer.open(bin, w.backend, w.user, extra)))
    const ids = []
    for (const app of apps) {
      if (sharing) {
        const thread = await mint(w)
        await app.call('thread/resume', { threadId: thread.id, path: thread.path })
        ids.push(thread.id)
      } else ids.push((await app.call('thread/start', setup(w.cwd))).thread.id)
    }
    w.backend.valid = 77
    const all = word => Promise.all(apps.map((app, i) => app.turn(ids[i], `PROBE:${word}`)))
    const first = await all('race')
    const second = await all('again')
    await Promise.all(apps.map(app => app.close()))
    const saved = savedSerial(w.auth) === w.backend.valid && fs.statSync(w.auth).nlink === 1
    const detail = { first: first.map(turn => turn.status), second: second.map(turn => turn.status), refreshes: w.backend.refreshes, reused: w.backend.reused, error: first.find(turn => turn.error)?.error.message }
    check(round, `1b two Codexes refresh at the same instant, ${name}: login survives`, saved, detail)
    check(round, `1b two Codexes refresh at the same instant, ${name}: next turns work`, second.every(turn => turn.status === 'completed'), '')
    check(round, `1b two Codexes refresh at the same instant, ${name}: no turn lost`, first.every(turn => turn.status === 'completed'), '')
    w.backend.close()
  }
}

const describe = file => {
  try {
    const stat = fs.lstatSync(file)
    return stat.isSymbolicLink() ? 'link' : stat.isDirectory() ? 'folder' : `file(${stat.nlink} links)`
  } catch (error) {
    return error.code
  }
}

function makeLink(kind, target, link) {
  if (kind === 'hardlink') return fs.linkSync(target, link)
  if (kind === 'symlink') return fs.symlinkSync(target, link, 'file')
  const made = spawnSync(linktool, [kind, link, target], { encoding: 'utf8' })
  if (made.status !== 0) throw new Error(`${made.stdout}${made.stderr}`)
}

async function linkedLogin(round, kind) {
  const w = await world(`${kind} ${round}`)
  const link = path.join(w.orx, 'auth.json')
  const id = what => `2 ${kind}: ${what}`
  try {
    makeLink(kind, w.auth, link)
  } catch (error) {
    check(round, id('create'), false, error.message)
    w.backend.close()
    return
  }
  check(round, id('create'), true, describe(link))
  const app = await AppServer.open(bin, w.backend, w.orx)
  const account = await app.call('account/read', {}).catch(error => ({ error: error.message }))
  const { thread } = await app.call('thread/start', setup(w.cwd))
  const loaded = await app.turn(thread.id, 'PROBE:load').catch(error => ({ status: error.message }))
  check(round, id('Codex loads the login'), account.account?.type === 'chatgpt' && loaded.status === 'completed', { account, turn: loaded.status, error: loaded.error })
  if (loaded.status === 'completed') {
    w.backend.valid = 77
    const turn = await app.turn(thread.id, 'PROBE:refresh').catch(error => ({ status: error.message }))
    check(round, id('refresh is saved to the real file'), savedSerial(w.auth) === 100 && turn.status === 'completed' && describe(link) !== 'ENOENT',
      { turn: turn.status, error: turn.error, refreshes: w.backend.refreshes, reused: w.backend.reused, real: savedSerial(w.auth), realIs: describe(w.auth), viaLink: savedSerial(link), linkIs: describe(link), codex: app.stderr.split('\n').filter(line => /auth|credential/i.test(line)).slice(-2) })
  }
  await app.close()
  const { code, out } = await run(bin, ['logout', ...configArgs(w.backend)], { env: codexEnv(w.backend, w.orx) }).catch(error => ({ code: null, out: error.message }))
  check(round, id('logout'), null, { code, revokes: w.backend.revokes, out: out.slice(-300), real: describe(w.auth), link: describe(link) })
  w.backend.close()
}

async function saveThroughLink(round, kind) {
  const w = await world(`save ${kind} ${round}`)
  const link = path.join(w.orx, 'auth.json')
  const id = what => `2 save ${kind}: ${what}`
  try {
    fs.copyFileSync(w.auth, link)
    const app = await AppServer.open(bin, w.backend, w.orx)
    const { thread } = await app.call('thread/start', setup(w.cwd))
    const loaded = await app.turn(thread.id, 'PROBE:load')
    fs.rmSync(link)
    makeLink(kind, w.auth, link)
    w.backend.valid = 77
    const turn = await app.turn(thread.id, 'PROBE:refresh').catch(error => ({ status: error.message }))
    await app.close()
    check(round, id('refresh after a good load reaches the real file'), turn.status === 'completed' && savedSerial(w.auth) === 100,
      { loaded: loaded.status, turn: turn.status, error: turn.error?.message, refreshes: w.backend.refreshes, real: savedSerial(w.auth), realIs: describe(w.auth), link: describe(link) })
    const login = spawnSync(bin, ['login', '--with-api-key', ...configArgs(w.backend)], { env: codexEnv(w.backend, w.orx), input: 'sk-fake-not-a-key\n', encoding: 'utf8', timeout: 30000 })
    check(round, id('fake API key login reaches the real file'), read(w.auth).OPENAI_API_KEY === 'sk-fake-not-a-key',
      { code: login.status, out: `${login.stdout}${login.stderr}`.slice(-300), real: describe(w.auth), link: describe(link) })
  } catch (error) {
    check(round, id('stopped early'), false, error.message)
  }
  w.backend.close()
}

const version = await run(bin, ['--version'], {})
console.log(`codex ${version.out.trim()} on ${process.platform}, node ${process.version}, rounds ${rounds}`)
const guard = setTimeout(() => {
  console.log('FAIL | probe timed out')
  process.exit(3)
}, 9 * 60000)
const attempt = async (round, name, job) => {
  if (only && !only.split(',').includes(name.split(' ')[0])) return
  const started = Date.now()
  await job().catch(error => check(round, `${name} stopped early`, false, error.stack))
  console.log(`time | r${round} | ${name} | ${Date.now() - started}ms`)
}
for (let round = 1; round <= Number(rounds); round++) {
  await Promise.all([
    attempt(round, 'share', () => shareHome(round)),
    attempt(round, 'exec', () => ephemeral(round)),
    attempt(round, 'race', () => concurrentRefresh(round)),
  ])
  await attempt(round, 'config', () => subAgentConfig(round))
  const kinds = windows ? ['hardlink', 'symlink', 'junction-dir', 'junction-file'] : ['hardlink', 'symlink']
  await Promise.all(kinds.map(kind => attempt(round, `link ${kind}`, () => linkedLogin(round, kind))))
  const saves = windows ? ['symlink', 'junction-dir'] : ['symlink']
  await Promise.all(saves.map(kind => attempt(round, `save ${kind}`, () => saveThroughLink(round, kind))))
}
clearTimeout(guard)
console.log('\nSUMMARY')
const ids = [...new Set(rows.map(row => row.id))]
for (const id of ids) {
  const mine = rows.filter(row => row.id === id)
  const count = verdict => mine.filter(row => row.verdict === verdict).length
  console.log(`${count('FAIL') ? 'FAIL' : count('PASS') ? 'PASS' : 'INFO'} | ${count('PASS')} pass ${count('FAIL')} fail ${count('INFO')} info | ${id}`)
}
process.exit(0)
