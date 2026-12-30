import { readdirSync, readFileSync, rmSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { changed, formats, releaseBinary, written } from '../compat.ts'
import type { Orx } from '../src/orx.ts'
import { anything, checked, object, parse, present } from '../src/shape.ts'
import { send, test as base } from '../src/test.ts'
import {
  BUILT, expect, hasFile, huggingFace, killSupervisor, kubernetes, modal, modalGpu, type Place, prepareLaunches, ray, releaseEnv,
  rentedBox, type Run, slurm, slurmCluster, sshContainer, sshHost, thisBuild, thisComputer, tinker, vercel,
} from '../src/upgrade.ts'

type Launch = Awaited<ReturnType<typeof prepareLaunches>>
type Older = { orx: Orx; launch: Launch; upgrade: (meanwhile?: () => unknown) => Promise<void> }

const test = base.extend<{ startOlder: (binary: string, place: Place) => Promise<Older> }>({
  startOlder: async ({ page, runs, launchOrx }, provide) => {
    const closing: (() => Promise<unknown>)[] = []
    await provide(async (binary, place) => {
      const service = await place.start?.()
      if (service?.close) closing.push(service.close)
      const orx = await launchOrx({ binary, env: { ...releaseEnv, ...service?.env }, seed: service?.seed })
      const launch = await prepareLaunches(page, orx, runs, place)
      return { orx, launch, upgrade: (meanwhile) => orx.restart('SIGTERM', { ...thisBuild, meanwhile }) }
    })
    for (const close of closing) await close()
  },
})

test.describe.configure({ timeout: 120_000 })
test.skip(process.platform === 'win32', 'runs detach differently on Windows')

const linux = process.platform === 'linux'

const loss = (step: number, value: number) => ({ orx: { step, m: { loss: value } } })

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

async function openProgress(page: Page, orx: Orx) {
  await page.goto(orx.url)
  await page.getByRole('button', { name: 'New tab' }).click()
  await page.getByRole('menuitem', { name: 'Progress' }).click()
  return (title: string) => page.getByRole('list', { name: 'Experiments' }).getByRole('listitem').filter({ hasText: title })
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

  for (const place of [sshHost, slurmCluster, thisComputer, tinker, rentedBox, ...(linux ? [sshContainer] : []), huggingFace, kubernetes, ray, modal, modalGpu, vercel]) {
    test(`runs ${version} left on ${place.name} finish or stop in the new version, and a new one works`, async ({ page, startOlder, runs }) => {
      const { orx, launch, upgrade } = await startOlder(RELEASED, place)
      await launch('Baseline', [loss(1, 0.5), { hold: 'baseline' }, loss(2, 0.25), { log: 'baseline finished' }])
      await launch('Unwanted', [{ hold: 'unwanted' }])
      await runs.reached('baseline')
      await runs.reached('unwanted')

      await upgrade()

      const experiment = await openProgress(page, orx)
      await expect(experiment('Baseline')).toContainText('Running')
      await experiment('Unwanted').getByRole('button', { name: 'Stop', exact: true }).click()
      await page.getByRole('dialog').getByRole('button', { name: 'Stop run', exact: true }).click()
      await expect(experiment('Unwanted')).toContainText('Cancelled')
      runs.release('baseline')
      await expect(experiment('Baseline')).toContainText('Done')
      await experiment('Baseline').getByRole('button', { name: 'Logs' }).click()
      await expect(page.getByText('baseline finished')).toBeVisible()
      await page.getByRole('button', { name: 'Progress', exact: true }).click()
      await experiment('Baseline').getByRole('button', { name: 'Baseline', exact: true }).click()
      await expect(page.getByRole('img', { name: /^loss 0\.25/ })).toBeVisible()
      const chart = page.getByRole('group', { name: /Left and right arrow keys read each value/ })
      await chart.press('Home')
      await expect(chart.getByRole('status')).toHaveText(/step.*1.*: loss 0\.5$/)

      const after = await launch('Follow-up', [{ log: 'follow-up finished' }])
      await expect((await openProgress(page, orx))('Follow-up')).toContainText('Done')
      await storesRunsAsRecorded(after, place.name)
    })
  }

  test(`a job still queued on Slurm when ${version} is replaced runs in the new version`, async ({ page, startOlder }) => {
    const { orx, launch, upgrade } = await startOlder(RELEASED, slurmCluster)
    slurm(orx, 'hold')
    await launch('Queued', [{ log: 'queued finished' }])

    await upgrade()

    const experiment = await openProgress(page, orx)
    slurm(orx, 'release')
    await expect(experiment('Queued')).toContainText('Done')
    await experiment('Queued').getByRole('button', { name: 'Logs' }).click()
    await expect(page.getByText('queued finished')).toBeVisible()
  })

  if (linux) test(`runs that ended before or while ${version} was replaced show how they ended in the new version`, async ({ page, startOlder, runs }) => {
    const { orx, launch, upgrade } = await startOlder(RELEASED, slurmCluster)
    const finished = await launch('Baseline', [{ log: 'baseline finished' }])
    const crashed = await launch('Sweep', [{ hold: 'sweep' }, { log: 'out of memory' }, { exit: 3 }])
    const killed = await launch('Remote', [{ hold: 'remote' }], sshHost)
    await runs.reached('sweep')
    await runs.reached('remote')
    await expect((await openProgress(page, orx))('Baseline')).toContainText('Done')

    await upgrade(async () => {
      rmSync(finished.dir, { recursive: true })
      runs.release('sweep')
      await hasFile(crashed, 'exit.json')
      killSupervisor(killed)
    })

    const experiment = await openProgress(page, orx)
    await expect(experiment('Remote')).toContainText('Outcome unavailable')
    await expect(experiment('Sweep')).toContainText('Failed')
    await expect(experiment('Baseline')).toContainText('Done')
    await experiment('Sweep').getByRole('button', { name: 'Logs' }).click()
    await expect(page.getByText('out of memory')).toBeVisible()
    await page.getByRole('button', { name: 'Progress', exact: true }).click()
    await experiment('Baseline').getByRole('button', { name: 'Logs' }).click()
    await expect(page.getByText('baseline finished')).toBeVisible()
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
