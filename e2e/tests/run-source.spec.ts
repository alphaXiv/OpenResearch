import { execFileSync } from 'node:child_process'
import { chmodSync, existsSync, readFileSync, readdirSync, symlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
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
