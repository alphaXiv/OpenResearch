import { execFileSync, spawnSync } from 'node:child_process'
import { once } from 'node:events'
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:https'
import type { AddressInfo } from 'node:net'
import path from 'node:path'
import { sshLog } from '../src/orx.ts'
import { expect, test } from '../src/test.ts'

test.skip(process.platform === 'win32', 'a persistent remote host needs a Unix socket')

const older = { version: '0.1.0', build: '0.1.0', protocol: 9 }
const binary = (home: string) => path.join(home, '.cargo/bin/orx')
const records = (home: string, pattern: RegExp) => sshLog(home).records.filter((line) => pattern.test(line))
const installs = (home: string) => records(home, /curl --proto/)
const calls = (home: string) => readFileSync(path.join(home, 'calls'), 'utf8').trim().split('\n')
const faults = (home: string, fault: object) => writeFileSync(path.join(home, 'faults.json'), JSON.stringify(fault))
const shape = (home: string, link: object) => {
  writeFileSync(path.join(home, 'link.tmp'), JSON.stringify(link))
  renameSync(path.join(home, 'link.tmp'), path.join(home, 'tunnel-link.json'))
}

function startHost(home: string) {
  const tmp = path.join(home, 'tmp')
  mkdirSync(tmp, { recursive: true })
  execFileSync(binary(home), ['remote-host', 'ensure'], {
    env: { HOME: home, TMPDIR: tmp, PATH: '/usr/bin:/bin:/usr/sbin:/sbin', ORX_SKIP_DEMO_PREWARM: '1', ORX_TEST_SPEEDUP: '20' },
    cwd: home, stdio: 'pipe',
  })
}

function hosts(home: string) {
  return spawnSync('pgrep', ['-f', `${home}/.*up .*--remote-host`], { encoding: 'utf8' }).stdout.trim().split('\n').filter(Boolean)
}

for (const matched of [true, false]) {
  for (const newer of [true, false]) {
    test(`${matched ? 'matched' : 'manual'} update with a ${newer ? 'newer' : 'previous'} incompatible running host`, async ({ launchOrx }) => {
      test.setTimeout(60_000)
      const orx = await launchOrx()
      const home = orx.addRemote('disk', {
        legacy: true, reports: '90.0.0', protocol: 10,
        runningAs: newer ? { version: '99.0.0', build: '99.0.0', protocol: 11 } : older,
      })
      startHost(home)
      const session = await orx.connect('disk', matched)
      if (newer) {
        expect((await session.wait('needsLocalUpdate')).error).toContain('99.0.0')
        expect(records(home, /remote-host restart/)).toEqual([])
      } else {
        if (!matched) {
          await session.wait('needsUpdate')
          await session.post('update')
        }
        await session.wait('connected')
        expect(calls(home).filter((line) => line.startsWith('remote-host restart'))).toEqual([expect.stringMatching(/^remote-host restart --expected-instance [\w-]+$/)])
        expect(calls(home).filter((line) => /--channel|--require-dashboard-protocol/.test(line))).toEqual([])
        expect(hosts(home)).toHaveLength(1)
        expect(sshLog(home).channels.map((channel) => Boolean(channel.forward))).toEqual([false, false, true])
      }
      expect(installs(home)).toEqual([])
    })
  }
}

test('a newer incompatible installed binary is never overwritten', async ({ launchOrx }) => {
  test.setTimeout(30_000)
  const orx = await launchOrx()
  const home = orx.addRemote('future', { reports: '90.0.0', protocol: 11, runningAs: older })
  startHost(home)
  expect((await (await orx.connect('future', true)).wait('needsLocalUpdate')).error).toContain('90.0.0')
  expect(records(home, /remote-host restart|curl --proto/)).toEqual([])
})

test('a restart still reporting the old protocol leaves the host running and reports the fix', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('stuck', { runningAs: older, restartTakes: false })
  startHost(home)
  const session = await orx.connect('stuck', true)
  expect((await session.wait('disconnected')).error).toContain("didn't restart into the installed version")
  expect(records(home, /remote-host restart/)).toHaveLength(1)
  expect(hosts(home)).toHaveLength(1)
})

test('an automatic update that would stop work waits for the person to agree', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const refusal = "OpenResearch can't restart yet: an agent is working that a restart would stop."
  const home = orx.addRemote('busy', { runningAs: older, script: `case "$*" in
  *--stop-agents*) ;;
  'remote-host restart'*) echo "${refusal}" >&2; exit 1 ;;
esac` })
  startHost(home)
  const session = await orx.connect('busy', true)
  await expect.poll(async () => (await session.status()).error, { timeout: 15_000 }).toContain(refusal)
  expect((await session.status()).status).toBe('needsUpdate')
  expect(records(home, /remote-host restart/)).toHaveLength(1)
  await session.post('update', { stopAgents: true })
  await session.wait('connected')
  expect(records(home, /remote-host restart/)).toHaveLength(2)
  expect(hosts(home)).toHaveLength(1)
})

test('a host too slow to answer status right after its restart still connects', async ({ launchOrx }) => {
  test.setTimeout(60_000)
  const orx = await launchOrx()
  const home = orx.addRemote('slow', { runningAs: older, script: `if [ "$2" = status ] && [ -f "$HOME/restarted" ]; then
  echo 'The persistent OpenResearch host is not responding.' >&2
  exit 1
fi` })
  startHost(home)
  await (await orx.connect('slow', true)).wait('connected')
  expect(records(home, /remote-host restart/)).toHaveLength(1)
  expect(hosts(home)).toHaveLength(1)
})

for (const staged of [false, true]) {
  test(`desktop refuses the ${staged ? 'restart' : 'update'} pin and never falls back to an unpinned restart`, async ({ launchOrx }) => {
    test.setTimeout(40_000)
    const orx = await launchOrx()
    const home = orx.addRemote('desktop', {
      reports: '0.1.0', protocol: 9, runningAs: older, legacy: !staged,
      script: staged ? `if [ "$1" = update ]; then echo 'OpenResearch is ready. The running app installs it when it restarts.'; exit 0; fi
if [ "$2" = restart ]; then echo 'Usage: orx remote-host restart --require-dashboard-protocol' >&2; exit 2; fi
if [ "$2" = status ]; then "$real" "$@" | sed -E 's/"appliesStagedUpdates":false/"appliesStagedUpdates":true/;s/"dashboardProtocol":[0-9]+/"dashboardProtocol":9/;s/"version":"[^"]*"/"version":"0.1.0"/;s/"buildId":"[^"]*"/"buildId":"0.1.0"/'; exit; fi` : undefined,
    })
    startHost(home)
    const bundle = path.join(home, 'Applications/OpenResearch.app/Contents/MacOS')
    mkdirSync(bundle, { recursive: true })
    renameSync(binary(home), path.join(bundle, 'orx'))
    const session = await orx.connect('desktop', true)
    await session.wait('needsUpdate')
    await expect(session.post('update')).rejects.toThrow(staged ? 'cannot install it on restart' : 'too old to verify')
    const restarts = calls(home).filter((line) => line.includes('remote-host restart'))
    expect(restarts).toEqual(staged ? [expect.stringContaining('--require-dashboard-protocol 10')] : [])
    expect(calls(home).filter((line) => line.startsWith('update'))).toHaveLength(1)
  })
}

async function installer(dir: string, outcome: string) {
  mkdirSync(dir, { recursive: true })
  const key = path.join(dir, 'key.pem')
  const cert = path.join(dir, 'cert.pem')
  const config = path.join(dir, 'openssl.cnf')
  writeFileSync(config, '[req]\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\n[ext]\nsubjectAltName=IP:127.0.0.1\nbasicConstraints=CA:TRUE\n')
  execFileSync('openssl', ['req', '-x509', '-nodes', '-newkey', 'rsa:2048', '-days', '1', '-subj', '/CN=localhost', '-config', config, '-keyout', key, '-out', cert], { stdio: 'pipe' })
  const server = createServer({ key: readFileSync(key), cert: readFileSync(cert) }, (_, response) => {
    const script = 'echo run >> "$HOME/sentinel"\n'
    if (outcome === '404') response.writeHead(404).end()
    else if (outcome === 'empty') response.end()
    else if (outcome === 'cut') {
      response.writeHead(200, { 'Content-Length': 4096, connection: 'close' })
      response.write(script, () => response.destroy())
    } else if (outcome === 'fail') response.end(script + 'echo broken >&2; exit 3\n')
    else if (outcome === 'noop') response.end(script)
    else response.end(script + 'cp "$HOME/installer-source" "$CARGO_HOME/bin/new" && chmod 755 "$CARGO_HOME/bin/new" && mv -f "$CARGO_HOME/bin/new" "$CARGO_HOME/bin/orx"\n')
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  const url = `https://127.0.0.1:${(server.address() as AddressInfo).port}/install.sh`
  return {
    env: { ORX_TEST_REMOTE_INSTALLER: url },
    prepare(home: string) {
      copyFileSync(cert, path.join(home, 'ca.pem'))
      renameSync(binary(home), path.join(home, 'installer-source'))
    },
    close() {
      server.close()
      rmSync(dir, { recursive: true, force: true })
    },
  }
}

for (const [outcome, message] of Object.entries({
  tmp: "Couldn't create a temporary directory",
  '404': 'curl: (22)',
  cut: "couldn't download",
  empty: 'downloaded an empty installer',
  fail: '(exit 3): broken',
  noop: 'finished, but no working',
  success: '',
})) {
  test(`HTTPS installer ${outcome} reports the right step and removes the temporary directory`, async ({ launchOrx }, info) => {
    test.setTimeout(45_000)
    const fixture = await installer(info.outputPath('https'), outcome)
    try {
      const orx = await launchOrx({ env: fixture.env })
      const home = orx.addRemote('install')
      fixture.prepare(home)
      const temp = path.join(home, 'install-tmp')
      mkdirSync(temp)
      if (outcome === 'tmp') writeFileSync(path.join(temp, 'file'), '')
      writeFileSync(path.join(home, '.profile'), `export TMPDIR='${temp}${outcome === 'tmp' ? '/file' : ''}'\n`)
      faults(home, { trace: true })
      const session = await orx.connect('install')
      const { installPaths } = await session.wait('needsInstall')
      const result = session.post('install', installPaths!)
      if (message) {
        await expect(result).rejects.toThrow(message)
        const { error } = await session.wait('disconnected')
        expect(error).not.toMatch(/[0-9a-f]{32}/)
        expect(existsSync(binary(home))).toBe(false)
      } else {
        await result
        await session.wait('connected')
        expect(existsSync(binary(home))).toBe(true)
      }
      expect(readdirSync(temp)).toEqual(outcome === 'tmp' ? ['file'] : [])
      expect(existsSync(path.join(home, 'sentinel'))).toBe(['fail', 'noop', 'success'].includes(outcome))
      expect(installs(home)).toHaveLength(1)
    } finally {
      fixture.close()
    }
  })
}


for (const mode of ['hold', 'refuse', 'manual']) {
  test(`legacy peer and first authenticated health (${mode})`, async ({ launchOrx, agent }, info) => {
    test.setTimeout(75_000)
    const fixture = await installer(info.outputPath('https'), 'success')
    try {
      const orx = await launchOrx({ env: fixture.env })
      const { version } = await (await fetch(`${orx.url}/api/health`)).json()
      const home = orx.addRemote('legacy', {
        legacy: true, reports: '0.1.0', protocol: 10,
        runningAs: { version, build: '0.1.0', protocol: 10 },
      })
      const wrapper = path.join(home, 'wrapper')
      renameSync(binary(home), wrapper)
      copyFileSync(path.join(home, '.real/orx'), binary(home))
      fixture.prepare(home)
      renameSync(wrapper, binary(home))
      if (mode === 'hold') shape(home, { holdRequest: '/api/health' })
      if (mode === 'refuse') shape(home, { health: 'unhealthy' })
      const session = await orx.connect('legacy', mode !== 'manual')
      if (mode === 'refuse') {
        await expect.poll(async () => (await session.status()).error, { intervals: [25], timeout: 20_000 })
          .toBe("'legacy' did not report a healthy OpenResearch.")
        await expect.poll(() => sshLog(home).channels.length, { timeout: 30_000 }).toBeGreaterThanOrEqual(3)
        await session.post('disconnect')
        expect(installs(home)).toEqual([])
        return
      }
      if (mode === 'hold') {
        await agent.reached('/api/health')
        expect(installs(home)).toEqual([])
        expect((await session.status()).status).not.toBe('connected')
        shape(home, {})
        agent.release('/api/health')
      } else {
        expect((await session.wait('connected')).canUpdate).toBe(true)
        expect(readFileSync(path.join(home, 'rejected'), 'utf8').trim()).toBe('--no-telemetry version --identity')
        expect(calls(home).slice(0, 4)).toEqual(['--no-telemetry version --identity', '--version', '--no-telemetry version --build-id', '--no-telemetry version --dashboard-protocol'])
        await session.post('update')
      }
      await expect.poll(() => existsSync(path.join(home, 'sentinel')), { timeout: 25_000 }).toBe(true)
      await expect.poll(async () => (await session.status()).buildId, { timeout: 25_000 }).not.toBe('0.1.0')
      await session.wait('connected')
      expect(installs(home)).toHaveLength(1)
      expect(readFileSync(path.join(home, 'rejected'), 'utf8').trim().split('\n')).toEqual(['--no-telemetry version --identity', '--no-telemetry version --identity'])
    } finally {
      fixture.close()
    }
  })
}

test('a manual update racing reconnect performs only one install', async ({ launchOrx, agent }, info) => {
  test.setTimeout(60_000)
  const fixture = await installer(info.outputPath('https'), 'success')
  try {
    const orx = await launchOrx({ env: fixture.env })
    const home = orx.addRemote('race', { reports: '0.1.0', protocol: 9 })
    copyFileSync(path.join(home, '.real/orx'), path.join(home, 'installer-source'))
    copyFileSync(info.outputPath('https/cert.pem'), path.join(home, 'ca.pem'))
    faults(home, { hold: 'curl --proto' })
    const session = await orx.connect('race')
    await session.wait('needsUpdate')
    const update = session.post('update')
    await agent.reached('curl --proto')
    await session.post('reconnect')
    agent.release('curl --proto')
    await update
    await session.wait('connected')
    expect(installs(home)).toHaveLength(1)
    expect(readFileSync(path.join(home, 'sentinel'), 'utf8')).toBe('run\n')
  } finally {
    fixture.close()
  }
})

test('“Stop using” answers while an update of the machine is still going on', async ({ launchOrx, agent }, info) => {
  test.setTimeout(60_000)
  const fixture = await installer(info.outputPath('https'), 'success')
  try {
    const orx = await launchOrx({ env: fixture.env })
    const home = orx.addRemote('slow', { reports: '0.1.0', protocol: 10 })
    copyFileSync(path.join(home, '.real/orx'), path.join(home, 'installer-source'))
    copyFileSync(info.outputPath('https/cert.pem'), path.join(home, 'ca.pem'))
    faults(home, { prompt: 'Password:', keys: true, agent: { accepted: true }, hold: 'curl --proto' })
    const session = await orx.connect('slow')
    const { account } = (await session.wait('connected')).sshKey!
    const key = `/api/remote/sessions/${session.id}/ssh-key`
    await orx.api(key, { account })
    expect((await session.status()).sshKey).toMatchObject({ inUse: true })

    const update = session.post('update')
    await agent.reached('curl --proto')
    await orx.api(`${key}?${new URLSearchParams({ account, onlyIfNotInUse: 'false' })}`, undefined, 'DELETE')
    expect((await session.status()).sshKey).toMatchObject({ inUse: false })
    agent.release('curl --proto')
    await update
  } finally {
    fixture.close()
  }
})

for (const change of ['build', 'protocol']) {
  test(`a ${change} change during handoff rechecks before publishing the route`, async ({ launchOrx }) => {
    test.setTimeout(60_000)
    const orx = await launchOrx()
    const home = orx.addRemote('change', { script: change === 'build' ? `if [ "$2" = ensure ] && [ "$3" = --expected-instance ] && [ ! -f "$HOME/changed" ]; then
  touch "$HOME/changed"
  "$real" "$@" | sed -E 's/"buildId":"[^"]*"/"buildId":"canary-20261221.1"/'
  exit
fi` : 'true' })
    if (change === 'protocol') shape(home, { health: 'protocol' })
    const session = await orx.connect('change', true)
    await expect.poll(() => records(home, / -ilc /).length, { timeout: 25_000 }).toBeGreaterThanOrEqual(2)
    if (change === 'protocol') shape(home, {})
    await session.wait('connected')
    expect(installs(home)).toEqual([])
    expect(sshLog(home).channels.length).toBeGreaterThanOrEqual(4)
    if (change === 'build') expect(records(home, /^X /)).toHaveLength(1)
  })
}

for (const partial of [false, true]) {
  for (const action of ['ensure', 'restart', 'install']) {
    test(`lost ${action} reply (${partial ? 'partial F' : 'missing F'}) re-probes before repeating an effect`, async ({ launchOrx }, info) => {
      test.setTimeout(75_000)
      const fixture = action === 'install' ? await installer(info.outputPath('https'), 'success') : null
      try {
        const orx = await launchOrx({ env: fixture?.env })
        const home = orx.addRemote('lost', action === 'restart' ? { runningAs: older } : {})
        if (action === 'restart') startHost(home)
        fixture?.prepare(home)
        const match = action === 'install' ? 'curl --proto' : `remote-host ${action}`
        faults(home, { dropAfter: match, partial })
        const session = await orx.connect('lost', action === 'restart')
        if (action === 'install') {
          const { installPaths } = await session.wait('needsInstall')
          await expect(session.post('install', installPaths!)).rejects.toThrow('ssh lost failed (exit 255)')
        }
        expect((await session.wait('disconnected')).error).toContain('ssh lost failed (exit 255)')
        expect(existsSync(path.join(home, 'tunnel.pid'))).toBe(false)
        faults(home, {})
        await session.post('reconnect')
        await session.wait('connected')
        expect(hosts(home)).toHaveLength(1)
        expect(records(home, new RegExp(match)).filter((line) => action !== 'ensure' || !line.includes('--expected-instance'))).toHaveLength(1)
      } finally {
        fixture?.close()
      }
    })
  }
}
