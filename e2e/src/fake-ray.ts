import { spawnSync } from 'node:child_process'
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http'
import { tmpdir } from 'node:os'
import path from 'node:path'
import { buffer, json } from 'node:stream/consumers'
import { startJob, type Job } from './fake-job.ts'
import { listen } from './listen.ts'
import { anything, checked, type Checked, object, optional, present, record, string } from './shape.ts'

const submissionCheck = object({ entrypoint: string, submission_id: string, metadata: anything, runtime_env: object({ working_dir: string, env_vars: optional(record(string)) }) })
type Submission = Checked<typeof submissionCheck>

export async function startRay() {
  const root = mkdtempSync(path.join(tmpdir(), 'fake-ray-'))
  const jobs = new Map<string, { submission: Submission; job: Job }>()
  const packageFile = (name: string) => path.join(root, name)

  function submit(submission: Submission) {
    const directory = path.join(root, submission.submission_id)
    mkdirSync(directory)
    const zip = packageFile(submission.runtime_env.working_dir.replace('gcs://', ''))
    spawnSync('python3', ['-m', 'zipfile', '-e', zip, directory])
    jobs.set(submission.submission_id, { submission, job: startJob(['bash', '-c', submission.entrypoint], directory, submission.runtime_env.env_vars) })
  }

  const logs = ({ submission, job }: { submission: Submission; job: Job }) =>
    `${job.startedAt.toISOString().replace('T', ' ').replace('.', ',').replace('Z', '')}\tINFO job_manager.py:588 -- Runtime env is setting up.\nRunning entrypoint for job ${submission.submission_id}: ${submission.entrypoint}\n${job.output()}`

  function details({ submission, job }: { submission: Submission; job: Job }) {
    const [status, message] = job.queued()
      ? ['PENDING', 'Job has not started yet. It may be waiting for the runtime environment to be set up.']
      : !job.finishedAt
      ? ['RUNNING', 'Job is currently running.']
      : job.stopped
        ? ['STOPPED', 'Job was intentionally stopped.']
        : job.exitCode === 0
          ? ['SUCCEEDED', 'Job finished successfully.']
          : ['FAILED', `Job entrypoint command failed with exit code ${job.exitCode}, last available logs (truncated to 20,000 chars):\n${logs({ submission, job }).slice(-20_000)}`]
    return {
      type: 'SUBMISSION',
      job_id: null,
      submission_id: submission.submission_id,
      status,
      message,
      entrypoint: submission.entrypoint,
      metadata: submission.metadata,
      start_time: job.startedAt.getTime(),
      end_time: job.queued() ? null : (job.finishedAt?.getTime() ?? null),
      driver_exit_code: job.queued() || job.stopped ? null : (job.exitCode ?? null),
    }
  }

  const answer = async (request: IncomingMessage, response: ServerResponse) => {
    const reply = (value: object) => response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify(value))
    const refuse = (status: number, reason: string) => response.writeHead(status, { 'content-type': 'text/plain' }).end(reason)
    const [, , resource, id, action] = present(request.url).split('/')

    if (resource === 'version') return reply({ version: '4', ray_version: '2.61.0', ray_commit: 'e2e', session_name: 'e2e' })
    if (resource === 'packages' && request.method === 'GET') return existsSync(packageFile(action)) ? response.end() : refuse(404, `Package gcs://${action} does not exist`)
    if (resource === 'packages') {
      writeFileSync(packageFile(action), await buffer(request))
      return response.end()
    }
    if (resource === 'jobs' && request.method === 'POST' && !id) {
      const submission = checked(submissionCheck, await json(request))
      if (jobs.has(submission.submission_id)) return refuse(500, `Job with submission_id ${submission.submission_id} already exists.`)
      submit(submission)
      return reply({ job_id: submission.submission_id, submission_id: submission.submission_id })
    }
    const found = jobs.get(id)
    if (resource !== 'jobs' || !found) return refuse(404, `Job ${id} does not exist`)
    if (action === 'stop') {
      const stopped = !found.job.finishedAt
      found.job.stop(3000).catch(console.error)
      return reply({ stopped })
    }
    if (action === 'logs') return reply({ logs: found.job.queued() ? '' : logs(found) })
    return reply(details(found))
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
