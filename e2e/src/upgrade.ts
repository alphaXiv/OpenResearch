import { execFileSync } from 'node:child_process'
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Page } from '@playwright/test'
import { shapeOf } from '../compat.ts'
import { installScript } from './fake-command.ts'
import { startDocker } from './fake-docker.ts'
import { startOpenResearch, TOKEN as OPENRESEARCH_TOKEN } from './fake-openresearch.ts'
import { startHuggingFace, TOKEN } from './fake-huggingface.ts'
import { startKubernetes } from './fake-kubernetes.ts'
import { startRay } from './fake-ray.ts'
import type { Orx } from './orx.ts'
import type { Runs, RunStep } from './run.ts'
import { anything, type Check, checked, nullish, number, object, parse, present, string } from './shape.ts'
import { expect as baseExpect } from './test.ts'

export const expect = baseExpect.configure({ timeout: 30_000 })
export const BUILT = present(process.env.ORX_E2E_BINARY, 'ORX_E2E_BINARY')
export const thisBuild = { binary: BUILT, env: { ORX_HOST_BIN_DIR: path.dirname(BUILT), ORX_TEST_SPEEDUP: '4' } }
export const releaseEnv = { ORX_TELEMETRY_ENV: 'e2e', ORX_NO_UPDATE_CHECK: '1' }

const FAKE_SLURM = path.join(import.meta.dirname, 'fake-slurm.ts')

type Leases = Awaited<ReturnType<typeof startOpenResearch>>['leases']
export type Service = { leases?: Leases; env?: Record<string, string>; seed?: (root: string) => void; close?: () => Promise<unknown> }
export type Place = {
  name: string
  where: string[]
  start?: () => Service | Promise<Service>
  runDir?: (orx: Orx, id: string) => string
  filesOnHost?: (orx: Orx, id: string) => string[]
  codeWhenCancelled?: number
  serviceLines?: RegExp
}

const engine = (orx: Orx, host: string) => path.join(orx.root, 'remotes', host, '.orx', 'engine')
const runDirOn = (host: string) => (orx: Orx, id: string) => path.join(engine(orx, host), 'runs', id)
const onHost = (host: string) => ({
  runDir: runDirOn(host),
  filesOnHost: (orx: Orx, id: string) => [runDirOn(host)(orx, id), path.join(engine(orx, host), 'run-signals', `${id}.json`)],
})
const inLocalRuns = { runDir: (orx: Orx, id: string) => path.join(orx.data, 'local-runs', id) }
const containerHome = (root: string) => path.join(root, 'remotes', 'trainer-home')

export const sshHost: Place = { name: 'an SSH host', where: ['--backend', 'ssh', '--host', 'gpu-box'], ...onHost('gpu-box') }

export const thisComputer: Place = { name: 'this computer', where: ['--backend', 'local'], ...inLocalRuns }

export const tinker: Place = {
  name: 'this computer for Tinker',
  where: ['--backend', 'tinker'],
  start: () => ({ env: { TINKER_API_KEY: 'e2e' } }),
  ...inLocalRuns,
}

export const slurmCluster: Place = {
  name: 'a Slurm cluster',
  where: ['--backend', 'slurm', '--host', 'cluster'],
  start: () => ({
    seed(root) {
      for (const program of ['sbatch', 'squeue', 'scancel', 'sacct']) installScript(path.join(root, 'remotes', 'bin', program), `exec '${process.execPath}' '${FAKE_SLURM}' ${program} "$@"`)
    },
  }),
  ...onHost('cluster'),
}

export const sshContainer: Place = {
  name: 'a container on an SSH host',
  where: ['--backend', 'ssh', '--host', 'gpu-box', '--container', 'trainer'],
  async start() {
    const docker = await startDocker()
    return { seed: (root) => docker.install(path.join(root, 'remotes', 'bin', 'docker'), containerHome(root)), close: () => docker.close() }
  },
  runDir: runDirOn('gpu-box'),
  filesOnHost: (orx, id) => [runDirOn('gpu-box')(orx, id), path.join(containerHome(orx.root), '.orx', 'runs', id)],
  codeWhenCancelled: 15,
}

export const huggingFace: Place = {
  name: 'Hugging Face',
  where: ['--backend', 'hf', '--flavor', 'cpu-basic'],
  async start() {
    const huggingFace = await startHuggingFace()
    return {
      env: { HF_ENDPOINT: huggingFace.url, HF_TOKEN: TOKEN },
      seed: (root) => installScript(path.join(root, 'home/.config/openresearch/envs/huggingface/bin/python'), `export PYTHONPATH='${path.join(import.meta.dirname, 'fake-huggingface')}' PYTHONDONTWRITEBYTECODE=1\nexec python3 "$@"`),
      close: () => huggingFace.close(),
    }
  },
}

export const kubernetes: Place = {
  name: 'Kubernetes',
  where: ['--backend', 'k8s'],
  async start() {
    const cluster = await startKubernetes()
    return { seed: (root) => cluster.install(path.join(root, 'bin', 'kubectl')), close: () => cluster.close() }
  },
}

export const ray: Place = {
  name: 'Ray',
  where: ['--backend', 'ray'],
  serviceLines: /^.* -- Runtime env is setting up\.\nRunning entrypoint for job .*\n/,
  async start() {
    const cluster = await startRay()
    return { env: { RAY_DASHBOARD_URL: cluster.url }, close: () => cluster.close() }
  },
}

const pythonWith = (sdk: string, root: string, name: string) => {
  const modules = [sdk, 'fake-sandbox'].map((module) => path.join(import.meta.dirname, module)).join(':')
  installScript(path.join(root, 'bin', name), `export FAKE_SANDBOXES='${path.join(root, 'sandboxes')}' PYTHONPATH='${modules}' PYTHONDONTWRITEBYTECODE=1\nexec python3 "$@"`)
}

export const modal: Place = {
  name: 'Modal',
  where: ['--backend', 'modal', '--flavor', 'cpu'],
  start: () => ({
    env: { ORX_MODAL_PYTHON: 'fake-modal-python', MODAL_TOKEN_ID: 'ak-e2e', MODAL_TOKEN_SECRET: 'as-e2e' },
    seed: (root) => pythonWith('fake-modal', root, 'fake-modal-python'),
  }),
  codeWhenCancelled: 137,
}

export const modalGpu: Place = { ...modal, name: 'a Modal GPU', where: ['--backend', 'modal', '--flavor', 't4'] }

export const vercel: Place = {
  name: 'Vercel',
  where: ['--backend', 'vercel'],
  start: () => ({
    env: { ORX_VERCEL_PYTHON: 'fake-vercel-python', VERCEL_OIDC_TOKEN: 'e2e' },
    seed: (root) => pythonWith('fake-vercel', root, 'fake-vercel-python'),
  }),
}

export const rentedBox: Place = {
  name: 'a rented box',
  where: ['--backend', 'openresearch', '--flavor', 'cpu5c'],
  async start() {
    const api = await startOpenResearch('rented-box')
    return {
      leases: api.leases,
      seed(root) {
        installScript(path.join(root, 'remotes', 'bin', 'uv'), 'exit 0')
        const config = path.join(root, 'home', '.config', 'openresearch')
        mkdirSync(config, { recursive: true })
        writeFileSync(path.join(config, 'credentials.json'), JSON.stringify({ apiUrl: api.url, token: OPENRESEARCH_TOKEN }))
      },
      close: api.close,
    }
  },
  runDir(orx, id) {
    const box = readdirSync(path.join(orx.root, 'remotes')).find((host) => existsSync(runDirOn(host)(orx, id)))
    return runDirOn(box ?? 'no box has this run')(orx, id)
  },
}

const kubernetesJob = {
  apiVersion: 'batch/v1',
  kind: 'Job',
  metadata: { name: 'train-{{ORX_RUN}}' },
  spec: { template: { spec: { restartPolicy: 'Never', containers: [{ name: 'train', image: 'python:3.12', command: ['bash', '-c', 'eval "$ORX_SCRIPT"'] }] } } },
}

async function createProject(orx: Orx) {
  const project = await orx.createProject('upgrade')
  const repo = path.join(orx.root, 'home', 'projects', 'upgrade')
  mkdirSync(path.join(repo, '.orx'), { recursive: true })
  writeFileSync(path.join(repo, '.orx', 'k8s.yaml'), JSON.stringify(kubernetesJob))
  for (const args of [['add', '.orx/k8s.yaml'], ['commit', '-qm', 'Add the Kubernetes manifest']]) execFileSync('git', args, { cwd: repo, env: orx.env })
  return project
}

export type Run = Awaited<ReturnType<Awaited<ReturnType<typeof prepareLaunches>>>>

export async function prepareLaunches(page: Page, orx: Orx, runs: Runs, { where, runDir, serviceLines = /^/ }: Pick<Place, 'where' | 'runDir' | 'serviceLines'>) {
  await orx.onboard()
  const project = await createProject(orx)
  const get = async <T>(check: Check<T>, route: string) => {
    const response = await page.request.get(`${orx.url}/api/runs/${route}`)
    await expect(response).toBeOK()
    return checked(check, await response.json())
  }
  return async (title: string, work: RunStep[] | string) => {
    const command = typeof work === 'string' ? work : `echo "pid $BASHPID"; ${runs.script(work)}`
    const created = await orx.cli(['create-experiment', project.id, '--title', title, '--run-command', command])
    const experiment = present(/id: *(\S+)/.exec(created), 'an experiment id')[1]
    const id = present(/Run (\S+) submitted/.exec(await orx.cli(['exp', 'run', experiment, ...where])), 'a run id')[1]
    const log = async () => Buffer.from((await get(object({ data: nullish(string) }), `${id}/log?start=0&end=65536`)).data ?? '', 'base64').toString()
    return {
      id,
      get dir() {
        return present(runDir, 'a run directory')(orx, id)
      },
      cancel: () => orx.cli(['exp', 'cancel', experiment]),
      cleanUp: async (): Promise<unknown> => (await page.request.post(`${orx.url}/api/runs/${id}/cleanup`, { headers: { origin: orx.url } })).json(),
      shape: async () => shapeOf((await get(object({ run: object({ backend: object({ handle: anything }) }) }), id)).run.backend.handle, runDir?.(orx, id)),
      async pid() {
        await expect.poll(log, title).toMatch(/^pid \d+$/m)
        return Number(present(/^pid (\d+)$/m.exec(await log()), 'a pid line')[1])
      },
      ends: (status: string, exitCode?: number) => expect.poll(async () => {
        const { run } = await get(object({ run: object({ status: string, exitCode: nullish(number) }) }), id)
        return { status: run.status, exitCode: run.exitCode }
      }, title).toEqual({ status, exitCode }),
      logs: (text: string) => expect.poll(async () => (await log()).replace(serviceLines, '').replace(/^pid \d+\n/, ''), title).toBe(text),
      charts: (points: number[][]) => expect.poll(async () => (await get(object({ series: object({ loss: anything }) }), `${id}/monitor`)).series.loss, title).toEqual(points),
    }
  }
}

export const alive = (pid: number) => execFileSync('ps', ['-A', '-o', 'pid=,stat='], { encoding: 'utf8' }).split('\n').map((line) => line.trim().split(/\s+/)).some(([id, stat]) => Number(id) === pid && !stat.startsWith('Z'))

export const readJson = <T>(check: Check<T>, run: Run, name: string) => parse(check, readFileSync(path.join(run.dir, name), 'utf8'))
export const writeJson = (run: Run, name: string, value: object) => writeFileSync(path.join(run.dir, name), JSON.stringify(value))
export const hasFile = (run: Run, name: string) => expect.poll(() => existsSync(path.join(run.dir, name)), name).toBe(true)

export const killSupervisor = (run: Run) => process.kill(-readJson(object({ pid: number }), run, 'wrapper.json').pid, 'SIGKILL')

export const slurm = (orx: Orx, ...args: string[]) =>
  execFileSync(process.execPath, [FAKE_SLURM, ...args], { env: { ...process.env, HOME: path.join(orx.root, 'remotes', 'cluster') }, encoding: 'utf8' })
