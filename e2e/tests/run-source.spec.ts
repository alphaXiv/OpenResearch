import { execFileSync } from 'node:child_process'
import { chmodSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, symlinkSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import { expect, test } from '../src/test.ts'

const COMMAND = 'cat VERSION; test ! -e internal.txt; echo "lr: 9" > config.yaml; mkdir -p out; echo weights > out/model.pt'

test('a local run takes its files from git, and later keeps only what it created or changed', async ({ launchOrx }) => {
  const orx = await launchOrx()
  const project = await orx.createProject('source')
  const repo = path.join(orx.env.HOME, 'projects', 'source')
  const git = (...args: string[]) => execFileSync('git', ['-C', repo, ...args], { env: orx.env, encoding: 'utf8' }).trim()
  const cli = (...args: string[]) => execFileSync(orx.binary(), args, { env: orx.env, encoding: 'utf8' })
  const status = (run: string) => cli('runs', project.id).split('\n').find((line) => line.startsWith(run))?.split(/\s+/)[1]

  mkdirSync(path.join(repo, 'src'))
  writeFileSync(path.join(repo, 'src', 'train.py'), 'print(1)\n')
  writeFileSync(path.join(repo, 'config.yaml'), 'lr: 1\n')
  writeFileSync(path.join(repo, 'VERSION'), '$Format:%H$\n')
  writeFileSync(path.join(repo, 'internal.txt'), 'not for runs\n')
  writeFileSync(path.join(repo, 'tool.sh'), '#!/bin/sh\n')
  chmodSync(path.join(repo, 'tool.sh'), 0o755)
  symlinkSync('src/train.py', path.join(repo, 'link.py'))
  writeFileSync(path.join(repo, '.gitattributes'), 'VERSION export-subst\ninternal.txt export-ignore\n')
  git('add', '-A')
  git('commit', '-q', '-m', 'Add the training code')

  const experiment = /^ *id: *(\S+)/m.exec(cli('create-experiment', project.id, '--title', 'Base', '--run-command', COMMAND))![1]
  const files = (run: string) => path.join(orx.data, 'local-runs', run, 'repo')
  const runs: string[] = []
  for (let i = 0; i < 4; i++) {
    const run = /Run (\S+) submitted/.exec(cli('exp', 'run', experiment, '--backend', 'local'))![1]
    await expect.poll(() => status(run)).toBe('done')
    expect(readFileSync(path.join(orx.data, 'local-runs', run, 'log'), 'utf8').trim()).toBe(git('rev-parse', 'HEAD'))
    expect(lstatSync(path.join(files(run), 'tool.sh')).mode & 0o100).toBe(0o100)
    expect(lstatSync(path.join(files(run), 'link.py')).isSymbolicLink()).toBe(true)
    runs.push(run)
  }

  const [oldest, , , newest] = runs
  const snapshots = path.join(orx.data, 'source-snapshots')
  expect(existsSync(snapshots) ? readdirSync(snapshots) : []).toEqual([])

  await orx.restart()
  await expect.poll(() => existsSync(path.join(files(oldest), 'src')), { timeout: 30_000 }).toBe(false)
  expect(readdirSync(files(oldest)).sort()).toEqual(['VERSION', 'config.yaml', 'link.py', 'out'])
  expect(readFileSync(path.join(files(oldest), 'config.yaml'), 'utf8')).toBe('lr: 9\n')
  expect(readFileSync(path.join(files(oldest), 'out', 'model.pt'), 'utf8')).toBe('weights\n')
  expect(readFileSync(path.join(files(newest), 'src', 'train.py'), 'utf8')).toBe('print(1)\n')
})
