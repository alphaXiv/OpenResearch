import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { buffer, json } from 'node:stream/consumers'
import { startJob, type Job } from './fake-job.ts'
import { listen } from './listen.ts'
import { array, checked, type Checked, object, optional, present, record, string } from './shape.ts'

const submissionCheck = object({
  command: array(string),
  environment: optional(record(string)),
  secrets: record(string),
  labels: record(string),
  volumes: array(object({ source: string, path: string, mountPath: string })),
})
type Submission = Checked<typeof submissionCheck>

export const TOKEN = 'hf_e2e'
const NAMESPACE = 'e2e'

export async function startHuggingFace() {
  const root = mkdtempSync(path.join(tmpdir(), 'fake-huggingface-'))
  const jobs = new Map<string, { submission: Submission; job: Job }>()
  const bucket = (source: string, folder: string) => path.join(root, source, folder)

  function submit(submission: Submission) {
    const id = `687fb701029421ae5549d${String(jobs.size + 1).padStart(3, '0')}`
    const directory = path.join(root, id)
    mkdirSync(directory)
    const [volume] = submission.volumes
    const command = submission.command.map((part) => part.replaceAll(`${volume.mountPath}/`, `${bucket(volume.source, volume.path)}/`))
    jobs.set(id, { submission, job: startJob(command, directory, { ...submission.environment, ...submission.secrets }) })
    return id
  }

  function info(id: string) {
    const { submission, job } = present(jobs.get(id), id)
    const { secrets, ...shown } = submission
    const status = job.queued()
      ? { stage: 'SCHEDULING', message: null }
      : !job.finishedAt
      ? { stage: 'RUNNING', message: null }
      : job.stopped
        ? { stage: 'CANCELED', message: null }
        : job.exitCode === 0
          ? { stage: 'COMPLETED', message: null }
          : { stage: 'ERROR', message: `Job failed with exit code: ${job.exitCode}. Reason: Error` }
    return {
      id,
      ...shown,
      secrets: Object.keys(secrets),
      createdAt: job.startedAt.toISOString(),
      ...(job.queued() ? {} : { startedAt: job.startedAt.toISOString(), finishedAt: job.finishedAt?.toISOString() }),
      status,
      owner: { id: '5e9ecfc04957053f60648a3e', name: NAMESPACE, type: 'user' },
    }
  }

  const answer = async (request: IncomingMessage, response: ServerResponse) => {
    const reply = (value: object, status = 200) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value))
    const url = new URL(present(request.url), 'http://huggingface')
    const [, api, resource, namespace, id, action] = url.pathname.split('/')

    if (request.headers.authorization !== `Bearer ${TOKEN}` && namespace !== 'hardware') return reply({ error: 'Invalid username or password.' }, 401)
    if (api === 'fake-upload') {
      const file = path.join(root, url.pathname.slice('/fake-upload/'.length))
      mkdirSync(path.dirname(file), { recursive: true })
      writeFileSync(file, await buffer(request))
      return reply({})
    }
    if (resource === 'whoami-v2') return reply({ type: 'user', id: '5e9ecfc04957053f60648a3e', name: NAMESPACE, orgs: [], auth: { type: 'access_token', accessToken: { displayName: 'e2e', role: 'write' } } })
    if (namespace === 'hardware') return reply([{ name: 'cpu-basic', prettyName: 'CPU Basic', cpu: '2 vCPU', ram: '16 GB', accelerator: null, unitCostMicroUSD: 167, unitCostUSD: 0.000167, unitLabel: 'minute' }])
    if (resource !== 'jobs' || namespace !== NAMESPACE) return reply({ error: 'Not Found' }, 404)
    if (!id && request.method === 'POST') return reply(info(submit(checked(submissionCheck, await json(request)))))
    if (!id) {
      const wanted = url.searchParams.getAll('label').map((label) => label.split('='))
      return reply([...jobs].filter(([, { submission }]) => wanted.every(([label, value]) => submission.labels[label] === value)).map(([id]) => info(id)))
    }
    const found = jobs.get(id)
    if (!found) return reply({ error: 'Job not found' }, 404)
    if (action === 'cancel') {
      await found.job.stop()
      return reply(info(id))
    }
    if (action === 'logs') {
      const hungUp = new AbortController()
      response.once('close', () => hungUp.abort())
      response.writeHead(200, { 'content-type': 'text/event-stream' })
      response.write(': keep-alive\n\n')
      const print = ({ at, text }: { at: string; text: string }) => response.write(`data: ${JSON.stringify({ data: text, timestamp: at })}\n\n`)
      const tail = url.searchParams.get('tail')
      if (!tail) print({ at: found.job.startedAt.toISOString(), text: `===== Job started at ${found.job.startedAt.toISOString().slice(0, 19).replace('T', ' ')} =====` })
      await found.job.follow(tail ? Math.max(0, found.job.lines.length - Number(tail)) : 0, print, hungUp.signal)
      return response.end()
    }
    return action ? reply({ error: 'Not Found' }, 404) : reply(info(id))
  }
  const server = createServer((request, response) => void answer(request, response))
  const url = await listen(server)

  return {
    url,
    async close() {
      await Promise.all([...jobs.values()].map(({ job }) => job.stop()))
      server.closeAllConnections()
      await new Promise((resolve) => server.close(resolve))
      rmSync(root, { recursive: true, force: true })
    },
  }
}
