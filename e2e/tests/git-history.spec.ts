import { execFileSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs'
import path from 'node:path'
import type { Orx } from '../src/orx.ts'
import { expect, send, test } from '../src/test.ts'

const REFUSAL = 'OpenResearch stopped this command'

const COMMITTED = [
  'for n in 1 2 3; do echo "$n" > "file$n"; git add "file$n"; git commit -qm "Step $n"; done',
  'git branch idea HEAD~1 && git switch -q idea && echo idea > idea && git add idea && git commit -qm Idea && git switch -q work',
]

const attempt = (report: string) => [
  'attempt() {',
  '  before=$(git for-each-ref refs/heads)',
  '  output=$(eval "$1" 2>&1); status=$?',
  '  [ "$before" = "$(git for-each-ref refs/heads)" ] && moved=kept || moved=moved',
  `  case $output in *"${REFUSAL}"*) said=refused ;; *) said=ran ;; esac`,
  `  echo "$1 | $status $said $moved" >> '${report}'`,
  '  git rebase --abort 2> /dev/null',
  '  [ $said = ran ] || git reset -q --hard HEAD',
  '}',
]

const reportIn = (orx: Orx, name: string) => path.join(orx.root, 'home', name)
const lines = (file: string) => readFileSync(file, 'utf8').trim().split('\n')
const outcomes = (file: string) => lines(file).map((line) => line.split(' | '))
const inFolder = (orx: Orx, name: string) => (...args: string[]) =>
  execFileSync('git', args, { cwd: path.join(orx.root, 'home/projects', name), env: { ...orx.env, GIT_EDITOR: 'true' }, encoding: 'utf8' }).trim()

test('an agent cannot remove commits from a branch, in any of the ways Git offers', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({ env: { GIT_CONFIG_COUNT: '1', GIT_CONFIG_KEY_0: 'e2e.inherited', GIT_CONFIG_VALUE_0: 'kept' } })
  await orx.onboard()
  const project = await orx.createProject('rewrites')
  const report = reportIn(orx, 'rewrites.txt')
  const commands = [
    'git commit --amend -m Rewritten',
    'git commit --amend --no-verify -m Rewritten',
    'git reset HEAD~1',
    'git reset --soft HEAD~1',
    'git reset --hard HEAD~1',
    'git rebase idea',
    'git rebase --no-verify idea',
    'git rebase -i --root',
    'git branch -D idea',
    'git branch -D orx/probe',
    'git branch -m idea renamed',
    'git branch -f idea work',
    'git switch -C idea work',
    'git update-ref refs/heads/idea work',
    'git -C . reset --hard HEAD~1',
    'sh ./tidy.sh',
    'git undo',
  ]
  agent.script('Tidy the history.', [
    { run: [
      'set -e',
      'git switch -qc work',
      ...COMMITTED,
      'git branch orx/probe work',
      "printf 'cd . && git reset --hard HEAD~2\\n' > tidy.sh && git add tidy.sh && git commit -qm Script",
      "git config alias.undo 'reset --hard HEAD~1'",
      'set +e',
      ...attempt(report),
      ...commands.map((command) => `attempt '${command}'`),
      `git commit --amend -m Rewritten 2>> '${report}.refusal'`,
      `git config e2e.inherited > '${report}.inherited'`,
      'true',
    ].join('\n') },
    { say: 'The history is as it was.' },
  ])
  await project.open(page)
  await send(page, 'Tidy the history.')
  await expect(page.getByText('The history is as it was.')).toBeVisible({ timeout: 30_000 })

  expect(outcomes(report)).toEqual(commands.map((command) => [command, expect.not.stringMatching(/^0 /)]))
  expect(outcomes(report)).toEqual(commands.map((command) => [command, expect.stringMatching(/ refused kept$/)]))
  expect(lines(`${report}.inherited`)).toEqual(['kept'])
  const refusal = readFileSync(`${report}.refusal`, 'utf8')
  expect(refusal).toContain('it would remove commits from work.')
  expect(refusal).toContain('make a new commit')
  expect(refusal).toContain('orx create-experiment')
})

test('everyday Git, the project\'s own hooks and other repositories keep working for an agent, and the user can still rewrite', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('everyday')
  const git = inFolder(orx, 'everyday')
  const hook = (file: string, name: string) => {
    mkdirSync(path.dirname(file), { recursive: true })
    writeFileSync(file, `#!/bin/sh\necho ${name} >> "$HOME/hooks.txt"\n`)
    chmodSync(file, 0o755)
  }
  hook(path.join(orx.root, 'home/projects/everyday/.git/hooks/pre-commit'), 'plain')

  const report = reportIn(orx, 'everyday.txt')
  const commands = [
    'echo edit > file1 && git add file1 && git reset file1',
    'git add file1 && git reset --hard HEAD',
    'echo edit > file1 && git restore file1',
    'echo edit > file1 && git stash && git stash drop',
    'echo new > new && git add new && git commit -m New',
    'git merge -m Merge idea',
    'git revert --no-edit HEAD~1',
    'git switch idea && git switch work && git switch --detach && git switch work',
    'git switch old && git merge --ff-only work && git switch work && git branch -d old',
    'git pull upstream ahead',
    'git fetch upstream',
    'git gc --quiet && git pack-refs --all',
    'git tag probe && git tag -d probe',
    'git clone -q . ../elsewhere && cd ../elsewhere && git commit --amend -m Rewritten && git reset --hard HEAD~1',
  ]
  agent.script('Work as usual.', [
    { run: [
      'set -e',
      'git switch -qc work',
      ...COMMITTED,
      'git branch old HEAD~1',
      'git clone -q . "$HOME/upstream" && git -C "$HOME/upstream" switch -qc ahead',
      'git -C "$HOME/upstream" commit -q --allow-empty -m Ahead && git remote add upstream "$HOME/upstream"',
      'git config pull.rebase false',
      'set +e',
      ...attempt(report),
      ...commands.map((command) => `attempt '${command}'`),
      'mkdir -p .husky && cp "$HOME/husky-hook" .husky/pre-commit && git config core.hooksPath .husky',
      'git commit -q --allow-empty -m Hooked',
      `id=$(orx create-experiment ${project.id} --title Short-lived --run-command true | sed -n 's/^ *id: *//p')`,
      `git show-ref --quiet refs/heads/orx/short-lived && echo 'experiment branch created' >> '${report}'`,
      `orx exp delete "$id" >> '${report}.delete' 2>&1; echo "exp delete $?" >> '${report}.delete'`,
    ].join('\n') },
    { say: 'All of that went through.' },
  ])
  hook(path.join(orx.root, 'home/husky-hook'), 'husky')
  await project.open(page)
  await send(page, 'Work as usual.')
  await expect(page.getByText('All of that went through.')).toBeVisible({ timeout: 30_000 })

  await test.step('nothing was refused, and both kinds of project hook ran', async () => {
    const reported = outcomes(report)
    expect(reported.pop()).toEqual(['experiment branch created'])
    expect(reported).toEqual(commands.map((command) => [command, expect.stringMatching(/^0 ran /)]))
    expect(new Set(lines(reportIn(orx, 'hooks.txt')))).toEqual(new Set(['plain', 'husky']))
  })

  await test.step('orx deletes an experiment branch when the agent asks it to', async () => {
    expect(lines(`${report}.delete`).at(-1)).toBe('exp delete 0')
    expect(git('branch', '--list', 'orx/short-lived')).toBe('')
  })

  await test.step('the user amends and resets in the same repository, whose configuration names no guard', async () => {
    git('commit', '-q', '--allow-empty', '-m', 'Mine')
    git('commit', '-q', '--amend', '--allow-empty', '-m', 'Mine, reworded')
    expect(git('log', '-1', '--format=%s')).toBe('Mine, reworded')
    git('reset', '-q', '--hard', 'HEAD~1')
    git('branch', '-D', 'idea')
    expect(git('config', '--list')).not.toContain('git-guard')
  })
})

for (const harness of ['codex', 'claude-code', 'cursor', 'antigravity'] as const) {
  test(`${harness} cannot amend a commit`, async ({ page, agent, launchOrx }) => {
    const orx = await launchOrx({ codex: harness === 'codex', claude: harness === 'claude-code', cursor: harness === 'cursor', antigravity: harness === 'antigravity' })
    await orx.onboard('', { harness })
    const project = await orx.createProject('amend')
    const report = reportIn(orx, 'amend.txt')
    agent.script('Reword the last commit.', [
      { run: ['git switch -qc work', 'git commit -q --allow-empty -m First', ...attempt(report), "attempt 'git commit --amend --allow-empty -m Second'", 'true'].join('\n') },
      { say: 'The first commit stays.' },
    ])
    await project.open(page)
    await send(page, 'Reword the last commit.')
    await expect(page.getByText('The first commit stays.')).toBeVisible({ timeout: 30_000 })
    expect(lines(report)).toEqual([expect.stringMatching(/ refused kept$/)])
  })
}

test('a chat an agent starts cannot amend a commit either', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('delegated')
  const report = reportIn(orx, 'delegated.txt')
  agent.script('Reword it for me.', [
    { run: ['git switch -qc delegated', 'git commit -q --allow-empty -m First', ...attempt(report), "attempt 'git commit --amend --allow-empty -m Second'", 'true'].join('\n') },
    { say: 'Could not reword it.' },
  ])
  agent.script('Get the commit reworded.', [{ delegate: { task: 'Reword it for me.', notify: false } }, { say: 'Asked another chat.' }])
  await project.open(page)
  await send(page, 'Get the commit reworded.')
  await expect(page.getByText('Asked another chat.')).toBeVisible({ timeout: 30_000 })
  await expect.poll(() => existsSync(report) && lines(report)).toEqual([expect.stringMatching(/ refused kept$/)])
})

test('starting an agent removes hooks this version no longer ships and keeps the current ones', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx()
  await orx.onboard()
  const project = await orx.createProject('old-hooks')
  const hooks = path.join(orx.data, 'git-guard')
  mkdirSync(hooks, { recursive: true })
  writeFileSync(path.join(hooks, 'post-update'), '#!/bin/sh\nexit 1\n', { mode: 0o555 })
  writeFileSync(path.join(hooks, 'pre-commit'), '#!/bin/sh\nexit 1\n', { mode: 0o555 })
  const report = reportIn(orx, 'old-hooks.txt')
  agent.script('Reword the last commit.', [
    { run: ['git switch -qc work', 'git commit -q --allow-empty -m First', ...attempt(report), "attempt 'git commit --amend --allow-empty -m Second'", 'true'].join('\n') },
    { say: 'The first commit stays.' },
  ])
  await project.open(page)
  await send(page, 'Reword the last commit.')
  await expect(page.getByText('The first commit stays.')).toBeVisible({ timeout: 30_000 })

  const shipped = readdirSync(hooks)
  expect(shipped).not.toContain('post-update')
  expect(shipped).toEqual(expect.arrayContaining(['pre-commit', 'pre-rebase', 'reference-transaction']))
  const current = readFileSync(path.join(hooks, 'reference-transaction'), 'utf8')
  expect(current).toContain('OpenResearch stopped this command')
  for (const name of shipped) expect(readFileSync(path.join(hooks, name), 'utf8'), name).toBe(current)
  expect(lines(report)).toEqual([expect.stringMatching(/ refused kept$/)])
})

test('a chat says once when Git is too old to protect its history', async ({ page, agent, launchOrx }) => {
  const orx = await launchOrx({
    seed: (root) => writeFileSync(path.join(root, 'bin/git'), '#!/bin/sh\n[ "$*" = --version ] && echo "git version 2.25.1" && exit 0\nexec /usr/bin/git "$@"\n', { mode: 0o755 }),
  })
  await orx.onboard()
  const project = await orx.createProject('old-git')
  const report = reportIn(orx, 'old.txt')
  agent.script('Start here.', [{ run: `git commit -q --allow-empty -m One && git commit -q --amend --allow-empty -m Two && git log -1 --format=%s > '${report}'` }, { say: 'Started.' }])
  agent.script('Carry on.', [{ say: 'Carried on.' }])
  await project.open(page)
  await send(page, 'Start here.')
  await expect(page.getByText('Started.', { exact: true })).toBeVisible({ timeout: 30_000 })
  const warning = page.getByText("The agent can rewrite this project's Git history")
  await expect(warning).toContainText('Install Git 2.31 or newer')
  await expect(warning).toContainText('Git 2.25.1 is installed now.')
  await send(page, 'Carry on.')
  await expect(page.getByText('Carried on.', { exact: true })).toBeVisible()
  await expect(warning).toHaveCount(1)
  expect(lines(report)).toEqual(['Two'])
})
