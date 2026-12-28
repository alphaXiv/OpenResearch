import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { changed, formats, releaseBinary, written } from '../compat.ts'
import { installScript } from '../src/fake-command.ts'
import { startOpenResearch } from '../src/fake-openresearch.ts'
import type { Orx } from '../src/orx.ts'
import { send, test as base } from '../src/test.ts'
import {
  alive, BUILT, expect, hasFile, huggingFace, killSupervisor, kubernetes, type Place, prepareLaunches, ray, readJson, releaseEnv, type Run,
  slurm, slurmCluster, sshContainer, sshHost, thisBuild, thisComputer, tinker, vercel, writeJson,
} from '../src/upgrade.ts'

const FAKE_MODAL = path.join(import.meta.dirname, '../src/fake-modal')

type Launch = Awaited<ReturnType<typeof prepareLaunches>>
type Older = { orx: Orx; launch: Launch; upgrade: (meanwhile?: () => Promise<unknown>) => Promise<void> }

const test = base.extend<{ startOlder: (binary: string, place: Place) => Promise<Older> }>({
  startOlder: async ({ page, runs, launchOrx }, use) => {
    const closing: (() => Promise<unknown>)[] = []
    await use(async (binary, place) => {
      const service = await place.start?.()
      if (service?.close) closing.push(service.close)
      const orx = await launchOrx({ binary, env: { ...releaseEnv, ...service?.env }, seed: service?.seed })
      const launch = await prepareLaunches(page, orx, runs, place)
      return { orx, launch, upgrade: (meanwhile) => orx.restart('SIGTERM', { ...thisBuild, meanwhile }) }
    })
    for (const close of closing) await close()
  },
})

const leftovers: number[] = []
test.afterEach(() => {
  for (const pid of leftovers.splice(0).filter(alive)) process.kill(pid)
})

test.describe.configure({ timeout: 120_000 })
test.skip(process.platform === 'win32', 'runs detach differently on Windows')

const linux = process.platform === 'linux'
const placesWithRunDirs = [sshHost, slurmCluster, thisComputer, tinker, ...(linux ? [sshContainer] : [])]
const hostedServices = [huggingFace, kubernetes, ray, vercel]

const loss = (step: number, value: number) => ({ orx: { step, m: { loss: value } } })
const lossLine = (step: number, value: number) => `::orx:: ${JSON.stringify({ step, m: { loss: value } })}\n`

async function storesRunsAsRecorded(run: Run, place: string) {
  const shape = await run.shape()
  expect(shape, changed(place, shape)).toEqual(written.shape![place])
}

for (const { release, shape: recorded } of formats) {
  if (!release || !recorded) continue
  const { version } = release
  const RELEASED = releaseBinary(version)
  const lastRelease = { binary: RELEASED, env: releaseEnv }
  const olderStoredRunsAsRecorded = async (run: Run, place: string) =>
    expect(await run.shape(), `e2e/older_supported_formats.json does not say what ${version} writes on ${place}`).toEqual(recorded[place])

  for (const place of [...placesWithRunDirs, ...hostedServices]) {
    test(`a run ${version} left on ${place.name} finishes under this build, and another one stops`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const finishing = await launch('Finishing', [loss(1, 0.5), { hold: 'finish' }, loss(2, 0.25)])
      const stopping = await launch('Stopping', [{ hold: 'stop' }])
      await runs.reached('finish')
      await runs.reached('stop')
      const payload = await stopping.pid()

      await upgrade()

      await test.step('the first run finishes with its whole log and chart', async () => {
        runs.release('finish')
        await finishing.ends('done', 0)
        await finishing.logs(lossLine(1, 0.5) + lossLine(2, 0.25))
        await finishing.charts([[1, 0.5], [2, 0.25]])
      })
      await test.step('cancelling the second run ends its process', async () => {
        await stopping.cancel()
        await stopping.ends('cancelled', place.codeWhenCancelled)
        expect(alive(payload)).toBe(false)
      })
    })
  }

  for (const place of placesWithRunDirs) {
    test(`run files on ${place.name} are what older_supported_formats.json says`, async ({ startOlder }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const before = await launch('From the older build', [{ log: 'before' }])
      await before.ends('done', 0)
      await olderStoredRunsAsRecorded(before, place.name)

      await upgrade()

      const after = await launch('From this build', [{ log: 'after' }])
      await after.ends('done', 0)
      await after.logs('after\n')
      await storesRunsAsRecorded(after, place.name)
    })
  }

  for (const place of hostedServices) {
    test(`the handle of a run on ${place.name} is what older_supported_formats.json says`, async ({ startOlder }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const before = await launch('From the older build', 'true')
      await before.hasHandle()
      await olderStoredRunsAsRecorded(before, place.name)

      await upgrade()

      const after = await launch('From this build', 'true')
      await after.hasHandle()
      await storesRunsAsRecorded(after, place.name)
    })
  }

  for (const place of [sshHost, slurmCluster, thisComputer]) {
    test(`a run ${version} left on ${place.name} that ended while orx was closed keeps its exit code and log`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const run = await launch('Ended while closed', [{ hold: 'closed' }, { log: 'nobody watching' }, { exit: 3 }])
      await runs.reached('closed')

      await upgrade(async () => {
        runs.release('closed')
        await hasFile(run, 'exit.json')
      })

      await run.ends('failed', 3)
      await run.logs('nobody watching\n')
    })

    test(`the output ${version} kept from ${place.name} outlives the run’s own files`, async ({ startOlder }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const run = await launch('Finished', [loss(1, 0.5), { log: 'before the upgrade' }])
      await run.ends('done', 0)

      await upgrade(async () => rmSync(run.dir, { recursive: true, force: true }))

      await run.logs(`${lossLine(1, 0.5)}before the upgrade\n`)
      await run.charts([[1, 0.5]])
    })
  }

  for (const place of [sshHost, slurmCluster, ...(linux ? [sshContainer] : [])]) {
    test(`this build removes the files of a ${version} run from ${place.name} once three newer runs exist`, async ({ startOlder }) => {
      const { orx, launch, upgrade } = await startOlder(RELEASED, place)
      const old = await launch('Old', [{ log: 'old' }])
      await old.ends('done', 0)
      const files = place.filesOnHost!(orx, old.id)
      await upgrade()
      expect(files.filter(existsSync)).toEqual(files)

      for (const title of ['Newer', 'Newer still', 'Newest']) await launch(title, 'true')

      await expect.poll(() => files.filter(existsSync)).toEqual([])
    })
  }

  for (const place of linux ? [sshHost, thisComputer] : []) {
    test(`a ${version} run on ${place.name} whose supervisor and processes died is reported lost`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const run = await launch('Killed', [{ hold: 'killed' }])
      await runs.reached('killed')
      await upgrade(async () => killSupervisor(run))
      await run.ends('lost')
    })

    test(`a ${version} run on ${place.name} is reported lost after a reboot, and nothing is signalled`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const run = await launch('Rebooted', [{ hold: 'rebooted' }])
      await runs.reached('rebooted')
      const nowSomeoneElses = await run.pid()

      await upgrade(async () => writeJson(run, 'wrapper.json', { ...readJson(run, 'wrapper.json'), boot_id: 'the boot before this one' }))

      await run.ends('lost')
      expect(alive(nowSomeoneElses)).toBe(true)
    })
  }

  if (linux) {
    const leaveProcessBehind = async (launch: Launch) => {
      const run = await launch('Leftover', 'sleep 3600 & echo "pid $!"')
      await run.ends('done', 0)
      const leftover = await run.pid()
      leftovers.push(leftover)
      return { run, leftover }
    }

    test(`this build cleans up a process that a ${version} run left on an SSH host`, async ({ startOlder }) => {
      const { launch, upgrade } = await startOlder(RELEASED, sshHost)
      const { run, leftover } = await leaveProcessBehind(launch)
      await upgrade()
      expect(alive(leftover)).toBe(true)
      expect(await run.cleanUp()).toBe('accepted')
      await expect.poll(() => alive(leftover)).toBe(false)
    })

    test(`this build cleans up a process that a ${version} run left on this computer, once`, async ({ startOlder }) => {
      const { launch, upgrade } = await startOlder(RELEASED, thisComputer)
      const { run, leftover } = await leaveProcessBehind(launch)
      await upgrade()
      expect(alive(leftover)).toBe(true)
      expect(await run.cleanUp()).toBe('accepted')
      await expect.poll(() => alive(leftover)).toBe(false)
      await hasFile(run, 'cleanup.json')
      expect(await run.cleanUp()).toBe('nothing_lingering')
    })

    test(`this build starts a run that ${version} had only handed to an SSH host`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, sshHost)
      const run = await launch('Accepted', [{ hold: 'accepted' }, { log: 'started again' }])
      await runs.reached('accepted')

      await upgrade(async () => {
        killSupervisor(run)
        const handedOver = ['launch.json', 'source.tar']
        for (const name of readdirSync(run.dir)) if (!handedOver.includes(name)) rmSync(path.join(run.dir, name), { recursive: true })
      })

      runs.release('accepted')
      await run.ends('done', 0)
      await run.logs('started again\n')
    })
  }

  test(`a ${version} job still waiting in the Slurm queue starts under this build, and another one is withdrawn`, async ({ startOlder }) => {
    const { orx, launch, upgrade } = await startOlder(RELEASED, slurmCluster)
    slurm(orx, 'next', 'PENDING')
    const queued = await launch('Queued', [{ log: 'waited its turn' }])
    const withdrawn = await launch('Withdrawn', 'true')

    await upgrade()

    await withdrawn.cancel()
    await withdrawn.ends('cancelled')
    expect(slurm(orx, 'state', withdrawn.id)).toBe('CANCELLED')
    slurm(orx, 'start')
    await queued.ends('done', 0)
    await queued.logs('waited its turn\n')
  })

  test(`a ${version} job whose Slurm node failed is reported failed once its grace period is over`, async ({ startOlder }) => {
    const { orx, launch, upgrade } = await startOlder(RELEASED, slurmCluster)
    slurm(orx, 'next', 'NODE_FAIL')
    const run = await launch('Evicted', 'true')
    await hasFile(run, 'slurm-terminal.json')

    await upgrade(async () => {
      const evidence = readJson(run, 'slurm-terminal.json')
      evidence.since.secs_since_epoch -= 600
      writeJson(run, 'slurm-terminal.json', evidence)
    })

    await run.ends('failed')
  })

  test(`a run ${version} left on a rented box finishes, and its lease is released`, async ({ page, runs, launchOrx }) => {
    const api = await startOpenResearch('rented-box')
    try {
      const orx = await launchOrx({
        ...lastRelease,
        seed(root) {
          installScript(path.join(root, 'remotes', 'bin', 'uv'), 'exit 0')
          const config = path.join(root, 'home', '.config', 'openresearch')
          mkdirSync(config, { recursive: true })
          writeFileSync(path.join(config, 'credentials.json'), JSON.stringify({ apiUrl: api.url, token: 'e2e' }))
        },
      })
      const launch = await prepareLaunches(page, orx, runs, { where: ['--backend', 'openresearch', '--flavor', 'cpu5c'] })
      const finishing = await launch('Finishing', [{ log: 'before' }, { hold: 'rented finish' }, { log: 'after' }])
      const stopped = await launch('Stopped', [{ hold: 'rented stop' }])
      await Promise.all(['rented finish', 'rented stop'].map((name) => runs.reached(name)))
      await olderStoredRunsAsRecorded(finishing, 'a rented box')
      await orx.restart('SIGTERM', thisBuild)

      runs.release('rented finish')
      await finishing.ends('done', 0)
      await finishing.logs('before\nafter\n')
      const released = (sandbox: string) => api.leases.filter((lease) => lease.sandbox === sandbox && lease.operation === 'release')
      await expect.poll(() => released('box-1').map(({ agent }) => agent), 'the box itself hears that its output was kept').toContain('orx-host')
      await stopped.cancel()
      await stopped.ends('cancelled')
      await expect.poll(() => released('box-2').length).toBeGreaterThan(0)
      const next = await launch('Launched by this build', [{ log: 'still works' }])
      await next.ends('done', 0)
      await storesRunsAsRecorded(next, 'a rented box')
      for (const { sandbox, token, body } of api.leases) expect({ token, body }).toEqual({ token: `Bearer lease-${sandbox}`, body: '{}' })
    } finally {
      await api.close()
    }
  })

  test(`runs ${version} left on Modal are followed and stopped by the sandbox they started in`, async ({ page, runs, launchOrx }) => {
    const orx = await launchOrx({
      ...lastRelease,
      env: { ...releaseEnv, ORX_MODAL_PYTHON: 'fake-modal-python', MODAL_TOKEN_ID: 'ak-e2e', MODAL_TOKEN_SECRET: 'as-e2e' },
      seed(root) {
        const sandboxes = path.join(root, 'sandboxes')
        mkdirSync(sandboxes)
        installScript(path.join(root, 'bin', 'fake-modal-python'), `export FAKE_MODAL_SANDBOXES='${sandboxes}' PYTHONPATH='${FAKE_MODAL}' PYTHONDONTWRITEBYTECODE=1\nexec python3 "$@"`)
      },
    })
    const sandbox = (id: string) => path.join(orx.root, 'sandboxes', id)
    const launch = await prepareLaunches(page, orx, runs, { where: ['--backend', 'modal', '--flavor', 'cpu'] })
    const finishing = await launch('Finishing', 'true')
    await finishing.hasJob('sb-1')
    const stopped = await launch('Stopped', 'true')
    await stopped.hasJob('sb-2')
    await olderStoredRunsAsRecorded(finishing, 'Modal')
    await orx.restart('SIGTERM', { ...thisBuild, meanwhile: async () => writeFileSync(sandbox('sb-1'), 'finished') })

    await finishing.ends('done', 0)
    await finishing.logs('hello\n')
    await stopped.cancel()
    await stopped.ends('cancelled', 137)
    expect(readFileSync(sandbox('sb-2'), 'utf8')).toBe('terminated')
    const next = await launch('Launched by this build', 'true')
    await next.hasJob('sb-3')
    await storesRunsAsRecorded(next, 'Modal')
  })

  test(`this build and ${version} find each other’s server and share SSH connections`, async ({ page, launchOrx }) => {
    const registry = { 'gpu-box:e2e': { host: 'gpu-box', native_id: 'e2e', socket_name: 'e2e-socket', queries: [{ args: ['gpu-box'], output: 'hostname gpu-box' }] } }
    const orx = await launchOrx({
      ...lastRelease,
      seed(root) {
        mkdirSync(path.join(root, 'home', '.ssh'))
        writeFileSync(path.join(root, 'home', '.ssh', 'openresearch_connections.json'), JSON.stringify(registry))
      },
    })
    const shared = (name: string) => path.join(orx.root, 'home', '.ssh', name)
    await orx.onboard()
    const project = await orx.createProject('Shared')
    const runtime = `/tmp/orx-${process.getuid!()}`
    const published = () => readdirSync(runtime).filter((name) => name.endsWith('.server.json')).filter((name) => {
      try {
        const { pid, port } = JSON.parse(readFileSync(path.join(runtime, name), 'utf8'))
        return pid === orx.pid() && port === Number(new URL(orx.url).port)
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ENOENT') return false
        throw error
      }
    }).length
    const reaches = async (executable: string) => {
      const answer = await orx.cli(['project', 'view', project.id], executable).catch(({ stderr }: { stderr: string }) => stderr)
      expect(answer).toMatch(/^Shared \(local\)|they must match/m)
      expect(published()).toBe(1)
    }
    await reaches(BUILT)
    await expect.poll(() => existsSync(shared('openresearch_config'))).toBe(true)
    await orx.restart('SIGTERM', { ...thisBuild, meanwhile: async () => rmSync(shared('openresearch_config')) })
    await reaches(RELEASED)
    const older = await page.request.get(`${orx.url}/api/v2/runs`)
    expect([older.status(), (await older.json()).error]).toEqual([409, expect.stringContaining('orx update')])
    await expect.poll(() => existsSync(shared('openresearch_config'))).toBe(true)
    expect(readFileSync(shared('openresearch_config'), 'utf8')).toMatch(/^Match final originalhost "?gpu-box"? exec ".*openresearch_match .* %C '%n'"$/m)
    expect(JSON.parse(readFileSync(shared('openresearch_connections.json'), 'utf8'))).toEqual(registry)
  })

  test(`${version} still runs on an SSH host this build already used`, async ({ page, runs, launchOrx }) => {
    const newer = await launchOrx(thisBuild)
    const env = { ...releaseEnv, ORX_E2E_REMOTES: path.join(newer.root, 'remotes') }
    const older = await launchOrx({ ...lastRelease, env })
    const first = await (await prepareLaunches(page, newer, runs, sshHost))('From this build', [{ hold: 'newer run' }, { log: 'newer' }])
    await runs.reached('newer run')
    const second = await (await prepareLaunches(page, older, runs, sshHost))('From the older build', [{ log: 'older' }])
    await second.ends('done', 0)
    await second.logs('older\n')
    runs.release('newer run')
    await first.ends('done', 0)
    await first.logs('newer\n')
    await older.stop()
  })

  test(`a chat waiting for a run ${version} started hears from this build how it ended`, async ({ page, agent, runs, launchOrx }) => {
    const orx = await launchOrx(lastRelease)
    await orx.onboard()
    const project = await orx.createProject('upgrade')
    agent.script('Start the long run.', [{ run: [
      'set -e',
      `id=$(orx create-experiment ${project.id} --title Awaited --run-command '${runs.script([{ hold: 'awaited' }])}' | sed -n 's/^ *id: *//p')`,
      'orx exp run "$id" --backend local',
      'orx exp wake "$id"',
    ].join('\n') }, { say: 'It is running.' }])
    await project.open(page)
    await send(page, 'Start the long run.')
    await expect(page.getByText('It is running.', { exact: true })).toBeVisible()
    await runs.reached('awaited')
    await orx.restart('SIGTERM', thisBuild)
    await page.reload()
    agent.script('finished with status **done**', [{ say: 'The awaited run is done.' }])
    runs.release('awaited')
    await expect(page.getByText('The awaited run is done.', { exact: true })).toBeVisible()
  })
}
