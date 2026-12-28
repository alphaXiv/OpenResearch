import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { changed, formats, releaseBinary, shapeOf, written } from '../compat.ts'
import { startOpenResearch } from '../src/fake-openresearch.ts'
import type { Orx } from '../src/orx.ts'
import type { Runs, RunStep } from '../src/run.ts'
import { expect as baseExpect, send, test } from '../src/test.ts'

const expect = baseExpect.configure({ timeout: 30_000 })
const BUILT = process.env.ORX_E2E_BINARY!
const thisBuild = { binary: BUILT, env: { ORX_HOST_BIN_DIR: path.dirname(BUILT), ORX_TEST_SPEEDUP: '4' } }
const FAKE_MODAL = path.join(import.meta.dirname, '../src/fake-modal')
const FAKE_SLURM = path.join(import.meta.dirname, '../src/fake-slurm.ts')

const cleanups: (() => void)[] = []
test.afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup()
})

test.describe.configure({ timeout: 120_000 })
test.skip(process.platform === 'win32', 'runs detach differently on Windows')

const install = (file: string, script: string) => {
  mkdirSync(path.dirname(file), { recursive: true })
  writeFileSync(file, `#!/bin/sh\n${script}\n`, { mode: 0o755 })
}

async function launcher(page: Page, orx: Orx, runs: Runs, where: string[]) {
  await orx.onboard()
  const project = await orx.createProject('upgrade')
  const get = async (route: string) => {
    const response = await page.request.get(`${orx.url}/api/runs/${route}`)
    await expect(response).toBeOK()
    return response.json()
  }
  return async (title: string, work: RunStep[] | string, setup = '') => {
    const command = typeof work === 'string' ? work : runs.script(work)
    const created = await orx.cli(['create-experiment', project.id, '--title', title, '--run-command', `${setup}${command}`])
    const experiment = /id: *(\S+)/.exec(created)![1]
    const id = /Run (\S+) submitted/.exec(await orx.cli(['exp', 'run', experiment, ...where]))![1]
    return {
      id,
      experiment,
      shape: async (dir?: string) => shapeOf((await get(id)).run.backend.handle, dir),
      job: (job: string) => expect.poll(async () => (await get(id)).run.backend.jobId, title).toBe(job),
      ends: (status: string, exitCode?: number) => expect.poll(async () => {
        const { run } = await get(id)
        return { status: run.status, exitCode: run.exitCode }
      }, title).toEqual({ status, exitCode }),
      log: (text: string) => expect.poll(async () => Buffer.from((await get(`${id}/log?start=0&end=65536`)).data ?? '', 'base64').toString(), title).toBe(text),
      loss: (points: number[][]) => expect.poll(async () => (await get(`${id}/monitor`)).series.loss, title).toEqual(points),
    }
  }
}

type Run = Awaited<ReturnType<Awaited<ReturnType<typeof launcher>>>>

async function writesTheSame(run: Run, place: string, dir?: string) {
  const shape = await run.shape(dir)
  expect(shape, changed(place, shape)).toEqual(written.shape![place])
}

const loss = (step: number, value: number): RunStep => ({ orx: { step, m: { loss: value } } })
const logged = (step: number, value: number) => `::orx:: ${JSON.stringify({ step, m: { loss: value } })}\n`
const alive = (pid: number) => execFileSync('ps', ['-A', '-o', 'pid='], { encoding: 'utf8' }).split('\n').some((line) => Number(line) === pid)

for (const { release, shape: old } of formats) {
  if (!release || !old) continue
  const RELEASED = releaseBinary(release.version)
  const writes = async (run: Run, place: string, dir?: string) => expect(await run.shape(dir), `e2e/older_supported_formats.json does not say what ${release.version} writes on ${place}`).toEqual(old[place])
  const lastRelease = { binary: RELEASED, env: { ORX_TELEMETRY_ENV: 'e2e', ORX_NO_UPDATE_CHECK: '1' } }

  for (const { place, where, host } of [
    { place: 'an SSH host', where: ['--backend', 'ssh', '--host', 'gpu-box'], host: 'gpu-box' },
    { place: 'a Slurm cluster', where: ['--backend', 'slurm', '--host', 'cluster'], host: 'cluster' },
    { place: 'this computer', where: ['--backend', 'local'], host: undefined },
  ]) {
    test(`runs ${release.version} left on ${place} finish, stop and clean up under this build`, async ({ page, runs, launchOrx }) => {
      const slurm = host === 'cluster'
      const orphans = process.platform === 'linux' && !slurm
      const orx = await launchOrx({
        ...lastRelease,
        seed(root) {
          for (const program of ['sbatch', 'squeue', 'scancel', 'sacct']) install(path.join(root, 'remotes', 'bin', program), `exec '${process.execPath}' '${FAKE_SLURM}' ${program} "$@"`)
        },
      })
      const engine = path.join(orx.root, 'remotes', host ?? '', '.orx', 'engine')
      const dir = (id: string) => (host ? path.join(engine, 'runs', id) : path.join(orx.data, 'local-runs', id))
      const pidIn = (id: string) => Number(/^pid (\d+)$/m.exec(readFileSync(path.join(dir(id), 'log'), 'utf8'))![1])
      const hold = (name: string) => `${name} on ${place}`
      const launch = await launcher(page, orx, runs, where)

      const finished = await launch('Finished', [loss(1, 0.5), { log: 'before the upgrade' }])
      await finished.ends('done', 0)
      await writes(finished, place, dir(finished.id))
      const running = await launch('Running', [loss(1, 0.5), { hold: hold('running') }, loss(2, 0.25)])
      const closed = await launch('Ended while closed', [{ hold: hold('closed') }, { log: 'nobody watching' }, { exit: 3 }])
      const stopped = await launch('Stopped', [{ hold: hold('stopped') }], 'echo "pid $$"; ')
      const killed = orphans ? await launch('Killed', [{ hold: hold('killed') }]) : undefined
      const leftover = orphans ? await launch('Leftover', 'sleep 3600 & echo "pid $!"') : undefined
      if (leftover) cleanups.push(() => {
        if (!existsSync(path.join(dir(leftover.id), 'log'))) return
        const pid = pidIn(leftover.id)
        if (alive(pid)) process.kill(pid)
      })
      const accepted = host === 'gpu-box' ? await launch('Accepted', [{ hold: hold('accepted') }, { log: 'started again' }]) : undefined
      await Promise.all(['running', 'closed', 'stopped', ...(killed ? ['killed'] : []), ...(accepted ? ['accepted'] : [])].map((name) => runs.reached(hold(name))))
      const scheduler = (...args: string[]) => execFileSync(process.execPath, [FAKE_SLURM, ...args], { env: { ...process.env, HOME: path.join(orx.root, 'remotes', 'cluster') }, encoding: 'utf8' })
      const waiting = async (state: string, title: string, work: RunStep[] | string) => {
        scheduler('next', state)
        return launch(title, work)
      }
      const evicted = slurm ? await waiting('NODE_FAIL', 'Evicted', 'true') : undefined
      if (evicted) await expect.poll(() => existsSync(path.join(dir(evicted.id), 'slurm-terminal.json'))).toBe(true)
      const queued = slurm ? await waiting('PENDING', 'Queued', [{ log: 'waited its turn' }]) : undefined
      const withdrawn = slurm ? await waiting('PENDING', 'Withdrawn', 'true') : undefined
      await leftover?.ends('done', 0)
      const payload = pidIn(stopped.id)
      const lingering = leftover && pidIn(leftover.id)

      await orx.restart('SIGTERM', { ...thisBuild, meanwhile: async () => {
        runs.release(hold('closed'))
        await expect.poll(() => existsSync(path.join(dir(closed.id), 'exit.json'))).toBe(true)
        rmSync(dir(finished.id), { recursive: true, force: true })
        for (const run of [killed, accepted].filter((run) => run !== undefined)) process.kill(-JSON.parse(readFileSync(path.join(dir(run.id), 'wrapper.json'), 'utf8')).pid, 'SIGKILL')
        if (accepted) for (const name of readdirSync(dir(accepted.id))) if (!['launch.json', 'source.tar'].includes(name)) rmSync(path.join(dir(accepted.id), name), { recursive: true })
        if (evicted) {
          const file = path.join(dir(evicted.id), 'slurm-terminal.json')
          const evidence = JSON.parse(readFileSync(file, 'utf8'))
          evidence.since.secs_since_epoch -= 600
          writeFileSync(file, JSON.stringify(evidence))
        }
      } })

      await closed.ends('failed', 3)
      await closed.log('nobody watching\n')
      await finished.log(`${logged(1, 0.5)}before the upgrade\n`)
      await finished.loss([[1, 0.5]])
      runs.release(hold('running'))
      await running.ends('done', 0)
      await running.log(`${logged(1, 0.5)}${logged(2, 0.25)}`)
      await running.loss([[1, 0.5], [2, 0.25]])
      await orx.cli(['exp', 'cancel', stopped.experiment])
      await stopped.ends('cancelled')
      expect(alive(payload)).toBe(false)
      await killed?.ends('lost')
      if (leftover && lingering) {
        expect(alive(lingering)).toBe(true)
        const cleanup = async () => (await page.request.post(`${orx.url}/api/runs/${leftover.id}/cleanup`, { headers: { origin: orx.url } })).json()
        expect(await cleanup()).toBe('accepted')
        await expect.poll(() => alive(lingering)).toBe(false)
        if (!host) {
          await expect.poll(() => existsSync(path.join(dir(leftover.id), 'cleanup.json'))).toBe(true)
          expect(await cleanup()).toBe('nothing_lingering')
        }
      }
      if (accepted) {
        runs.release(hold('accepted'))
        await accepted.ends('done', 0)
        await accepted.log('started again\n')
      }
      if (queued && withdrawn && evicted) {
        await evicted.ends('failed')
        await orx.cli(['exp', 'cancel', withdrawn.experiment])
        await withdrawn.ends('cancelled')
        expect(scheduler('state', withdrawn.id)).toBe('CANCELLED')
        scheduler('start')
        await queued.ends('done', 0)
        await queued.log('waited its turn\n')
      }
      const next = await launch('Launched by this build', [{ log: 'still works' }])
      await next.ends('done', 0)
      await next.log('still works\n')
      await writesTheSame(next, place, dir(next.id))
      if (host) {
        await expect.poll(() => [dir(running.id), path.join(engine, 'run-signals', `${running.id}.json`)].filter(existsSync)).toEqual([])
      }
    })
  }

  test(`a run ${release.version} left on a rented box finishes, and its lease is released`, async ({ page, runs, launchOrx }) => {
    const api = await startOpenResearch('rented-box')
    try {
      const orx = await launchOrx({
        ...lastRelease,
        seed(root) {
          install(path.join(root, 'remotes', 'bin', 'uv'), 'exit 0')
          const config = path.join(root, 'home', '.config', 'openresearch')
          mkdirSync(config, { recursive: true })
          writeFileSync(path.join(config, 'credentials.json'), JSON.stringify({ apiUrl: api.url, token: 'e2e' }))
        },
      })
      const launch = await launcher(page, orx, runs, ['--backend', 'openresearch', '--flavor', 'cpu5c'])
      const finishing = await launch('Finishing', [{ log: 'before' }, { hold: 'rented finish' }, { log: 'after' }])
      const stopped = await launch('Stopped', [{ hold: 'rented stop' }])
      await Promise.all(['rented finish', 'rented stop'].map((name) => runs.reached(name)))
      await writes(finishing, 'a rented box')
      await orx.restart('SIGTERM', thisBuild)

      runs.release('rented finish')
      await finishing.ends('done', 0)
      await finishing.log('before\nafter\n')
      const released = (sandbox: string) => api.leases.filter((lease) => lease.sandbox === sandbox && lease.operation === 'release')
      await expect.poll(() => released('box-1').map(({ agent }) => agent), 'the box itself hears that its output was kept').toContain('orx-host')
      await orx.cli(['exp', 'cancel', stopped.experiment])
      await stopped.ends('cancelled')
      await expect.poll(() => released('box-2').length).toBeGreaterThan(0)
      const next = await launch('Launched by this build', [{ log: 'still works' }])
      await next.ends('done', 0)
      await writesTheSame(next, 'a rented box')
      for (const { sandbox, token, body } of api.leases) expect({ token, body }).toEqual({ token: `Bearer lease-${sandbox}`, body: '{}' })
    } finally {
      await api.close()
    }
  })

  test(`runs ${release.version} left on Modal are followed and stopped by the sandbox they started in`, async ({ page, runs, launchOrx }) => {
    const orx = await launchOrx({
      ...lastRelease,
      env: { ...lastRelease.env, ORX_MODAL_PYTHON: 'fake-modal-python', MODAL_TOKEN_ID: 'ak-e2e', MODAL_TOKEN_SECRET: 'as-e2e' },
      seed(root) {
        const sandboxes = path.join(root, 'sandboxes')
        mkdirSync(sandboxes)
        install(path.join(root, 'bin', 'fake-modal-python'), `export FAKE_MODAL_SANDBOXES='${sandboxes}' PYTHONPATH='${FAKE_MODAL}' PYTHONDONTWRITEBYTECODE=1\nexec python3 "$@"`)
      },
    })
    const sandbox = (id: string) => path.join(orx.root, 'sandboxes', id)
    const launch = await launcher(page, orx, runs, ['--backend', 'modal', '--flavor', 'cpu'])
    const finishing = await launch('Finishing', 'true')
    await finishing.job('sb-1')
    const stopped = await launch('Stopped', 'true')
    await stopped.job('sb-2')
    await writes(finishing, 'Modal')
    await orx.restart('SIGTERM', { ...thisBuild, meanwhile: async () => writeFileSync(sandbox('sb-1'), 'finished') })

    await finishing.ends('done', 0)
    await finishing.log('hello\n')
    await orx.cli(['exp', 'cancel', stopped.experiment])
    await stopped.ends('cancelled', 137)
    expect(readFileSync(sandbox('sb-2'), 'utf8')).toBe('terminated')
    const next = await launch('Launched by this build', 'true')
    await next.job('sb-3')
    await writesTheSame(next, 'Modal')
  })

  test(`this build and ${release.version} find each other’s server and share SSH connections`, async ({ page, launchOrx }) => {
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

  test(`${release.version} still runs on an SSH host this build already used`, async ({ page, runs, launchOrx }) => {
    const newer = await launchOrx(thisBuild)
    const env = { ...lastRelease.env, ORX_E2E_REMOTES: path.join(newer.root, 'remotes') }
    const older = await launchOrx({ ...lastRelease, env })
    const where = ['--backend', 'ssh', '--host', 'gpu-box']
    const first = await (await launcher(page, newer, runs, where))('From this build', [{ hold: 'newer run' }, { log: 'newer' }])
    await runs.reached('newer run')
    const second = await (await launcher(page, older, runs, where))('From the older build', [{ log: 'older' }])
    await second.ends('done', 0)
    await second.log('older\n')
    runs.release('newer run')
    await first.ends('done', 0)
    await first.log('newer\n')
    await older.stop()
  })

  test(`a chat waiting for a run ${release.version} started hears from this build how it ended`, async ({ page, agent, runs, launchOrx }) => {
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
