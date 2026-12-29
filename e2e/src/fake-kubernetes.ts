import { copyFileSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs'
import { once } from 'node:events'
import { spawn } from 'node:child_process'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { text } from 'node:stream/consumers'
import { serveCommand } from './fake-command.ts'
import { startJob, type Job } from './fake-job.ts'
import { anything, array, type Checked, nullish, number, object, optional, parse, present, record, string } from './shape.ts'

const container = object({ name: string, command: nullish(array(string)), env: nullish(array(object({ name: string, value: nullish(string) }))) })
const manifestCheck = object({
  metadata: object({ name: string, namespace: optional(string), labels: nullish(record(string)) }),
  spec: object({ template: object({ metadata: object({ labels: nullish(object({})) }), spec: object({ containers: array(container), terminationGracePeriodSeconds: nullish(number) }) }) }),
})
const draft = object({ metadata: nullish(object({})) })
const patch = object({ spec: anything })
type Manifest = Checked<typeof manifestCheck>
type Running = { manifest: Manifest; pod: string; files: string; job: Job; deletedAt?: Date }

const SOURCE = '/tmp/orx-source'
const JOB_LAGS_POD_MS = 1000
const second = (time: Date) => `${time.toISOString().slice(0, 19)}Z`

export async function startKubernetes() {
  const root = mkdtempSync(path.join(tmpdir(), 'fake-kubernetes-'))
  const jobs = new Map<string, Running>()
  const inPod = (value: string, { files }: { files: string }) => value.replaceAll(SOURCE, `${files}/orx-source`).replaceAll('cd /tmp;', `cd ${files};`)

  function create(manifest: Manifest) {
    const { name } = manifest.metadata
    const files = path.join(root, name)
    mkdirSync(path.join(files, 'orx-source'), { recursive: true })
    const [{ command, env: variables }] = manifest.spec.template.spec.containers
    const env: Record<string, string> = {}
    const expand = (value: string) => value.replace(/\$(\$|\((\w+)\))/g, (reference: string, escaped: string, name: string) => escaped === '$' ? '$' : (env[name] ?? reference))
    for (const { name, value } of present(variables, 'env')) env[name] = expand(inPod(present(value, `the value of ${name}`), { files }))
    jobs.set(name, { manifest, pod: `${name}-x7k2p`, files, job: startJob(present(command, 'a command'), files, env) })
  }

  function jobObject({ manifest, job, deletedAt }: Running) {
    const startTime = second(job.startedAt)
    const status = !job.finishedAt || Date.now() - job.finishedAt.getTime() < JOB_LAGS_POD_MS
      ? { startTime, active: 1, ready: job.queued() || job.finishedAt ? 0 : 1 }
      : job.exitCode === 0
        ? { startTime, succeeded: 1, completionTime: second(job.finishedAt), conditions: [{ type: 'Complete', status: 'True' }] }
        : { startTime, failed: 1, conditions: [{ type: 'Failed', status: 'True', reason: 'BackoffLimitExceeded', message: 'Job has reached the specified backoff limit' }] }
    const metadata = deletedAt ? { ...manifest.metadata, deletionTimestamp: second(deletedAt), finalizers: ['foregroundDeletion'] } : manifest.metadata
    return { ...manifest, metadata, status }
  }

  function podObject({ manifest, pod, job }: Running) {
    const { metadata, spec } = manifest.spec.template
    const startedAt = second(job.startedAt)
    const state = job.queued()
      ? { waiting: { reason: 'ContainerCreating' } }
      : job.finishedAt
      ? { terminated: { exitCode: job.exitCode, reason: job.exitCode ? 'Error' : 'Completed', startedAt, finishedAt: second(job.finishedAt) } }
      : { running: { startedAt } }
    return {
      apiVersion: 'v1',
      kind: 'Pod',
      metadata: { ...metadata, name: pod, namespace: manifest.metadata.namespace, labels: { ...metadata.labels, 'job-name': manifest.metadata.name } },
      spec,
      status: { phase: job.queued() ? 'Pending' : !job.finishedAt ? 'Running' : job.exitCode ? 'Failed' : 'Succeeded', startTime: startedAt, containerStatuses: [{ name: spec.containers[0].name, state }] },
    }
  }

  const kubectl = await serveCommand(async (args, stdin, reply, hungUp) => {
    const option = (name: string) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined)
    const print = (value: object) => {
      reply.out(`${JSON.stringify(value)}\n`)
      return 0
    }
    const missing = (kind: string, name: string) => {
      reply.err(`Error from server (NotFound): ${kind} "${name}" not found\n`)
      return 1
    }
    const ofPod = (name: string) => [...jobs.values()].find(({ pod }) => pod === name)
    const waiting = ({ pod, manifest }: Running) => {
      const [{ name }] = manifest.spec.template.spec.containers
      reply.err(verb === 'logs'
        ? `Error from server (BadRequest): container "${name}" in pod "${pod}" is waiting to start: ContainerCreating\n`
        : `error: Internal error occurred: unable to upgrade connection: container not found ("${name}")\n`)
      return 1
    }
    const [verb, subject, name] = args

    if (verb === 'version') return 0
    if (verb === 'auth') {
      reply.out('yes\n')
      return 0
    }
    if (verb === 'apply') {
      await text(stdin)
      reply.out('secret/orx-env configured\n')
      return 0
    }
    if (verb === 'create') {
      const input = await text(stdin)
      if (args.includes('--dry-run=client')) {
        const manifest = parse(draft, input)
        return print({ ...manifest, metadata: { ...manifest.metadata, namespace: option('-n') } })
      }
      const manifest = parse(manifestCheck, input)
      if (jobs.has(manifest.metadata.name)) {
        reply.err(`Error from server (AlreadyExists): error when creating "STDIN": jobs.batch "${manifest.metadata.name}" already exists\n`)
        return 1
      }
      create(manifest)
      reply.out(`job.batch/${manifest.metadata.name} created\n`)
      return 0
    }
    const selector = option('-l')
    if (verb === 'get' && subject === 'job' && selector) {
      const [label, value] = selector.split('=')
      return print({ apiVersion: 'v1', kind: 'List', items: [...jobs.values()].filter(({ manifest }) => manifest.metadata.labels?.[label] === value).map(jobObject) })
    }
    if (verb === 'get' && subject === 'job') {
      const running = jobs.get(name)
      return running ? print(jobObject(running)) : missing('jobs.batch', name)
    }
    if (verb === 'get' && subject === 'pod') {
      const running = ofPod(name)
      return running ? print(podObject(running)) : missing('pods', name)
    }
    if (verb === 'get' && subject === 'pods') {
      const running = jobs.get(present(selector, '-l').replace('job-name=', ''))
      return print({ apiVersion: 'v1', kind: 'List', items: running ? [podObject(running)] : [] })
    }
    if (verb === 'patch' && subject === 'job') {
      Object.assign(present(jobs.get(name), name).manifest.spec, parse(patch, present(option('-p'), '-p')).spec)
      reply.out(`job.batch/${name} patched\n`)
      return 0
    }
    if (verb === 'cp') {
      const [, pod, file] = present(/^[^/]+\/([^:]+):(.+)$/.exec(name), 'a pod and a file')
      const running = ofPod(pod)
      if (!running) return missing('pods', pod)
      if (running.job.queued()) return waiting(running)
      copyFileSync(subject, inPod(file, running))
      return 0
    }
    if (verb === 'exec') {
      const separator = args.indexOf('--')
      const pod = args[separator - 1]
      const running = ofPod(pod)
      if (!running) return missing('pods', pod)
      if (running.job.queued()) return waiting(running)
      const [program, ...rest] = args.slice(separator + 1).map((arg) => inPod(arg, running))
      const child = spawn(program, rest)
      stdin.pipe(child.stdin)
      child.stdin.on('error', () => {})
      child.stdout.on('data', reply.out)
      child.stderr.on('data', reply.err)
      await once(child, 'close')
      if (child.exitCode) reply.err(`command terminated with exit code ${child.exitCode}\n`)
      return child.exitCode ?? 137
    }
    if (verb === 'logs') {
      const pod = present(args.find((arg) => arg.startsWith('pod/')), 'a pod').slice('pod/'.length)
      const running = ofPod(pod)
      if (!running) return missing('pods', pod)
      if (running.job.queued()) return waiting(running)
      const since = args.find((arg) => arg.startsWith('--since-time='))?.slice('--since-time='.length)
      const from = since ? running.job.lines.findIndex(({ at }) => at.slice(0, 19) >= since.slice(0, 19)) : 0
      await running.job.follow(from < 0 ? running.job.lines.length : from, ({ at, text }) => reply.out(`${at} ${text}\n`), hungUp)
      return 0
    }
    if (verb === 'delete') {
      const job = subject.replace('job/', '')
      const running = jobs.get(job)
      if (!running) return missing('jobs.batch', job)
      running.deletedAt ??= new Date()
      running.job.stop((running.manifest.spec.template.spec.terminationGracePeriodSeconds ?? 30) * 1000).then(() => jobs.delete(job)).catch(console.error)
      reply.out(`job.batch "${job}" deleted\n`)
      return 0
    }
    reply.err(`fake kubectl: ${args.join(' ')} is not faked\n`)
    return 1
  })

  return {
    install: kubectl.install,
    async close() {
      await Promise.all([...jobs.values()].map(({ job }) => job.stop()))
      await kubectl.close()
      rmSync(root, { recursive: true, force: true })
    },
  }
}
