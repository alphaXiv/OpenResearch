import { execFile, execFileSync } from 'node:child_process'
import { chmodSync, existsSync, readFileSync, readdirSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http'
import path from 'node:path'
import { buffer } from 'node:stream/consumers'
import { promisify } from 'node:util'
import { listen } from '../src/listen.ts'
import { type Checked, object, parse, present, string } from '../src/shape.ts'
import { expect, test } from '../src/test.ts'

const submission = object({ submission_id: string, runtime_env: object({ working_dir: string }) })

test('a local run takes its files from git, saves no archive, and keeps only its outputs once it finishes', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const project = await orx.createProject('source')
  const repo = path.join(orx.env.HOME, 'projects', 'source')
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: orx.env, encoding: 'utf8' }).trim()
  const cli = (...args: string[]) => execFileSync(orx.binary(), args, { env: orx.env, encoding: 'utf8' })

  writeFileSync(path.join(repo, 'VERSION'), '$Format:%H$\n')
  writeFileSync(path.join(repo, 'internal.txt'), 'not for runs\n')
  writeFileSync(path.join(repo, 'tool.sh'), '#!/bin/sh\ncat VERSION\nls -A | LC_ALL=C sort | tr "\\n" " "\n[ -L link.sh ] && echo linked\necho weights > "$ORX_OUTPUT_DIR/model.pt"\necho scratch > left.txt\n')
  chmodSync(path.join(repo, 'tool.sh'), 0o755)
  symlinkSync('tool.sh', path.join(repo, 'link.sh'))
  writeFileSync(path.join(repo, '.gitattributes'), 'VERSION export-subst\ninternal.txt export-ignore\n')
  git('add', '-A')
  git('commit', '-q', '-m', 'Add the training code')
  const commit = git('rev-parse', 'HEAD')
  writeFileSync(path.join(repo, 'tool.sh'), 'echo uncommitted\n')

  const experiment = present(/^ *id: *(\S+)/m.exec(cli('create-experiment', project.id, '--title', 'Base', '--run-command', './link.sh')))[1]
  const run = present(/Run (\S+) submitted/.exec(cli('exp', 'run', experiment, '--backend', 'local')))[1]
  await expect.poll(() => cli('runs', project.id)).toMatch(new RegExp(`${run} +done`))

  const dir = path.join(orx.data, 'local-runs', run)
  expect(readFileSync(path.join(dir, 'log'), 'utf8').trim().split('\n')).toEqual([commit, '.gitattributes VERSION link.sh tool.sh linked'])
  expect(readdirSync(orx.data).filter((name) => name.startsWith('source-'))).toEqual([])

  await orx.restart()
  await expect.poll(() => existsSync(path.join(dir, 'repo')), { timeout: 50_000 }).toBe(false)
  expect(readFileSync(path.join(dir, 'outputs', 'model.pt'), 'utf8')).toBe('weights\n')
})

test('a remote run streams its committed files and saves no archive', async ({ launchOrx }) => {
  const uploads: { url: string; chunked: boolean; bytes: Buffer }[] = []
  const jobs: Checked<typeof submission>[] = []
  const answerRay = async (request: IncomingMessage, response: ServerResponse) => {
    const url = present(request.url)
    const body = await buffer(request)
    const answer = (status: number, value: unknown = {}) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value))
    if (url === '/api/version') return answer(200, { ray_version: '2.9.0' })
    if (request.method === 'PUT') {
      uploads.push({ url, chunked: request.headers['transfer-encoding'] === 'chunked', bytes: body })
      return answer(200)
    }
    if (request.method === 'POST') {
      const job = parse(submission, body.toString())
      jobs.push(job)
      return answer(200, { submission_id: job.submission_id })
    }
    if (url.endsWith('/logs')) return answer(200, { logs: 'trained\n' })
    const job = jobs.find((job) => url.includes(job.submission_id))
    return job ? answer(200, { submission_id: job.submission_id, status: 'SUCCEEDED', start_time: 1, end_time: 2 }) : answer(404)
  }
  const ray = createServer((request, response) => void answerRay(request, response))
  const address = await listen(ray)
  try {
    const orx = await launchOrx({ env: { RAY_DASHBOARD_URL: address } })
    const project = await orx.createProject('streamed')
    const repo = path.join(orx.env.HOME, 'projects', 'streamed')
    const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: orx.env, encoding: 'utf8' }).trim()
    const cli = async (...args: string[]) => (await promisify(execFile)(orx.binary(), args, { env: orx.env })).stdout

    writeFileSync(path.join(repo, 'train.py'), 'print("trained")\n')
    git('add', '-A')
    git('commit', '-q', '-m', 'Add the training code')
    const commit = git('rev-parse', 'HEAD')

    const experiment = present(/^ *id: *(\S+)/m.exec(await cli('create-experiment', project.id, '--title', 'Base', '--run-command', 'python train.py')))[1]
    const run = present(/Run (\S+) submitted/.exec(await cli('exp', 'run', experiment, '--backend', 'ray')))[1]
    await expect.poll(() => cli('runs', project.id)).toMatch(new RegExp(`${run} +done`))

    expect(uploads).toHaveLength(1)
    expect(uploads[0].url).toBe(`/api/packages/gcs/_ray_pkg_${commit}.zip`)
    expect(uploads[0].chunked).toBe(true)
    expect(uploads[0].bytes.includes('train.py')).toBe(true)
    expect(jobs[0].runtime_env.working_dir).toBe(`gcs://_ray_pkg_${commit}.zip`)
    expect(existsSync(path.join(orx.data, 'store.db'))).toBe(true)
    expect(readdirSync(orx.data).filter((name) => name.startsWith('source-'))).toEqual([])
  } finally {
    ray.close()
  }
})
