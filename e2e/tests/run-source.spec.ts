import { execFile, execFileSync } from 'node:child_process'
import { chmodSync, existsSync, readFileSync, readdirSync, symlinkSync, writeFileSync } from 'node:fs'
import { createServer } from 'node:http'
import type { AddressInfo } from 'node:net'
import path from 'node:path'
import { promisify } from 'node:util'
import { expect, test } from '../src/test.ts'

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

  const experiment = /^ *id: *(\S+)/m.exec(cli('create-experiment', project.id, '--title', 'Base', '--run-command', './link.sh'))![1]
  const run = /Run (\S+) submitted/.exec(cli('exp', 'run', experiment, '--backend', 'local'))![1]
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
  const jobs: { submission_id: string; runtime_env: { working_dir: string } }[] = []
  const ray = createServer(async (request, response) => {
    const chunks: Buffer[] = []
    for await (const chunk of request) chunks.push(chunk)
    const body = Buffer.concat(chunks)
    const answer = (status: number, value: unknown = {}) => response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(value))
    if (request.url === '/api/version') return answer(200, { ray_version: '2.9.0' })
    if (request.method === 'PUT') {
      uploads.push({ url: request.url!, chunked: request.headers['transfer-encoding'] === 'chunked', bytes: body })
      return answer(200)
    }
    if (request.method === 'POST') {
      jobs.push(JSON.parse(body.toString()))
      return answer(200, { submission_id: jobs.at(-1)!.submission_id })
    }
    if (request.url!.endsWith('/logs')) return answer(200, { logs: 'trained\n' })
    const job = jobs.find((job) => request.url!.includes(job.submission_id))
    return job ? answer(200, { submission_id: job.submission_id, status: 'SUCCEEDED', start_time: 1, end_time: 2 }) : answer(404)
  })
  await new Promise<void>((resolve) => ray.listen(0, '127.0.0.1', resolve))
  try {
    const orx = await launchOrx({ env: { RAY_DASHBOARD_URL: `http://127.0.0.1:${(ray.address() as AddressInfo).port}` } })
    const project = await orx.createProject('streamed')
    const repo = path.join(orx.env.HOME, 'projects', 'streamed')
    const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: orx.env, encoding: 'utf8' }).trim()
    const cli = async (...args: string[]) => (await promisify(execFile)(orx.binary(), args, { env: orx.env })).stdout

    writeFileSync(path.join(repo, 'train.py'), 'print("trained")\n')
    git('add', '-A')
    git('commit', '-q', '-m', 'Add the training code')
    const commit = git('rev-parse', 'HEAD')

    const experiment = /^ *id: *(\S+)/m.exec(await cli('create-experiment', project.id, '--title', 'Base', '--run-command', 'python train.py'))![1]
    const run = /Run (\S+) submitted/.exec(await cli('exp', 'run', experiment, '--backend', 'ray'))![1]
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
