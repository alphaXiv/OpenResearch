import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, renameSync, statSync, symlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { output } from '../src/api.ts'
import { sshLog } from '../src/orx.ts'
import { present } from '../src/shape.ts'
import { expect, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

const faults = (home: string, options: object) => writeFileSync(path.join(home, 'faults.json'), JSON.stringify(options))
const settings = (home: string) => path.join(home, '.config/openresearch/settings.json')
const binary = (home: string) => path.join(home, '.cargo/bin/orx')
const profile = (home: string, body: string) => writeFileSync(path.join(home, '.profile'), body)

function tools(home: string, names: string) {
  const dir = path.join(home, 'tools')
  mkdirSync(dir)
  for (const name of names.split(' ')) {
    const tool = execFileSync('/bin/sh', ['-c', `PATH=/usr/bin:/bin; command -v ${name}`], { encoding: 'utf8' }).trim()
    symlinkSync(tool, path.join(dir, name))
  }
  writeFileSync(path.join(home, 'path'), dir)
}

test('a host that answers stopping while it restarts connects once it is back', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('stopping', { script: `if [ "$2" = status ] && [ -f "$HOME/stopping" ]; then
  rm "$HOME/stopping"
  "$real" "$@" | sed 's/"status":"status"/"status":"stopping"/' | tee "$HOME/answer"
  exit 0
fi` })
  const session = await orx.connect('stopping')
  await session.wait('connected')
  await session.post('disconnect')
  writeFileSync(path.join(home, 'stopping'), '')
  await session.post('reconnect')
  await session.wait('connected')
  expect(readFileSync(path.join(home, 'answer'), 'utf8')).toContain('"status":"stopping"')
})

test('loss during the probe is a transport error and a manual reconnect recovers', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('loss')
  faults(home, { killShellAt: '--identity' })
  const session = await orx.connect('loss')
  expect((await session.wait('disconnected')).error).toContain('ssh loss failed (exit 255)')
  faults(home, {})
  await session.post('reconnect')
  await session.wait('connected')
})

test('missing tail and tools available only after login still allow a trusted connection', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('minimal')
  tools(home, 'sh cat')
  profile(home, 'export PATH=/usr/bin:/bin')
  await (await orx.connect('minimal')).wait('connected')
  expect(sshLog(home).channels).toHaveLength(2)
})

test('a login profile that changes folders and adds a relative one to PATH still connects', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('relative')
  mkdirSync(path.join(home, 'project'))
  renameSync(path.dirname(binary(home)), path.join(home, 'project/bin'))
  profile(home, 'cd "$HOME/project"; PATH="bin:$PATH"')
  await (await orx.connect('relative')).wait('connected')
})

for (const branch of ['python', 'fresh', 'identical', 'different', 'concurrent']) {
  test(`setup preserves remote settings (${branch})`, async ({ launchOrx }) => {
    test.setTimeout(40_000)
    const orx = await launchOrx()
    const home = orx.addRemote('setup')
    const file = settings(home)
    mkdirSync(path.dirname(file), { recursive: true })
    const extra = { theme: 'dark', extra: [1], large: 'a'.repeat(300 * 1024) }
    const same = { dataDir: path.join(home, '.local/share/openresearch'), cacheDir: path.join(home, '.cache/openresearch'), orxBinaryPath: binary(home) }
    if (branch !== 'python') tools(home, 'sh mkdir chmod id find dirname readlink cat ln rm')
    if (branch === 'python') writeFileSync(file, JSON.stringify(extra))
    if (branch === 'identical') writeFileSync(file, JSON.stringify(same))
    if (branch === 'different') writeFileSync(file, '{"theme":"blue"}')
    const before = existsSync(file) ? statSync(file).ino : null
    renameSync(binary(home), path.join(home, 'hidden'))
    const session = await orx.connect('setup')
    const { installPaths } = await session.wait('needsInstall')
    renameSync(path.join(home, 'hidden'), binary(home))
    if (branch === 'concurrent') faults(home, { before: { match: 'create_fresh', run: `echo '{"other":1}' > '${file}'` } })
    const setup = session.post('install', present(installPaths, 'install paths'))
    if (branch === 'different' || branch === 'concurrent') {
      await expect(setup).rejects.toThrow('python3 is not available')
      expect(readFileSync(file, 'utf8')).toBe(branch === 'different' ? '{"theme":"blue"}' : '{"other":1}\n')
      expect(sshLog(home).channels).toHaveLength(2)
    } else {
      await setup
      await session.wait('connected')
      expect(sshLog(home).channels).toHaveLength(3)
      const raw = readFileSync(file, 'utf8')
      expect(JSON.parse(raw)).toEqual(branch === 'python' ? { ...extra, ...same } : same)
      if (branch === 'identical') {
        expect(statSync(file).ino).toBe(before)
        expect(raw).toBe(JSON.stringify(same))
      } else {
        expect(statSync(file).mode & 0o777).toBe(0o600)
        expect(raw).toContain('\n  "')
      }
    }
  })
}

test('a held turn after the preview refuses stop and leaves the host attached', async ({ page, agent, launchOrx }) => {
  test.setTimeout(75_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('active')
  const session = await orx.connect('active', false)
  await session.wait('connected')
  const prefix = `/_orx/workspaces/${session.id}`
  await orx.onboard(prefix)
  const api = `${orx.url}${prefix}/api`
  const headers = { origin: orx.url }
  const project = await page.request.post(`${api}/projects`, {
    headers, data: { name: 'Alive', path: path.join(home, 'alive'), createFolder: true, requireNewFolder: true, initializeGit: true },
  })
  await expect(project).toBeOK()
  const { project: { id } } = await output('projects.create', project)
  const chat = await page.request.post(`${api}/chat/sessions`, { headers, data: { projectId: id } })
  const { session: { id: chatId } } = await output('chats.create', chat)
  const { instanceId, ...expectedPreview } = await session.preview()
  agent.script('Hold this turn', [{ hold: 'stop-review' }])
  const turn = await page.request.post(`${api}/chat/sessions/${chatId}/message`, { headers, data: { text: 'Hold this turn' } })
  await expect(turn).toBeOK()
  await agent.reached('stop-review')
  try {
    await expect(session.post('stop-host', { expectedInstanceId: instanceId, expectedPreview })).rejects.toThrow(/409.*Remote activity changed/)
    expect((await session.preview()).activeTurnCount).toBe(1)
    expect((await session.status()).status).toBe('connected')
  } finally {
    agent.release('stop-review')
  }
})

test('Also stop sends the preview once and offers Start after the host exits', async ({ page, launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  await orx.onboard()
  const home = orx.addRemote('stop')
  const session = await orx.connect('stop', false)
  await session.wait('connected')
  const host = () => spawnSync('pgrep', ['-f', `${home}/.*up .*--remote-host`]).status
  expect(host()).toBe(0)
  await orx.onboard(`/_orx/workspaces/${session.id}`)
  await (await orx.createProject('Local')).open(page)
  await page.getByRole('button', { name: /^Machines/ }).click()
  await page.getByRole('button', { name: /Actions for .*stop/ }).click()
  await page.getByRole('menuitem', { name: /Disconnect/ }).click()
  const dialog = page.getByRole('dialog')
  await dialog.getByRole('checkbox', { name: /Also stop/ }).check()
  await dialog.getByRole('button', { name: 'Disconnect', exact: true }).click()
  expect((await session.wait('disconnected')).canStartNewHost).toBe(true)
  await expect.poll(host).toBe(1)
  const { channels, records } = sshLog(home)
  expect(channels).toHaveLength(4)
  expect(records.filter((line) => line.includes('remote-host stop'))).toHaveLength(1)
})
