import { execFileSync, spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { sshLog } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

const faults = (home: string, options: object) => writeFileSync(path.join(home, 'faults.json'), JSON.stringify(options))
const settings = (home: string) => path.join(home, '.config/openresearch/settings.json')
const binary = (home: string) => path.join(home, '.cargo/bin/orx')
const profile = (home: string, body: string) => writeFileSync(path.join(home, '.profile'), body)
const calls = (home: string) => readFileSync(path.join(home, 'calls'), 'utf8')

function tools(home: string, names: string) {
  const dir = path.join(home, 'tools')
  mkdirSync(dir)
  for (const name of names.split(' ')) {
    const tool = execFileSync('/bin/sh', ['-c', `PATH=/usr/bin:/bin; command -v ${name}`], { encoding: 'utf8' }).trim()
    symlinkSync(tool, path.join(dir, name))
  }
  writeFileSync(path.join(home, 'path'), dir)
}

test('login noise, trace, an outer read and a profile read never consume a command', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('noise')
  writeFileSync(path.join(home, 'rc'), 'read -r unused\n')
  profile(home, `set -x; read -r unused || true; printf '00000000000000000000000000000000F999\\033]0;title\\007'`)
  faults(home, { trace: true, flushBytes: 1 })
  await (await orx.connect('noise')).wait('connected')
  expect(sshLog(home).records.map((r) => r[0])).toEqual(['R', 'R', 'R', 'R', 'R', 'Q', 'R', 'X'])
})

for (const shell of ['dash', 'bash', 'zsh', 'busybox']) {
  test(`${shell} sh hands coalesced input to attach`, async ({ launchOrx }) => {
    test.setTimeout(30_000)
    test.skip(shell === 'busybox' && process.platform === 'darwin' && !existsSync('/usr/bin/busybox'), 'BusyBox is installed in Linux CI')
    const orx = await launchOrx()
    const home = orx.addRemote('shell', { script: `if [ "$2" = attach ]; then
  IFS= read -r token && IFS= read -r ping && [ "$ping" = ping ] && [ "\${#token}" = 72 ] || exit 1
  echo received >> "$HOME/calls"
  { printf '%s\\n' "$token" "$ping"; cat; } | "$real" "$@"
  exit $?
fi` })
    writeFileSync(path.join(home, 'shell'), shell)
    faults(home, { coalesce: true })
    await (await orx.connect('shell')).wait('connected')
    expect(calls(home)).toContain('received')
  })
}

for (const [name, fault] of Object.entries({
  'unexpected frame after settings': { inject: { after: 'F2', bytes: '<N>F9\n' } },
  'missing D': { replace: { from: '<N>D\n', to: '' } },
  'repeated B': { inject: { after: 'B1', bytes: '<N>B1\n' } },
  'wrong record number': { replace: { from: '<N>F1', to: '<N>F8' } },
  'unknown frame': { inject: { after: 'R', bytes: '<N>Z\n' } },
  'field in stderr': { inject: { after: 'D', bytes: '<N>Kuser=a\n' } },
  'field over 4 KiB': { inject: { after: 'B1', bytes: `<N>Kuser=${'x'.repeat(5120)}\n` } },
  'duplicate path': { inject: { after: 'B3', bytes: '<N>Kpath=/other\n' } },
  'truncated field': { inject: { after: 'B3', bytes: '<N>Kpath=/other' } },
  'login path sent twice': { inject: { after: 'B1', bytes: '<N>Vpath\n' } },
  'key from another record': { inject: { after: 'B1', bytes: '<N>Kinstall=ok\n' } },
  'oversized status': { inject: { after: 'B4', bytes: 'x'.repeat(262145) } },
})) {
  test(`rejects ${name} before starting the host`, async ({ launchOrx }) => {
    test.setTimeout(25_000)
    const orx = await launchOrx()
    const home = orx.addRemote('bad')
    faults(home, fault)
    const info = await (await orx.connect('bad')).wait('disconnected')
    expect(info.error).toContain("Couldn't read the reply from 'bad'")
    expect(sshLog(home).records.join('\n')).not.toMatch(/remote-host ensure|^X /m)
    if (name.includes('settings')) expect(sshLog(home).records).toHaveLength(3)
  })
}

for (const frame of ['Kuser=', 'E', 'F']) {
  for (const exit of [0, 255]) {
    test(`a partial ${frame} and ssh exit ${exit} leave no later effect or listener`, async ({ launchOrx }) => {
      test.setTimeout(25_000)
      const orx = await launchOrx()
      const home = orx.addRemote('cut')
      faults(home, { cut: { at: `<N>${frame}`, exit } })
      const info = await (await orx.connect('cut')).wait('disconnected')
      expect(info.error).toContain(exit ? 'ssh cut failed (exit 255)' : "Couldn't read the reply")
      expect(sshLog(home).records).toHaveLength(1)
      expect(existsSync(path.join(home, 'tunnel.pid'))).toBe(false)
    })
  }
}

test('a refusal wins even next to a trusted path and writable paths stay repairable', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('rejected')
  chmodSync(path.dirname(binary(home)), 0o777)
  faults(home, { inject: { after: 'B3', bytes: '<N>Kpath=/other\n<N>Kversion=1\n' } })
  const info = await (await orx.connect('rejected')).wait('disconnected')
  expect(info.error).toContain('group- or world-writable')
  expect(info.repairCommand).toContain('chmod go-w')
  expect(info.repairCommand).toContain(path.dirname(binary(home)))
  expect(sshLog(home).records.join('\n')).not.toContain('remote-host')
})

test('login noise streams past without growing the dashboard by 32 MiB', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('loud')
  profile(home, 'head -c 67108864 /dev/zero')
  const rss = () => process.platform === 'linux'
    ? Number(readFileSync(`/proc/${orx.pid()}/status`, 'utf8').match(/VmRSS:\s+(\d+)/)![1])
    : Number(execFileSync('ps', ['-o', 'rss=', '-p', String(orx.pid())]))
  const before = rss()
  const session = await orx.connect('loud')
  await session.wait('connected')
  expect(rss() - before).toBeLessThan(32 * 1024)
})

test('the error retains the end of a megabyte of unterminated stderr', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  orx.addRemote('stderr', { script: `if [ "$2" = ensure ]; then head -c 1048576 /dev/zero | tr '\\000' x >&2; printf final >&2; exit 1; fi` })
  const { error } = await (await orx.connect('stderr')).wait('disconnected')
  expect(error).toMatch(/^ssh stderr failed \(exit 1\): x+final$/)
  expect(error!.split(': ')[1].length).toBeLessThanOrEqual(4096)
})

test('control characters in settings, trailing newlines in roots and invalid setup input stop at their source', async ({ launchOrx }) => {
  test.setTimeout(40_000)
  const orx = await launchOrx()
  const home = orx.addRemote('controls')
  profile(home, 'export XDG_CONFIG_HOME="/tmp/bad\n"')
  const session = await orx.connect('controls')
  expect((await session.wait('disconnected')).error).toContain('XDG_CONFIG_HOME')
  expect(sshLog(home).records).toHaveLength(1)
  profile(home, '')
  mkdirSync(path.dirname(settings(home)), { recursive: true })
  writeFileSync(settings(home), JSON.stringify({ dataDir: '/tmp/\u0001' }))
  await session.post('reconnect')
  expect((await session.wait('disconnected')).error).toContain(`dataDir in ${settings(home)}`)
  expect(sshLog(home).records.join('\n')).not.toContain('remote-host')
  rmSync(binary(home))
  rmSync(settings(home))
  await session.post('reconnect')
  const { installPaths } = await session.wait('needsInstall')
  await expect(session.post('install', { ...installPaths, binary: '/bad\r' })).rejects.toThrow(/400.*Binary contains a line break/)
  expect(existsSync(settings(home))).toBe(false)
})

for (const [name, response] of Object.entries({
  'missing marker': 'echo noise',
  'malformed JSON': 'echo ORX_REMOTE_HOST=bad',
  'control in the instance': `"$real" "$@" | sed -E 's/"instanceId":"[^"]*"/"instanceId":"bad\\\\u0001"/'`,
})) {
  test(`status with ${name} never starts a host`, async ({ launchOrx }) => {
    test.setTimeout(30_000)
    const orx = await launchOrx()
    const home = orx.addRemote('status', { script: `if [ "$2" = status ] && [ -f "$HOME/bad" ]; then ${response}; exit 0; fi` })
    const session = await orx.connect('status')
    await session.wait('connected')
    await session.post('disconnect')
    const before = calls(home)
    writeFileSync(path.join(home, 'bad'), '')
    await session.post('reconnect')
    expect((await session.wait('disconnected')).error).toContain("Couldn't read OpenResearch's status")
    expect(calls(home).slice(before.length)).not.toContain('ensure')
  })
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

for (const busy of [2, 3]) {
  test(`a busy host retries twice in the same session (${busy} failures)`, async ({ launchOrx }) => {
    test.setTimeout(30_000)
    const orx = await launchOrx()
    const home = orx.addRemote('busy', { script: `if [ "$2" = ensure ] && [ "$(grep -c 'remote-host ensure' "$HOME/calls")" -le ${busy} ]; then
  echo 'The persistent OpenResearch host is not responding.' >&2
  exit 1
fi` })
    const session = await orx.connect('busy')
    const info = await session.wait(busy === 2 ? 'connected' : 'disconnected')
    if (busy === 3) expect(info.error).toContain('The persistent OpenResearch host is not responding.')
    const log = sshLog(home)
    expect(log.channels).toHaveLength(busy === 2 ? 2 : 1)
    expect(log.records.filter((line) => line.includes('remote-host ensure') && !line.includes('--expected-instance'))).toHaveLength(3)
  })
}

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

test('missing tail still shows the end of a long error', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('minimal', { script: `if [ "$2" = ensure ]; then
  i=0; while [ $i -lt 1000 ]; do echo "line $i" >&2; i=$((i+1)); done
  printf 'last words' >&2
  exit 1
fi` })
  tools(home, 'sh cat')
  profile(home, 'export PATH=/usr/bin:/bin')
  const { error } = await (await orx.connect('minimal')).wait('disconnected')
  expect(error).toMatch(/^ssh minimal failed \(exit 1\): line \d+\n[^]*\nline 999\nlast words$/)
  expect(error).not.toContain('line 0\n')
})

const packages = (count: number) => Array.from({ length: count }, (_, i) => `/opt/spack/linux-rhel9-x86_64/gcc-13.2.0/package-${i}-abcdefghijklmnopqrstuvwxyz012345/bin`).join(':')

for (const [name, entries, logins] of [
  ['of 7 KiB', packages(80), 1],
  ['of 90 KiB', packages(1_000), 2],
  ['with a line break', '/opt/two\nlines', 2],
  ['with a tab', '/opt/two\tcolumns', 2],
  ['that isn’t UTF-8', `/opt/caf$(printf '\\351')`, 2],
] as const) {
  test(`a login PATH ${name} still brings the tools the trust checks need`, async ({ launchOrx }) => {
    test.setTimeout(30_000)
    const orx = await launchOrx()
    const home = orx.addRemote('path')
    tools(home, 'sh cat')
    profile(home, `export PATH="/usr/bin:/bin:${entries}"`)
    await (await orx.connect('path')).wait('connected')
    expect(readFileSync(path.join(home, 'logins'), 'utf8')).toBe('login\n'.repeat(logins))
  })
}

test('an outer startup program waiting for EOF cannot hang stop preview', async ({ launchOrx }) => {
  test.setTimeout(20_000)
  const orx = await launchOrx()
  const home = orx.addRemote('eof')
  const session = await orx.connect('eof')
  await session.wait('connected')
  writeFileSync(path.join(home, 'rc'), 'cat >/dev/null\n')
  await expect(session.preview()).rejects.toThrow(/Timed out.*eof/)
  expect(sshLog(home).channels).toHaveLength(3)
})

for (const removed of [true, false]) {
  test(`failed attach ${removed ? 'exec' : 'marker'} never runs another command or publishes a token`, async ({ launchOrx }) => {
    test.setTimeout(30_000)
    const orx = await launchOrx()
    const home = orx.addRemote('final', removed ? {} : { script: '[ "$2" = attach ] && exit 7' })
    faults(home, { sentinel: true, ...(removed ? { before: { match: '^X ', run: 'rm "$HOME/.cargo/bin/orx"' } } : {}) })
    const session = await orx.connect('final')
    expect((await session.wait('disconnected')).error).toBe('SSH closed before the remote dashboard became ready.')
    expect(existsSync(path.join(home, 'sentinel'))).toBe(false)
    expect(existsSync(binary(home))).toBe(!removed)
    const files = [path.join(home, 'ssh.log'), orx.log, path.join(orx.data, 'remote-sessions', `${session.id}.json`), path.join(orx.data, 'store.db'), path.join(orx.data, 'store.db-wal')]
    for (const file of files.filter(existsSync)) {
      expect(readFileSync(file, 'latin1')).not.toMatch(/(?:[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}){2}/)
    }
    expect(existsSync(path.join(home, 'tunnel.pid'))).toBe(false)
  })
}

test('two refused forwards retry with fresh ports and one prepare', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('bind')
  writeFileSync(path.join(home, 'refuse-forwards'), '2')
  await (await orx.connect('bind')).wait('connected')
  const { channels, records } = sshLog(home)
  expect(channels).toHaveLength(4)
  expect(new Set(channels.slice(1).map((c) => c.forward)).size).toBe(3)
  expect(records.filter((r) => r === 'Q')).toHaveLength(1)
  expect(records.filter((r) => r.startsWith('X '))).toHaveLength(1)
})

test('a truncated ensure on the forwarded channel never attaches or leaves a listener', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('cut-forward')
  faults(home, { cut: { at: '<N>F', exit: 0 }, forwardOnly: true })
  const session = await orx.connect('cut-forward')
  expect((await session.wait('disconnected')).error).toContain("Couldn't read the reply")
  expect(sshLog(home).channels[1].forward).toBeTruthy()
  expect(sshLog(home).records.at(-1)).toContain('ensure --expected-instance')
  expect(existsSync(path.join(home, 'tunnel.pid'))).toBe(false)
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
    const setup = session.post('install', installPaths!)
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
  const { project: { id } } = await project.json()
  const chat = await page.request.post(`${api}/chat/sessions`, { headers, data: { projectId: id } })
  const { session: { id: chatId } } = await chat.json()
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
  const stopped = page.waitForResponse((response) => response.url().endsWith('/_orx/stop-host') && response.request().method() === 'POST')
  await dialog.getByRole('button', { name: 'Disconnect', exact: true }).click()
  expect((await stopped).status()).toBe(202)
  expect((await session.wait('disconnected')).canStartNewHost).toBe(true)
  await expect.poll(host).toBe(1)
  const { channels, records } = sshLog(home)
  expect(channels).toHaveLength(4)
  expect(records.filter((line) => line.includes('remote-host stop'))).toHaveLength(1)
})
