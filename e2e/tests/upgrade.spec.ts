import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { changed, formats, releaseBinary, written } from '../compat.ts'
import type { Orx } from '../src/orx.ts'
import { anything, checked, number, object, parse, present } from '../src/shape.ts'
import { send, test as base } from '../src/test.ts'
import {
  alive, BUILT, expect, hasFile, huggingFace, killSupervisor, kubernetes, modal, modalGpu, type Place, prepareLaunches, ray, readJson, releaseEnv,
  rentedBox, type Run, type Service, slurm, slurmCluster, sshContainer, sshHost, thisBuild, thisComputer, tinker, vercel, writeJson,
} from '../src/upgrade.ts'

type Launch = Awaited<ReturnType<typeof prepareLaunches>>
type Older = Pick<Service, 'leases'> & { orx: Orx; launch: Launch; upgrade: (meanwhile?: () => unknown) => Promise<void> }

const test = base.extend<{ startOlder: (binary: string, place: Place) => Promise<Older> }>({
  startOlder: async ({ page, runs, launchOrx }, provide) => {
    const closing: (() => Promise<unknown>)[] = []
    await provide(async (binary, place) => {
      const service = await place.start?.()
      if (service?.close) closing.push(service.close)
      const orx = await launchOrx({ binary, env: { ...releaseEnv, ...service?.env }, seed: service?.seed })
      const launch = await prepareLaunches(page, orx, runs, place)
      return { leases: service?.leases, orx, launch, upgrade: (meanwhile) => orx.restart('SIGTERM', { ...thisBuild, meanwhile }) }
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
const placesWithRunDirs = [sshHost, slurmCluster, thisComputer, tinker, rentedBox, ...(linux ? [sshContainer] : [])]
const hostedServices = [huggingFace, kubernetes, ray, modal, modalGpu, vercel]

const loss = (step: number, value: number) => ({ orx: { step, m: { loss: value } } })
const lossLine = (step: number, value: number) => `::orx:: ${JSON.stringify({ step, m: { loss: value } })}\n`

async function storesRunsAsRecorded(run: Run, place: string) {
  await expect.poll(run.shape).toEqual(present(written.shape, 'recorded shapes')[place]).catch(async (cause) => {
    throw new Error(changed(place, await run.shape()), { cause })
  })
}

function serverRecordsOf(orx: Orx) {
  const runtime = `/tmp/orx-${present(process.getuid?.(), 'a user id')}`
  return readdirSync(runtime).filter((name) => name.endsWith('.server.json')).filter((name) => {
    try {
      const { pid, port } = parse(object({ pid: anything, port: anything }), readFileSync(path.join(runtime, name), 'utf8'))
      return pid === orx.pid() && port === Number(new URL(orx.url).port)
    } catch (error) {
      if (error instanceof Error && 'code' in error && error.code === 'ENOENT') return false
      throw error
    }
  })
}

test('a 0.2.x command is told to update', async ({ page, orx }) => {
  const answer = await page.request.get(`${orx.url}/api/v2/runs`)
  expect([answer.status(), checked(object({ error: anything }), await answer.json()).error]).toEqual([409, expect.stringContaining('orx update')])
})

for (const { release, shape } of formats) {
  if (!release || !shape) continue
  const { version } = release
  const RELEASED = releaseBinary(version)
  const lastRelease = { binary: RELEASED, env: releaseEnv }

  for (const place of [...placesWithRunDirs, ...hostedServices]) {
    test(`a run ${version} left on ${place.name} finishes under this build, another one stops, and a new one is stored as recorded`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const finishing = await launch('Finishing', [loss(1, 0.5), { hold: 'finish' }, loss(2, 0.25)])
      const stopping = await launch('Stopping', [{ hold: 'stop' }])
      await runs.reached('finish')
      await runs.reached('stop')

      await upgrade()
      const payload = await stopping.pid()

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
      await test.step('a new run is stored as older_supported_formats.json says', async () => {
        const after = await launch('From this build', 'echo after')
        await after.ends('done', 0)
        await after.logs('after\n')
        await storesRunsAsRecorded(after, place.name)
      })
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

      await upgrade(() => rmSync(run.dir, { recursive: true, force: true }))

      await run.logs(`${lossLine(1, 0.5)}before the upgrade\n`)
      await run.charts([[1, 0.5]])
    })
  }

  for (const place of [sshHost, slurmCluster, ...(linux ? [sshContainer] : [])]) {
    test(`this build keeps the files of a ${version} run on ${place.name}, and deletes only the source of its own`, async ({ startOlder, runs }) => {
      const { orx, launch, upgrade } = await startOlder(RELEASED, place)
      const filesOf = (run: Run) => present(place.filesOnHost, 'files on the host')(orx, run.id)
      const inside = (run: Run, name: string) => filesOf(run).map((file) => path.join(file, name)).filter(existsSync)
      const old = await launch('Old', [{ hold: 'old' }])
      await runs.reached('old')
      const oldSource = inside(old, 'repo')
      expect(oldSource).not.toEqual([])
      await upgrade()
      runs.release('old')
      await old.ends('done', 0)

      const own = await launch('Own', 'echo weights > "$ORX_OUTPUT_DIR/model.pt"')
      await own.ends('done', 0)
      await expect.poll(() => inside(own, 'repo')).toEqual([])

      expect(inside(own, 'outputs/model.pt')).toHaveLength(1)
      expect([...filesOf(own), ...filesOf(old), ...oldSource].filter((file) => !existsSync(file))).toEqual([])
    })
  }

  for (const place of linux ? [sshHost, thisComputer] : []) {
    test(`a ${version} run on ${place.name} whose supervisor and processes died is reported lost`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const run = await launch('Killed', [{ hold: 'killed' }])
      await runs.reached('killed')
      await upgrade(() => killSupervisor(run))
      await run.ends('lost')
    })

    test(`a ${version} run on ${place.name} is reported lost after a reboot, and nothing is signalled`, async ({ startOlder, runs }) => {
      const { launch, upgrade } = await startOlder(RELEASED, place)
      const run = await launch('Rebooted', [{ hold: 'rebooted' }])
      await runs.reached('rebooted')
      const nowSomeoneElses = await run.pid()

      await upgrade(() => writeJson(run, 'wrapper.json', { ...readJson(object({}), run, 'wrapper.json'), boot_id: 'the boot before this one' }))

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
  }

  test(`this build starts a run that ${version} had only handed to an SSH host`, async ({ startOlder, runs }) => {
    const { launch, upgrade } = await startOlder(RELEASED, sshHost)
    const run = await launch('Accepted', [{ hold: 'accepted' }, { log: 'started again' }])
    await runs.reached('accepted')

    await upgrade(() => {
      killSupervisor(run)
      const handedOver = ['launch.json', 'source.tar']
      for (const name of readdirSync(run.dir)) if (!handedOver.includes(name)) rmSync(path.join(run.dir, name), { recursive: true })
    })

    runs.release('accepted')
    await run.ends('done', 0)
    await run.logs('started again\n')
  })

  test(`a ${version} job still waiting in the Slurm queue starts under this build, and another one is withdrawn`, async ({ startOlder }) => {
    const { orx, launch, upgrade } = await startOlder(RELEASED, slurmCluster)
    slurm(orx, 'hold')
    const queued = await launch('Queued', [{ log: 'waited its turn' }])
    const withdrawn = await launch('Withdrawn', 'true')

    await upgrade()

    await withdrawn.cancel()
    await withdrawn.ends('cancelled')
    expect(slurm(orx, 'state', withdrawn.id)).toBe('CANCELLED')
    slurm(orx, 'release')
    await queued.ends('done', 0)
    await queued.logs('waited its turn\n')
  })

  test(`a ${version} job whose Slurm node failed is reported failed once its grace period is over`, async ({ startOlder, runs }) => {
    const { orx, launch, upgrade } = await startOlder(RELEASED, slurmCluster)
    const run = await launch('Evicted', [{ hold: 'evicted' }])
    await runs.reached('evicted')
    slurm(orx, 'fail', run.id)
    await launch('Makes orx ask Slurm again', 'true')
    await hasFile(run, 'slurm-terminal.json')

    await upgrade(() => {
      const evidence = readJson(object({ since: object({ secs_since_epoch: number }) }), run, 'slurm-terminal.json')
      evidence.since.secs_since_epoch -= 600
      writeJson(run, 'slurm-terminal.json', evidence)
    })

    await run.ends('failed')
  })

  test(`this build releases the leases of the boxes ${version} rented`, async ({ startOlder, runs }) => {
    const { leases, launch, upgrade } = await startOlder(RELEASED, rentedBox)
    const finishing = await launch('Finishing', [{ hold: 'rented finish' }])
    const stopping = await launch('Stopping', [{ hold: 'rented stop' }])
    await runs.reached('rented finish')
    await runs.reached('rented stop')
    const releasedBy = (sandbox: string) => present(leases, 'leases').filter((lease) => lease.sandbox === sandbox && lease.operation === 'release').map(({ agent }) => agent)

    await upgrade()

    runs.release('rented finish')
    await finishing.ends('done', 0)
    await expect.poll(() => releasedBy('box-1'), 'the box itself hears that its output was kept').toContain('orx-host')
    await stopping.cancel()
    await stopping.ends('cancelled')
    await expect.poll(() => releasedBy('box-2').length).toBeGreaterThan(0)
    for (const { sandbox, token, body } of present(leases, 'leases')) expect({ token, body }).toEqual({ token: `Bearer lease-${sandbox}`, body: '{}' })
  })

  test(`this build and ${version} find each other’s server`, async ({ launchOrx }) => {
    const orx = await launchOrx(lastRelease)
    await orx.onboard()
    const project = await orx.createProject('Shared')
    const reachesTheOnlyServer = async (executable: string) => {
      const answer = await orx.cli(['project', 'view', project.id], executable).catch(({ stderr }: { stderr: string }) => stderr)
      expect(answer).toMatch(/^Shared \(local\)|they must match/m)
      expect(serverRecordsOf(orx)).toHaveLength(1)
    }
    await reachesTheOnlyServer(BUILT)
    await orx.restart('SIGTERM', thisBuild)
    await reachesTheOnlyServer(RELEASED)
  })

  test(`this build shares the SSH connections ${version} recorded`, async ({ launchOrx }) => {
    const connections = { 'gpu-box:e2e': { host: 'gpu-box', native_id: 'e2e', socket_name: 'e2e-socket', queries: [{ args: ['gpu-box'], output: 'hostname gpu-box' }] } }
    const orx = await launchOrx({
      ...lastRelease,
      seed(root) {
        mkdirSync(path.join(root, 'home', '.ssh'))
        writeFileSync(path.join(root, 'home', '.ssh', 'openresearch_connections.json'), JSON.stringify(connections))
      },
    })
    const inSshDir = (name: string) => path.join(orx.root, 'home', '.ssh', name)
    const configWritten = () => expect.poll(() => existsSync(inSshDir('openresearch_config'))).toBe(true)
    await configWritten()

    await orx.restart('SIGTERM', { ...thisBuild, meanwhile: () => rmSync(inSshDir('openresearch_config')) })

    await configWritten()
    expect(readFileSync(inSshDir('openresearch_config'), 'utf8')).toMatch(/^Match final originalhost "?gpu-box"? exec ".*openresearch_match .* %C '%n'"$/m)
    expect(JSON.parse(readFileSync(inSshDir('openresearch_connections.json'), 'utf8'))).toEqual(connections)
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
